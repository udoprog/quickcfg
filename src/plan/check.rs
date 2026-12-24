//! Checking what a plan would overwrite against what was last written, before
//! anything runs.

use super::{Change, Listed, Plan, describe_change};
use crate::{
    UnitId,
    error::{Error, Message},
    file_system,
    state::{FileKind, FileRecord, State},
    unit::{self, Unit},
};
use because::Context as _;
use fanfare::Scope;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use terrarium::{Filesystem, Kind};

/// Why a path stops a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    /// It was changed since it was last written.
    Modified,
    /// It was never written, and differs from what would be.
    Untracked,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Modified => "modified",
            Reason::Untracked => "untracked",
        }
    }

    pub(super) fn describe(self) -> &'static str {
        match self {
            Reason::Modified => "changed since qc wrote it",
            Reason::Untracked => "not written by qc",
        }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

/// A path the plan would overwrite or remove.
#[derive(Debug, Clone, Serialize)]
pub struct Conflict {
    /// The unit which writes or removes it.
    pub unit: UnitId,
    pub path: PathBuf,
    pub reason: Reason,
    /// From what is there to what would be written, if anything.
    #[serde(skip)]
    pub change: Change,
}

/// What checking a plan found.
#[derive(Debug, Default)]
pub struct Check {
    pub conflicts: Vec<Conflict>,
    /// Records to write for up to date paths and parent directories, by URI:
    /// those not recorded yet, recorded for a system which is now described
    /// differently, or recorded with other contents than the configuration
    /// writes.
    pub adopt: Vec<(String, FileRecord)>,
    /// Records to drop, by URI and recorded path.
    pub forget: Vec<(String, String)>,
}

impl Check {
    /// Print each conflict with a diff, then fail unless `force`.
    pub fn guard(&self, force: bool, scope: &Scope) -> Result<(), Error> {
        if self.conflicts.is_empty() {
            return Ok(());
        }

        super::render::conflicts(&self.conflicts).print(scope);

        if force {
            scope.warning(format_args!(
                "overwriting {} path(s) (--force)",
                self.conflicts.len()
            ));
            return Ok(());
        }

        Err(Message::Conflicts(self.conflicts.len()).into())
    }

    /// Record what was adopted and forget what was dropped.
    pub fn record(self, state: &mut State<'_>) {
        for (uri, file) in self.adopt {
            state.record_file(uri, file);
        }

        for (uri, path) in self.forget {
            state.forget_file(uri, path);
        }
    }
}

impl Plan {
    /// Check every path the plan writes or removes against what is recorded as
    /// last written there.
    ///
    /// A path which was recorded and is still as written, or is already what
    /// would be written, is fine. Otherwise it is a conflict.
    pub fn check(&self, fs: &Filesystem, state: &State<'_>) -> Result<Check, Error> {
        let mut check = Check {
            forget: self.forget.clone(),
            ..Check::default()
        };

        for unit in self.units() {
            if let Unit::Remove(u) = unit.unit() {
                if !removal_conflicts(fs, u)? {
                    continue;
                }

                let Some(change) = describe_change(fs, unit.unit())? else {
                    continue;
                };

                check.conflicts.push(Conflict {
                    unit: unit.id,
                    path: u.path().to_owned(),
                    reason: Reason::Modified,
                    change,
                });

                continue;
            }

            let Some((path, kind, _)) = unit.unit().writes() else {
                continue;
            };

            // Directories are only created where there are none.
            if kind == FileKind::Directory {
                continue;
            }

            let Some(disk) = on_disk(fs, path)? else {
                continue;
            };

            let Some(expected) = expected(fs, unit.unit())? else {
                continue;
            };

            if disk.kind == Some(kind) && disk.checksum.as_deref() == Some(expected.as_str()) {
                continue;
            }

            let recorded = unit
                .record
                .as_deref()
                .and_then(|(uri, file)| state.files.get(uri).filter(|r| r.path() == file.path()));

            let reason = match recorded {
                Some(r) if disk.kind == Some(r.kind) && disk.checksum == r.checksum => continue,
                Some(..) => Reason::Modified,
                None => Reason::Untracked,
            };

            let Some(change) = describe_change(fs, unit.unit())? else {
                continue;
            };

            check.conflicts.push(Conflict {
                unit: unit.id,
                path: path.to_owned(),
                reason,
                change,
            });
        }

        // A directory can be listed by several systems.
        let mut listed = BTreeMap::<&str, Vec<&Listed>>::new();

        for path in self.systems.iter().flat_map(|s| &s.records) {
            listed.entry(&path.uri).or_default().push(path);
        }

        for (&uri, paths) in &listed {
            let files = paths.iter().map(|p| &p.file).collect::<Vec<_>>();
            let by_time = paths.iter().find_map(|p| p.by_time.as_deref());

            // A directory where something else was written. Unless that is a
            // symlink which leads to it, someone else replaced what was
            // written, and the directory is not ours to remove.
            if let Some(first) = files.first()
                && first.kind == FileKind::Directory
                && let Some((uri, r)) = recorded_at(state, uri)
                && r.path() == first.path()
                && r.kind != FileKind::Directory
            {
                let disk = on_disk(fs, r.path())?;

                if disk.is_some_and(|d| d.kind == Some(FileKind::Directory)) {
                    check.forget.push((uri.to_owned(), r.path.clone()));
                }

                continue;
            }

            if let Some(file) = adopt(fs, state, uri, &files, by_time)? {
                check.adopt.push((uri.to_owned(), file));
            }
        }

        // What each system lists or writes inside of each directory, in the
        // order of the configuration.
        let written = self
            .units()
            .filter_map(|u| u.record.as_deref())
            .map(|(_, file)| file);
        let unchanged = self
            .systems
            .iter()
            .flat_map(|s| &s.records)
            .map(|p| &p.file);
        let mut inside = BTreeMap::<&Path, BTreeMap<usize, &FileRecord>>::new();

        for file in unchanged.chain(written) {
            for dir in Path::new(&file.path).ancestors() {
                inside
                    .entry(dir)
                    .or_default()
                    .insert(file.system_index, file);
            }
        }

        // A directory created as the parent of what a system writes is not
        // listed again, so it counts as listed by the systems writing in it.
        for (uri, dir) in &state.files {
            if dir.kind != FileKind::Directory || listed.contains_key(uri.as_str()) {
                continue;
            }

            let Some(systems) = inside.get(Path::new(&dir.path)) else {
                continue;
            };

            let files = systems
                .values()
                .map(|file| listed_by(dir, file))
                .collect::<Vec<_>>();

            if let Some(file) = adopt(fs, state, uri, &files.iter().collect::<Vec<_>>(), None)? {
                check.adopt.push((uri.clone(), file));
            }
        }

        Ok(check)
    }
}

/// The record under `uri`, with its own URI. That of a directory a system
/// copies to can end in a separator, unlike that of a file or symlink there.
fn recorded_at<'a>(state: &'a State<'_>, uri: &str) -> Option<(&'a String, &'a FileRecord)> {
    let find = |uri: &str| state.files.get_key_value(uri);
    find(uri).or_else(|| find(uri.trim_end_matches(std::path::is_separator)))
}

/// The record of a directory, as if listed by the system which wrote `file`.
fn listed_by(dir: &FileRecord, file: &FileRecord) -> FileRecord {
    let same_system = dir.system_id == file.system_id && dir.system_type == file.system_type;

    FileRecord {
        system_index: file.system_index,
        system_id: file.system_id.clone(),
        system_type: file.system_type.clone(),
        // What another system created it from says nothing about this one.
        source: dir.source.clone().filter(|_| same_system),
        ..dir.clone()
    }
}

/// What to record for an up to date path, given what each system listing it
/// would record, or `None` to leave the state as it is.
///
/// Its contents are what the configuration writes, unless `by_time` has what
/// it is copied from. Then only their modification times are known to be the
/// same.
fn adopt(
    fs: &Filesystem,
    state: &State<'_>,
    uri: &str,
    files: &[&FileRecord],
    by_time: Option<&Path>,
) -> Result<Option<FileRecord>, Error> {
    let Some(&first) = files.first() else {
        return Ok(None);
    };

    let recorded = state.files.get(uri).filter(|r| r.path() == first.path());
    let owned = recorded.and_then(|r| files.iter().find(|f| same_owner(r, f)));

    let file = match (recorded, owned) {
        (Some(r), Some(file)) => {
            if first.kind == FileKind::Directory || by_time.is_some() && !written_since(fs, r)? {
                return Ok(None);
            }

            *file
        }
        // Stay with the same system if it still lists the path.
        (Some(r), None) => files
            .iter()
            .find(|f| f.system_id == r.system_id && f.system_type == r.system_type)
            .map_or(first, |f| *f),
        // A directory which was already there is not ours to remove.
        (None, _) if first.kind == FileKind::Directory => return Ok(None),
        (None, _) => first,
    };

    let Some(disk) = on_disk(fs, Path::new(&file.path))? else {
        return Ok(None);
    };

    if disk.kind != Some(file.kind) {
        return Ok(None);
    }

    let updated = match recorded {
        Some(r) if r.kind == file.kind && r.checksum == disk.checksum => {
            if owned.is_some() {
                return Ok(None);
            }

            // Only who wrote it changes.
            r.updated
        }
        // Changed since, but not to what would be written.
        Some(..) if !matches_source(fs, &disk, by_time)? => return Ok(None),
        _ => state.now,
    };

    Ok(Some(FileRecord {
        checksum: disk.checksum,
        updated,
        ..file.clone()
    }))
}

/// Whether the modification time of a recorded file is after it was recorded.
///
/// This is so when a run copied a newer source but was killed before storing
/// that, or when the same change was made to both files. It saves reading
/// every file on each run to find those.
fn written_since(fs: &Filesystem, r: &FileRecord) -> Result<bool, Error> {
    let path = Path::new(&r.path);

    let Some(meta) = file_system::try_open_meta(fs, path)? else {
        return Ok(false);
    };

    let modified = meta
        .modified()
        .with_context(|| Message::ComparingModified(path.to_owned()))?;

    Ok(r.updated.is_before(modified))
}

/// Whether what is on disk is the same as `source`, if there is one to compare
/// with.
fn matches_source(fs: &Filesystem, disk: &Disk, source: Option<&Path>) -> Result<bool, Error> {
    let Some(source) = source else {
        return Ok(true);
    };

    let content = fs
        .read(source)
        .with_context(|| Message::Reading(source.to_owned()))?;

    Ok(disk.checksum == Some(unit::sha256(&content)))
}

fn same_owner(a: &FileRecord, b: &FileRecord) -> bool {
    a.system_index == b.system_index
        && a.system_id == b.system_id
        && a.system_type == b.system_type
        && a.source == b.source
}

/// Whether what is at a path to remove differs from what was recorded.
fn removal_conflicts(fs: &Filesystem, u: &unit::Remove) -> Result<bool, Error> {
    // Only empty directories are removed.
    if u.file.kind == FileKind::Directory {
        return Ok(false);
    }

    let Some(disk) = on_disk(fs, u.path())? else {
        return Ok(false);
    };

    Ok(disk.kind != Some(u.file.kind) || disk.checksum != u.file.checksum)
}

/// What is at a path.
struct Disk {
    /// `None` for anything but a file, symlink or directory.
    kind: Option<FileKind>,
    checksum: Option<String>,
}

fn on_disk(fs: &Filesystem, path: &Path) -> Result<Option<Disk>, Error> {
    let Some(meta) = file_system::try_open_meta(fs, path)? else {
        return Ok(None);
    };

    let kind = match meta.kind() {
        Kind::Symlink => Some(FileKind::Symlink),
        Kind::File => Some(FileKind::File),
        Kind::Dir => Some(FileKind::Directory),
        _ => None,
    };

    let checksum = match kind {
        Some(kind) => unit::checksum(fs, kind, path)
            .with_context(|| Message::Checksumming(path.to_owned()))?,
        None => None,
    };

    Ok(Some(Disk { kind, checksum }))
}

/// The checksum of what a unit writes, or `None` if it leaves the contents as
/// they are.
fn expected(fs: &Filesystem, unit: &Unit) -> Result<Option<String>, Error> {
    let checksum = match unit {
        Unit::CopyFile(u) => {
            let content = fs
                .read(&u.from)
                .with_context(|| Message::Reading(u.from.clone()))?;
            unit::sha256(&content)
        }
        Unit::WriteTemplate(u) => unit::sha256(&u.content),
        Unit::WriteFile(u) => unit::sha256(&u.content),
        Unit::Symlink(u) => unit::sha256(u.link.as_os_str().as_encoded_bytes()),
        _ => return Ok(None),
    };

    Ok(Some(checksum))
}
