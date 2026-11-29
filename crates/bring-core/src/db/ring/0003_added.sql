-- When a file reached the Ring (Unix seconds): an upload's commit, or the
-- scan that found it on the Ring's disk. Rows from before this are filled in
-- by bringd from the file's ctime, the moment it was moved or copied in.
ALTER TABLE files ADD COLUMN added_at INTEGER;
CREATE INDEX files_no_added ON files(id) WHERE added_at IS NULL AND deleted = 0;
