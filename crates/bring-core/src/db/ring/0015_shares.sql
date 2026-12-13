CREATE TABLE shares (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    token TEXT NOT NULL UNIQUE,
    path TEXT NOT NULL,
    file_id INTEGER REFERENCES files(id) ON DELETE CASCADE,
    expires_at INTEGER,
    revoked INTEGER NOT NULL DEFAULT 0
);

INSERT INTO meta (key, value) VALUES ('shares_revision', 1);
