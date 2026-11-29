-- Where each Ring's libraries are attached (as it said last): their place
-- on the Ring and their folder on the Ring's computer. No watched folder
-- may overlap one; their folders are shown as libraries.
CREATE TABLE ring_mounts (
  ring_id   INTEGER NOT NULL REFERENCES rings(id) ON DELETE CASCADE,
  ring_path TEXT NOT NULL,
  name      TEXT NOT NULL,
  root      TEXT NOT NULL,
  PRIMARY KEY (ring_id, ring_path)
) WITHOUT ROWID;
