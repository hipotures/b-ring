-- When the file reached the Ring (Unix seconds), as the Ring's index says.
ALTER TABLE entries ADD COLUMN added_at INTEGER;
CREATE INDEX entries_added_at ON entries(ring_id, added_at);
