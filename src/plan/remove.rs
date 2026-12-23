//! Planning the removal of recorded files which the plan no longer writes.

use crate::{
    UnitAllocator,
    error::{Error, Message},
    file_system::{self, Place},
    state::{FileKind, FileRecord},
    unit::{Dependency, Remove, SystemUnit, UnitId},
};
use because::Context as _;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use terrarium::{FileId, Filesystem, Kind};

/// What to do about recorded files the plan no longer writes.
#[derive(Default)]
pub(super) struct Removals {
    pub(super) units: Vec<SystemUnit>,
    /// Records to drop without touching the disk, by URI and recorded path.
    pub(super) forget: Vec<(String, String)>,
}

/// Plan removing every recorded file, symlink and directory which is not in
/// `produced`, at the path it was recorded at.
///
/// A record whose path is produced, but which is now known by another URI, is
/// only forgotten. So is one whose path is already gone, or now names something
/// else than what was written, see [`Disk::to_remove`]. A directory is only
/// removed if everything in it is, and is kept while anything produced is
/// inside of it.
///
/// `leaves` are the files and symlinks in `produced`.
pub(super) fn plan(
    fs: &Filesystem,
    root: &Path,
    files: &BTreeMap<String, FileRecord>,
    produced: &HashSet<PathBuf>,
    leaves: &[&Path],
    uri: impl Fn(&Path) -> Option<String>,
    allocator: &UnitAllocator,
) -> Result<Removals, Error> {
    let kept = produced
        .iter()
        .flat_map(|p| p.ancestors())
        .collect::<HashSet<_>>();

    let mut out = Removals::default();
    let mut dropped = Vec::new();

    for (key, file) in files {
        let path = Path::new(&file.path);

        if kept.contains(path) {
            if uri(path).as_deref() != Some(key.as_str()) {
                out.forget.push((key.clone(), file.path.clone()));
            }

            continue;
        }

        dropped.push((key, file));
    }

    if dropped.is_empty() {
        return Ok(out);
    }

    let disk = Disk::new(fs, root, produced, leaves)?;
    let mut removed = HashMap::<PathBuf, UnitId>::new();
    let mut dirs = Vec::new();

    for (key, file) in dropped {
        let Some(place) = disk.to_remove(file)? else {
            out.forget.push((key.clone(), file.path.clone()));
            continue;
        };

        if file.kind == FileKind::Directory {
            dirs.push((key, file, place));
            continue;
        }

        let unit = remove(allocator, key, file, place);
        removed.insert(PathBuf::from(&file.path), unit.id);
        out.units.push(unit);
    }

    // Deepest first, so a directory knows what is removed from it.
    dirs.sort_by_key(|(_, file, _)| Reverse(Path::new(&file.path).components().count()));

    for (key, file, place) in dirs {
        let path = Path::new(&file.path);

        // Holding something which stays.
        let Some(dependencies) = removed_entries(fs, path, &removed)? else {
            out.forget.push((key.clone(), file.path.clone()));
            continue;
        };

        let mut unit = remove(allocator, key, file, place);
        unit.dependencies = dependencies;
        removed.insert(path.to_owned(), unit.id);
        out.units.push(unit);
    }

    Ok(out)
}

fn remove(allocator: &UnitAllocator, uri: &str, file: &FileRecord, place: Place) -> SystemUnit {
    allocator.unit(Remove {
        uri: uri.to_owned(),
        file: file.clone(),
        place,
    })
}

/// What the paths which are not to be removed name on disk.
struct Disk<'a> {
    fs: &'a Filesystem,
    root: &'a Path,
    canonical_root: PathBuf,
    root_id: FileId,
    /// Everything produced which exists, and everything above it.
    produced: HashSet<Place>,
    /// The files and symlinks among what is produced.
    leaves: HashSet<Place>,
}

impl<'a> Disk<'a> {
    fn new(
        fs: &'a Filesystem,
        root: &'a Path,
        produced: &HashSet<PathBuf>,
        leaves: &[&Path],
    ) -> Result<Self, Error> {
        let reading = || Message::ReadingMetadata(root.to_owned());
        let mut above = Above::default();
        let mut places = Vec::new();

        for path in produced {
            above.add(fs, path)?;
            places.extend(place(fs, path)?);
        }

        above.places.extend(places);

        Ok(Disk {
            fs,
            root,
            canonical_root: fs.canonicalize(root).with_context(reading)?,
            root_id: fs.metadata(root).with_context(reading)?.id(),
            produced: above.places,
            leaves: leaves
                .iter()
                .filter_map(|path| place(fs, path).transpose())
                .collect::<Result<_, _>>()?,
        })
    }

    /// What is at the path of `file`, or `None` if it is not to be removed.
    ///
    /// Something above the path may have been replaced by a symlink since it
    /// was written, or be spelled in another way by the plan. So what is there
    /// is left alone if it is:
    ///
    /// * the source it was written from, or anything produced.
    /// * reached through a symlink which is produced.
    /// * in the configuration root, while the path is not.
    fn to_remove(&self, file: &FileRecord) -> Result<Option<Place>, Error> {
        let path = Path::new(&file.path);

        let Some(meta) = file_system::try_open_meta(self.fs, path)? else {
            return Ok(None);
        };

        if file.kind == FileKind::Directory && meta.kind() != Kind::Dir {
            return Ok(None);
        }

        let found = Place::new(self.fs, path, &meta)?;

        if self.produced.contains(&found) || self.is_source(file, found) {
            return Ok(None);
        }

        let mut above = Above::default();
        above.add(self.fs, path)?;

        if !above.places.is_disjoint(&self.leaves) || self.leads_into_root(path)? {
            return Ok(None);
        }

        Ok(Some(found))
    }

    fn is_source(&self, file: &FileRecord, found: Place) -> bool {
        file.source.as_deref().is_some_and(|source| {
            // A source which can't be read is not what was just found.
            place(self.fs, &self.root.join(source)).is_ok_and(|source| source == Some(found))
        })
    }

    /// Whether `path` is outside of the configuration root as written, but in
    /// it on disk.
    fn leads_into_root(&self, path: &Path) -> Result<bool, Error> {
        let inside = |root: &Path| {
            path.strip_prefix(root)
                .is_ok_and(|rest| !rest.components().any(|c| c == Component::ParentDir))
        };

        if inside(self.root) || inside(&self.canonical_root) {
            return Ok(false);
        }

        let Some(parent) = path.parent() else {
            return Ok(false);
        };

        let reading = || Message::ReadingMetadata(parent.to_owned());

        for dir in self
            .fs
            .canonicalize(parent)
            .with_context(reading)?
            .ancestors()
        {
            if self.fs.metadata(dir).with_context(reading)?.id() == self.root_id {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

fn place(fs: &Filesystem, path: &Path) -> Result<Option<Place>, Error> {
    file_system::try_open_meta(fs, path)?
        .map(|meta| Place::new(fs, path, &meta))
        .transpose()
}

/// Every directory and symlink passed through to get to the paths added.
#[derive(Default)]
struct Above {
    seen: HashSet<PathBuf>,
    places: HashSet<Place>,
}

impl Above {
    fn add(&mut self, fs: &Filesystem, path: &Path) -> Result<(), Error> {
        let mut pending = Vec::from_iter(path.parent().map(Path::to_owned));

        while let Some(next) = pending.pop() {
            for dir in next.ancestors() {
                // Everything above it has been seen as well.
                if dir.as_os_str().is_empty() || !self.seen.insert(dir.to_owned()) {
                    break;
                }

                let Some(meta) = file_system::try_open_meta(fs, dir)? else {
                    continue;
                };

                // Each symlink is only followed once, so a loop ends.
                if self.places.insert(Place::new(fs, dir, &meta)?) && meta.kind() == Kind::Symlink {
                    let link = fs
                        .read_link(dir)
                        .with_context(|| Message::ReadingLink(dir.to_owned()))?;

                    pending.push(dir.parent().unwrap_or(dir).join(link));
                }
            }
        }

        Ok(())
    }
}

/// The units removing everything in `dir`, or `None` if something in it is not
/// removed.
fn removed_entries(
    fs: &Filesystem,
    dir: &Path,
    removed: &HashMap<PathBuf, UnitId>,
) -> Result<Option<Vec<Dependency>>, Error> {
    let reading = || Message::ReadingDirectory(dir.to_owned());
    let mut dependencies = Vec::new();

    for entry in fs.read_dir(dir).with_context(reading)? {
        let entry = entry.with_context(reading)?;

        let Some(id) = removed.get(&entry.path()) else {
            return Ok(None);
        };

        dependencies.push(Dependency::Unit(*id));
    }

    Ok(Some(dependencies))
}
