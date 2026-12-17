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

-- Every file, symlink and directory written, by where it was written to.
--
-- `uri` is `qc://<what>/<path>` by the innermost of the user's directories the
-- file is in, or its absolute path if it is in none of them. `path` is the
-- absolute path it resolved to when it was written.
--
-- `checksum` is the SHA-256 in hex of the contents of a file or the target of
-- a symlink, and is null for a directory.
--
-- `system_index` is the system's number as `qc --plan` shows it, `system_type`
-- its `type:`, and `source` what it was written from: relative to the
-- configuration root when in it, otherwise absolute.
CREATE TABLE files (
    uri TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('file', 'symlink', 'directory')),
    checksum TEXT,
    system_index INTEGER NOT NULL,
    system_id TEXT,
    system_type TEXT NOT NULL,
    source TEXT,
    updated INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- The entries the `path` system put in the user's `Path` on Windows, in order,
-- so that those it no longer lists can be taken out again while the user's own
-- are kept.
CREATE TABLE path_entries (
    position INTEGER PRIMARY KEY,
    entry TEXT NOT NULL
) STRICT;
