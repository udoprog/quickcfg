//! Walk a directory through a [`Filesystem`], skipping what ignore files
//! exclude.
//!
//! This follows the rules of [`ignore::WalkBuilder`] with hidden files
//! included:
//!
//! * `.ignore` files apply in the walked directories and every directory
//!   above them.
//! * `.gitignore` files and `.git/info/exclude` apply only inside a git
//!   repository (a directory with `.git` or `.jj` in it, or one above it), and
//!   only up to the root of that repository.
//! * The global excludes of git apply inside a repository.
//!
//! The closest ignore file which has a say about a path decides, and `.ignore`
//! files win over `.gitignore` files, which win over `.git/info/exclude`.
//!
//! Symbolic links are listed but never followed, except for the root of the
//! walk. Entries are listed depth first, every directory before what it
//! contains, in the order of their names.

use crate::error::{Error, Message};
use because::Context as _;
use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::io;
use std::path::{Path, PathBuf};
use terrarium::{Filesystem, Kind, Metadata};

/// An entry found by [`walk`].
pub(crate) struct Entry {
    pub(crate) path: PathBuf,
    /// The metadata of the entry, of the link itself for a symbolic link.
    pub(crate) metadata: Metadata,
}

/// Read the global excludes of git from the real filesystem, or nothing if
/// they can't be read.
pub(crate) fn global_excludes() -> Gitignore {
    let (gitignore, error) = Gitignore::global();

    if let Some(error) = error {
        log::debug!("reading the global git excludes: {error}");
    }

    gitignore
}

/// List `root` and everything below it which isn't ignored.
pub(crate) fn walk(
    fs: &dyn Filesystem,
    root: &Path,
    global: &Gitignore,
) -> Result<Vec<Entry>, Error> {
    let metadata = fs
        .symlink_metadata(root)
        .with_context(|| Message::Walking(root.to_owned()))?;

    let is_dir = match metadata.kind() {
        Kind::Dir => true,
        Kind::Symlink => {
            fs.metadata(root)
                .with_context(|| Message::Walking(root.to_owned()))?
                .kind()
                == Kind::Dir
        }
        _ => false,
    };

    let mut entries = vec![Entry {
        path: root.to_owned(),
        metadata,
    }];

    if !is_dir {
        return Ok(entries);
    }

    let mut walker = Walker {
        fs,
        root,
        absolute_root: fs.canonicalize(root).ok(),
        global,
        parents: Vec::new(),
        layers: Vec::new(),
    };

    if let Some(absolute_root) = walker.absolute_root.clone() {
        let mut parents = absolute_root.ancestors().skip(1).collect::<Vec<_>>();
        parents.reverse();

        for parent in parents {
            let layer = Layer::read(fs, parent)?;
            walker.parents.push(layer);
        }
    }

    walker.walk(root, &mut entries)?;
    Ok(entries)
}

struct Walker<'a> {
    fs: &'a dyn Filesystem,
    root: &'a Path,
    /// The canonical path of the root, which the ignore files above the root
    /// are matched against.
    absolute_root: Option<PathBuf>,
    global: &'a Gitignore,
    /// The ignore files above the root, outermost first.
    parents: Vec<Layer>,
    /// The ignore files of the directories being walked, outermost first.
    layers: Vec<Layer>,
}

impl Walker<'_> {
    fn walk(&mut self, dir: &Path, entries: &mut Vec<Entry>) -> Result<(), Error> {
        let mut paths = Vec::new();

        for e in self
            .fs
            .read_dir(dir)
            .with_context(|| Message::Walking(dir.to_owned()))?
        {
            let e = e.with_context(|| Message::Walking(dir.to_owned()))?;
            paths.push(e.path());
        }

        paths.sort();

        self.layers.push(Layer::read(self.fs, dir)?);

        for path in paths {
            let metadata = self
                .fs
                .symlink_metadata(&path)
                .with_context(|| Message::ReadingMetadata(path.clone()))?;

            let is_dir = metadata.kind() == Kind::Dir;

            if self.is_ignored(&path, is_dir) {
                log::debug!("ignoring {}", path.display());
                continue;
            }

            entries.push(Entry {
                path: path.clone(),
                metadata,
            });

            if is_dir {
                self.walk(&path, entries)?;
            }
        }

        self.layers.pop();
        Ok(())
    }

    fn is_ignored(&self, path: &Path, is_dir: bool) -> bool {
        let any_git = self.layers.iter().chain(&self.parents).any(|l| l.has_git);

        let mut ignore = Match::None;
        let mut gitignore = Match::None;
        let mut exclude = Match::None;
        let mut saw_git = false;

        let mut matched = |layer: &Layer, path: &Path| {
            if ignore.is_none() {
                ignore = layer.ignore.matched(path, is_dir).map(|_| ());
            }

            if any_git && !saw_git {
                if gitignore.is_none() {
                    gitignore = layer.gitignore.matched(path, is_dir).map(|_| ());
                }

                if exclude.is_none() {
                    exclude = layer.exclude.matched(path, is_dir).map(|_| ());
                }
            }

            saw_git |= layer.has_git;
        };

        for layer in self.layers.iter().rev() {
            matched(layer, path);
        }

        if let Some(absolute_root) = &self.absolute_root
            && let Ok(relative) = path.strip_prefix(self.root)
        {
            let path = absolute_root.join(relative);

            for layer in self.parents.iter().rev() {
                matched(layer, &path);
            }
        }

        let global = if any_git {
            self.global.matched(path, is_dir).map(|_| ())
        } else {
            Match::None
        };

        ignore.or(gitignore).or(exclude).or(global).is_ignore()
    }
}

/// The ignore files of one directory.
struct Layer {
    ignore: Gitignore,
    gitignore: Gitignore,
    exclude: Gitignore,
    /// If the directory is the root of a repository.
    has_git: bool,
}

impl Layer {
    fn read(fs: &dyn Filesystem, dir: &Path) -> Result<Self, Error> {
        let git = dir.join(".git");
        let git_kind = fs.metadata(&git).ok().map(|m| m.kind());
        let has_git = git_kind.is_some() || fs.metadata(&dir.join(".jj")).is_ok();

        let exclude = match git_kind {
            Some(Kind::File) => common_git_dir(fs, &git)?.map(|d| d.join("info").join("exclude")),
            _ => Some(git.join("info").join("exclude")),
        };

        Ok(Layer {
            ignore: matcher(fs, dir, Some(&dir.join(".ignore")))?,
            gitignore: matcher(fs, dir, Some(&dir.join(".gitignore")))?,
            exclude: matcher(fs, dir, exclude.as_deref())?,
            has_git,
        })
    }
}

/// Build a matcher for the ignore file at `path`, whose patterns are relative
/// to `dir`. It matches nothing if there is no such file.
fn matcher(fs: &dyn Filesystem, dir: &Path, path: Option<&Path>) -> Result<Gitignore, Error> {
    let mut builder = GitignoreBuilder::new(dir);

    if let Some(path) = path
        && let Some(contents) = read(fs, path)?
    {
        const UTF8_BOM: &[u8] = "\u{feff}".as_bytes();
        let contents = contents.strip_prefix(UTF8_BOM).unwrap_or(&contents);

        for line in contents.split(|&b| b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);

            // Like git, lines which aren't UTF-8 are skipped.
            let Ok(line) = std::str::from_utf8(line) else {
                log::warn!("{}: skipping a line which is not UTF-8", path.display());
                continue;
            };

            if let Err(error) = builder.add_line(Some(path.to_owned()), line) {
                log::warn!("{}: {error}", path.display());
            }
        }
    }

    builder
        .build()
        .with_context(|| Message::Walking(dir.to_owned()))
}

/// The common git directory of a worktree whose `.git` is the file at `git`,
/// or `None` if it isn't one.
fn common_git_dir(fs: &dyn Filesystem, git: &Path) -> Result<Option<PathBuf>, Error> {
    let Some(contents) = read(fs, git)? else {
        return Ok(None);
    };

    let first = |contents: &[u8]| {
        let line = contents.split(|&b| b == b'\n').next().unwrap_or_default();
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        String::from_utf8(line.to_vec()).ok()
    };

    let Some(git_dir) = first(&contents)
        .as_deref()
        .and_then(|line| line.strip_prefix("gitdir: "))
        .map(PathBuf::from)
    else {
        return Ok(None);
    };

    let Some(common_dir) = read(fs, &git_dir.join("commondir"))?
        .as_deref()
        .and_then(first)
    else {
        return Ok(None);
    };

    if common_dir.starts_with('.') {
        Ok(Some(git_dir.join(common_dir)))
    } else {
        Ok(Some(PathBuf::from(common_dir)))
    }
}

/// Read the file at `path`, or `None` if there is none.
fn read(fs: &dyn Filesystem, path: &Path) -> Result<Option<Vec<u8>>, Error> {
    match fs.read(path) {
        Ok(contents) => Ok(Some(contents)),
        // A directory with the name of an ignore file has no rules in it.
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::IsADirectory
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e).with_context(|| Message::Reading(path.to_owned())),
    }
}

#[cfg(test)]
mod tests;
