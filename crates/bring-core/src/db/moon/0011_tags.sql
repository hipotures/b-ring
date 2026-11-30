-- Each entry's tags as its Ring sent them (see ring/0006_tags.sql): `via`
-- is user, folder, rule or source.
CREATE TABLE entry_tags (
  entry_id INTEGER NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
  tag      TEXT NOT NULL COLLATE NOCASE,
  via      TEXT NOT NULL,
  PRIMARY KEY (entry_id, tag)
) WITHOUT ROWID;
CREATE INDEX entry_tags_tag ON entry_tags(tag, entry_id);

-- Fetch every Ring's index again from the start: rows fetched by an
-- earlier build carried tags it did not keep.
UPDATE sync_cursor SET last_seq = 0;
