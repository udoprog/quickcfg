-- The schema as it is now, which is what a new database is built from. The
-- other files in here are only recorded on one.
--
-- Those are for databases that already exist, so a change to the schema is two
-- edits: one to this file, and the same change in a new file named after the
-- date, like 2026-12-16-00-state.sql, added to the list in src/db.rs. What has
-- been released is never changed.
--
-- Timestamps are milliseconds since the Unix epoch.

-- When each repository was last checked for updates: `git` for the
-- configuration repository, `git-sync/<id>` for each git-sync system.
CREATE TABLE last_update (
    name TEXT PRIMARY KEY,
    updated INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- The ids of what only runs once, and when it did.
CREATE TABLE once (
    id TEXT PRIMARY KEY,
    updated INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- Checksums of what was last applied, by id.
CREATE TABLE hashes (
    id TEXT PRIMARY KEY,
    hash INTEGER NOT NULL,
    updated INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
