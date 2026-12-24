//! The state database, `.state/qc.db` in the configuration root.

use std::io;
use std::path::Path;
use std::time::Duration;

use because::Context as _;
use sqll::{Connection, Migrations, OpenOptions};
use terrarium::Filesystem;

use crate::error::{Cause, Error, Message, Result};
use crate::state::{DiskState, FileKind, FileRecord, Hashed};
use crate::{Load, Timestamp};

/// What a new database is built from. See its top for how to change it.
const SCHEMA: &str = include_str!("../migrations/0000-00-00-00-schema.sql");

/// What an existing database is brought up to [`SCHEMA`] by, in order.
const MIGRATIONS: &[(&str, &str)] = &[
    (
        "2026-12-16-00-state",
        include_str!("../migrations/2026-12-16-00-state.sql"),
    ),
    (
        "2026-12-16-01-files",
        include_str!("../migrations/2026-12-16-01-files.sql"),
    ),
    (
        "2026-12-17-00-path-entries",
        include_str!("../migrations/2026-12-17-00-path-entries.sql"),
    ),
    (
        "2026-12-24-00-template-hashes",
        include_str!("../migrations/2026-12-24-00-template-hashes.sql"),
    ),
    (
        "2026-12-24-01-trailing-separators",
        include_str!("../migrations/2026-12-24-01-trailing-separators.sql"),
    ),
];

fn migrate(c: &Connection) -> Result<(), sqll::Error> {
    Migrations::new()
        .fresh_schema(SCHEMA)
        .run(c, MIGRATIONS.iter().copied())?;
    Ok(())
}

/// What became of a `.state.yml` beside the database.
#[derive(Debug)]
pub enum Legacy {
    /// There was none.
    Missing,
    /// It was imported.
    Imported,
    /// It could not be parsed, and is left alone.
    Invalid(Error),
}

/// A connection to the state database.
pub struct Db {
    c: Connection,
}

impl Db {
    /// Open the database at `path`, creating or migrating it as necessary.
    pub fn open(path: &Path) -> Result<Self> {
        let c = OpenOptions::new()
            .read_write()
            .create()
            .busy_timeout(Duration::from_secs(10))
            .open(path)
            .with_context(|| Message::OpeningDatabase(path.to_owned()))?;

        migrate(&c).with_context(|| Message::MigratingDatabase(path.to_owned()))?;

        Ok(Self { c })
    }

    /// A copy in memory of the database at `path`, or an empty one if there is
    /// none. Nothing done to it is written back.
    #[allow(
        clippy::disallowed_methods,
        reason = "SQLite opens the database itself"
    )]
    pub fn snapshot(path: &Path) -> Result<Self> {
        let reading = || Message::ReadingDatabase(path.to_owned());
        let c = Connection::open_in_memory().with_context(reading)?;

        if path.is_file() {
            let read = || {
                let file = OpenOptions::new()
                    .read_only()
                    .busy_timeout(Duration::from_secs(10))
                    .open(path)?;
                c.deserialize(c"main", file.serialize(c"main")?)
            };

            read().with_context(reading)?;
        }

        migrate(&c).with_context(reading)?;
        Ok(Self { c })
    }

    /// An empty database in memory.
    #[cfg(test)]
    pub(crate) fn memory() -> Self {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap();
        Self { c }
    }

    /// Import the `.state.yml` at `path` of `fs` in one transaction, then remove
    /// it unless `keep`.
    pub fn import(&self, fs: &Filesystem, path: &Path, keep: bool) -> Result<Legacy> {
        let mut state = match DiskState::load(fs, path) {
            Ok(Some(state)) => state,
            Ok(None) => return Ok(Legacy::Missing),
            Err(error) => return Ok(Legacy::Invalid(error)),
        };

        // Of Handlebars templates, which a migration deletes from a database.
        state
            .hashes
            .retain(|id, _| !id.starts_with("copy-template/"));

        self.save(&state)?;

        if !keep {
            match fs.remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| Message::Removing(path.to_owned()));
                }
                _ => {}
            }
        }

        Ok(Legacy::Imported)
    }

    /// Everything stored.
    pub fn load(&self) -> Result<DiskState> {
        self.try_load().context(Message::LoadingState)
    }

    fn try_load(&self) -> Result<DiskState, Cause> {
        let mut state = DiskState::default();

        let mut stmt = self.c.prepare("SELECT name, updated FROM last_update")?;

        while let Some((name, updated)) = stmt.next::<(String, i64)>()? {
            state.last_update.insert(name, timestamp(updated)?);
        }

        let mut stmt = self.c.prepare("SELECT id, updated FROM once")?;

        while let Some((id, updated)) = stmt.next::<(String, i64)>()? {
            state.once.insert(id, timestamp(updated)?);
        }

        let mut stmt = self.c.prepare("SELECT id, hash, updated FROM hashes")?;

        while let Some((id, hash, updated)) = stmt.next::<(String, i64, i64)>()? {
            let hashed = Hashed {
                hash: hash.cast_unsigned(),
                updated: timestamp(updated)?,
            };

            state.hashes.insert(id, hashed);
        }

        let mut stmt = self.c.prepare(
            "SELECT uri, path, kind, checksum, system_index, system_id, system_type, source, updated FROM files",
        )?;

        type Row = (
            String,
            String,
            String,
            Option<String>,
            i64,
            Option<String>,
            String,
            Option<String>,
            i64,
        );

        while let Some(row) = stmt.next::<Row>()? {
            let (uri, path, kind, checksum, system_index, system_id, system_type, source, updated) =
                row;

            let kind = FileKind::parse(&kind).with_context(|| Message::UnknownFileKind {
                uri: uri.clone(),
                kind,
            })?;

            let file = FileRecord {
                path,
                kind,
                checksum,
                system_index: usize::try_from(system_index)?,
                system_id,
                system_type,
                source,
                updated: timestamp(updated)?,
            };

            state.files.insert(uri, file);
        }

        let mut stmt = self
            .c
            .prepare("SELECT entry FROM path_entries ORDER BY position")?;

        let mut entries = Vec::new();

        while let Some(entry) = stmt.next::<String>()? {
            entries.push(entry);
        }

        state.path_entries = (!entries.is_empty()).then_some(entries);
        Ok(state)
    }

    /// Store everything in `state` in one transaction, replacing what is
    /// stored under the same names and deleting the files it forgot.
    pub fn save(&self, state: &DiskState) -> Result<()> {
        self.try_save(state).context(Message::SavingState)
    }

    fn try_save(&self, state: &DiskState) -> Result<(), Cause> {
        self.c.transaction(|c| {
            let mut stmt =
                c.prepare("INSERT OR REPLACE INTO last_update (name, updated) VALUES (?, ?)")?;

            for (name, updated) in &state.last_update {
                stmt.execute((name.as_str(), millis(*updated)?))?;
            }

            let mut stmt = c.prepare("INSERT OR REPLACE INTO once (id, updated) VALUES (?, ?)")?;

            for (id, updated) in &state.once {
                stmt.execute((id.as_str(), millis(*updated)?))?;
            }

            let mut stmt =
                c.prepare("INSERT OR REPLACE INTO hashes (id, hash, updated) VALUES (?, ?, ?)")?;

            for (id, hashed) in &state.hashes {
                let hash = hashed.hash.cast_signed();
                stmt.execute((id.as_str(), hash, millis(hashed.updated)?))?;
            }

            let mut stmt = c.prepare("DELETE FROM files WHERE uri = ? AND path = ?")?;

            for (uri, path) in &state.forgotten {
                stmt.execute((uri.as_str(), path.as_str()))?;
            }

            let mut stmt = c.prepare(
                "INSERT OR REPLACE INTO files (uri, path, kind, checksum, system_index, system_id, system_type, source, updated) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?;

            for (uri, file) in &state.files {
                stmt.execute((
                    uri.as_str(),
                    file.path.as_str(),
                    file.kind.as_str(),
                    file.checksum.as_deref(),
                    i64::try_from(file.system_index)?,
                    file.system_id.as_deref(),
                    file.system_type.as_str(),
                    file.source.as_deref(),
                    millis(file.updated)?,
                ))?;
            }

            if let Some(entries) = &state.path_entries {
                c.execute("DELETE FROM path_entries")?;

                let mut stmt =
                    c.prepare("INSERT INTO path_entries (position, entry) VALUES (?, ?)")?;

                for (position, entry) in entries.iter().enumerate() {
                    stmt.execute((i64::try_from(position)?, entry.as_str()))?;
                }
            }

            Ok(())
        })
    }
}

fn timestamp(millis: i64) -> Result<Timestamp> {
    u64::try_from(millis)
        .ok()
        .and_then(Timestamp::from_millis)
        .with_context(|| Message::TimestampOutOfRange(millis))
}

fn millis(timestamp: Timestamp) -> Result<i64> {
    i64::try_from(timestamp.as_millis()?).context(Message::ConvertingTimestamp)
}

#[cfg(test)]
mod tests;
