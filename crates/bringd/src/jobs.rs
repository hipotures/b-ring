//! Background jobs: one scheduler for everything the Ring does to files on
//! its own (hashes and thumbnails, metadata, later descriptions by a model).
//!
//! A job hands out one unit of work at a time ([`Job::next`]); the scheduler
//! runs it on one of its worker threads. There are `slots` workers in all
//! (1 by default) and each job may use at most its own `workers` of them.
//! Whenever a worker is free it asks the jobs in order of priority, so a
//! more important job that gets work takes the next free worker: the less
//! important one finishes the file it is on and then waits.
//!
//! A unit that fails is tried again a few times after a short sleep (the
//! disk or a tool may have been busy); then the job records the error and
//! the scheduler goes on with the next one.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::store::Db;

/// Most workers the scheduler will run at once.
pub const MAX_SLOTS: usize = 16;
/// Tries of one unit before it counts as failed.
const ATTEMPTS: u32 = 3;
/// Sleep before the second try; doubled for each next one.
const RETRY_SLEEP: Duration = Duration::from_secs(2);
/// A worker with nothing to do looks again this often anyway.
const IDLE_POLL: Duration = Duration::from_secs(30);
/// Completions counted for the rate.
const RATE_WINDOW: Duration = Duration::from_secs(60);

/// One unit of work: a file, by row id or path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Item {
    /// The job's own key (a row id, or 0 when `label` says it all).
    pub id: i64,
    /// What to show next to an error (a path).
    pub label: String,
}

/// Why a unit did not get done.
#[derive(Debug)]
pub enum JobError {
    /// Worth another try (busy disk, a tool timed out).
    Retry(String),
    /// Will not get better by trying again (a damaged file).
    Fail(String),
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Retry(m) | Self::Fail(m) => f.write_str(m),
        }
    }
}

/// Where a job stands, as far as the job itself knows.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    /// Units waiting for a worker.
    pub pending: u64,
    /// Units done (by this daemon run, or kept in the job's database).
    pub done: u64,
    /// Units that failed for good.
    pub errors: u64,
    /// Units waiting for a decision (e.g. a new metadata schema).
    pub waiting: u64,
    /// Units the owner set aside (files of an ignored metadata schema).
    pub ignored: u64,
}

/// A failed unit.
#[derive(Debug, Clone, Serialize)]
pub struct ErrorRow {
    pub label: String,
    pub message: String,
    /// Unix seconds.
    pub at: i64,
}

/// A kind of background work.
pub trait Job: Send + Sync + 'static {
    /// Stable name, e.g. `hash`, `meta-image`.
    fn id(&self) -> &'static str;
    fn title(&self) -> &'static str;
    /// Higher goes first.
    fn priority(&self) -> i32;
    /// The next unit not handed out yet, or `None` when there is none.
    /// Called with the scheduler locked: keep it short.
    fn next(&self) -> Option<Item>;
    fn run(&self, item: &Item) -> Result<(), JobError>;
    /// Records that `item` failed for good.
    fn failed(&self, item: &Item, message: &str);
    /// Called after `run` (or `failed`) with the unit handed out by `next`.
    fn release(&self, _item: &Item) {}
    fn counts(&self) -> Counts;
    /// The latest failures, newest first.
    fn errors(&self, limit: usize) -> Vec<ErrorRow>;
    /// Puts failed units back to be done again; returns how many.
    fn retry_errors(&self) -> u64;
    /// Its own rate, when a unit is not one file (a slice of a scan).
    fn per_minute(&self) -> Option<u32> {
        None
    }
}

/// Settings of one job (kept in the Ring's `meta` table).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct JobSettings {
    pub workers: u32,
    pub paused: bool,
}

impl Default for JobSettings {
    fn default() -> Self {
        Self {
            workers: 1,
            paused: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub slots: u32,
    pub jobs: HashMap<String, JobSettings>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            slots: 1,
            jobs: HashMap::new(),
        }
    }
}

/// A change to the settings: what is `None` stays.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SettingsUpdate {
    pub slots: Option<u32>,
    #[serde(default)]
    pub jobs: HashMap<String, JobSettingsUpdate>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct JobSettingsUpdate {
    pub workers: Option<u32>,
    pub paused: Option<bool>,
}

/// One job as the Ring's settings screens show it.
#[derive(Debug, Clone, Serialize)]
pub struct JobView {
    pub id: &'static str,
    pub title: &'static str,
    pub priority: i32,
    /// `running`, `queued` (has work, waits for a worker), `paused` or `idle`.
    pub state: &'static str,
    pub workers: u32,
    pub paused: bool,
    pub running: u32,
    #[serde(flatten)]
    pub counts: Counts,
    /// Units done in the last minute.
    pub per_minute: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobsView {
    pub slots: u32,
    pub max_slots: u32,
    pub jobs: Vec<JobView>,
}

struct Run {
    running: u32,
    recent: VecDeque<Instant>,
}

struct State {
    settings: Settings,
    runs: Vec<Run>,
    running: u32,
    spawned: usize,
    /// Set by `wake`; a waiting worker looks for work when it sees it.
    woken: bool,
    stopped: bool,
}

struct Inner {
    /// By priority, highest first.
    jobs: Vec<Arc<dyn Job>>,
    state: Mutex<State>,
    cv: Condvar,
    db: Db,
}

/// Handle to the scheduler.
#[derive(Clone)]
pub struct Jobs {
    inner: Arc<Inner>,
}

const SETTINGS_KEY: &str = "jobs";

fn load_settings(db: &Db) -> Settings {
    let raw: Option<Vec<u8>> = db
        .lock()
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [SETTINGS_KEY],
            |r| r.get(0),
        )
        .optional()
        .unwrap_or_else(|e| {
            warn!(error = %e, "cannot read job settings");
            None
        });
    raw.and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_settings(db: &Db, s: &Settings) {
    let json = serde_json::to_vec(s).expect("settings serialize");
    if let Err(e) = db.lock().execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SETTINGS_KEY, json],
    ) {
        warn!(error = %e, "cannot save job settings");
    }
}

impl Jobs {
    /// A scheduler for `jobs`; nothing runs before [`Jobs::start`].
    pub fn new(db: Db, mut jobs: Vec<Arc<dyn Job>>) -> Self {
        jobs.sort_by_key(|j| std::cmp::Reverse(j.priority()));
        let settings = load_settings(&db);
        let runs = jobs
            .iter()
            .map(|_| Run {
                running: 0,
                recent: VecDeque::new(),
            })
            .collect();
        Self {
            inner: Arc::new(Inner {
                jobs,
                state: Mutex::new(State {
                    settings,
                    runs,
                    running: 0,
                    spawned: 0,
                    woken: true,
                    stopped: false,
                }),
                cv: Condvar::new(),
                db,
            }),
        }
    }

    /// Starts the workers.
    pub fn start(&self) {
        let mut st = self.lock();
        self.spawn_workers(&mut st);
    }

    /// Stops the workers once their current units are done (tests).
    pub fn stop(&self) {
        self.lock().stopped = true;
        self.inner.cv.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn spawn_workers(&self, st: &mut State) {
        let want = (st.settings.slots as usize).clamp(1, MAX_SLOTS);
        while st.spawned < want {
            let me = self.clone();
            let n = st.spawned;
            match std::thread::Builder::new()
                .name(format!("bring-job-{n}"))
                .spawn(move || me.worker())
            {
                Ok(_) => st.spawned += 1,
                Err(e) => {
                    warn!(error = %e, "cannot start a job worker");
                    break;
                }
            }
        }
    }

    /// Tells the workers there may be new work.
    pub fn wake(&self) {
        self.lock().woken = true;
        self.inner.cv.notify_all();
    }

    /// The job with this id.
    pub fn job(&self, id: &str) -> Option<Arc<dyn Job>> {
        self.inner.jobs.iter().find(|j| j.id() == id).cloned()
    }

    fn job_settings(st: &State, id: &str) -> JobSettings {
        st.settings.jobs.get(id).cloned().unwrap_or_default()
    }

    /// Takes the next unit: from the most important job that has one and
    /// may use another worker.
    fn take(&self, st: &mut State) -> Option<(usize, Item)> {
        if st.running >= st.settings.slots.max(1) {
            return None;
        }
        for (i, job) in self.inner.jobs.iter().enumerate() {
            let js = Self::job_settings(st, job.id());
            if js.paused || st.runs[i].running >= js.workers.max(1) {
                continue;
            }
            if let Some(item) = job.next() {
                return Some((i, item));
            }
        }
        None
    }

    fn worker(self) {
        loop {
            let (i, item) = {
                let mut st = self.lock();
                loop {
                    if st.stopped {
                        return;
                    }
                    if let Some(found) = self.take(&mut st) {
                        st.running += 1;
                        st.runs[found.0].running += 1;
                        break found;
                    }
                    st.woken = false;
                    let (guard, _) = self
                        .inner
                        .cv
                        .wait_timeout_while(st, IDLE_POLL, |s| !s.woken && !s.stopped)
                        .unwrap_or_else(|e| e.into_inner());
                    st = guard;
                }
            };
            let job = self.inner.jobs[i].clone();
            self.run_one(&*job, &item);
            job.release(&item);
            let mut st = self.lock();
            st.running -= 1;
            let run = &mut st.runs[i];
            run.running -= 1;
            let now = Instant::now();
            run.recent.push_back(now);
            while run
                .recent
                .front()
                .is_some_and(|t| now.duration_since(*t) > RATE_WINDOW)
            {
                run.recent.pop_front();
            }
            // A worker freed: whoever waits may take the next unit.
            st.woken = true;
            self.inner.cv.notify_all();
        }
    }

    fn run_one(&self, job: &dyn Job, item: &Item) {
        let mut sleep = RETRY_SLEEP;
        for attempt in 1..=ATTEMPTS {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run(item)))
                .unwrap_or_else(|_| Err(JobError::Fail("crashed while reading the file".into())));
            match res {
                Ok(()) => return,
                Err(JobError::Retry(m)) if attempt < ATTEMPTS => {
                    debug!(job = job.id(), item = %item.label, attempt, error = %m, "will try again");
                    std::thread::sleep(sleep);
                    sleep *= 2;
                }
                Err(e) => {
                    warn!(job = job.id(), item = %item.label, error = %e, "job failed");
                    job.failed(item, &e.to_string());
                    return;
                }
            }
        }
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings.clone()
    }

    /// Changes the settings given; unknown job ids are ignored.
    pub fn update(&self, upd: &SettingsUpdate) -> JobsView {
        {
            let mut st = self.lock();
            if let Some(n) = upd.slots {
                st.settings.slots = n.clamp(1, MAX_SLOTS as u32);
            }
            for (id, u) in &upd.jobs {
                if self.job(id).is_none() {
                    continue;
                }
                let js = st.settings.jobs.entry(id.clone()).or_default();
                if let Some(w) = u.workers {
                    js.workers = w.clamp(1, MAX_SLOTS as u32);
                }
                if let Some(p) = u.paused {
                    js.paused = p;
                }
            }
            save_settings(&self.inner.db, &st.settings);
            self.spawn_workers(&mut st);
            st.woken = true;
        }
        self.inner.cv.notify_all();
        self.view()
    }

    /// Every job with its settings and counts.
    pub fn view(&self) -> JobsView {
        // Counts may query a database: not under the scheduler lock.
        let counts: Vec<Counts> = self.inner.jobs.iter().map(|j| j.counts()).collect();
        let mut st = self.lock();
        let now = Instant::now();
        let slots = st.settings.slots;
        let jobs = self
            .inner
            .jobs
            .iter()
            .zip(counts)
            .enumerate()
            .map(|(i, (job, counts))| {
                let js = Self::job_settings(&st, job.id());
                let run = &mut st.runs[i];
                while run
                    .recent
                    .front()
                    .is_some_and(|t| now.duration_since(*t) > RATE_WINDOW)
                {
                    run.recent.pop_front();
                }
                let state = if run.running > 0 {
                    "running"
                } else if js.paused {
                    "paused"
                } else if counts.pending > 0 {
                    "queued"
                } else {
                    "idle"
                };
                JobView {
                    id: job.id(),
                    title: job.title(),
                    priority: job.priority(),
                    state,
                    workers: js.workers,
                    paused: js.paused,
                    running: run.running,
                    per_minute: job.per_minute().unwrap_or(run.recent.len() as u32),
                    counts,
                }
            })
            .collect();
        JobsView {
            slots,
            max_slots: MAX_SLOTS as u32,
            jobs,
        }
    }
}

#[cfg(test)]
mod tests;
