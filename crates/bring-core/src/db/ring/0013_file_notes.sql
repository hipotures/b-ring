-- Metadata patches (bring-core::patch): fields set by another app on the
-- device (a dictated description of a screenshot), kept next to the file
-- and never written into it, so its bytes and hash stay as uploaded.
CREATE TABLE file_notes (
  file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  field   TEXT NOT NULL,          -- 'description' | 'title'
  value   TEXT NOT NULL,
  at      INTEGER NOT NULL,       -- Unix seconds
  PRIMARY KEY (file_id, field)
) WITHOUT ROWID;

-- Every patch applied or turned down: what, for which file, by whom.
CREATE TABLE meta_patches (
  id        INTEGER PRIMARY KEY,
  file_id   INTEGER,              -- NULL: the target was not found
  path      TEXT NOT NULL,        -- the target's path then
  device_id INTEGER REFERENCES devices(id) ON DELETE SET NULL,
  producer  TEXT,
  fields    TEXT NOT NULL,        -- JSON array of {name, value}
  outcome   TEXT NOT NULL,        -- 'applied' | an error
  at        INTEGER NOT NULL
);
CREATE INDEX meta_patches_file ON meta_patches(file_id);
