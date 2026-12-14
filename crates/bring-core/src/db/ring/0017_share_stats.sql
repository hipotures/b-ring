ALTER TABLE shares ADD COLUMN views INTEGER NOT NULL DEFAULT 0;
ALTER TABLE shares ADD COLUMN downloads INTEGER NOT NULL DEFAULT 0;
ALTER TABLE shares ADD COLUMN bytes_sent INTEGER NOT NULL DEFAULT 0;
ALTER TABLE shares ADD COLUMN first_accessed_at INTEGER;
ALTER TABLE shares ADD COLUMN last_accessed_at INTEGER;

CREATE TABLE share_file_stats (
    share_id INTEGER NOT NULL REFERENCES shares(id) ON DELETE CASCADE,
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    views INTEGER NOT NULL DEFAULT 0,
    downloads INTEGER NOT NULL DEFAULT 0,
    bytes_sent INTEGER NOT NULL DEFAULT 0,
    last_accessed_at INTEGER NOT NULL,
    PRIMARY KEY (share_id, file_id)
);

CREATE TABLE share_visitors (
    share_id INTEGER NOT NULL REFERENCES shares(id) ON DELETE CASCADE,
    visitor_hash TEXT NOT NULL,
    first_seen_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    views INTEGER NOT NULL DEFAULT 0,
    downloads INTEGER NOT NULL DEFAULT 0,
    bytes_sent INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (share_id, visitor_hash)
);
