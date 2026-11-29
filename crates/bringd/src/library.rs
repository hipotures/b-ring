//! External libraries: folders elsewhere on the Ring's computer, indexed in
//! place and shown as `external/<name>/…`.
//!
//! The Ring never writes to, moves or deletes anything in a library; it only
//! reads. Files are not hashed (millions of photos would take days);
//! thumbnails are made when someone first looks at them.
//!
//! One background thread scans the libraries, one at a time. A scan walks
//! the folder in path order (children sorted by name, a folder as
//! `name/`), which is the order of the `files.path` index, and merges the
//! walk with the library's rows: new files are added, changed ones updated,
//! rows whose file is gone are tombstoned. It commits in batches with short
//! pauses so uploads and browsing go on, and keeps how far it got
//! (`scan_cursor`) so a restarted daemon goes on where it stopped.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use bring_core::RelPath;
use bring_core::api::{EXTERNAL_DIR, LibraryError, LibraryInfo};
use bring_core::db::{self, DbError};
use rusqlite::{Connection, OptionalExtension, params};
use tracing::{info, warn};

use crate::devices;
use crate::hasher::HashQueue;
use crate::store::{self, Db, DiskStat, FileRow};
use crate::thumbs::{self, ThumbStore};

/// Rows written per transaction.
const BATCH_OPS: usize = 1000;
/// Files looked at before the progress is saved even when nothing changed.
const BATCH_SEEN: u64 = 5000;
/// Longest time between progress saves.
const BATCH_TIME: Duration = Duration::from_secs(1);
/// Pause after each batch, so other users of the database get their turn.
const YIELD: Duration = Duration::from_millis(5);
/// Rows of the library read from the index at a time.
const DB_PAGE: u32 = 2000;

#[derive(Debug, thiserror::Error)]
pub enum LibraryErr {
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Db(#[from] DbError),
}

impl From<rusqlite::Error> for LibraryErr {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.into())
    }
}

fn invalid(msg: impl Into<String>) -> LibraryErr {
    LibraryErr::Invalid(msg.into())
}

/// `external/<name>/`
fn prefix_of(name: &str) -> String {
    format!("{EXTERNAL_DIR}/{name}/")
}

/// Handle to the scanning thread.
#[derive(Clone)]
pub struct Libraries {
    wake: Arc<(Mutex<bool>, Condvar)>,
}

/// Where the scan sends the files that need their hash, thumbnail or
/// preview: the hasher, the same one that does the Ring folder's files.
pub struct Handoff<'a> {
    pub send: &'a dyn Fn(RelPath),
    /// To see whether a picture's preview is stored already.
    pub thumbs: Option<&'a ThumbStore>,
}

impl Libraries {
    /// Starts the scanning thread; it picks up scans left running by the
    /// last run of the daemon.
    pub fn spawn(db: Db, hashq: HashQueue, thumbs: ThumbStore) -> Self {
        let wake = Arc::new((Mutex::new(true), Condvar::new()));
        let w = wake.clone();
        let spawned = std::thread::Builder::new()
            .name("bring-libraries".into())
            .spawn(move || {
                let send = |p: RelPath| hashq.enqueue(p);
                worker(
                    &db,
                    &w,
                    &Handoff {
                        send: &send,
                        thumbs: Some(&thumbs),
                    },
                )
            });
        if let Err(e) = spawned {
            warn!(error = %e, "cannot start the library scanner");
        }
        Self { wake }
    }

    /// Looks for work now (after an add, rescan or remove).
    pub fn wake(&self) {
        let (lock, cv) = &*self.wake;
        *lock.lock().unwrap_or_else(|p| p.into_inner()) = true;
        cv.notify_one();
    }
}

fn worker(db: &Db, wake: &(Mutex<bool>, Condvar), hand: &Handoff) {
    loop {
        {
            let (lock, cv) = wake;
            let mut flag = lock.lock().unwrap_or_else(|p| p.into_inner());
            // Woken by a command, or once a minute to look anyway.
            if !*flag {
                flag = cv
                    .wait_timeout(flag, Duration::from_secs(60))
                    .unwrap_or_else(|p| p.into_inner())
                    .0;
            }
            *flag = false;
        }
        loop {
            // Not `match next_job(&db.lock())`: the guard would live through
            // the whole match, and the scan locks the database itself.
            let job = next_job(&db.lock());
            match job {
                Ok(Some(Job::Scan(lib))) => {
                    if let Err(e) = scan(db, &lib, hand) {
                        warn!(library = %lib.name, error = %e, "library scan failed");
                        let _ = finish(&db.lock(), &lib, "failed", Some(&e.to_string()));
                    }
                }
                Ok(Some(Job::Drop(id))) => {
                    if let Err(e) = drop_rows(db, id, hand.thumbs) {
                        warn!(error = %e, "removing a library's files failed");
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    warn!(error = %e, "reading libraries failed");
                    break;
                }
            }
        }
    }
}

/// A library being scanned.
#[derive(Debug, Clone)]
struct Lib {
    id: i64,
    name: String,
    root: PathBuf,
    started: i64,
    cursor: Option<String>,
}

enum Job {
    Scan(Lib),
    /// A removed library: its rows, previews and thumbnails are cleared,
    /// then the library itself.
    Drop(i64),
}

fn next_job(c: &Connection) -> Result<Option<Job>, DbError> {
    let scan = c
        .query_row(
            "SELECT id, name, root, scan_started_at, scan_cursor FROM libraries
             WHERE state = 'scanning' ORDER BY id LIMIT 1",
            [],
            |r| {
                Ok(Lib {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    root: PathBuf::from(r.get::<_, String>(2)?),
                    started: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                    cursor: r.get(4)?,
                })
            },
        )
        .optional()?;
    if let Some(lib) = scan {
        return Ok(Some(Job::Scan(lib)));
    }
    let gone: Option<i64> = c
        .query_row(
            "SELECT id FROM libraries WHERE state = 'removed' LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(gone.map(Job::Drop))
}

/// Clears a removed library from the Ring, a batch at a time: its live rows
/// become tombstones (so devices drop them) no longer tied to the library,
/// its previews and the thumbnails nothing else uses are deleted, and at
/// the end the library, its errors and its device list go. Its folder is
/// not touched.
fn drop_rows(db: &Db, id: i64, thumbs: Option<&ThumbStore>) -> Result<(), DbError> {
    loop {
        let mut c = db.lock();
        type Row = (i64, bool, u64, i64, Option<Vec<u8>>);
        let rows: Vec<Row> = c
            .prepare(
                "SELECT id, deleted, size, mtime_ns, thumb_blake3 FROM files
                 WHERE library_id = ?1 LIMIT ?2",
            )?
            .query_map(params![id, BATCH_OPS as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?;
        if rows.is_empty() {
            let n = c.execute("DELETE FROM libraries WHERE id = ?1 AND state = 'removed'", [id])?;
            if n > 0 {
                info!(library = id, "removed library cleared from the Ring");
            }
            return Ok(());
        }
        let tx = c.transaction()?;
        for &(fid, deleted, ..) in &rows {
            if deleted {
                tx.execute("UPDATE files SET library_id = NULL WHERE id = ?1", [fid])?;
            } else {
                let seq = db::next_seq(&tx)?;
                tx.execute(
                    "UPDATE files SET deleted = 1, seq = ?1, library_id = NULL WHERE id = ?2",
                    params![seq, fid],
                )?;
            }
        }
        tx.commit()?;
        if let Some(store) = thumbs {
            for (fid, _, size, mtime_ns, thumb) in rows {
                store.remove_preview(&thumbs::preview_key(fid, &DiskStat { size, mtime_ns }));
                let Some(hash) = thumb.and_then(|h| <[u8; 32]>::try_from(h).ok()) else {
                    continue;
                };
                let used: bool = c.query_row(
                    "SELECT EXISTS (SELECT 1 FROM files WHERE thumb_blake3 = ?1 AND deleted = 0)",
                    [&hash[..]],
                    |r| r.get(0),
                )?;
                if !used {
                    store.remove_thumb(&bring_core::model::Blake3Hash(hash));
                }
            }
        }
        drop(c);
        std::thread::sleep(YIELD);
    }
}

fn finish(c: &Connection, lib: &Lib, state: &str, error: Option<&str>) -> Result<(), DbError> {
    c.execute(
        "UPDATE libraries SET state = ?1, scan_finished_at = ?2, scan_cursor = NULL,
           last_error = COALESCE(?3, last_error)
         WHERE id = ?4 AND state = 'scanning' AND scan_started_at IS ?5",
        params![state, devices::now_secs(), error, lib.id, lib.started],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Scanning
// ---------------------------------------------------------------------------

/// A row of the library in the index.
struct DbRow {
    id: i64,
    path: String,
    stat: DiskStat,
    deleted: bool,
    mime: Option<String>,
    /// No hash yet, or a thumbnail could be made and is missing.
    unfinished: bool,
}

enum Op {
    Insert {
        path: RelPath,
        stat: DiskStat,
    },
    Update {
        id: i64,
        path: RelPath,
        stat: DiskStat,
    },
    Tombstone {
        id: i64,
    },
}

#[derive(Default)]
struct Delta {
    dirs: u64,
    files: u64,
    bytes: u64,
    added: u64,
    changed: u64,
    removed: u64,
    errors: Vec<(String, String)>,
}

struct Scan<'a> {
    db: &'a Db,
    hand: &'a Handoff<'a>,
    /// Written in this batch; handed over once it is committed.
    to_hand: Vec<RelPath>,
    lib: &'a Lib,
    prefix: String,
    end: String,
    /// Skip everything up to and including this path (relative to the root).
    resume: Option<String>,
    rows: VecDeque<DbRow>,
    rows_after: String,
    rows_done: bool,
    ops: Vec<Op>,
    delta: Delta,
    seen: u64,
    last_rel: Option<String>,
    last_flush: Instant,
    /// The library was removed or rescanned meanwhile: stop.
    stale: bool,
}

/// Scans one library to the end (or until it is removed or restarted).
fn scan(db: &Db, lib: &Lib, hand: &Handoff) -> Result<(), LibraryErr> {
    let prefix = prefix_of(&lib.name);
    // Safety net for an unmounted disk: an empty or missing folder must not
    // tombstone the whole library.
    let live: i64 = db.lock().query_row(
        "SELECT COUNT(*) FROM (SELECT 1 FROM files WHERE library_id = ?1 AND deleted = 0 LIMIT 1)",
        [lib.id],
        |r| r.get(0),
    )?;
    let empty = match std::fs::read_dir(&lib.root) {
        Ok(mut it) => it.next().is_none(),
        Err(e) => {
            let msg = format!(
                "cannot read {}: {e} (disk not mounted?)",
                lib.root.display()
            );
            finish(&db.lock(), lib, "failed", Some(&msg))?;
            return Ok(());
        }
    };
    if empty && live > 0 {
        let msg = format!(
            "{} is empty (disk not mounted?); nothing was removed from the index",
            lib.root.display()
        );
        finish(&db.lock(), lib, "failed", Some(&msg))?;
        return Ok(());
    }
    if lib.cursor.is_none() {
        db.lock()
            .execute("DELETE FROM library_errors WHERE library_id = ?1", [lib.id])?;
    }
    info!(library = %lib.name, root = %lib.root.display(), resume = ?lib.cursor, "library scan");
    let rows_after = match &lib.cursor {
        Some(c) => format!("{prefix}{c}"),
        None => prefix.clone(),
    };
    let mut s = Scan {
        db,
        hand,
        to_hand: Vec::new(),
        lib,
        end: format!("{EXTERNAL_DIR}/{}0", lib.name),
        prefix,
        resume: lib.cursor.clone(),
        rows: VecDeque::new(),
        rows_after,
        rows_done: false,
        ops: Vec::new(),
        delta: Delta::default(),
        seen: 0,
        last_rel: lib.cursor.clone(),
        last_flush: Instant::now(),
        stale: false,
    };
    s.walk_dir(&lib.root.clone(), "")?;
    if s.stale {
        return Ok(());
    }
    // Whatever is left in the index is gone from the disk.
    while let Some(r) = s.next_row()? {
        s.gone(r);
        s.maybe_flush()?;
        if s.stale {
            return Ok(());
        }
    }
    s.flush()?;
    if !s.stale {
        let c = db.lock();
        let errors: i64 = c.query_row(
            "SELECT errors FROM libraries WHERE id = ?1",
            [lib.id],
            |r| r.get(0),
        )?;
        finish(&c, lib, "done", None)?;
        info!(library = %lib.name, errors, "library scan done");
    }
    Ok(())
}

impl Scan<'_> {
    fn walk_dir(&mut self, dir: &Path, rel: &str) -> Result<(), LibraryErr> {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) => {
                self.unreadable(rel, &e.to_string())?;
                return Ok(());
            }
        };
        let mut kids: Vec<(String, std::fs::DirEntry, bool)> = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    self.error(rel, &e.to_string());
                    continue;
                }
            };
            let Ok(ft) = entry.file_type() else { continue };
            // Symlinks and special files are not library files.
            if !ft.is_dir() && !ft.is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                self.error(
                    &join(rel, &entry.file_name().to_string_lossy()),
                    "name is not valid UTF-8",
                );
                continue;
            };
            kids.push((name, entry, ft.is_dir()));
        }
        // Path order: a folder sorts as "name/".
        kids.sort_by_cached_key(|k| key(&k.0, k.2));
        for (name, entry, is_dir) in kids {
            if self.stale {
                return Ok(());
            }
            let child = join(rel, &name);
            if is_dir {
                if let Some(cur) = &self.resume {
                    let as_dir = format!("{child}/");
                    if !cur.starts_with(&as_dir) && as_dir.as_str() < cur.as_str() {
                        continue; // done before the restart
                    }
                }
                self.delta.dirs += 1;
                self.walk_dir(&entry.path(), &child)?;
            } else {
                if let Some(cur) = &self.resume {
                    if child.as_str() <= cur.as_str() {
                        continue;
                    }
                    self.resume = None;
                }
                self.file(&child, entry.metadata().map(|m| DiskStat::of(&m)))?;
            }
        }
        Ok(())
    }

    fn file(&mut self, rel: &str, stat: std::io::Result<DiskStat>) -> Result<(), LibraryErr> {
        let full = format!("{}{rel}", self.prefix);
        self.tombstone_before(&full)?;
        let path = match RelPath::new(&full) {
            Ok(p) => p,
            Err(e) => {
                self.error(rel, &e.to_string());
                return self.progress(rel);
            }
        };
        let same = self.rows.front().is_some_and(|r| r.path == full);
        let row = if same { self.rows.pop_front() } else { None };
        match stat {
            Err(e) => {
                // Unreadable is not deleted: keep any row as it is.
                self.error(rel, &e.to_string());
            }
            Ok(stat) => {
                self.delta.files += 1;
                self.delta.bytes += stat.size;
                match row {
                    None => {
                        self.delta.added += 1;
                        self.to_hand.push(path.clone());
                        self.ops.push(Op::Insert { path, stat });
                    }
                    Some(r) if r.deleted || r.stat != stat => {
                        if r.deleted {
                            self.delta.added += 1;
                        } else {
                            self.delta.changed += 1;
                        }
                        self.to_hand.push(path.clone());
                        self.ops.push(Op::Update {
                            id: r.id,
                            path,
                            stat,
                        });
                    }
                    // Indexed before, but its hash, thumbnail or preview is
                    // still missing (a restart, a failed read).
                    Some(r) => {
                        let mime = r.mime.as_deref();
                        let no_preview = thumbs::has_preview_kind(mime)
                            && self
                                .hand
                                .thumbs
                                .is_some_and(|t| !t.has_preview(&thumbs::preview_key(r.id, &stat)));
                        if r.unfinished || no_preview {
                            self.to_hand.push(path);
                        }
                    }
                }
            }
        }
        self.progress(rel)
    }

    fn progress(&mut self, rel: &str) -> Result<(), LibraryErr> {
        self.seen += 1;
        self.last_rel = Some(rel.to_owned());
        self.maybe_flush()
    }

    /// A folder that cannot be listed: its rows stay as they are.
    fn unreadable(&mut self, rel: &str, err: &str) -> Result<(), LibraryErr> {
        self.error(if rel.is_empty() { "." } else { rel }, err);
        if rel.is_empty() {
            return Ok(());
        }
        let under = format!("{}{rel}/", self.prefix);
        self.tombstone_before(&under)?;
        while let Some(r) = self.peek_row()? {
            if !r.path.starts_with(&under) {
                break;
            }
            self.rows.pop_front();
        }
        Ok(())
    }

    fn error(&mut self, rel: &str, err: &str) {
        self.delta.errors.push((rel.to_owned(), err.to_owned()));
    }

    fn gone(&mut self, r: DbRow) {
        if !r.deleted {
            self.delta.removed += 1;
            self.ops.push(Op::Tombstone { id: r.id });
        }
    }

    /// Rows that sort before `full` were not met by the walk: gone.
    fn tombstone_before(&mut self, full: &str) -> Result<(), LibraryErr> {
        while let Some(r) = self.peek_row()? {
            if r.path.as_str() >= full {
                break;
            }
            let r = self.rows.pop_front().expect("peeked");
            self.gone(r);
        }
        Ok(())
    }

    fn peek_row(&mut self) -> Result<Option<&DbRow>, LibraryErr> {
        if self.rows.is_empty() && !self.rows_done {
            self.fetch()?;
        }
        Ok(self.rows.front())
    }

    fn next_row(&mut self) -> Result<Option<DbRow>, LibraryErr> {
        self.peek_row()?;
        Ok(self.rows.pop_front())
    }

    fn fetch(&mut self) -> Result<(), LibraryErr> {
        let c = self.db.lock();
        let mut stmt = c.prepare(
            "SELECT id, path, size, mtime_ns, deleted, mime,
                    blake3 IS NULL, thumb_blake3 IS NULL FROM files
             WHERE path > ?1 AND path < ?2 ORDER BY path LIMIT ?3",
        )?;
        let page: Vec<DbRow> = stmt
            .query_map(params![self.rows_after, self.end, DB_PAGE], |r| {
                let mime: Option<String> = r.get(5)?;
                Ok(DbRow {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    stat: DiskStat {
                        size: r.get(2)?,
                        mtime_ns: r.get(3)?,
                    },
                    deleted: r.get(4)?,
                    unfinished: r.get::<_, bool>(6)?
                        || (r.get::<_, bool>(7)? && thumbs::is_thumbable(mime.as_deref())),
                    mime,
                })
            })?
            .collect::<Result<_, _>>()?;
        if let Some(last) = page.last() {
            self.rows_after = last.path.clone();
        }
        self.rows_done = page.len() < DB_PAGE as usize;
        self.rows.extend(page);
        Ok(())
    }

    fn maybe_flush(&mut self) -> Result<(), LibraryErr> {
        if self.ops.len() >= BATCH_OPS
            || self.seen >= BATCH_SEEN
            || self.last_flush.elapsed() >= BATCH_TIME
        {
            self.flush()?;
        }
        Ok(())
    }

    /// Writes the batch and the progress in one transaction.
    fn flush(&mut self) -> Result<(), LibraryErr> {
        let ops = std::mem::take(&mut self.ops);
        let d = std::mem::take(&mut self.delta);
        let to_hand = std::mem::take(&mut self.to_hand);
        self.seen = 0;
        self.last_flush = Instant::now();
        let now = devices::now_secs();
        {
            let mut c = self.db.lock();
            let tx = c.transaction()?;
            let still = tx.execute(
                "UPDATE libraries SET dirs = dirs + ?1, files = files + ?2, bytes = bytes + ?3,
                   added = added + ?4, changed = changed + ?5, removed = removed + ?6,
                   errors = errors + ?7, scan_cursor = ?8
                 WHERE id = ?9 AND state = 'scanning' AND scan_started_at IS ?10",
                params![
                    d.dirs,
                    d.files,
                    d.bytes,
                    d.added,
                    d.changed,
                    d.removed,
                    d.errors.len() as u64,
                    self.last_rel,
                    self.lib.id,
                    self.lib.started
                ],
            )?;
            if still == 0 {
                self.stale = true;
                return Ok(()); // rolled back on drop
            }
            for op in &ops {
                let seq = db::next_seq(&tx)?;
                match op {
                    Op::Insert { path, stat } => {
                        tx.execute(
                            "INSERT INTO files (path, folder, size, mtime_ns, mime, seq, added_at, library_id)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
                            params![
                                path,
                                EXTERNAL_DIR,
                                stat.size,
                                stat.mtime_ns,
                                store::guess_mime(path),
                                seq,
                                self.lib.id
                            ],
                        )?;
                    }
                    Op::Update { id, path, stat } => {
                        tx.execute(
                            "UPDATE files SET size = ?1, mtime_ns = ?2, mime = ?3, blake3 = NULL,
                               thumb_blake3 = NULL, deleted = 0, seq = ?4, library_id = ?5
                             WHERE id = ?6",
                            params![
                                stat.size,
                                stat.mtime_ns,
                                store::guess_mime(path),
                                seq,
                                self.lib.id,
                                id
                            ],
                        )?;
                    }
                    Op::Tombstone { id } => {
                        tx.execute(
                            "UPDATE files SET deleted = 1, seq = ?1 WHERE id = ?2",
                            params![seq, id],
                        )?;
                    }
                }
            }
            for (path, error) in &d.errors {
                tx.execute(
                    "INSERT INTO library_errors (library_id, path, error, at) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (library_id, path) DO UPDATE SET error = excluded.error, at = excluded.at",
                    params![self.lib.id, path, error, now],
                )?;
            }
            if let Some((path, error)) = d.errors.last() {
                tx.execute(
                    "UPDATE libraries SET last_error = ?1 WHERE id = ?2",
                    params![format!("{path}: {error}"), self.lib.id],
                )?;
            }
            tx.commit()?;
        }
        // Now that the rows are in the index, the hasher can find them.
        for path in to_hand {
            (self.hand.send)(path);
        }
        std::thread::sleep(YIELD);
        Ok(())
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn key(name: &str, is_dir: bool) -> String {
    if is_dir {
        format!("{name}/")
    } else {
        name.to_owned()
    }
}

// ---------------------------------------------------------------------------
// Commands (control socket) and lookups
// ---------------------------------------------------------------------------

const INFO_COLS: &str = "id, name, root, state, created_at, scan_started_at, scan_finished_at,
    dirs, files, bytes, added, changed, removed, errors, last_error";

fn info_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, LibraryInfo)> {
    let name: String = r.get(1)?;
    Ok((
        r.get(0)?,
        LibraryInfo {
            ring_path: format!("{EXTERNAL_DIR}/{name}"),
            name,
            root: r.get(2)?,
            state: r.get(3)?,
            created_at: r.get(4)?,
            scan_started_at: r.get(5)?,
            scan_finished_at: r.get(6)?,
            dirs: r.get(7)?,
            files: r.get(8)?,
            bytes: r.get(9)?,
            added: r.get(10)?,
            changed: r.get(11)?,
            removed: r.get(12)?,
            errors: r.get(13)?,
            last_error: r.get(14)?,
            devices: Vec::new(),
        },
    ))
}

fn with_devices(c: &Connection, id: i64, mut info: LibraryInfo) -> Result<LibraryInfo, DbError> {
    info.devices = c
        .prepare(
            "SELECT d.slug FROM library_devices ld JOIN devices d ON d.id = ld.device_id
             WHERE ld.library_id = ?1 AND d.revoked_at IS NULL ORDER BY d.slug",
        )?
        .query_map([id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(info)
}

/// All libraries except removed ones.
pub fn list(c: &Connection) -> Result<Vec<LibraryInfo>, DbError> {
    let rows: Vec<(i64, LibraryInfo)> = c
        .prepare(&format!(
            "SELECT {INFO_COLS} FROM libraries WHERE state != 'removed' ORDER BY name"
        ))?
        .query_map([], info_row)?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|(id, i)| with_devices(c, id, i))
        .collect()
}

fn by_name(c: &Connection, name: &str) -> Result<Option<(i64, LibraryInfo)>, DbError> {
    Ok(c.query_row(
        &format!("SELECT {INFO_COLS} FROM libraries WHERE name = ?1"),
        [name],
        info_row,
    )
    .optional()?)
}

fn active(c: &Connection, name: &str) -> Result<(i64, LibraryInfo), LibraryErr> {
    match by_name(c, name)? {
        Some((id, i)) if i.state != "removed" => Ok((id, i)),
        _ => Err(invalid(format!("no library {name:?}"))),
    }
}

/// Registers a library and queues its first scan. `name` becomes a path
/// segment (lower case letters, digits and dashes).
pub fn add(
    c: &Connection,
    name: &str,
    root: &str,
    ring_root: &Path,
    devices: &[String],
) -> Result<LibraryInfo, LibraryErr> {
    let slug = devices::slugify(name);
    let root = Path::new(root);
    if !root.is_absolute() {
        return Err(invalid("give the folder as an absolute path"));
    }
    let root = root
        .canonicalize()
        .map_err(|e| invalid(format!("{}: {e}", root.display())))?;
    if !root.is_dir() {
        return Err(invalid(format!("{} is not a folder", root.display())));
    }
    let ring_root = ring_root
        .canonicalize()
        .unwrap_or_else(|_| ring_root.to_owned());
    if root.starts_with(&ring_root) || ring_root.starts_with(&root) {
        return Err(invalid(format!(
            "{} overlaps the Ring folder {}",
            root.display(),
            ring_root.display()
        )));
    }
    for other in list(c)? {
        let o = Path::new(&other.root);
        if other.name != slug && (root.starts_with(o) || o.starts_with(&root)) {
            return Err(invalid(format!(
                "{} overlaps library {:?} ({})",
                root.display(),
                other.name,
                other.root
            )));
        }
    }
    let mut device_ids = Vec::new();
    for d in devices {
        let dev = devices::find(c, d)?
            .filter(|d| d.revoked_at.is_none())
            .ok_or_else(|| invalid(format!("no device {d:?} (see `bring devices`)")))?;
        device_ids.push(dev.id);
    }
    let now = devices::now_secs();
    let id = match by_name(c, &slug)? {
        Some((_, i)) if i.state != "removed" => {
            return Err(invalid(format!("library {slug:?} exists (at {})", i.root)));
        }
        Some(_) => {
            return Err(invalid(format!(
                "library {slug:?} is still being detached; try again in a moment"
            )));
        }
        None => {
            c.execute(
                "INSERT INTO libraries (name, root, created_at, state, scan_started_at)
                 VALUES (?1, ?2, ?3, 'scanning', ?3)",
                params![slug, root.to_string_lossy(), now],
            )?;
            c.last_insert_rowid()
        }
    };
    for dev in device_ids {
        c.execute(
            "INSERT OR IGNORE INTO library_devices (library_id, device_id) VALUES (?1, ?2)",
            params![id, dev],
        )?;
    }
    info!(library = %slug, root = %root.display(), "library attached");
    let (id, info) = active(c, &slug)?;
    Ok(with_devices(c, id, info)?)
}

/// Gives one more device a library's files. Rows it was not sent before
/// get new `seq`s, so its next index sync fetches them.
pub fn share(c: &mut Connection, name: &str, device: &str) -> Result<LibraryInfo, LibraryErr> {
    let (id, _) = active(c, name)?;
    let dev = devices::find(c, device)?
        .filter(|d| d.revoked_at.is_none())
        .ok_or_else(|| invalid(format!("no device {device:?} (see `bring devices`)")))?;
    let tx = c.transaction()?;
    let new = tx.execute(
        "INSERT OR IGNORE INTO library_devices (library_id, device_id) VALUES (?1, ?2)",
        params![id, dev.id],
    )?;
    if new > 0 {
        // `base + id` is unique and above every seq handed out so far.
        let base: i64 = tx.query_row("SELECT value FROM meta WHERE key = 'next_seq'", [], |r| {
            r.get(0)
        })?;
        let max_id: i64 = tx.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM files WHERE library_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE files SET seq = ?1 + id WHERE library_id = ?2",
            params![base, id],
        )?;
        tx.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'next_seq'",
            [base + max_id + 1],
        )?;
    }
    tx.commit()?;
    let (id, info) = active(c, name)?;
    Ok(with_devices(c, id, info)?)
}

/// Starts the scan over (a running one stops at its next batch).
pub fn rescan(c: &Connection, name: &str) -> Result<LibraryInfo, LibraryErr> {
    let (id, _) = active(c, name)?;
    c.execute(
        "UPDATE libraries SET state = 'scanning', scan_started_at = ?1, scan_finished_at = NULL,
           scan_cursor = NULL, dirs = 0, files = 0, bytes = 0, added = 0, changed = 0,
           removed = 0, errors = 0, last_error = NULL
         WHERE id = ?2",
        params![devices::now_secs(), id],
    )?;
    let (id, info) = active(c, name)?;
    Ok(with_devices(c, id, info)?)
}

/// Starts a new scan of every library `device` gets that is not being
/// scanned already ("Sync now" on that device: files added to the folder
/// show up). Returns how many were started.
pub fn rescan_for_device(c: &Connection, device: i64) -> Result<usize, DbError> {
    Ok(c.execute(
        "UPDATE libraries SET state = 'scanning', scan_started_at = ?1, scan_finished_at = NULL,
           scan_cursor = NULL, dirs = 0, files = 0, bytes = 0, added = 0, changed = 0,
           removed = 0, errors = 0, last_error = NULL
         WHERE state IN ('done', 'failed')
           AND id IN (SELECT library_id FROM library_devices WHERE device_id = ?2)",
        params![devices::now_secs(), device],
    )?)
}

/// Drops a library from the Ring: the scanning thread clears its rows,
/// previews, thumbnails and the library itself; its folder is not touched.
pub fn remove(c: &Connection, name: &str) -> Result<LibraryInfo, LibraryErr> {
    let (id, mut info) = active(c, name)?;
    c.execute(
        "UPDATE libraries SET state = 'removed', scan_cursor = NULL WHERE id = ?1",
        [id],
    )?;
    info.state = "removed".into();
    info!(library = %name, "library detached");
    Ok(info)
}

pub fn errors(c: &Connection, name: &str) -> Result<Vec<LibraryError>, LibraryErr> {
    let (id, _) = active(c, name)?;
    Ok(c.prepare(
        "SELECT path, error, at FROM library_errors WHERE library_id = ?1
             ORDER BY path LIMIT 1000",
    )?
    .query_map([id], |r| {
        Ok(LibraryError {
            path: r.get(0)?,
            error: r.get(1)?,
            at: r.get(2)?,
        })
    })?
    .collect::<Result<_, _>>()?)
}

/// Where a row's file is on disk: under the Ring folder, or under its
/// library's folder. `None` for a library that is gone.
pub fn disk_path(
    c: &Connection,
    ring_root: &Path,
    row: &FileRow,
) -> Result<Option<PathBuf>, DbError> {
    let Some(lib) = row.library_id else {
        return Ok(Some(row.path.to_fs_path(ring_root)));
    };
    let found: Option<(String, String)> = c
        .query_row(
            "SELECT name, root FROM libraries WHERE id = ?1 AND state != 'removed'",
            [lib],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(found.and_then(|(name, root)| {
        let rel = row.path.as_str().strip_prefix(&prefix_of(&name))?;
        Some(Path::new(&root).join(rel))
    }))
}

#[cfg(test)]
mod tests;
