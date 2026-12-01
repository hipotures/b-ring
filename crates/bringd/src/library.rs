//! External libraries: folders elsewhere on the Ring's computer, indexed in
//! place and shown as `external/<name>/…`.
//!
//! The Ring never writes to, moves or deletes anything in a library; it only
//! reads. Files are not hashed (millions of photos would take days);
//! thumbnails are made when someone first looks at them.
//!
//! The library job of the scheduler ([`crate::jobs`]) scans the libraries,
//! one at a time, in slices of a few seconds. A scan walks
//! the folder in path order (children sorted by name, a folder as
//! `name/`), which is the order of the `files.path` index, and merges the
//! walk with the library's rows: new files are added, changed ones updated,
//! rows whose file is gone are tombstoned. It commits in batches with short
//! pauses so uploads and browsing go on, and keeps how far it got
//! (`scan_cursor`) so a restarted daemon goes on where it stopped.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use bring_core::RelPath;
use bring_core::api::{DeviceFolder, EXTERNAL_DIR, LibraryError, LibraryInfo, LibraryMount};
use bring_core::db::{self, DbError};
use rusqlite::{Connection, OptionalExtension, params};
use tracing::{info, warn};

use crate::devices;
use crate::hasher::HashQueue;
use crate::jobs::{Counts, ErrorRow, Item, JobError, Jobs};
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

/// Where a library's rows start: `<mount>/`, or `external/<name>/` for one
/// attached before libraries went into devices' folders.
fn prefix_of(name: &str, mount: Option<&str>) -> String {
    match mount {
        Some(m) => format!("{m}/"),
        None => format!("{EXTERNAL_DIR}/{name}/"),
    }
}

/// `prefix_of` without the trailing `/`.
fn ring_path_of(name: &str, mount: Option<&str>) -> String {
    let mut p = prefix_of(name, mount);
    p.pop();
    p
}

/// Handle to the library job: commands call [`Libraries::wake`] after they
/// start a scan or remove a library.
#[derive(Clone)]
pub struct Libraries {
    job: Arc<LibraryJob>,
}

/// Where the scan sends the files that need their hash, thumbnail or
/// preview: the hasher, the same one that does the Ring folder's files.
pub struct Handoff<'a> {
    pub send: &'a dyn Fn(RelPath),
    /// To see whether a picture's preview is stored already.
    pub thumbs: Option<&'a ThumbStore>,
}

impl Libraries {
    /// The job; register `job()` with the scheduler, then [`Self::attach`].
    /// Scans left running by the last run of the daemon go on from where
    /// they stopped.
    pub fn new(db: Db, hashq: HashQueue, thumbs: ThumbStore) -> Self {
        Self {
            job: Arc::new(LibraryJob {
                db,
                hashq,
                thumbs,
                busy: Mutex::new(false),
                maybe: AtomicBool::new(true),
                recent: Mutex::new(VecDeque::new()),
                jobs: OnceLock::new(),
            }),
        }
    }

    pub fn job(&self) -> Arc<LibraryJob> {
        self.job.clone()
    }

    pub fn attach(&self, jobs: &Jobs) {
        let _ = self.job.jobs.set(jobs.clone());
        jobs.wake();
    }

    /// Looks for work now (after an add, rescan or remove).
    pub fn wake(&self) {
        self.job.maybe.store(true, Ordering::SeqCst);
        if let Some(jobs) = self.job.jobs.get() {
            jobs.wake();
        }
    }
}

/// Scans of libraries and clearing of removed ones, as a job of the
/// scheduler. One unit is a slice of [`SLICE`]: the scan saves how far it
/// got and stops, so a paused job or a more important one gets its turn,
/// and the next unit goes on from there.
pub struct LibraryJob {
    db: Db,
    hashq: HashQueue,
    thumbs: ThumbStore,
    /// A slice is handed out (one at a time: a scan is one walk).
    busy: Mutex<bool>,
    /// There may be a scan or a removal to do. `next` runs under the
    /// scheduler's lock, so it does not ask the database; a unit that finds
    /// nothing clears this, and [`Libraries::wake`] sets it.
    maybe: AtomicBool,
    /// Files looked at by recent slices, for the rate.
    recent: Mutex<VecDeque<(Instant, u64)>>,
    jobs: OnceLock<Jobs>,
}

/// Longest run of one unit of the library job.
const SLICE: Duration = Duration::from_secs(5);
/// Failures listed in the job's errors.
const ERRORS_SHOWN: usize = 1000;

impl LibraryJob {
    /// Does one slice; `None` when there was nothing to do.
    fn slice(&self, until: Instant) -> Result<Option<u64>, DbError> {
        let send = |p: RelPath| self.hashq.enqueue(p);
        let hand = Handoff {
            send: &send,
            thumbs: Some(&self.thumbs),
        };
        // Not `match next_job(&self.db.lock())`: the guard would live
        // through the whole match, and the scan locks the database itself.
        let job = next_job(&self.db.lock())?;
        match job {
            Some(Job::Scan(lib)) => match scan(&self.db, &lib, &hand, Some(until)) {
                Ok(n) => Ok(Some(n)),
                Err(e) => {
                    warn!(library = %lib.name, error = %e, "library scan failed");
                    finish(&self.db.lock(), &lib, "failed", Some(&e.to_string()))?;
                    Ok(Some(0))
                }
            },
            Some(Job::Drop(id)) => {
                drop_rows(&self.db, id, Some(&self.thumbs), Some(until))?;
                Ok(Some(0))
            }
            None => Ok(None),
        }
    }
}

impl crate::jobs::Job for LibraryJob {
    fn id(&self) -> &'static str {
        "library"
    }
    fn title(&self) -> &'static str {
        "Library scans"
    }
    fn priority(&self) -> i32 {
        // Above hashing: a scan only lists folders, and the files it finds
        // are what the hasher then works on.
        200
    }
    fn next(&self) -> Option<Item> {
        let mut busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        if *busy || !self.maybe.load(Ordering::SeqCst) {
            return None;
        }
        *busy = true;
        Some(Item {
            id: 0,
            label: "libraries".into(),
        })
    }
    fn run(&self, _item: &Item) -> Result<(), JobError> {
        // Cleared first: a wake while this unit looks is not lost.
        self.maybe.store(false, Ordering::SeqCst);
        let n = match self.slice(Instant::now() + SLICE) {
            Ok(Some(n)) => n,
            Ok(None) => return Ok(()),
            Err(e) => {
                self.maybe.store(true, Ordering::SeqCst);
                return Err(JobError::Retry(e.to_string()));
            }
        };
        self.maybe.store(true, Ordering::SeqCst);
        let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        recent.push_back((now, n));
        while recent
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_secs(60))
        {
            recent.pop_front();
        }
        Ok(())
    }
    fn failed(&self, item: &Item, message: &str) {
        warn!(library = %item.label, error = %message, "library job failed");
    }
    fn release(&self, _item: &Item) {
        *self.busy.lock().unwrap_or_else(|e| e.into_inner()) = false;
    }
    fn counts(&self) -> Counts {
        let res = self.db.lock().query_row(
            "SELECT COALESCE(SUM(state IN ('scanning', 'removed')), 0),
                    COALESCE(SUM(CASE WHEN state != 'removed' THEN files END), 0),
                    COALESCE(SUM(CASE WHEN state != 'removed' THEN errors END), 0)
             FROM libraries",
            [],
            |r| {
                Ok(Counts {
                    pending: r.get::<_, i64>(0)? as u64,
                    done: r.get::<_, i64>(1)? as u64,
                    errors: r.get::<_, i64>(2)? as u64,
                    ..Counts::default()
                })
            },
        );
        res.unwrap_or_else(|e| {
            warn!(error = %e, "cannot count libraries");
            Counts::default()
        })
    }
    fn per_minute(&self) -> Option<u32> {
        let recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        Some(
            recent
                .iter()
                .filter(|(t, _)| now.duration_since(*t) <= Duration::from_secs(60))
                .map(|(_, n)| *n)
                .sum::<u64>() as u32,
        )
    }
    fn errors(&self, limit: usize) -> Vec<ErrorRow> {
        let c = self.db.lock();
        let rows = c
            .prepare(
                "SELECT l.name, e.path, e.error, e.at FROM library_errors e
                 JOIN libraries l ON l.id = e.library_id
                 WHERE l.state != 'removed'
                 UNION ALL
                 SELECT name, NULL, last_error, COALESCE(scan_finished_at, 0) FROM libraries
                 WHERE state = 'failed' AND last_error IS NOT NULL
                 ORDER BY 4 DESC LIMIT ?1",
            )
            .and_then(|mut st| {
                st.query_map([limit.min(ERRORS_SHOWN) as i64], |r| {
                    let lib: String = r.get(0)?;
                    let path: Option<String> = r.get(1)?;
                    Ok(ErrorRow {
                        label: match path {
                            Some(p) => format!("{lib}/{p}"),
                            None => lib,
                        },
                        message: r.get(2)?,
                        at: r.get(3)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()
            });
        rows.unwrap_or_else(|e| {
            warn!(error = %e, "cannot read library errors");
            Vec::new()
        })
    }
    /// Scans again the libraries with errors; returns the errors they had.
    fn retry_errors(&self) -> u64 {
        let res = (|| -> Result<u64, DbError> {
            let c = self.db.lock();
            let n: i64 = c.query_row(
                "SELECT COALESCE(SUM(errors + (state = 'failed')), 0) FROM libraries
                 WHERE state IN ('done', 'failed') AND (errors > 0 OR state = 'failed')",
                [],
                |r| r.get(0),
            )?;
            c.execute(
                "UPDATE libraries SET state = 'scanning', scan_started_at = ?1, scan_finished_at = NULL,
                   scan_cursor = NULL, dirs = 0, files = 0, bytes = 0, added = 0, changed = 0,
                   removed = 0, errors = 0, last_error = NULL
                 WHERE state IN ('done', 'failed') AND (errors > 0 OR state = 'failed')",
                params![devices::now_secs()],
            )?;
            Ok(n as u64)
        })();
        if let Some(jobs) = self.jobs.get() {
            jobs.wake();
        }
        res.unwrap_or_else(|e| {
            warn!(error = %e, "cannot rescan libraries");
            0
        })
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
    /// Where its rows start (`<mount>/`).
    prefix: String,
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
            "SELECT id, name, root, scan_started_at, scan_cursor, mount FROM libraries
             WHERE state = 'scanning' ORDER BY id LIMIT 1",
            [],
            |r| {
                let name: String = r.get(1)?;
                let mount: Option<String> = r.get(5)?;
                Ok(Lib {
                    id: r.get(0)?,
                    prefix: prefix_of(&name, mount.as_deref()),
                    name,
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
fn drop_rows(
    db: &Db,
    id: i64,
    thumbs: Option<&ThumbStore>,
    until: Option<Instant>,
) -> Result<(), DbError> {
    loop {
        if until.is_some_and(|u| Instant::now() >= u) {
            return Ok(()); // the next unit goes on
        }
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
            let n = c.execute(
                "DELETE FROM libraries WHERE id = ?1 AND state = 'removed'",
                [id],
            )?;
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
    /// End of this slice: after the batch that passes it, the scan stops
    /// with its progress saved.
    until: Option<Instant>,
    yielded: bool,
    /// Files looked at in this slice.
    looked: u64,
}

/// Scans one library to the end (or until it is removed or restarted, or
/// `until` passes). Returns how many files it looked at.
fn scan(db: &Db, lib: &Lib, hand: &Handoff, until: Option<Instant>) -> Result<u64, LibraryErr> {
    let prefix = lib.prefix.clone();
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
            return Ok(0);
        }
    };
    if empty && live > 0 {
        let msg = format!(
            "{} is empty (disk not mounted?); nothing was removed from the index",
            lib.root.display()
        );
        finish(&db.lock(), lib, "failed", Some(&msg))?;
        return Ok(0);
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
        // Everything under "a/b/" sorts before "a/b0" ('0' follows '/').
        end: format!("{}0", &prefix[..prefix.len() - 1]),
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
        until,
        yielded: false,
        looked: 0,
    };
    s.walk_dir(&lib.root.clone(), "")?;
    if s.stopped() {
        return Ok(s.looked);
    }
    // Whatever is left in the index is gone from the disk.
    while let Some(r) = s.next_row()? {
        s.gone(r);
        s.maybe_flush()?;
        if s.stopped() {
            return Ok(s.looked);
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
    Ok(s.looked)
}

impl Scan<'_> {
    /// Removed or rescanned meanwhile, or the slice is over.
    fn stopped(&self) -> bool {
        self.stale || self.yielded
    }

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
            if self.stopped() {
                return Ok(());
            }
            let child = join(rel, &name);
            if is_dir {
                let mut counted = false;
                if let Some(cur) = &self.resume {
                    let as_dir = format!("{child}/");
                    if !cur.starts_with(&as_dir) && as_dir.as_str() < cur.as_str() {
                        continue; // done before the restart
                    }
                    // A folder the last slice was in is counted already.
                    counted = cur.starts_with(&as_dir);
                }
                if !counted {
                    self.delta.dirs += 1;
                }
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
        self.looked += 1;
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
            || self.until.is_some_and(|u| Instant::now() >= u)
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
                                self.lib.prefix.split('/').next().unwrap_or_default(),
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
        if self.until.is_some_and(|u| Instant::now() >= u) {
            self.yielded = true;
        } else {
            std::thread::sleep(YIELD);
        }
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
    dirs, files, bytes, added, changed, removed, errors, last_error, mount";

fn info_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, LibraryInfo)> {
    let name: String = r.get(1)?;
    let mount: Option<String> = r.get(15)?;
    Ok((
        r.get(0)?,
        LibraryInfo {
            ring_path: ring_path_of(&name, mount.as_deref()),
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
        },
    ))
}

/// All libraries except removed ones.
pub fn list(c: &Connection) -> Result<Vec<LibraryInfo>, DbError> {
    let rows: Vec<(i64, LibraryInfo)> = c
        .prepare(&format!(
            "SELECT {INFO_COLS} FROM libraries WHERE state != 'removed' ORDER BY name"
        ))?
        .query_map([], info_row)?
        .collect::<Result<_, _>>()?;
    Ok(rows.into_iter().map(|(_, i)| i).collect())
}

/// Where every library is attached, also those being detached (their rows
/// are still there).
pub fn mounts(c: &Connection) -> Result<Vec<LibraryMount>, DbError> {
    Ok(
        c.prepare("SELECT name, root, mount FROM libraries ORDER BY name")?
            .query_map([], |r| {
                let name: String = r.get(0)?;
                let mount: Option<String> = r.get(2)?;
                Ok(LibraryMount {
                    ring_path: ring_path_of(&name, mount.as_deref()),
                    name,
                    root: r.get(1)?,
                })
            })?
            .collect::<Result<_, _>>()?,
    )
}

/// The library attached at `path` or above it, if any.
pub fn mounted_at(c: &Connection, path: &str) -> Result<Option<String>, DbError> {
    Ok(mounts(c)?
        .into_iter()
        .find(|m| path == m.ring_path || path.starts_with(&format!("{}/", m.ring_path)))
        .map(|m| m.name))
}

/// A library attached inside the folder of the device `slug`, if any.
pub fn on_device(c: &Connection, slug: &str) -> Result<Option<String>, DbError> {
    Ok(mounts(c)?
        .into_iter()
        .find(|m| m.ring_path.starts_with(&format!("{slug}/")))
        .map(|m| m.name))
}

/// Stores the folders `device` uploads from, replacing what it sent before.
pub fn set_device_folders(
    c: &mut Connection,
    device: i64,
    folders: &[DeviceFolder],
) -> Result<(), DbError> {
    let tx = c.transaction()?;
    tx.execute("DELETE FROM device_folders WHERE device_id = ?1", [device])?;
    for f in folders {
        tx.execute(
            "INSERT OR REPLACE INTO device_folders (device_id, local_dir, ring_folder)
             VALUES (?1, ?2, ?3)",
            params![device, f.local_dir, f.ring_folder],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// This computer's name, as its Moon names itself by default (see
/// bring-moon's `hostname`).
pub fn this_host() -> Option<String> {
    let run = |cmd: &str, args: &[&str]| -> Option<String> {
        let out = std::process::Command::new(cmd).args(args).output().ok()?;
        out.status
            .success()
            .then(|| String::from_utf8(out.stdout).ok())
            .flatten()
            .map(|s| s.trim().to_owned())
    };
    let name = if cfg!(target_os = "macos") {
        run("scutil", &["--get", "ComputerName"])
    } else {
        std::fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()
            .map(|s| s.trim().to_owned())
    };
    name.filter(|s| !s.is_empty())
        .or_else(|| run("uname", &["-n"]).map(|s| s.trim_end_matches(".local").to_owned()))
        .filter(|s| !s.is_empty())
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

/// Where to attach a library: into whose folder, and what is "home" there.
pub struct Place<'a> {
    /// Device (slug or id); `None`: the one named like `host`.
    pub to: Option<&'a str>,
    /// This computer's name.
    pub host: Option<&'a str>,
    /// A folder under it goes in under its path from here
    /// (`~/Photos/2024` -> `<device>/Photos/2024`); others by their name.
    pub home: Option<&'a Path>,
}

/// Attaches a library and queues its first scan. It goes into a device's
/// folder (`<device>/<path under home>`), where every device sees it. Its
/// `name` (default: the folder's name) names it in commands.
///
/// Refused when it would overlap: the Ring folder, another library, a
/// folder some Moon uploads from (and frees after uploading), where that
/// Moon's files go on the Ring, or files already on the Ring there.
pub fn add(
    c: &Connection,
    name: Option<&str>,
    root: &str,
    ring_root: &Path,
    place: &Place,
) -> Result<LibraryInfo, LibraryErr> {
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
    let base = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| invalid("cannot attach the root folder"))?;
    let slug = devices::slugify(name.unwrap_or(&base));
    if slug.is_empty() {
        return Err(invalid("give the library a name with --name"));
    }
    // Into whose folder.
    let dev = match place.to {
        Some(d) => devices::find(c, d)?
            .filter(|d| d.revoked_at.is_none())
            .ok_or_else(|| invalid(format!("no device {d:?} (see `bring devices`)")))?,
        None => {
            let host = place.host.map(devices::slugify).unwrap_or_default();
            devices::find(c, &host)?
                .filter(|d| d.revoked_at.is_none() && !host.is_empty())
                .ok_or_else(|| {
                    invalid(format!(
                        "no device named like this computer ({host:?}); say whose folder it goes into with --to DEVICE (see `bring devices`)"
                    ))
                })?
        }
    };
    let rel = place
        .home
        .and_then(|h| h.canonicalize().ok())
        .and_then(|h| root.strip_prefix(h).ok().map(Path::to_owned))
        .filter(|r| !r.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from(&base));
    let mount = format!("{}/{}", dev.slug, rel.to_string_lossy());
    let mount = RelPath::new(&mount)
        .map_err(|e| invalid(format!("{mount:?} cannot be a place on the Ring: {e}")))?
        .as_str()
        .to_owned();
    let root_s = root.to_string_lossy().into_owned();
    let lib_overlap = |o: &LibraryMount| {
        bring_core::api::paths_overlap(&root_s, &o.root)
            || bring_core::api::paths_overlap(&mount, &o.ring_path)
    };
    if let Some(o) = mounts(c)?.into_iter().find(lib_overlap) {
        return Err(invalid(format!(
            "{} ({mount}) overlaps library {:?} ({}, {})",
            root.display(),
            o.name,
            o.root,
            o.ring_path
        )));
    }
    // A folder a Moon uploads from (and frees after uploading), or where
    // its files go: attaching would empty it, or mix with its uploads.
    let folders: Vec<(String, String, String)> = c
        .prepare(
            "SELECT d.slug, f.local_dir, f.ring_folder FROM device_folders f
             JOIN devices d ON d.id = f.device_id WHERE d.revoked_at IS NULL",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (who, local, ring) in folders {
        if bring_core::api::paths_overlap(&root_s, &local) {
            return Err(invalid(format!(
                "{} overlaps {local}, a folder {who} uploads from (and frees after uploading); a library is never touched, so it cannot be both",
                root.display()
            )));
        }
        if bring_core::api::paths_overlap(&mount, &ring) {
            return Err(invalid(format!(
                "{mount} overlaps {ring}, where {who} uploads {local}; attach it elsewhere (--to, or move the folder)"
            )));
        }
    }
    // Files the Ring keeps there already, on its disk or in its index.
    if ring_root.join(&mount).exists() {
        return Err(invalid(format!(
            "{} exists in the Ring folder; a library cannot go there",
            ring_root.join(&mount).display()
        )));
    }
    let taken: Option<String> = c
        .query_row(
            "SELECT path FROM files WHERE deleted = 0 AND (path = ?1 OR (path >= ?2 AND path < ?3)) LIMIT 1",
            params![mount, format!("{mount}/"), format!("{mount}0")],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(p) = taken {
        return Err(invalid(format!(
            "the Ring has files at {mount} already ({p})"
        )));
    }
    let now = devices::now_secs();
    match by_name(c, &slug)? {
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
                "INSERT INTO libraries (name, root, created_at, state, scan_started_at, mount)
                 VALUES (?1, ?2, ?3, 'scanning', ?3, ?4)",
                params![slug, root_s, now, mount],
            )?;
        }
    }
    info!(library = %slug, root = %root.display(), at = %mount, "library attached");
    Ok(active(c, &slug)?.1)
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
    Ok(active(c, name)?.1)
}

/// Starts a new scan of every library not being scanned already (a
/// device's "Sync now": files added to the folders show up). Returns how
/// many were started.
pub fn rescan_all(c: &Connection) -> Result<usize, DbError> {
    Ok(c.execute(
        "UPDATE libraries SET state = 'scanning', scan_started_at = ?1, scan_finished_at = NULL,
           scan_cursor = NULL, dirs = 0, files = 0, bytes = 0, added = 0, changed = 0,
           removed = 0, errors = 0, last_error = NULL
         WHERE state IN ('done', 'failed')",
        params![devices::now_secs()],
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
    let found: Option<(String, String, Option<String>)> = c
        .query_row(
            "SELECT name, root, mount FROM libraries WHERE id = ?1 AND state != 'removed'",
            [lib],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(found.and_then(|(name, root, mount)| {
        let rel = row
            .path
            .as_str()
            .strip_prefix(&prefix_of(&name, mount.as_deref()))?;
        Some(Path::new(&root).join(rel))
    }))
}

#[cfg(test)]
mod tests;
