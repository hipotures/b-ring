-- Text a file carries that its search finds (ring index `text`: a
-- screenshot's dictated note and the text read off its screen).
ALTER TABLE entries ADD COLUMN text TEXT;

DROP TRIGGER entries_fts_insert;
DROP TRIGGER entries_fts_delete;
DROP TRIGGER entries_fts_update;
DROP TABLE entries_fts;

CREATE VIRTUAL TABLE entries_fts USING fts5(
  name, description, title, text, content = 'entries', content_rowid = 'id', tokenize = 'trigram');
INSERT INTO entries_fts (entries_fts) VALUES ('rebuild');

CREATE TRIGGER entries_fts_insert AFTER INSERT ON entries
BEGIN
  INSERT INTO entries_fts (rowid, name, description, title, text)
  VALUES (NEW.id, NEW.name, NEW.description, NEW.title, NEW.text);
END;

CREATE TRIGGER entries_fts_delete AFTER DELETE ON entries
BEGIN
  INSERT INTO entries_fts (entries_fts, rowid, name, description, title, text)
  VALUES ('delete', OLD.id, OLD.name, OLD.description, OLD.title, OLD.text);
END;

CREATE TRIGGER entries_fts_update AFTER UPDATE OF ring_path, description, title, text ON entries
BEGIN
  INSERT INTO entries_fts (entries_fts, rowid, name, description, title, text)
  VALUES ('delete', OLD.id, OLD.name, OLD.description, OLD.title, OLD.text);
  INSERT INTO entries_fts (rowid, name, description, title, text)
  VALUES (NEW.id, NEW.name, NEW.description, NEW.title, NEW.text);
END;
