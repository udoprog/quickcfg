-- What was in .state.yml.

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
