CREATE TABLE sharing_setup (
  id           INTEGER PRIMARY KEY CHECK (id = 1),
  public_url   TEXT NOT NULL,
  private_url  TEXT NOT NULL
);

CREATE TABLE sharing_setup_applied (
  ring_id      INTEGER PRIMARY KEY REFERENCES rings(id) ON DELETE CASCADE
);
