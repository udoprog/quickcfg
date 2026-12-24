-- The directory `copy-dir` and `link-dir` write to was recorded with a
-- separator at its end, so it could be recorded beside a file or symlink at the
-- same path. Paths no longer end in one.

-- Only what was written last can still be there.
DELETE FROM files WHERE EXISTS (
    SELECT 1 FROM files AS other
    WHERE other.uri IN (files.uri || '/', files.uri || '\', rtrim(files.uri, '/\'))
        AND other.uri <> files.uri
        AND other.updated >= files.updated
);

-- A backslash is part of the name in a path which starts with a slash.
UPDATE files SET
    uri = CASE uri
        WHEN path THEN rtrim(path, CASE WHEN path LIKE '/%' THEN '/' ELSE '\' END)
        ELSE uri
    END,
    path = rtrim(path, CASE WHEN path LIKE '/%' THEN '/' ELSE '\' END);
