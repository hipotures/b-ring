//! Background hashing queue: the one place where a file gets its hash, its
//! thumbnail and (pictures) its screen preview, whether it was uploaded to
//! the Ring folder or found in an external library.
//!
//! It is the most important job of the scheduler ([`crate::jobs`]): other
//! jobs wait while it has work. Paths are hashed one at a time unless its
//! workers are raised (the disk is the bottleneck). A hash is only
//! stored if the file did not change while it was being read and the index row
//! still describes that exact version; otherwise the watcher will re-queue it.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use bring_core::RelPath;
use bring_core::hash::hash_file;
use tracing::debug;

use crate::jobs::{Counts, ErrorRow, Item, Job, JobError, Jobs};
use crate::store::{self, Db, DiskStat};
use crate::thumbs::{self, ThumbStore};

/// Failures kept for the settings screens.
const KEEP_ERRORS: usize = 200;

/// Handle for enqueueing paths.
#[derive(Clone)]
pub struct HashQueue {
    job: Arc<HashJob>,
}

impl HashQueue {
    pub fn enqueue(&self, path: RelPath) {
        self.enqueue_all([path]);
    }

    pub fn enqueue_all(&self, paths: impl IntoIterator<Item = RelPath>) {
        let added = {
            let mut q = self.job.lock();
            let mut added = false;
            for p in paths {
                if q.queued.insert(p.clone()) {
                    q.order.push_back(p);
                    added = true;
                }
            }
            added
        };
        if added && let Some(jobs) = self.job.jobs.get() {
            jobs.wake();
        }
    }

    /// The job, to hand to the scheduler.
    pub fn job(&self) -> Arc<HashJob> {
        self.job.clone()
    }

    /// Lets the queue wake the scheduler's workers.
    pub fn attach(&self, jobs: &Jobs) {
        let _ = self.job.jobs.set(jobs.clone());
        jobs.wake();
    }
}

#[derive(Default)]
struct Queue {
    order: VecDeque<RelPath>,
    queued: HashSet<RelPath>,
    done: u64,
    failed: u64,
    errors: VecDeque<(RelPath, ErrorRow)>,
}

/// Hashes and thumbnails, as a job of the scheduler.
pub struct HashJob {
    root: PathBuf,
    db: Db,
    thumbs: ThumbStore,
    queue: Mutex<Queue>,
    jobs: OnceLock<Jobs>,
}

impl HashJob {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The queue and its job; register `queue.job()` with the scheduler.
pub fn new(root: PathBuf, db: Db, thumbs: ThumbStore) -> HashQueue {
    HashQueue {
        job: Arc::new(HashJob {
            root,
            db,
            thumbs,
            queue: Mutex::new(Queue::default()),
            jobs: OnceLock::new(),
        }),
    }
}

impl Job for HashJob {
    fn id(&self) -> &'static str {
        "hash"
    }
    fn title(&self) -> &'static str {
        "Hashes & thumbnails"
    }
    fn priority(&self) -> i32 {
        100
    }
    fn next(&self) -> Option<Item> {
        let mut q = self.lock();
        let path = q.order.pop_front()?;
        // Out of `queued` now: a change while it is being hashed queues it again.
        q.queued.remove(&path);
        Some(Item {
            id: 0,
            label: path.to_string(),
        })
    }
    fn run(&self, item: &Item) -> Result<(), JobError> {
        let path = RelPath::new(&item.label).map_err(|e| JobError::Fail(e.to_string()))?;
        match process(&self.root, &self.db, &self.thumbs, &path) {
            Ok(()) => {
                self.lock().done += 1;
                Ok(())
            }
            Err(HashError::Io(e)) => Err(JobError::Retry(e.to_string())),
            Err(HashError::Db(e)) => Err(JobError::Retry(e.to_string())),
        }
    }
    fn failed(&self, item: &Item, message: &str) {
        let Ok(path) = RelPath::new(&item.label) else {
            return;
        };
        let mut q = self.lock();
        q.failed += 1;
        q.errors.retain(|(p, _)| *p != path);
        q.errors.push_front((
            path,
            ErrorRow {
                label: item.label.clone(),
                message: message.to_owned(),
                at: crate::devices::now_secs(),
            },
        ));
        q.errors.truncate(KEEP_ERRORS);
    }
    fn counts(&self) -> Counts {
        let q = self.lock();
        Counts {
            pending: q.order.len() as u64,
            done: q.done,
            errors: q.errors.len() as u64,
            waiting: 0,
            ignored: 0,
        }
    }
    fn errors(&self, limit: usize) -> Vec<ErrorRow> {
        self.lock()
            .errors
            .iter()
            .take(limit)
            .map(|(_, e)| e.clone())
            .collect()
    }
    fn retry_errors(&self) -> u64 {
        let n = {
            let mut q = self.lock();
            let paths: Vec<RelPath> = q.errors.drain(..).map(|(p, _)| p).collect();
            for p in &paths {
                if q.queued.insert(p.clone()) {
                    q.order.push_back(p.clone());
                }
            }
            paths.len() as u64
        };
        if let Some(jobs) = self.jobs.get() {
            jobs.wake();
        }
        n
    }
}

#[derive(Debug, thiserror::Error)]
enum HashError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Db(#[from] bring_core::db::DbError),
}

fn process(
    root: &std::path::Path,
    db: &Db,
    thumbs: &ThumbStore,
    path: &RelPath,
) -> Result<(), HashError> {
    let row = match store::file_by_path(&db.lock(), path)? {
        Some(row) if !row.deleted => row,
        _ => return Ok(()), // not indexed yet
    };
    // Under the Ring folder, or under its library's folder.
    let Some(fs_path) = crate::library::disk_path(&db.lock(), root, &row)? else {
        return Ok(()); // its library is gone
    };
    let before = match std::fs::symlink_metadata(&fs_path) {
        Ok(m) if m.is_file() => DiskStat::of(&m),
        _ => return Ok(()), // gone or not a file; the watcher or scan handles it
    };
    if row.stat() != before {
        return Ok(()); // the row is outdated
    }
    let thumbable = thumbs::is_thumbable(row.mime.as_deref());
    let key = thumbs::preview_key(row.id, &before);
    let wants_preview = thumbs::has_preview_kind(row.mime.as_deref()) && !thumbs.has_preview(&key);

    let hash = match row.blake3 {
        None => {
            let (hash, n) = hash_file(&fs_path)?;
            let after = DiskStat::of(&std::fs::symlink_metadata(&fs_path)?);
            if after != before || n != before.size {
                debug!(%path, "file changed while hashing; waiting for the next event");
                return Ok(());
            }
            hash
        }
        // Hash known (e.g. a committed upload) but no thumbnail or preview yet.
        Some(hash) if (row.thumb.is_none() && thumbable) || wants_preview => hash,
        Some(_) => return Ok(()),
    };
    let thumb = match row.thumb {
        Some(t) if row.blake3.is_some() => Some(t),
        _ if thumbable => thumbs.generate(&fs_path, row.mime.as_deref()),
        _ => None,
    };
    if wants_preview {
        thumbs.preview(&fs_path, row.mime.as_deref(), &key);
    }
    // `set_hash` re-checks that the row still describes the hashed version.
    store::set_hash(&db.lock(), path, before, hash, thumb)?;
    debug!(%path, %hash, thumb = thumb.is_some(), "indexed");
    Ok(())
}
