-- Metadata schemas: which fields of a kind of file (pictures, videos,
-- audio) the Ring indexes. See docs/ARCHITECTURE.md §2.1 (Metadata).
--
-- A schema is recognized by the set of field names a file carries (a
-- camera, a phone, a tagging program writes the same fields every time),
-- not by their values. Files of a new set wait until the owner decides,
-- in the browser, which fields to index. The values themselves live in
-- separate databases (meta/<kind>.db), which can be thrown away and made
-- again; the decisions live here.

CREATE TABLE meta_schemas (
  -- AUTOINCREMENT: a forgotten schema's id is not given to a new one.
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  kind       TEXT NOT NULL CHECK (kind IN ('image', 'video', 'audio')),
  name       TEXT,
  -- 'new': waits for a decision; 'active': its files are indexed.
  state      TEXT NOT NULL DEFAULT 'new' CHECK (state IN ('new', 'active')),
  created_at INTEGER NOT NULL,
  decided_at INTEGER
);

-- The field-name sets that are this schema (more than one after a merge):
-- sorted names joined by newlines.
CREATE TABLE meta_schema_sigs (
  schema_id INTEGER NOT NULL REFERENCES meta_schemas(id) ON DELETE CASCADE,
  sig       TEXT NOT NULL,
  PRIMARY KEY (schema_id, sig)
) WITHOUT ROWID;

-- Every field seen in the schema's files. `target`: NULL = not indexed,
-- 'extra' = kept under its own name, else a common field ('taken_at',
-- 'model', …). `decided` = 0 for a field first seen after the decision.
CREATE TABLE meta_schema_fields (
  schema_id INTEGER NOT NULL REFERENCES meta_schemas(id) ON DELETE CASCADE,
  name      TEXT NOT NULL,
  sample    TEXT,
  target    TEXT,
  decided   INTEGER NOT NULL DEFAULT 0,
  pos       INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (schema_id, name)
) WITHOUT ROWID;
