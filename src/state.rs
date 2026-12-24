//! Model for the persisted state.

use crate::Timestamp;
use crate::config::Config;
use crate::error::Error;
use fxhash::FxHasher64;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::Path;

#[derive(Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Hashed {
    /// The last calculated hash.
    pub hash: u64,
    /// When it was last updated.
    pub updated: Timestamp,
}

/// What was written to a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    File,
    Symlink,
    Directory,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::File => "file",
            FileKind::Symlink => "symlink",
            FileKind::Directory => "directory",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "file" => Some(FileKind::File),
            "symlink" => Some(FileKind::Symlink),
            "directory" => Some(FileKind::Directory),
            _ => None,
        }
    }
}

/// A file, symlink or directory which was written, stored by its URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    /// The absolute path the URI resolved to when it was written.
    pub path: String,
    pub kind: FileKind,
    /// SHA-256 in hex of the contents of a file or the target of a symlink.
    pub checksum: Option<String>,
    /// The index of the system which wrote it, as `--plan` numbers them.
    pub system_index: usize,
    pub system_id: Option<String>,
    /// The `type:` of the system which wrote it.
    pub system_type: String,
    /// What it was written from, relative to the configuration root when in
    /// it.
    pub source: Option<String>,
    pub updated: Timestamp,
}

impl FileRecord {
    /// The path without a separator at its end, which the directory a system
    /// copies to is recorded with. The system follows a symlink there.
    pub fn path(&self) -> &Path {
        Path::new(&self.path).components().as_path()
    }
}

/// The persisted state, as stored in the database and in `.state.yml`.
#[derive(Deserialize, Serialize, Default, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DiskState {
    /// Last time git was updated.
    #[serde(default)]
    pub last_update: BTreeMap<String, Timestamp>,
    /// Things that should only happen once.
    #[serde(default)]
    pub once: BTreeMap<String, Timestamp>,
    #[serde(default)]
    pub hashes: BTreeMap<String, Hashed>,
    /// Files written, by URI. Only stored in the database.
    #[serde(skip)]
    pub files: BTreeMap<String, FileRecord>,
    /// Files no longer written, by URI and the path recorded for it.
    #[serde(skip)]
    pub forgotten: BTreeSet<(String, String)>,
    /// The entries the `path` system put in the user's `Path` on Windows, in
    /// order, if they are to be stored. Only stored in the database.
    #[serde(skip)]
    pub path_entries: Option<Vec<String>>,
}

impl DiskState {
    /// Convert into a state.
    pub fn into_state(self, config: &Config, now: Timestamp) -> State<'_> {
        State {
            dirty: false,
            last_update: self.last_update,
            once: self.once,
            hashes: self.hashes,
            files: self.files,
            forgotten: BTreeSet::new(),
            path_entries: self.path_entries.unwrap_or_default(),
            path_entries_dirty: false,
            config,
            now,
        }
    }
}

/// State model.
/// This keeps track of any changes with the dirty flag, which is an indication whether it should
/// be serialized or not.
#[derive(Debug, PartialEq, Eq)]
pub struct State<'a> {
    pub dirty: bool,
    /// Last time git was updated.
    pub last_update: BTreeMap<String, Timestamp>,
    /// Things that should only happen once.
    pub once: BTreeMap<String, Timestamp>,
    /// Things that have been tested against a hash.
    pub hashes: BTreeMap<String, Hashed>,
    /// Files written, by URI.
    pub files: BTreeMap<String, FileRecord>,
    /// Files no longer written, by URI and the path recorded for it.
    pub forgotten: BTreeSet<(String, String)>,
    /// The entries the `path` system put in the user's `Path` on Windows, in
    /// order.
    pub path_entries: Vec<String>,
    /// Whether `path_entries` changed.
    pub path_entries_dirty: bool,
    /// The current configuration.
    pub config: &'a Config,
    /// Current timestamp.
    pub now: Timestamp,
}

impl<'a> State<'a> {
    pub fn new(config: &'a Config, now: Timestamp) -> Self {
        State {
            dirty: Default::default(),
            last_update: Default::default(),
            once: Default::default(),
            hashes: Default::default(),
            files: Default::default(),
            forgotten: Default::default(),
            path_entries: Default::default(),
            path_entries_dirty: false,
            config,
            now,
        }
    }

    /// Get the last update timestamp for the given thing named `name`.
    pub fn last_update<'time>(&'time self, name: &str) -> Option<&'time Timestamp> {
        self.last_update.get(name)
    }

    /// Touch the thing with the given name.
    pub fn touch(&mut self, name: &str) {
        self.dirty = true;
        self.last_update.insert(name.to_string(), Timestamp::now());
    }

    /// Check if the given ID has run once.
    pub fn has_run_once(&self, id: &str) -> bool {
        self.once.contains_key(id)
    }

    /// Mark that something has happened once.
    pub fn touch_once(&mut self, id: &str) {
        self.dirty = true;
        self.once.insert(id.to_string(), Timestamp::now());
    }

    /// Whether `hash` is what was stored under `id`, less than
    /// `package_refresh` ago.
    pub fn is_hash_fresh<H: Hash>(&self, id: &str, hash: H) -> bool {
        let Some(hashed) = self.hashes.get(id) else {
            return false;
        };

        let mut state = FxHasher64::default();
        hash.hash(&mut state);

        hashed.hash == state.finish()
            && !hashed
                .updated
                .is_older_than(self.now, self.config.package_refresh)
    }

    /// Touch the hashed item.
    pub fn touch_hash<H: Hash>(&mut self, id: &str, hash: H) -> Result<(), Error> {
        let mut state = FxHasher64::default();
        hash.hash(&mut state);

        self.dirty = true;

        self.hashes.insert(
            id.to_string(),
            Hashed {
                hash: state.finish(),
                updated: Timestamp::now(),
            },
        );

        Ok(())
    }

    /// Record a file which was written.
    pub fn record_file(&mut self, uri: String, file: FileRecord) {
        self.dirty = true;
        self.files.insert(uri, file);
    }

    /// Forget the file recorded under `uri`, unless it has since been recorded
    /// at another path than `path`.
    pub fn forget_file(&mut self, uri: String, path: String) {
        self.dirty = true;

        if self.files.get(&uri).is_some_and(|r| r.path == path) {
            self.files.remove(&uri);
        }

        self.forgotten.insert((uri, path));
    }

    /// Record the entries the `path` system put in the user's `Path`.
    pub fn record_path_entries(&mut self, entries: Vec<String>) {
        self.dirty = true;
        self.path_entries_dirty = true;
        self.path_entries = entries;
    }

    /// Extend this state with another.
    pub fn extend(&mut self, other: State) {
        if let Some(other) = other.serialize() {
            self.extend_stored(other);
        }
    }

    /// Extend this state with what is to be stored of another.
    pub fn extend_stored(&mut self, other: DiskState) {
        self.dirty = true;
        self.last_update.extend(other.last_update);
        self.once.extend(other.once);
        self.hashes.extend(other.hashes);

        for (uri, path) in other.forgotten {
            self.forget_file(uri, path);
        }

        self.files.extend(other.files);

        if let Some(entries) = other.path_entries {
            self.path_entries_dirty = true;
            self.path_entries = entries;
        }
    }

    /// Serialize the state, returning `None` unless it is dirty.
    pub fn serialize(self) -> Option<DiskState> {
        if !self.dirty {
            return None;
        }

        Some(DiskState {
            last_update: self.last_update,
            once: self.once,
            hashes: self.hashes,
            files: self.files,
            forgotten: self.forgotten,
            path_entries: self.path_entries_dirty.then_some(self.path_entries),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::State;
    use crate::Timestamp;
    use crate::testing::empty_config;

    #[test]
    fn hashes_from_the_future_are_stale() {
        let config = empty_config();
        let now = Timestamp::now();
        let mut state = State::new(&config, now);
        state.touch_hash("a", "packages").unwrap();

        let at = |state: &mut State<'_>, updated| {
            state.hashes.get_mut("a").unwrap().updated = updated;
            state.is_hash_fresh("a", "packages")
        };

        assert!(at(&mut state, now));
        assert!(!state.is_hash_fresh("a", "others"));

        let later = now.as_millis().unwrap() + 60_000;
        assert!(!at(&mut state, Timestamp::from_millis(later).unwrap()));
    }
}
