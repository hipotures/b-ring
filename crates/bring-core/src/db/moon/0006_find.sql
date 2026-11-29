-- Finding files: by type, by extension, by name.
--
-- `name` is the last path segment, `ext` its lower-case extension ('' when
-- there is none, or for a hidden name like '.bashrc'), and `kind` one of
-- image, video, audio, document, archive, other: by MIME type when the Ring
-- sent one, else by extension (the same lists as the web page and Android).
-- SQLite computes them on every write, so no writer has to.
--
-- They are STORED (and `dir` becomes STORED too) so the type index answers
-- counts by itself: SQLite never reads a VIRTUAL column from an index, it
-- recomputes it from the row, which took seconds at 300k files. A stored
-- generated column cannot be added with ALTER TABLE, hence the rebuild (the
-- same steps as 0002).

CREATE TABLE entries_new (
  id                   INTEGER PRIMARY KEY,
  ring_id              INTEGER NOT NULL REFERENCES rings(id) ON DELETE CASCADE,
  ring_path            TEXT NOT NULL,
  local_path           TEXT,
  remote_file_id       INTEGER,
  size                 INTEGER NOT NULL,
  mtime_ns             INTEGER NOT NULL,
  mime                 TEXT,
  blake3               BLOB,
  thumb_blake3         BLOB,
  state                TEXT NOT NULL CHECK (state IN ('local-only', 'synced', 'remote-only')),
  suppressed           INTEGER NOT NULL DEFAULT 0,
  offload_after_upload INTEGER NOT NULL DEFAULT 0,
  -- The folder: `ring_path` up to and including its last '/' ('' at the
  -- top). rtrim() against the set of all non-'/' characters strips the name.
  dir  TEXT GENERATED ALWAYS AS (rtrim(ring_path, replace(ring_path, '/', ''))) STORED,
  name TEXT GENERATED ALWAYS AS (substr(ring_path, length(rtrim(ring_path, replace(ring_path, '/', ''))) + 1)) STORED,
  -- rtrim() against the set of all non-'.' characters keeps the name up to
  -- and including its last '.'.
  ext  TEXT GENERATED ALWAYS AS (
    CASE WHEN length(rtrim(name, replace(name, '.', ''))) > 1
         THEN lower(substr(name, length(rtrim(name, replace(name, '.', ''))) + 1))
         ELSE '' END) STORED,
  kind TEXT GENERATED ALWAYS AS (
    CASE
      WHEN mime LIKE 'image/%' THEN 'image'
      WHEN mime LIKE 'video/%' THEN 'video'
      WHEN mime LIKE 'audio/%' THEN 'audio'
      WHEN ext IN ('jpg','jpeg','png','gif','webp','bmp','heic','heif','avif','dng','tif','tiff','svg') THEN 'image'
      WHEN ext IN ('mp4','m4v','mov','mkv','webm','3gp','avi','mts','m2ts','wmv','mpg','mpeg') THEN 'video'
      WHEN ext IN ('mp3','m4a','aac','ogg','opus','flac','wav','amr','wma') THEN 'audio'
      WHEN ext IN ('pdf','doc','docx','odt','rtf','txt','md','csv','xls','xlsx','ods','ppt','pptx','odp','epub')
        OR mime = 'application/pdf' OR mime LIKE 'text/%' THEN 'document'
      WHEN ext IN ('zip','tar','gz','tgz','bz2','xz','zst','7z','rar','apk') THEN 'archive'
      ELSE 'other' END) STORED,
  UNIQUE (ring_id, ring_path)
);

INSERT INTO entries_new (
  id, ring_id, ring_path, local_path, remote_file_id, size, mtime_ns,
  mime, blake3, thumb_blake3, state, suppressed, offload_after_upload
)
SELECT id, ring_id, ring_path, local_path, remote_file_id, size, mtime_ns,
       mime, blake3, thumb_blake3, state, suppressed, offload_after_upload
FROM entries;

-- Dropping `entries` with foreign keys on deletes the outbox rows that point
-- at it; keep them aside (dir_stats is untouched: the drop fires no trigger,
-- and the rows come back unchanged).
CREATE TEMP TABLE outbox_migration_bak AS
SELECT entry_id, upload_id, hashed_size, hashed_mtime_ns, attempts, last_error, next_try_at
FROM outbox;

DROP TABLE outbox;
DROP TABLE entries;
ALTER TABLE entries_new RENAME TO entries;

CREATE TABLE outbox (
  entry_id        INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE,
  upload_id       TEXT,
  hashed_size     INTEGER NOT NULL,
  hashed_mtime_ns INTEGER NOT NULL,
  attempts        INTEGER NOT NULL DEFAULT 0,
  last_error      TEXT,
  next_try_at     INTEGER
);

INSERT INTO outbox (entry_id, upload_id, hashed_size, hashed_mtime_ns, attempts, last_error, next_try_at)
SELECT entry_id, upload_id, hashed_size, hashed_mtime_ns, attempts, last_error, next_try_at
FROM outbox_migration_bak
WHERE entry_id IN (SELECT id FROM entries);

DROP TABLE outbox_migration_bak;

CREATE INDEX entries_ring_local ON entries(ring_id, local_path);
CREATE INDEX entries_local_path ON entries(local_path);
CREATE INDEX entries_dir ON entries(ring_id, dir, mtime_ns);
-- Type and extension counts of a folder or a subtree (a range of `dir`)
-- come from this index alone.
CREATE INDEX entries_kind ON entries(ring_id, dir, kind, ext, suppressed, state);
-- Newest files of one type anywhere on a Ring.
CREATE INDEX entries_kind_time ON entries(ring_id, kind, mtime_ns);

-- The folder totals of 0005, recreated with the table.
CREATE TRIGGER dir_stats_insert AFTER INSERT ON entries WHEN NEW.suppressed = 0
BEGIN
  INSERT INTO dir_stats (ring_id, dir, n_local, n_synced, n_remote, b_local, b_synced, b_remote)
  VALUES (NEW.ring_id, NEW.dir,
    NEW.state = 'local-only', NEW.state = 'synced', NEW.state = 'remote-only',
    CASE WHEN NEW.state = 'local-only'  THEN NEW.size ELSE 0 END,
    CASE WHEN NEW.state = 'synced'      THEN NEW.size ELSE 0 END,
    CASE WHEN NEW.state = 'remote-only' THEN NEW.size ELSE 0 END)
  ON CONFLICT (ring_id, dir) DO UPDATE SET
    n_local  = n_local  + excluded.n_local,  n_synced = n_synced + excluded.n_synced,
    n_remote = n_remote + excluded.n_remote, b_local  = b_local  + excluded.b_local,
    b_synced = b_synced + excluded.b_synced, b_remote = b_remote + excluded.b_remote;
END;

CREATE TRIGGER dir_stats_delete AFTER DELETE ON entries WHEN OLD.suppressed = 0
BEGIN
  UPDATE dir_stats SET
    n_local  = n_local  - (OLD.state = 'local-only'),
    n_synced = n_synced - (OLD.state = 'synced'),
    n_remote = n_remote - (OLD.state = 'remote-only'),
    b_local  = b_local  - CASE WHEN OLD.state = 'local-only'  THEN OLD.size ELSE 0 END,
    b_synced = b_synced - CASE WHEN OLD.state = 'synced'      THEN OLD.size ELSE 0 END,
    b_remote = b_remote - CASE WHEN OLD.state = 'remote-only' THEN OLD.size ELSE 0 END
  WHERE ring_id = OLD.ring_id AND dir = OLD.dir;
END;


CREATE TRIGGER dir_stats_update_out AFTER UPDATE ON entries WHEN OLD.suppressed = 0
BEGIN
  UPDATE dir_stats SET
    n_local  = n_local  - (OLD.state = 'local-only'),
    n_synced = n_synced - (OLD.state = 'synced'),
    n_remote = n_remote - (OLD.state = 'remote-only'),
    b_local  = b_local  - CASE WHEN OLD.state = 'local-only'  THEN OLD.size ELSE 0 END,
    b_synced = b_synced - CASE WHEN OLD.state = 'synced'      THEN OLD.size ELSE 0 END,
    b_remote = b_remote - CASE WHEN OLD.state = 'remote-only' THEN OLD.size ELSE 0 END
  WHERE ring_id = OLD.ring_id AND dir = OLD.dir;
END;

CREATE TRIGGER dir_stats_update_in AFTER UPDATE ON entries WHEN NEW.suppressed = 0
BEGIN
  INSERT INTO dir_stats (ring_id, dir, n_local, n_synced, n_remote, b_local, b_synced, b_remote)
  VALUES (NEW.ring_id, NEW.dir,
    NEW.state = 'local-only', NEW.state = 'synced', NEW.state = 'remote-only',
    CASE WHEN NEW.state = 'local-only'  THEN NEW.size ELSE 0 END,
    CASE WHEN NEW.state = 'synced'      THEN NEW.size ELSE 0 END,
    CASE WHEN NEW.state = 'remote-only' THEN NEW.size ELSE 0 END)
  ON CONFLICT (ring_id, dir) DO UPDATE SET
    n_local  = n_local  + excluded.n_local,  n_synced = n_synced + excluded.n_synced,
    n_remote = n_remote + excluded.n_remote, b_local  = b_local  + excluded.b_local,
    b_synced = b_synced + excluded.b_synced, b_remote = b_remote + excluded.b_remote;
END;

-- Name search: any 3+ character piece of a name, case-insensitive.
CREATE VIRTUAL TABLE entries_fts USING fts5(
  name, content = 'entries', content_rowid = 'id', tokenize = 'trigram');
INSERT INTO entries_fts (entries_fts) VALUES ('rebuild');

CREATE TRIGGER entries_fts_insert AFTER INSERT ON entries
BEGIN
  INSERT INTO entries_fts (rowid, name) VALUES (NEW.id, NEW.name);
END;

CREATE TRIGGER entries_fts_delete AFTER DELETE ON entries
BEGIN
  INSERT INTO entries_fts (entries_fts, rowid, name) VALUES ('delete', OLD.id, OLD.name);
END;

CREATE TRIGGER entries_fts_rename AFTER UPDATE OF ring_path ON entries
BEGIN
  INSERT INTO entries_fts (entries_fts, rowid, name) VALUES ('delete', OLD.id, OLD.name);
  INSERT INTO entries_fts (rowid, name) VALUES (NEW.id, NEW.name);
END;
