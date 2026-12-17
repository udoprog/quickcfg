//! Planning the removal of recorded files which the plan no longer writes.

use crate::{
    UnitAllocator,
    error::{Error, Message},
    file_system,
    state::{FileKind, FileRecord},
    unit::{Dependency, Remove, SystemUnit, UnitId},
};
use because::Context as _;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use terrarium::{Filesystem, Kind};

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
/// only forgotten. So is one whose path is already gone. A directory is only
/// removed if everything in it is, and is kept while anything produced is
/// inside of it.
pub(super) fn plan(
    fs: &dyn Filesystem,
    files: &BTreeMap<String, FileRecord>,
    produced: &HashSet<PathBuf>,
    uri: impl Fn(&Path) -> Option<String>,
    allocator: &UnitAllocator,
) -> Result<Removals, Error> {
    let kept = produced
        .iter()
        .flat_map(|p| p.ancestors())
        .collect::<HashSet<_>>();

    let mut out = Removals::default();
    let mut removed = HashMap::<PathBuf, UnitId>::new();
    let mut dirs = Vec::new();

    for (key, file) in files {
        let path = Path::new(&file.path);

        if kept.contains(path) {
            if uri(path).as_deref() != Some(key.as_str()) {
                out.forget.push((key.clone(), file.path.clone()));
            }

            continue;
        }

        if file.kind == FileKind::Directory {
            dirs.push((key, file));
            continue;
        }

        if file_system::try_open_meta(fs, path)?.is_none() {
            out.forget.push((key.clone(), file.path.clone()));
            continue;
        }

        let unit = remove(allocator, key, file);
        removed.insert(path.to_owned(), unit.id);
        out.units.push(unit);
    }

    // Deepest first, so a directory knows what is removed from it.
    dirs.sort_by_key(|(_, file)| Reverse(Path::new(&file.path).components().count()));

    for (key, file) in dirs {
        let path = Path::new(&file.path);

        let dependencies = match file_system::try_open_meta(fs, path)? {
            Some(meta) if meta.kind() == Kind::Dir => removed_entries(fs, path, &removed)?,
            _ => None,
        };

        // Missing, or holding something which stays.
        let Some(dependencies) = dependencies else {
            out.forget.push((key.clone(), file.path.clone()));
            continue;
        };

        let mut unit = remove(allocator, key, file);
        unit.dependencies = dependencies;
        removed.insert(path.to_owned(), unit.id);
        out.units.push(unit);
    }

    Ok(out)
}

fn remove(allocator: &UnitAllocator, uri: &str, file: &FileRecord) -> SystemUnit {
    allocator.unit(Remove {
        uri: uri.to_owned(),
        file: file.clone(),
    })
}

/// The units removing everything in `dir`, or `None` if something in it is not
/// removed.
fn removed_entries(
    fs: &dyn Filesystem,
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
