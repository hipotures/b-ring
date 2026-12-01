-- Each entry's indexed metadata as its Ring sent it (ring/0014_file_meta):
-- one row per field. `text` is the value as shown and matched by a filter;
-- `num` the same value when it is a number, for sorting and ranges.
CREATE TABLE entry_meta (
  entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
  name     TEXT NOT NULL,
  text     TEXT NOT NULL,
  num      REAL,
  PRIMARY KEY (entry_id, name)
) WITHOUT ROWID;
CREATE INDEX entry_meta_text ON entry_meta(name, text, entry_id);
CREATE INDEX entry_meta_num ON entry_meta(name, num) WHERE num IS NOT NULL;

-- Fetch every Ring's index again: rows fetched by an earlier build did
-- not keep their metadata.
UPDATE sync_cursor SET last_seq = 0;
