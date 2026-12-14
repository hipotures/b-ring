//! SQLite index: connection setup and schema migrations for both roles.
//!
//! The schema version is tracked in `PRAGMA user_version`. Migrations are
//! append-only SQL files; each runs in its own transaction.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

/// Which index a database holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Ring,
    Moon,
}

const RING_MIGRATIONS: &[&str] = &[
    include_str!("ring/0001_init.sql"),
    include_str!("ring/0002_source.sql"),
    include_str!("ring/0003_added.sql"),
    include_str!("ring/0004_libraries.sql"),
    include_str!("ring/0005_library_mounts.sql"),
    include_str!("ring/0006_tags.sql"),
    include_str!("ring/0007_tag_colors.sql"),
    include_str!("ring/0008_trash_and_switches.sql"),
    include_str!("ring/0009_hidden.sql"),
    include_str!("ring/0010_meta_schemas.sql"),
    include_str!("ring/0011_schema_description.sql"),
    include_str!("ring/0012_schema_ignored.sql"),
    include_str!("ring/0013_file_notes.sql"),
    include_str!("ring/0014_file_meta.sql"),
    include_str!("ring/0015_shares.sql"),
    include_str!("ring/0016_sharing_setup.sql"),
    include_str!("ring/0017_share_stats.sql"),
];
const MOON_MIGRATIONS: &[&str] = &[
    include_str!("moon/0001_init.sql"),
    include_str!("moon/0002_multi_ring.sql"),
    include_str!("moon/0003_transfer_stats.sql"),
    include_str!("moon/0004_entry_offload.sql"),
    include_str!("moon/0005_dir_stats.sql"),
    include_str!("moon/0006_find.sql"),
    include_str!("moon/0007_source.sql"),
    include_str!("moon/0008_added.sql"),
    include_str!("moon/0009_added_at.sql"),
    include_str!("moon/0010_ring_mounts.sql"),
    include_str!("moon/0011_tags.sql"),
    include_str!("moon/0012_tag_colors.sql"),
    include_str!("moon/0013_trash_and_switches.sql"),
    include_str!("moon/0014_notes.sql"),
    include_str!("moon/0015_search_text.sql"),
    include_str!("moon/0016_entry_meta.sql"),
    include_str!("moon/0017_sharing.sql"),
];

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("database schema version {found} is newer than this build supports ({supported})")]
    SchemaTooNew { found: u32, supported: u32 },
    #[error("cannot obtain random bytes: {0}")]
    Random(#[from] getrandom::Error),
    #[error("corrupt meta value for key {0:?}")]
    CorruptMeta(&'static str),
}

fn migrations(role: Role) -> &'static [&'static str] {
    match role {
        Role::Ring => RING_MIGRATIONS,
        Role::Moon => MOON_MIGRATIONS,
    }
}

/// Opens (creating if needed) a database file, configures it and migrates it.
pub fn open(path: &Path, role: Role) -> Result<Connection, DbError> {
    let mut conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    init(&mut conn, role)?;
    Ok(conn)
}

/// Opens a fresh in-memory database (tests).
pub fn open_in_memory(role: Role) -> Result<Connection, DbError> {
    let mut conn = Connection::open_in_memory()?;
    init(&mut conn, role)?;
    Ok(conn)
}

fn init(conn: &mut Connection, role: Role) -> Result<(), DbError> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    // FULL: a committed transaction survives power loss. Index writes are
    // small; durability matters more than throughput here.
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    migrate(conn, role)?;
    if role == Role::Ring {
        ensure_random_meta(conn, "ring_id", 16)?;
        ensure_random_meta(conn, "stream_key", 32)?;
    }
    Ok(())
}

/// The schema version this build migrates to.
pub fn latest_version(role: Role) -> u32 {
    migrations(role).len() as u32
}

/// Applies all pending migrations.
pub fn migrate(conn: &mut Connection, role: Role) -> Result<(), DbError> {
    let list = migrations(role);
    let supported = list.len() as u32;
    let current: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current > supported {
        return Err(DbError::SchemaTooNew {
            found: current,
            supported,
        });
    }
    for (i, sql) in list.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i as u32 + 1)?;
        tx.commit()?;
    }
    Ok(())
}

fn ensure_random_meta(conn: &Connection, key: &str, len: usize) -> Result<(), DbError> {
    let mut value = vec![0u8; len];
    getrandom::fill(&mut value)?;
    conn.execute(
        "INSERT OR IGNORE INTO meta (key, value) VALUES (?1, ?2)",
        params![key, value],
    )?;
    Ok(())
}

/// Reads a fixed-size blob from the Ring `meta` table.
pub fn ring_meta_blob<const N: usize>(
    conn: &Connection,
    key: &'static str,
) -> Result<[u8; N], DbError> {
    let blob: Option<Vec<u8>> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?;
    blob.and_then(|b| b.try_into().ok())
        .ok_or(DbError::CorruptMeta(key))
}

/// Allocates the next change sequence number on a Ring index.
///
/// Must be called inside the transaction that performs the change, so the
/// counter and the change commit (or roll back) together.
pub fn next_seq(conn: &Connection) -> Result<i64, DbError> {
    let seq: i64 = conn.query_row(
        "UPDATE meta SET value = value + 1 WHERE key = 'next_seq' RETURNING value - 1",
        [],
        |r| r.get(0),
    )?;
    Ok(seq)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn ring_schema() {
        let conn = open_in_memory(Role::Ring).unwrap();
        assert_eq!(
            tables(&conn),
            [
                "device_folders",
                "devices",
                "file_meta",
                "file_notes",
                "file_tags",
                "files",
                "libraries",
                "library_devices",
                "library_errors",
                "meta",
                "meta_patches",
                "meta_schema_fields",
                "meta_schema_sigs",
                "meta_schemas",
                "shares",
                "source_names",
                "sqlite_sequence",
                "tag_batch_files",
                "tag_batches",
                "tag_rules",
                "tags",
                "upload_chunks",
                "uploads"
            ]
        );
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, latest_version(Role::Ring));
        let ring_id: [u8; 16] = ring_meta_blob(&conn, "ring_id").unwrap();
        assert_ne!(ring_id, [0; 16]);
        let _key: [u8; 32] = ring_meta_blob(&conn, "stream_key").unwrap();
    }

    #[test]
    fn moon_schema() {
        let conn = open_in_memory(Role::Moon).unwrap();
        assert_eq!(
            tables(&conn),
            [
                "dir_stats",
                "entries",
                "entries_fts",
                "entries_fts_config",
                "entries_fts_data",
                "entries_fts_docsize",
                "entries_fts_idx",
                "entry_meta",
                "entry_tags",
                "outbox",
                "ring_mounts",
                "rings",
                "sharing_setup",
                "sharing_setup_applied",
                "sync_cursor",
                "watched_folders"
            ]
        );
    }

    /// Folder totals must equal a recount of the entries after any sequence of changes.
    #[test]
    fn dir_stats_follow_entries() {
        let conn = open_in_memory(Role::Moon).unwrap();
        conn.execute_batch(
            "INSERT INTO rings (id, ring_id, lan_url, tls_cert_sha256, device_uuid, device_slug)
             VALUES (1, zeroblob(16), 'u', zeroblob(32), zeroblob(16), 's');",
        )
        .unwrap();
        let add = |path: &str, size: i64, state: &str| {
            conn.execute(
                "INSERT INTO entries (ring_id, ring_path, size, mtime_ns, state) VALUES (1, ?1, ?2, 0, ?3)",
                rusqlite::params![path, size, state],
            )
            .unwrap();
        };
        add("a.txt", 1, "synced");
        add("x/b.jpg", 10, "remote-only");
        add("x/c.jpg", 20, "local-only");
        add("x/y/d.jpg", 40, "synced");
        let dir: String = conn
            .query_row(
                "SELECT dir FROM entries WHERE ring_path = 'x/y/d.jpg'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(dir, "x/y/");
        let top: String = conn
            .query_row(
                "SELECT dir FROM entries WHERE ring_path = 'a.txt'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(top, "");

        conn.execute(
            "UPDATE entries SET state = 'synced', size = 25 WHERE ring_path = 'x/c.jpg'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE entries SET suppressed = 1 WHERE ring_path = 'x/b.jpg'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE entries SET ring_path = 'z/d.jpg' WHERE ring_path = 'x/y/d.jpg'",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM entries WHERE ring_path = 'a.txt'", [])
            .unwrap();
        add("x/e.jpg", 5, "remote-only");

        let totals = |sql: &str| -> Vec<(String, i64, i64, i64, i64, i64, i64)> {
            let mut st = conn.prepare(sql).unwrap();
            st.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
        };
        let live = totals(
            "SELECT dir, n_local, n_synced, n_remote, b_local, b_synced, b_remote
             FROM dir_stats WHERE n_local + n_synced + n_remote > 0 ORDER BY dir",
        );
        let recount = totals(
            "SELECT dir, SUM(state = 'local-only'), SUM(state = 'synced'), SUM(state = 'remote-only'),
                    SUM(CASE WHEN state = 'local-only' THEN size ELSE 0 END),
                    SUM(CASE WHEN state = 'synced' THEN size ELSE 0 END),
                    SUM(CASE WHEN state = 'remote-only' THEN size ELSE 0 END)
             FROM entries WHERE suppressed = 0 GROUP BY dir ORDER BY dir",
        );
        assert_eq!(live, recount);
        assert_eq!(live.len(), 2, "x/ and z/ remain: {live:?}");
    }

    /// Name, extension and type are derived per entry, and the name search
    /// index follows inserts, renames and deletes.
    #[test]
    fn find_columns_and_name_index() {
        let conn = open_in_memory(Role::Moon).unwrap();
        conn.execute_batch(
            "INSERT INTO rings (id, ring_id, lan_url, tls_cert_sha256, device_uuid, device_slug)
             VALUES (1, zeroblob(16), 'u', zeroblob(32), zeroblob(16), 's');",
        )
        .unwrap();
        let add = |path: &str, mime: Option<&str>| {
            conn.execute(
                "INSERT INTO entries (ring_id, ring_path, size, mtime_ns, mime, state)
                 VALUES (1, ?1, 1, 0, ?2, 'synced')",
                rusqlite::params![path, mime],
            )
            .unwrap();
        };
        add("cam/Wakacje Żółw.MP4", None);
        add("cam/clip", Some("video/mp4"));
        add("doc/notes.tar.gz", None);
        add("doc/.bashrc", None);
        add("doc/raport.PDF", None);
        add("x/song.bin", Some("audio/mpeg"));
        add("x/thing.xyz", Some("application/octet-stream"));
        let row = |p: &str| -> (String, String, String) {
            conn.query_row(
                "SELECT name, ext, kind FROM entries WHERE ring_path = ?1",
                [p],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        };
        let s = |a: &str, b: &str, c: &str| (a.to_owned(), b.to_owned(), c.to_owned());
        assert_eq!(
            row("cam/Wakacje Żółw.MP4"),
            s("Wakacje Żółw.MP4", "mp4", "video")
        );
        assert_eq!(row("cam/clip"), s("clip", "", "video"));
        assert_eq!(row("doc/notes.tar.gz"), s("notes.tar.gz", "gz", "archive"));
        assert_eq!(row("doc/.bashrc"), s(".bashrc", "", "other"));
        assert_eq!(row("doc/raport.PDF"), s("raport.PDF", "pdf", "document"));
        assert_eq!(row("x/song.bin"), s("song.bin", "bin", "audio"));
        assert_eq!(row("x/thing.xyz"), s("thing.xyz", "xyz", "other"));

        let find = |q: &str| -> Vec<String> {
            let mut st = conn
                .prepare(
                    "SELECT e.ring_path FROM entries_fts f JOIN entries e ON e.id = f.rowid
                     WHERE entries_fts MATCH ?1 ORDER BY e.ring_path",
                )
                .unwrap();
            st.query_map([q], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(find("\"żół\""), ["cam/Wakacje Żółw.MP4"]);
        assert_eq!(find("\"wakacje\""), ["cam/Wakacje Żółw.MP4"]);
        conn.execute("UPDATE entries SET ring_path = 'cam/Lato.mp4' WHERE ring_path = 'cam/Wakacje Żółw.MP4'", [])
            .unwrap();
        assert!(find("\"wakacje\"").is_empty());
        assert_eq!(find("\"lato\""), ["cam/Lato.mp4"]);
        conn.execute("DELETE FROM entries WHERE ring_path = 'cam/Lato.mp4'", [])
            .unwrap();
        assert!(find("\"lato\"").is_empty());
        // The index agrees with the table after all that.
        conn.execute(
            "INSERT INTO entries_fts (entries_fts, rank) VALUES ('integrity-check', 1)",
            [],
        )
        .unwrap();
    }

    #[test]
    fn reopen_is_idempotent_and_keeps_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ring.db");
        let id1: [u8; 16] = ring_meta_blob(&open(&path, Role::Ring).unwrap(), "ring_id").unwrap();
        let id2: [u8; 16] = ring_meta_blob(&open(&path, Role::Ring).unwrap(), "ring_id").unwrap();
        assert_eq!(id1, id2);
    }

    #[test]
    fn rejects_newer_schema() {
        let mut conn = open_in_memory(Role::Moon).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        assert!(matches!(
            migrate(&mut conn, Role::Moon),
            Err(DbError::SchemaTooNew { found: 99, .. })
        ));
    }

    #[test]
    fn seq_is_monotonic() {
        let conn = open_in_memory(Role::Ring).unwrap();
        let a = next_seq(&conn).unwrap();
        let b = next_seq(&conn).unwrap();
        assert_eq!((a, b), (1, 2));
    }

    #[test]
    fn active_upload_key_is_unique_but_failed_is_not() {
        let conn = open_in_memory(Role::Ring).unwrap();
        conn.execute(
            "INSERT INTO devices (device_uuid, name, slug, token_hash, created_at)
             VALUES (x'00', 'p', 'p', x'01', 0)",
            [],
        )
        .unwrap();
        let insert = |id: &str, state: &str| {
            conn.execute(
                "INSERT INTO uploads (id, device_id, client_key, target_path, size, chunk_size,
                   chunk_count, expected_blake3, state, created_at, updated_at)
                 VALUES (?1, 1, x'aa', 'a', 1, 1, 1, x'bb', ?2, 0, 0)",
                params![id, state],
            )
        };
        insert("u1", "failed").unwrap();
        insert("u2", "failed").unwrap();
        insert("u3", "open").unwrap();
        assert!(
            insert("u4", "open").is_err(),
            "second active upload must collide"
        );
        assert!(insert("u5", "committing").is_err());
        insert("u6", "committed").unwrap();
    }

    #[test]
    fn state_check_constraint() {
        let conn = open_in_memory(Role::Moon).unwrap();
        conn.execute(
            "INSERT INTO rings (ring_id, lan_url, tls_cert_sha256, device_uuid, device_slug)
             VALUES (x'0102030405060708090a0b0c0d0e0f10', 'https://127.0.0.1:7443',
                     x'0000000000000000000000000000000000000000000000000000000000000000',
                     x'11111111111111111111111111111111', 'phone')",
            [],
        )
        .unwrap();
        let err = conn.execute(
            "INSERT INTO entries (ring_id, ring_path, size, mtime_ns, state) VALUES (1, 'a', 0, 0, 'bogus')",
            [],
        );
        assert!(err.is_err());
    }

    #[test]
    fn moon_migrates_v1_to_v2_preserving_data_and_allowing_shared_folders() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        conn.execute_batch(include_str!("moon/0001_init.sql"))
            .unwrap();
        conn.pragma_update(None, "user_version", 1u32).unwrap();

        conn.execute(
            "INSERT INTO rings (id, ring_id, name, lan_url, tls_cert_sha256, device_uuid, device_slug)
             VALUES (1, x'0102030405060708090a0b0c0d0e0f10', 'Home', 'https://10.0.0.1:7443',
                     x'0000000000000000000000000000000000000000000000000000000000000000',
                     x'11111111111111111111111111111111', 'phone')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO watched_folders (id, local_dir, ring_folder, enabled)
             VALUES (10, '/sdcard/DCIM', 'DCIM/phone', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO entries (id, ring_path, local_path, size, mtime_ns, state)
             VALUES (42, 'DCIM/phone/a.jpg', '/sdcard/DCIM/a.jpg', 123, 456, 'local-only')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO outbox (entry_id, hashed_size, hashed_mtime_ns) VALUES (42, 123, 456)",
            [],
        )
        .unwrap();

        migrate(&mut conn, Role::Moon).unwrap();

        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, latest_version(Role::Moon));

        let wf_ring: i64 = conn
            .query_row(
                "SELECT ring_id FROM watched_folders WHERE id = 10",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(wf_ring, 1);

        let entry_ring: i64 = conn
            .query_row("SELECT ring_id FROM entries WHERE id = 42", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(entry_ring, 1);

        let outbox_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM outbox WHERE entry_id = 42", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(outbox_cnt, 1);

        // Second Ring can watch the exact same local_dir and have the same ring_path.
        conn.execute(
            "INSERT INTO rings (id, ring_id, name, lan_url, tls_cert_sha256, device_uuid, device_slug)
             VALUES (2, x'2102030405060708090a0b0c0d0e0f10', 'Backup', 'https://10.0.0.2:7443',
                     x'1111111111111111111111111111111111111111111111111111111111111111',
                     x'22222222222222222222222222222222', 'phone')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO watched_folders (ring_id, local_dir, ring_folder, enabled)
             VALUES (2, '/sdcard/DCIM', 'DCIM/phone', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO entries (ring_id, ring_path, local_path, size, mtime_ns, state)
             VALUES (2, 'DCIM/phone/a.jpg', '/sdcard/DCIM/a.jpg', 123, 456, 'local-only')",
            [],
        )
        .unwrap();
    }
}
