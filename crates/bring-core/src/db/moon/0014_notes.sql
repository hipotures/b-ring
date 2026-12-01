-- A file's description and title from a metadata patch (ring/0013), as the
-- Ring's index sends them; searched together with the name.
ALTER TABLE entries ADD COLUMN description TEXT;
ALTER TABLE entries ADD COLUMN title TEXT;

DROP TRIGGER entries_fts_insert;
DROP TRIGGER entries_fts_delete;
DROP TRIGGER entries_fts_rename;
DROP TABLE entries_fts;

CREATE VIRTUAL TABLE entries_fts USING fts5(
  name, description, title, content = 'entries', content_rowid = 'id', tokenize = 'trigram');
INSERT INTO entries_fts (entries_fts) VALUES ('rebuild');

CREATE TRIGGER entries_fts_insert AFTER INSERT ON entries
BEGIN
  INSERT INTO entries_fts (rowid, name, description, title)
  VALUES (NEW.id, NEW.name, NEW.description, NEW.title);
END;

CREATE TRIGGER entries_fts_delete AFTER DELETE ON entries
BEGIN
  INSERT INTO entries_fts (entries_fts, rowid, name, description, title)
  VALUES ('delete', OLD.id, OLD.name, OLD.description, OLD.title);
END;

CREATE TRIGGER entries_fts_update AFTER UPDATE OF ring_path, description, title ON entries
BEGIN
  INSERT INTO entries_fts (entries_fts, rowid, name, description, title)
  VALUES ('delete', OLD.id, OLD.name, OLD.description, OLD.title);
  INSERT INTO entries_fts (rowid, name, description, title)
  VALUES (NEW.id, NEW.name, NEW.description, NEW.title);
END;
