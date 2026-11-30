-- Tags: names given to files by hand, by a folder, by a rule, or by where
-- the file came from. See docs/ARCHITECTURE.md §2.1 (Tags).

-- Derived per file, the same way as the Moon's `entries` (moon/0006_find.sql),
-- so a rule matches the files a Moon's search finds. VIRTUAL: computed when
-- read, never stored.
ALTER TABLE files ADD COLUMN dir TEXT GENERATED ALWAYS AS
  (rtrim(path, replace(path, '/', ''))) VIRTUAL;
ALTER TABLE files ADD COLUMN name TEXT GENERATED ALWAYS AS
  (substr(path, length(rtrim(path, replace(path, '/', ''))) + 1)) VIRTUAL;
ALTER TABLE files ADD COLUMN ext TEXT GENERATED ALWAYS AS (
  CASE WHEN length(rtrim(name, replace(name, '.', ''))) > 1
       THEN lower(substr(name, length(rtrim(name, replace(name, '.', ''))) + 1))
       ELSE '' END) VIRTUAL;
ALTER TABLE files ADD COLUMN kind TEXT GENERATED ALWAYS AS (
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
    ELSE 'other' END) VIRTUAL;
-- What `source` is looked up by: the web host of an address (lower case,
-- without "www."), else the app package itself.
ALTER TABLE files ADD COLUMN source_host TEXT GENERATED ALWAYS AS (
  CASE WHEN instr(source, '://') = 0 THEN NULL
       ELSE lower(CASE WHEN instr(substr(source, instr(source, '://') + 3), '/') > 0
                       THEN substr(substr(source, instr(source, '://') + 3), 1, instr(substr(source, instr(source, '://') + 3), '/') - 1)
                       ELSE substr(source, instr(source, '://') + 3) END) END) VIRTUAL;
ALTER TABLE files ADD COLUMN source_key TEXT GENERATED ALWAYS AS (
  CASE WHEN source_host IS NULL THEN source
       WHEN source_host LIKE 'www.%' THEN substr(source_host, 5)
       ELSE source_host END) VIRTUAL;

CREATE TABLE tags (
  id         INTEGER PRIMARY KEY,
  -- "holidays", "people/Anna": '/' groups tags, nothing more.
  name       TEXT NOT NULL UNIQUE COLLATE NOCASE,
  created_at INTEGER NOT NULL
);

-- A file's tags. `via` says where one came from: given by hand ('user'), by
-- a tagged folder ('folder'), by a rule ('rule'), or by the file's source
-- ('source'). 'off': taken off by hand, and no folder, rule or source gives
-- it back.
CREATE TABLE file_tags (
  file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  tag_id  INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  via     TEXT NOT NULL CHECK (via IN ('user', 'folder', 'rule', 'source', 'off')),
  PRIMARY KEY (file_id, tag_id)
) WITHOUT ROWID;
CREATE INDEX file_tags_tag ON file_tags(tag_id, file_id);

-- Tags given to every file that matches, now and later. A tagged folder is a
-- rule with only `dir` (and `deep`) set and via = 'folder'.
CREATE TABLE tag_rules (
  id         INTEGER PRIMARY KEY,
  tag_id     INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  via        TEXT NOT NULL CHECK (via IN ('folder', 'rule')),
  -- A Ring folder without a trailing '/' ('' = all of the Ring).
  dir        TEXT NOT NULL,
  -- Subfolders too.
  deep       INTEGER NOT NULL,
  -- Like the Moon's search: a type, a lower-case extension, a piece of the
  -- name (any case).
  kind       TEXT,
  ext        TEXT,
  name       TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX tag_rules_tag ON tag_rules(tag_id);

-- Changes made by hand to many files at once, so they can be undone.
CREATE TABLE tag_batches (
  id        INTEGER PRIMARY KEY,
  tag_id    INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  added     INTEGER NOT NULL,
  at        INTEGER NOT NULL,
  undone_at INTEGER
);
-- Every file a batch changed and its `via` before (NULL: had no row).
CREATE TABLE tag_batch_files (
  batch_id INTEGER NOT NULL REFERENCES tag_batches(id) ON DELETE CASCADE,
  file_id  INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  prev_via TEXT,
  PRIMARY KEY (batch_id, file_id)
) WITHOUT ROWID;

-- Readable names of sources: app packages, and web hosts (which match
-- their subdomains too). The same lists as Android's FileSources.kt and the
-- web page's SOURCES. A source not listed is named by itself.
CREATE TABLE source_names (
  key   TEXT PRIMARY KEY,
  host  INTEGER NOT NULL,
  label TEXT NOT NULL
) WITHOUT ROWID;
INSERT INTO source_names (key, host, label) VALUES
  ('com.twitter.android', 0, 'X (Twitter)'),
  ('com.instagram.android', 0, 'Instagram'),
  ('com.facebook.katana', 0, 'Facebook'),
  ('com.facebook.orca', 0, 'Messenger'),
  ('com.whatsapp', 0, 'WhatsApp'),
  ('org.telegram.messenger', 0, 'Telegram'),
  ('org.thoughtcrime.securesms', 0, 'Signal'),
  ('com.discord', 0, 'Discord'),
  ('com.reddit.frontpage', 0, 'Reddit'),
  ('com.zhiliaoapp.musically', 0, 'TikTok'),
  ('com.snapchat.android', 0, 'Snapchat'),
  ('com.google.android.youtube', 0, 'YouTube'),
  ('com.android.chrome', 0, 'Chrome'),
  ('org.mozilla.firefox', 0, 'Firefox'),
  ('com.sec.android.app.sbrowser', 0, 'Samsung Internet'),
  ('com.android.providers.downloads', 0, 'Downloads'),
  ('com.android.providers.downloads.ui', 0, 'Downloads'),
  ('com.google.android.apps.docs', 0, 'Google Drive'),
  ('com.openai.chatgpt', 0, 'ChatGPT'),
  ('dji.mimo', 0, 'DJI Mimo'),
  ('com.sec.android.app.voicenote', 0, 'Voice Recorder'),
  ('com.sec.android.app.camera', 0, 'Camera'),
  ('com.google.android.GoogleCamera', 0, 'Camera'),
  ('com.samsung.android.app.smartcapture', 0, 'Screenshot'),
  ('com.android.systemui', 0, 'Screenshot'),
  ('com.google.android.apps.photos', 0, 'Google Photos'),
  ('twimg.com', 1, 'X (Twitter)'),
  ('x.com', 1, 'X (Twitter)'),
  ('twitter.com', 1, 'X (Twitter)'),
  ('cdninstagram.com', 1, 'Instagram'),
  ('instagram.com', 1, 'Instagram'),
  ('fbcdn.net', 1, 'Facebook'),
  ('redd.it', 1, 'Reddit'),
  ('reddit.com', 1, 'Reddit'),
  ('youtube.com', 1, 'YouTube'),
  ('googlevideo.com', 1, 'YouTube');

-- A file's automatic tags follow it: every write of a live file's path,
-- type or source gives it again the tags of its source and of the folders
-- and rules it matches (and drops those it no longer does); a deleted file
-- has none. A tag taken off by hand ('off') stays off. The writer bumps the
-- file's seq anyway, so the Moons get the new tags with the row.
CREATE TRIGGER files_tags_insert AFTER INSERT ON files WHEN NEW.deleted = 0
BEGIN
  INSERT OR IGNORE INTO tags (name, created_at)
    SELECT 'source/' || COALESCE(
             (SELECT s.label FROM source_names s
              WHERE s.key = NEW.source_key
                 OR (s.host = 1 AND NEW.source_host IS NOT NULL AND NEW.source_key LIKE '%.' || s.key)
              ORDER BY length(s.key) DESC LIMIT 1),
             NEW.source_key),
           CAST(strftime('%s', 'now') AS INTEGER)
    WHERE NEW.source_key IS NOT NULL AND NEW.source_key <> '';
  INSERT OR IGNORE INTO file_tags (file_id, tag_id, via)
    SELECT NEW.id, t.id, 'source' FROM tags t
    WHERE NEW.source_key IS NOT NULL AND NEW.source_key <> ''
      AND t.name = 'source/' || COALESCE(
             (SELECT s.label FROM source_names s
              WHERE s.key = NEW.source_key
                 OR (s.host = 1 AND NEW.source_host IS NOT NULL AND NEW.source_key LIKE '%.' || s.key)
              ORDER BY length(s.key) DESC LIMIT 1),
             NEW.source_key);
  INSERT OR IGNORE INTO file_tags (file_id, tag_id, via)
    SELECT NEW.id, r.tag_id, r.via FROM tag_rules r
    WHERE (CASE WHEN r.deep = 1
                THEN r.dir = '' OR (NEW.path >= r.dir || '/' AND NEW.path < r.dir || '0')
                ELSE NEW.dir = CASE WHEN r.dir = '' THEN '' ELSE r.dir || '/' END END)
      AND (r.kind IS NULL OR NEW.kind = r.kind)
      AND (r.ext IS NULL OR NEW.ext = r.ext)
      AND (r.name IS NULL OR instr(lower(NEW.name), lower(r.name)) > 0)
    ORDER BY r.via = 'folder' DESC;
END;

CREATE TRIGGER files_tags_update AFTER UPDATE OF path, mime, source, deleted ON files
BEGIN
  DELETE FROM file_tags
    WHERE file_id = NEW.id AND (NEW.deleted = 1 OR via IN ('folder', 'rule', 'source'));
  INSERT OR IGNORE INTO tags (name, created_at)
    SELECT 'source/' || COALESCE(
             (SELECT s.label FROM source_names s
              WHERE s.key = NEW.source_key
                 OR (s.host = 1 AND NEW.source_host IS NOT NULL AND NEW.source_key LIKE '%.' || s.key)
              ORDER BY length(s.key) DESC LIMIT 1),
             NEW.source_key),
           CAST(strftime('%s', 'now') AS INTEGER)
    WHERE NEW.deleted = 0 AND NEW.source_key IS NOT NULL AND NEW.source_key <> '';
  INSERT OR IGNORE INTO file_tags (file_id, tag_id, via)
    SELECT NEW.id, t.id, 'source' FROM tags t
    WHERE NEW.deleted = 0 AND NEW.source_key IS NOT NULL AND NEW.source_key <> ''
      AND t.name = 'source/' || COALESCE(
             (SELECT s.label FROM source_names s
              WHERE s.key = NEW.source_key
                 OR (s.host = 1 AND NEW.source_host IS NOT NULL AND NEW.source_key LIKE '%.' || s.key)
              ORDER BY length(s.key) DESC LIMIT 1),
             NEW.source_key);
  INSERT OR IGNORE INTO file_tags (file_id, tag_id, via)
    SELECT NEW.id, r.tag_id, r.via FROM tag_rules r
    WHERE NEW.deleted = 0
      AND (CASE WHEN r.deep = 1
                THEN r.dir = '' OR (NEW.path >= r.dir || '/' AND NEW.path < r.dir || '0')
                ELSE NEW.dir = CASE WHEN r.dir = '' THEN '' ELSE r.dir || '/' END END)
      AND (r.kind IS NULL OR NEW.kind = r.kind)
      AND (r.ext IS NULL OR NEW.ext = r.ext)
      AND (r.name IS NULL OR instr(lower(NEW.name), lower(r.name)) > 0)
    ORDER BY r.via = 'folder' DESC;
END;

-- The files there are already: their source tags, and new seqs (above all
-- handed out so far) so every Moon fetches them with their tags.
INSERT OR IGNORE INTO tags (name, created_at)
  SELECT DISTINCT 'source/' || COALESCE(
           (SELECT s.label FROM source_names s
            WHERE s.key = f.source_key
               OR (s.host = 1 AND f.source_host IS NOT NULL AND f.source_key LIKE '%.' || s.key)
            ORDER BY length(s.key) DESC LIMIT 1),
           f.source_key),
         CAST(strftime('%s', 'now') AS INTEGER)
  FROM files f WHERE f.deleted = 0 AND f.source_key IS NOT NULL AND f.source_key <> '';
INSERT OR IGNORE INTO file_tags (file_id, tag_id, via)
  SELECT f.id, t.id, 'source' FROM files f JOIN tags t
    ON t.name = 'source/' || COALESCE(
           (SELECT s.label FROM source_names s
            WHERE s.key = f.source_key
               OR (s.host = 1 AND f.source_host IS NOT NULL AND f.source_key LIKE '%.' || s.key)
            ORDER BY length(s.key) DESC LIMIT 1),
           f.source_key)
  WHERE f.deleted = 0 AND f.source_key IS NOT NULL AND f.source_key <> '';
UPDATE files SET seq = (SELECT value FROM meta WHERE key = 'next_seq') + id
  WHERE id IN (SELECT file_id FROM file_tags);
UPDATE meta SET value = value + (SELECT COALESCE(MAX(file_id) + 1, 0) FROM file_tags)
  WHERE key = 'next_seq';
