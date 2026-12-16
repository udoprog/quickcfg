//! The state database, `.state/qc.db` in the configuration root.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Error, anyhow};
use sqll::{Connection, Migrations, OpenOptions};

use crate::state::{DiskState, Hashed};
use crate::{Load, Timestamp};

/// What a new database is built from. See its top for how to change it.
const SCHEMA: &str = include_str!("../migrations/0000-00-00-00-schema.sql");

/// What an existing database is brought up to [`SCHEMA`] by, in order.
const MIGRATIONS: &[(&str, &str)] = &[(
    "2026-12-16-00-state",
    include_str!("../migrations/2026-12-16-00-state.sql"),
)];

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
    pub fn open(path: &Path) -> Result<Self, Error> {
        let c = OpenOptions::new()
            .read_write()
            .create()
            .busy_timeout(Duration::from_secs(10))
            .open(path)
            .with_context(|| anyhow!("Failed to open state database: {}", path.display()))?;

        migrate(&c)
            .with_context(|| anyhow!("Failed to migrate state database: {}", path.display()))?;

        Ok(Self { c })
    }

    /// A copy in memory of the database at `path`, or an empty one if there is
    /// none. Nothing done to it is written back.
    pub fn snapshot(path: &Path) -> Result<Self, Error> {
        let c = Connection::open_in_memory()?;

        if path.is_file() {
            let read = || {
                let file = OpenOptions::new()
                    .read_only()
                    .busy_timeout(Duration::from_secs(10))
                    .open(path)?;
                c.deserialize(c"main", file.serialize(c"main")?)
            };

            read().with_context(|| anyhow!("Failed to read state database: {}", path.display()))?;
        }

        migrate(&c)?;
        Ok(Self { c })
    }

    /// Import the `.state.yml` at `path` in one transaction, then remove it
    /// unless `keep`.
    pub fn import(&self, path: &Path, keep: bool) -> Result<Legacy, Error> {
        let state = match DiskState::load(path) {
            Ok(Some(state)) => state,
            Ok(None) => return Ok(Legacy::Missing),
            Err(error) => return Ok(Legacy::Invalid(error)),
        };

        self.save(&state)?;

        if !keep {
            match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(Error::from(e))
                        .with_context(|| anyhow!("Failed to remove {}", path.display()));
                }
                _ => {}
            }
        }

        Ok(Legacy::Imported)
    }

    /// Everything stored.
    pub fn load(&self) -> Result<DiskState, Error> {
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

        Ok(state)
    }

    /// Store everything in `state` in one transaction, replacing what is
    /// stored under the same names.
    pub fn save(&self, state: &DiskState) -> Result<(), Error> {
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

            Ok(())
        })
    }
}

fn timestamp(millis: i64) -> Result<Timestamp, Error> {
    u64::try_from(millis)
        .ok()
        .and_then(Timestamp::from_millis)
        .ok_or_else(|| anyhow!("Stored timestamp out of range: {millis}"))
}

fn millis(timestamp: Timestamp) -> Result<i64, Error> {
    Ok(i64::try_from(timestamp.as_millis()?)?)
}

#[cfg(test)]
mod tests;
