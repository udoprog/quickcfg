-- The entries the `path` system put in the user's `Path` on Windows, in order,
-- so that those it no longer lists can be taken out again while the user's own
-- are kept.
CREATE TABLE path_entries (
    position INTEGER PRIMARY KEY,
    entry TEXT NOT NULL
) STRICT;
