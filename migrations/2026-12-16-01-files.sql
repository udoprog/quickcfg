-- Every file, symlink and directory written, by where it was written to.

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
