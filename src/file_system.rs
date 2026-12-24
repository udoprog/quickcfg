//! Thread-safe utilities for creating files and directories.

use crate::error::{Error, Message};
use crate::hierarchy::Data;
use crate::os;
use crate::unit::{
    CopyFile, CopyPermissions, CopyTemplate, CreateDir, Dependency, Symlink, SystemUnit,
    UnitAllocator, WriteFile, WriteTemplate,
};
use crate::walk;
use because::Context as _;
use fxhash::FxHashMap;
use ignore::gitignore::Gitignore;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;
use terrarium::{File, FileId, FileTimes, Filesystem, Kind, Metadata, OpenOptions};

/// Synchronized bits of FileSystem.
#[derive(Default)]
pub struct FileSystemInner {
    // TODO: include the system that modified the paths for better diagnostics.
    paths: FxHashMap<PathBuf, Dependency>,
    invalid: bool,
}

/// Helper and tracker of any filesystem modifications.
pub struct FileSystem<'a> {
    fs: &'a Filesystem,
    state_dir: PathBuf,
    allocator: &'a UnitAllocator,
    data: &'a Data,
    /// Plan every file as out of date, whatever its modification time.
    ignore_modified: bool,
    global_excludes: Gitignore,
    inner: Mutex<FileSystemInner>,
}

macro_rules! dependency {
    ($name:ident, $slf:ident, $path:ident) => {{
        let mut inner = $slf.inner.lock().map_err(|_| Message::LockPoisoned)?;

        if let Some(dependency) = inner.paths.get_mut($path) {
            if let Dependency::$name(_) = *dependency {
                return Ok(*dependency);
            }

            return Err(Message::ConflictingPath($path.to_owned()).into());
        }

        let dependency = Dependency::$name($slf.allocator.allocate());
        Ok(*inner.paths.entry($path.to_owned()).or_insert(dependency))
    }};
}

impl<'a> FileSystem<'a> {
    /// Create new, thread-safe file utilities.
    pub fn new(
        fs: &'a Filesystem,
        state_dir: &Path,
        allocator: &'a UnitAllocator,
        data: &'a Data,
    ) -> FileSystem<'a> {
        FileSystem {
            fs,
            state_dir: state_dir.to_owned(),
            allocator,
            data,
            ignore_modified: false,
            global_excludes: Gitignore::empty(),
            inner: Mutex::new(FileSystemInner::default()),
        }
    }

    /// The filesystem files are planned against.
    pub fn fs(&self) -> &'a Filesystem {
        self.fs
    }

    /// Plan copying every file, even those which look up to date.
    pub(crate) fn ignoring_modified_times(mut self) -> Self {
        self.ignore_modified = true;
        self
    }

    /// Skip what the global excludes of git name when walking a directory
    /// inside a repository.
    pub fn with_global_excludes(mut self) -> Self {
        self.global_excludes = walk::global_excludes();
        self
    }

    /// List `root` and everything below it which isn't ignored.
    pub(crate) fn walk(&self, root: &Path) -> Result<Vec<walk::Entry>, Error> {
        walk::walk(self.fs, root, &self.global_excludes)
    }

    /// Validate that we haven't created any conflicting files.
    /// Logs details and errors in case duplicates are registered.
    pub fn validate(self) -> Result<(), Error> {
        let inner = self.inner.lock().map_err(|_| Message::LockPoisoned)?;

        if !inner.invalid {
            return Ok(());
        }

        Err(Message::ConflictingPaths.into())
    }

    /// Access or allocate a file dependency of the given path.
    pub fn file_dependency(&self, path: &Path) -> Result<Dependency, Error> {
        dependency!(File, self, path)
    }

    /// Access or allocate a directory dependency of the given path.
    pub fn dir_dependency(&self, path: &Path) -> Result<Dependency, Error> {
        dependency!(Dir, self, path)
    }

    /// Try to create a symlink at `path` which leads to `to`, replacing one
    /// which leads elsewhere. One which leads there is kept, however its target
    /// is written.
    pub fn link_to(
        &self,
        to: &Path,
        path: &Path,
        meta: Option<&Metadata>,
    ) -> Result<Option<SystemUnit>, Error> {
        if meta.is_some_and(|m| m.kind() == Kind::Symlink) && self.leads_to(path, to)? {
            return Ok(None);
        }

        self.symlink(to, path, self.relative_link(to, path)?, meta)
    }

    /// Whether the target of the symlink at `path` names the same thing as
    /// `to`. What can't be looked up does not.
    fn leads_to(&self, path: &Path, to: &Path) -> Result<bool, Error> {
        let link = self
            .fs
            .read_link(path)
            .with_context(|| Message::ReadingLink(path.to_owned()))?;

        let target = path.parent().unwrap_or(path).join(link);
        let place = |path: &Path| Place::of(self.fs, path).ok().flatten();
        Ok(place(&target).is_some_and(|target| place(to) == Some(target)))
    }

    /// The target of a symlink at `path` which leads to `to`, relative to the
    /// directory `path` is in.
    ///
    /// The system follows `..` from where that directory is on disk, which is
    /// somewhere else than its path says if anything in it is a symlink.
    fn relative_link(&self, to: &Path, path: &Path) -> Result<PathBuf, Error> {
        let Some(parent) = path.parent() else {
            return Ok(to.to_owned());
        };

        // Resolved in both, so that they still have it in common. What follows
        // in `to` is kept, as symlinks there may be meant to be changed.
        let shared = parent
            .components()
            .zip(to.components())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a)
            .collect::<PathBuf>();

        let target = match to.strip_prefix(&shared) {
            Ok(rest) if !shared.as_os_str().is_empty() => self.resolve(&shared)?.join(rest),
            _ => to.to_owned(),
        };

        let link = Self::path_relative_from(&target, &self.resolve(parent)?);
        Ok(link.unwrap_or_else(|| to.to_owned()))
    }

    /// Where `dir` is on disk, or will be once the directories missing from it
    /// are created.
    fn resolve(&self, dir: &Path) -> Result<PathBuf, Error> {
        for existing in dir.ancestors() {
            if !self.is_dir(existing) {
                continue;
            }

            let real = self
                .fs
                .canonicalize(existing)
                .with_context(|| Message::ReadingMetadata(existing.to_owned()))?;

            return Ok(match dir.strip_prefix(existing) {
                Ok(rest) => real.join(rest),
                Err(..) => real,
            });
        }

        Ok(dir.to_owned())
    }

    /// Try to create a symlink, replacing one which points elsewhere.
    pub fn symlink(
        &self,
        from: &Path,
        path: &Path,
        link: PathBuf,
        meta: Option<&Metadata>,
    ) -> Result<Option<SystemUnit>, Error> {
        let remove = match meta {
            Some(meta) => {
                if meta.kind() != Kind::Symlink {
                    return Err(Message::NotASymlink(path.to_owned()).into());
                }

                let actual_link = self
                    .fs
                    .read_link(path)
                    .with_context(|| Message::ReadingLink(path.to_owned()))?;

                if actual_link == link {
                    return Ok(None);
                }

                true
            }
            None => false,
        };

        let mut unit = self.allocator.unit(Symlink {
            from: from.to_owned(),
            remove,
            path: path.to_owned(),
            link,
        });

        if let Some(parent) = path.parent()
            && !self.is_dir(parent)
        {
            unit.dependencies.push(self.dir_dependency(parent)?);
        }

        unit.provides.push(self.file_dependency(path)?);
        Ok(Some(unit))
    }

    /// Optionally set up if we should copy a file.
    ///
    /// This is true if:
    ///
    /// * The destination file does not exist.
    /// * The destination file has a modified timestamp less than the source file.
    pub fn copy_file(
        &self,
        from: &Path,
        from_meta: &Metadata,
        to: &Path,
        to_meta: Option<&Metadata>,
        template: bool,
    ) -> Result<Option<SystemUnit>, Error> {
        let from_modified = match self.should_copy_file(from_meta, to, to_meta, template)? {
            Some(modified) => modified,
            // The contents are up to date, but the permissions might still have drifted.
            None => return self.copy_permissions(from, from_meta, to, to_meta),
        };

        let mut unit = if template {
            self.allocator.unit(CopyTemplate {
                from: from.to_owned(),
                from_modified,
                to: to.to_owned(),
                to_exists: to_meta.is_some(),
            })
        } else {
            self.allocator.unit(CopyFile {
                from: from.to_owned(),
                from_modified,
                to: to.to_owned(),
                to_exists: to_meta.is_some(),
            })
        };

        if let Some(parent) = to.parent()
            && !self.is_dir(parent)
        {
            unit.dependencies.push(self.dir_dependency(parent)?);
        }

        unit.provides.push(self.file_dependency(to)?);
        Ok(Some(unit))
    }

    /// Set up writing a rendered template, unless the destination already has
    /// the same contents.
    pub fn write_template(
        &self,
        from: &Path,
        from_meta: &Metadata,
        to: &Path,
        to_meta: Option<&Metadata>,
        content: Vec<u8>,
    ) -> Result<Option<SystemUnit>, Error> {
        if let Some(to_meta) = to_meta {
            if to_meta.kind() != Kind::File {
                return Err(Message::NotAFile(to.to_owned()).into());
            }

            let existing = self
                .fs
                .read(to)
                .with_context(|| Message::Reading(to.to_owned()))?;

            if existing == content {
                return self.copy_permissions(from, from_meta, to, Some(to_meta));
            }
        }

        let mut unit = self.allocator.unit(WriteTemplate {
            from: from.to_owned(),
            to: to.to_owned(),
            content,
        });

        if let Some(parent) = to.parent()
            && !self.is_dir(parent)
        {
            unit.dependencies.push(self.dir_dependency(parent)?);
        }

        unit.provides.push(self.file_dependency(to)?);
        Ok(Some(unit))
    }

    /// Set up writing generated contents to a file, creating its parent
    /// directories as needed, unless it already has the same contents.
    pub fn write_file(&self, to: &Path, content: Vec<u8>) -> Result<Vec<SystemUnit>, Error> {
        if let Some(to_meta) = self.try_open_meta(to)? {
            if to_meta.kind() != Kind::File {
                return Err(Message::NotAFile(to.to_owned()).into());
            }

            let existing = self
                .fs
                .read(to)
                .with_context(|| Message::Reading(to.to_owned()))?;

            if existing == content {
                return Ok(Vec::new());
            }
        }

        let mut units = Vec::new();

        let mut unit = self.allocator.unit(WriteFile {
            to: to.to_owned(),
            content,
        });

        if let Some(parent) = to.parent()
            && !self.is_dir(parent)
        {
            units.extend(self.create_dir_all(parent)?);
            unit.dependencies.push(self.dir_dependency(parent)?);
        }

        unit.provides.push(self.file_dependency(to)?);
        units.push(unit);
        Ok(units)
    }

    /// Set up a unit to sync permissions onto an existing destination file, if
    /// they differ from the source.
    fn copy_permissions(
        &self,
        from: &Path,
        from_meta: &Metadata,
        to: &Path,
        to_meta: Option<&Metadata>,
    ) -> Result<Option<SystemUnit>, Error> {
        // A missing destination is always copied wholesale.
        let Some(to_meta) = to_meta else {
            return Ok(None);
        };

        if !os::permissions_differ(from_meta, to_meta) {
            return Ok(None);
        }

        let mut unit = self.allocator.unit(CopyPermissions {
            from: from.to_owned(),
            to: to.to_owned(),
        });

        unit.provides.push(self.file_dependency(to)?);
        Ok(Some(unit))
    }

    /// Recursively set up units with dependencies to create the given directories.
    pub fn create_dir_all(&self, dir: &Path) -> Result<Vec<SystemUnit>, Error> {
        let mut inner = self.inner.lock().map_err(|_| Message::LockPoisoned)?;

        let dirs = {
            // Directory is already being created.
            if inner.paths.contains_key(dir) {
                return Ok(vec![]);
            }

            if self.is_dir(dir) {
                return Ok(vec![]);
            }

            let mut dirs = Vec::new();

            let mut c = dir;
            dirs.push(c);

            // Build up collection to create until we have found what we wanted.
            while let Some(parent) = c.parent() {
                if self.is_dir(parent) {
                    break;
                }

                if inner.paths.contains_key(parent) {
                    break;
                }

                dirs.push(parent);
                c = parent;
            }

            dirs
        };

        let mut out = Vec::new();

        for dir in dirs.into_iter().rev() {
            let mut unit = self.allocator.unit(CreateDir(dir.to_owned()));
            let current_dependency = Dependency::Dir(unit.id);
            let dependency = *inner
                .paths
                .entry(dir.to_owned())
                .or_insert(current_dependency);

            // Someone else is creating this dependency.
            if dependency != current_dependency {
                // Other system is creating the directory, do nothing!
                if let Dependency::Dir(_) = dependency {
                    continue;
                }

                return Err(Message::NotCreatedAsDirectory(dir.to_owned()).into());
            }

            unit.provides.push(dependency);

            if let Some(parent) = dir.parent() {
                unit.dependencies.extend(inner.paths.get(parent).cloned());
            }

            out.push(unit);
        }

        Ok(out)
    }

    /// Get the state path for the given ID.
    pub fn state_path(&self, id: &str) -> PathBuf {
        self.state_dir.join(id)
    }

    /// Try to open metadata, unless the file does not exist.
    ///
    /// If the file does not exist, returns `None`. Fails if something above it
    /// is not a directory, since nothing can be written there.
    pub fn try_open_meta(&self, p: &Path) -> Result<Option<Metadata>, Error> {
        match self.fs.symlink_metadata(p) {
            Ok(m) => Ok(Some(m)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| Message::ReadingMetadata(p.to_owned())),
        }
    }

    /// Whether `path` is a directory, following symlinks.
    pub(crate) fn is_dir(&self, path: &Path) -> bool {
        self.fs.metadata(path).is_ok_and(|m| m.kind() == Kind::Dir)
    }

    /// Whether `path` is a file, following symlinks.
    pub(crate) fn is_file(&self, path: &Path) -> bool {
        is_file(self.fs, path)
    }

    /// Test if we should create the destination directory.
    pub fn should_create_dir(path: &Path, meta: Option<&Metadata>) -> Result<bool, Error> {
        let meta = match meta {
            Some(meta) => meta,
            None => return Ok(true),
        };

        if meta.kind() != Kind::Dir {
            return Err(Message::NotADirectory(path.to_owned()).into());
        }

        Ok(false)
    }

    /// Construct a relative path from a provided base directory path to the provided path
    ///
    /// ```rust
    /// use quickcfg::FileSystem;
    /// use std::path::PathBuf;
    ///
    /// let baz: PathBuf = "/foo/bar/baz".into();
    /// let bar: PathBuf = "/foo/bar".into();
    /// let quux: PathBuf = "/foo/bar/quux".into();
    /// assert_eq!(FileSystem::path_relative_from(&bar, &baz), Some("../".into()));
    /// assert_eq!(FileSystem::path_relative_from(&baz, &bar), Some("baz".into()));
    /// assert_eq!(FileSystem::path_relative_from(&quux, &baz), Some("../quux".into()));
    /// assert_eq!(FileSystem::path_relative_from(&baz, &quux), Some("../baz".into()));
    /// assert_eq!(FileSystem::path_relative_from(&bar, &quux), Some("../".into()));
    /// ```
    pub fn path_relative_from(path: &Path, base: &Path) -> Option<PathBuf> {
        // Adapted from:
        // https://github.com/Manishearth/pathdiff/blob/f64de9f529424c43fe07cd5f16f4160c6fdab224/src/lib.rs
        use std::path::Component;

        if path.is_absolute() != base.is_absolute() {
            if path.is_absolute() {
                return Some(PathBuf::from(path));
            } else {
                return None;
            }
        }

        let mut ita = path.components();
        let mut itb = base.components();

        let mut comps = Vec::new();

        loop {
            match (ita.next(), itb.next()) {
                (None, None) => break,
                (Some(a), None) => {
                    comps.push(a);
                    comps.extend(ita.by_ref());
                    break;
                }
                (None, _) => comps.push(Component::ParentDir),
                (Some(a), Some(b)) if comps.is_empty() && a == b => (),
                (Some(a), Some(Component::CurDir)) => comps.push(a),
                (Some(_), Some(Component::ParentDir)) => return None,
                (Some(a), Some(_)) => {
                    comps.push(Component::ParentDir);
                    for _ in itb {
                        comps.push(Component::ParentDir);
                    }
                    comps.push(a);
                    comps.extend(ita.by_ref());
                    break;
                }
            }
        }

        Some(comps.iter().map(|c| c.as_os_str()).collect())
    }

    /// Update timestamps for the given path.
    pub fn touch(fs: &Filesystem, path: &Path, timestamp: &SystemTime) -> Result<(), Error> {
        fs.set_times(path, FileTimes::new().set_modified(*timestamp))
            .with_context(|| Message::UpdatingTimestamps(path.to_owned()))?;
        Ok(())
    }

    /// Test if we should copy the file.
    ///
    /// This is true if:
    ///
    /// * The destination file does not exist.
    /// * The destination file has a modified timestamp less than the source file.
    fn should_copy_file(
        &self,
        from: &Metadata,
        to: &Path,
        to_meta: Option<&Metadata>,
        template: bool,
    ) -> Result<Option<SystemTime>, Error> {
        let from_modified = from
            .modified()
            .with_context(|| Message::ComparingModified(to.to_owned()))?;

        let to_meta = match to_meta {
            Some(to_meta) => to_meta,
            None => return Ok(Some(from_modified)),
        };

        if to_meta.kind() != Kind::File {
            return Err(Message::NotAFile(to.to_owned()).into());
        }

        let to_modified = to_meta
            .modified()
            .with_context(|| Message::ComparingModified(to.to_owned()))?;

        let modified = if template {
            // use the modification time of the hierarchy if modified more recently.
            match self.data.last_modified.as_ref() {
                Some(data_modified) if from_modified < *data_modified => data_modified,
                _ => &from_modified,
            }
        } else {
            &from_modified
        };

        if self.ignore_modified || *modified != to_modified {
            return Ok(Some(*modified));
        }

        Ok(None)
    }
}

/// Read the metadata of `path` without following a symlink there, or `None`
/// if nothing is there, also when something above it is not a directory.
pub(crate) fn try_open_meta(fs: &Filesystem, path: &Path) -> Result<Option<Metadata>, Error> {
    match fs.symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) => match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Ok(None),
            _ => Err(e).with_context(|| Message::ReadingMetadata(path.to_owned())),
        },
    }
}

/// What a path names on disk, which is the same for every path naming it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Place {
    id: FileId,
    /// The directory it is in, to tell hard links apart. Unset for a
    /// directory, which has none.
    parent: Option<FileId>,
}

impl Place {
    /// The place of `path`, or `None` if nothing is there.
    pub(crate) fn of(fs: &Filesystem, path: &Path) -> Result<Option<Self>, Error> {
        try_open_meta(fs, path)?
            .map(|meta| Place::new(fs, path, &meta))
            .transpose()
    }

    /// The place of `path`, given its metadata as [`try_open_meta`] reads it.
    pub(crate) fn new(fs: &Filesystem, path: &Path, meta: &Metadata) -> Result<Self, Error> {
        let parent = if meta.kind() == Kind::Dir {
            None
        } else {
            let parent = match path.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent,
                _ => Path::new("."),
            };

            let meta = fs
                .metadata(parent)
                .with_context(|| Message::ReadingMetadata(parent.to_owned()))?;

            Some(meta.id())
        };

        Ok(Place {
            id: meta.id(),
            parent,
        })
    }
}

/// Whether `path` is a file, following symlinks.
pub(crate) fn is_file(fs: &Filesystem, path: &Path) -> bool {
    fs.metadata(path).is_ok_and(|m| m.kind() == Kind::File)
}

/// What gives a file written by [`replace`] its permissions.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Permissions<'a> {
    /// The file it replaces, or the defaults if there is none.
    Keep,
    /// The given file.
    Of(&'a Path),
}

/// Put a new file at `path`, replacing any there, once `fill` has written all
/// of it. If anything fails, what is at `path` stays as it was.
///
/// It is written to a temporary file beside `path`, whose name only depends on
/// that of `path`, so that one left by a run which was killed is replaced by
/// the next. Another run which is still writing it is not told apart from
/// that, and fails once it finds its file gone, rather than moving what it did
/// not write into place.
///
/// Where the permissions are those of another file, nobody else can open the
/// temporary file until it has them.
pub(crate) fn replace(
    fs: &Filesystem,
    path: &Path,
    permissions: Permissions<'_>,
    fill: impl FnOnce(&mut File) -> Result<(), Error>,
) -> Result<(), Error> {
    let like = match permissions {
        Permissions::Keep => is_file(fs, path).then_some(path),
        Permissions::Of(from) => Some(from),
    };

    let temporary = temporary_path(path);

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);

    if like.is_some() {
        os::only_for_owner(&mut options);
    }

    let mut file = create_temporary(fs, &temporary, || fs.open_with(&temporary, &options))
        .with_context(|| Message::Creating(temporary.clone()))?;

    let result = fill(&mut file).and_then(|()| match like {
        Some(like) => os::copy_permissions(fs, like, &temporary),
        None => Ok(()),
    });

    // While it is open, since nothing else can have its id until then.
    let ours = is_at(fs, &file, &temporary)?;

    // Windows does not move or remove an open file.
    drop(file);

    if !ours {
        return Err(Message::WrittenByAnother(path.to_owned()).into());
    }

    let result = result.and_then(|()| {
        fs.rename(&temporary, path)
            .with_context(|| Message::Writing(path.to_owned()))
    });

    if result.is_err() {
        // What went wrong first says more than failing to clean up after it.
        let _ = fs.remove_file(&temporary);
    }

    result
}

/// Put a new file with the given contents at `path`, see [`replace`].
pub(crate) fn replace_with(
    fs: &Filesystem,
    path: &Path,
    permissions: Permissions<'_>,
    contents: &[u8],
) -> Result<(), Error> {
    use std::io::Write as _;

    replace(fs, path, permissions, |file| {
        file.write_all(contents)
            .with_context(|| Message::Writing(path.to_owned()))
    })
}

/// Point the symlink at `path` to `link`, without a moment where there is
/// none.
pub(crate) fn replace_link(fs: &Filesystem, path: &Path, link: &Path) -> io::Result<()> {
    let temporary = temporary_path(path);
    create_temporary(fs, &temporary, || fs.symlink(link, &temporary))?;

    // Windows does not replace a symlink to a directory.
    let removed = if cfg!(windows) {
        fs.remove_file(path)
    } else {
        Ok(())
    };

    let result = removed.and_then(|()| fs.rename(&temporary, path));

    if result.is_err() {
        let _ = fs.remove_file(&temporary);
    }

    result
}

/// Call `create`, removing what is at the path it creates if that is taken.
fn create_temporary<T>(
    fs: &Filesystem,
    path: &Path,
    create: impl Fn() -> io::Result<T>,
) -> io::Result<T> {
    match create() {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        result => return result,
    }

    match fs.remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }

    create()
}

/// Whether `file` is what is at `path`.
fn is_at(fs: &Filesystem, file: &File, path: &Path) -> Result<bool, Error> {
    let reading = || Message::ReadingMetadata(path.to_owned());

    let Some(there) = try_open_meta(fs, path)? else {
        return Ok(false);
    };

    Ok(file.metadata().with_context(reading)?.id() == there.id())
}

/// The name is hashed to not go over the length limit when that of `path` is
/// near it.
pub(crate) fn temporary_path(path: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};

    let mut state = fxhash::FxHasher64::default();
    path.file_name().hash(&mut state);
    path.with_file_name(format!(".qc-{:016x}.tmp", state.finish()))
}

/// Write `contents` to `path`, replacing what a file there has, like
/// [`std::fs::write`].
pub(crate) fn write(fs: &Filesystem, path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write as _;

    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    fs.open_with(path, &options)?.write_all(contents)
}
