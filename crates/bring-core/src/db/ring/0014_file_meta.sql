-- A file's metadata as the Moons get it with the index: the fields picked
-- in its schema (and the stream's own facts) as one JSON object, written
-- by the metadata job (bringd::meta) from meta/<kind>.db. A change gives
-- the file a new seq.
CREATE TABLE file_meta (
  file_id INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
  fields  TEXT NOT NULL
);
