-- External libraries: folders elsewhere on the Ring's computer, indexed in
-- place (never copied, never written to) and shown under `external/<name>/`.

CREATE TABLE libraries (
  id               INTEGER PRIMARY KEY,
  -- Path segment under `external/`.
  name             TEXT NOT NULL UNIQUE,
  -- Absolute folder on the Ring's computer.
  root             TEXT NOT NULL,
  created_at       INTEGER NOT NULL,
  state            TEXT NOT NULL CHECK (state IN ('scanning', 'done', 'failed', 'removed')),
  scan_started_at  INTEGER,
  scan_finished_at INTEGER,
  -- Path (relative to `root`) up to which the running scan got; where it
  -- goes on after a restart.
  scan_cursor      TEXT,
  -- Counters of the running (or last) scan.
  dirs             INTEGER NOT NULL DEFAULT 0,
  files            INTEGER NOT NULL DEFAULT 0,
  bytes            INTEGER NOT NULL DEFAULT 0,
  added            INTEGER NOT NULL DEFAULT 0,
  changed          INTEGER NOT NULL DEFAULT 0,
  removed          INTEGER NOT NULL DEFAULT 0,
  errors           INTEGER NOT NULL DEFAULT 0,
  last_error       TEXT
);

-- Files and folders the last scan could not read.
CREATE TABLE library_errors (
  library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
  path       TEXT NOT NULL,
  error      TEXT NOT NULL,
  at         INTEGER NOT NULL,
  PRIMARY KEY (library_id, path)
) WITHOUT ROWID;

-- Devices that get a library's files in their index (a phone should not
-- get millions of rows).
CREATE TABLE library_devices (
  library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
  device_id  INTEGER NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
  PRIMARY KEY (library_id, device_id)
) WITHOUT ROWID;

ALTER TABLE files ADD COLUMN library_id INTEGER REFERENCES libraries(id);
CREATE INDEX files_library ON files(library_id) WHERE library_id IS NOT NULL;
