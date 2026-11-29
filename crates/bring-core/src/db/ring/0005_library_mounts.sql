-- Libraries are attached into a device's folder (`<device>/<path>`) and
-- every device gets them. NULL: the old place, `external/<name>`.
ALTER TABLE libraries ADD COLUMN mount TEXT;

-- The folders each Moon uploads from (and frees after uploading), as it
-- reported them last. A library must not overlap any of them.
CREATE TABLE device_folders (
  device_id   INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
  local_dir   TEXT NOT NULL,
  ring_folder TEXT NOT NULL,
  PRIMARY KEY (device_id, local_dir)
) WITHOUT ROWID;

-- Every device gets every library now: rows that went to some devices only
-- get new seqs, above all handed out so far, so the others fetch them.
UPDATE files SET seq = (SELECT value FROM meta WHERE key = 'next_seq') + id
  WHERE library_id IS NOT NULL;
UPDATE meta SET value = value + (SELECT COALESCE(MAX(id) + 1, 0) FROM files WHERE library_id IS NOT NULL)
  WHERE key = 'next_seq';
