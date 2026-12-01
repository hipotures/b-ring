use std::sync::atomic::{AtomicU32, Ordering};

use bring_core::db::{self, Role};

use super::*;

/// A job with `n` units that logs what ran, in order.
struct Fake {
    id: &'static str,
    priority: i32,
    queue: Mutex<VecDeque<i64>>,
    log: Arc<Mutex<Vec<String>>>,
    /// Units that fail this many times before they work.
    flaky: AtomicU32,
    hard_fail: bool,
    failed: Mutex<Vec<String>>,
    sleep: Duration,
}

impl Fake {
    fn new(id: &'static str, priority: i32, n: i64, log: Arc<Mutex<Vec<String>>>) -> Arc<Self> {
        Arc::new(Self {
            id,
            priority,
            queue: Mutex::new((0..n).collect()),
            log,
            flaky: AtomicU32::new(0),
            hard_fail: false,
            failed: Mutex::new(Vec::new()),
            sleep: Duration::from_millis(5),
        })
    }
    fn push(&self, n: i64) {
        self.queue.lock().unwrap().push_back(n);
    }
}

impl Job for Fake {
    fn id(&self) -> &'static str {
        self.id
    }
    fn title(&self) -> &'static str {
        self.id
    }
    fn priority(&self) -> i32 {
        self.priority
    }
    fn next(&self) -> Option<Item> {
        self.queue.lock().unwrap().pop_front().map(|id| Item {
            id,
            label: format!("{}{id}", self.id),
        })
    }
    fn run(&self, item: &Item) -> Result<(), JobError> {
        std::thread::sleep(self.sleep);
        if self.hard_fail {
            return Err(JobError::Fail("broken".into()));
        }
        if self
            .flaky
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(JobError::Retry("busy".into()));
        }
        self.log.lock().unwrap().push(item.label.clone());
        Ok(())
    }
    fn failed(&self, item: &Item, message: &str) {
        self.failed
            .lock()
            .unwrap()
            .push(format!("{}: {message}", item.label));
    }
    fn counts(&self) -> Counts {
        Counts {
            pending: self.queue.lock().unwrap().len() as u64,
            ..Counts::default()
        }
    }
    fn errors(&self, _limit: usize) -> Vec<ErrorRow> {
        Vec::new()
    }
    fn retry_errors(&self) -> u64 {
        0
    }
}

fn db() -> Db {
    Db::from_conn(db::open_in_memory(Role::Ring).unwrap())
}

fn wait_for(mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_more_important_job_goes_first_and_the_other_waits() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let low = Fake::new("low", 1, 3, log.clone());
    let high = Fake::new("high", 9, 0, log.clone());
    let jobs = Jobs::new(db(), vec![low.clone(), high.clone()]);
    jobs.start();
    // Let `low` start, then give `high` work: it overtakes after the
    // current unit of `low`.
    wait_for(|| !log.lock().unwrap().is_empty());
    for n in 0..3 {
        high.push(n);
    }
    jobs.wake();
    wait_for(|| log.lock().unwrap().len() == 6);
    jobs.stop();
    let log = log.lock().unwrap().clone();
    let first_high = log.iter().position(|l| l.starts_with("high")).unwrap();
    let highs: Vec<_> = log[first_high..first_high + 3].to_vec();
    assert_eq!(highs, ["high0", "high1", "high2"], "{log:?}");
    // `low` was not abandoned: all its units ran.
    assert_eq!(log.iter().filter(|l| l.starts_with("low")).count(), 3);
}

#[test]
fn a_busy_unit_is_tried_again_a_broken_one_is_recorded() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let flaky = Fake::new("flaky", 1, 1, log.clone());
    flaky.flaky.store(1, Ordering::SeqCst);
    let broken = Arc::new(Fake {
        hard_fail: true,
        ..Arc::into_inner(Fake::new("broken", 2, 2, log.clone())).unwrap()
    });
    let jobs = Jobs::new(db(), vec![flaky.clone(), broken.clone()]);
    jobs.start();
    wait_for(|| log.lock().unwrap().len() == 1 && broken.failed.lock().unwrap().len() == 2);
    jobs.stop();
    assert_eq!(*log.lock().unwrap(), ["flaky0"]);
    assert_eq!(
        *broken.failed.lock().unwrap(),
        ["broken0: broken", "broken1: broken"]
    );
}

#[test]
fn slots_and_pause_are_kept() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let a = Fake::new("a", 1, 2, log.clone());
    let d = db();
    let jobs = Jobs::new(d.clone(), vec![a.clone()]);
    let mut upd = SettingsUpdate {
        slots: Some(4),
        ..Default::default()
    };
    upd.jobs.insert(
        "a".into(),
        JobSettingsUpdate {
            workers: Some(2),
            paused: Some(true),
        },
    );
    upd.jobs.insert("nope".into(), JobSettingsUpdate::default());
    let view = jobs.update(&upd);
    assert_eq!(view.slots, 4);
    assert_eq!(view.jobs[0].state, "paused");
    assert_eq!(view.jobs[0].counts.pending, 2);
    jobs.stop();

    // Read back by a new scheduler.
    let again = Jobs::new(d, vec![a.clone()]);
    let s = again.settings();
    assert_eq!(s.slots, 4);
    assert_eq!(
        s.jobs["a"],
        JobSettings {
            workers: 2,
            paused: true
        }
    );
    assert!(!s.jobs.contains_key("nope"));
    // Paused: nothing runs.
    again.start();
    std::thread::sleep(Duration::from_millis(100));
    assert!(log.lock().unwrap().is_empty());
    let mut resume = SettingsUpdate::default();
    resume.jobs.insert(
        "a".into(),
        JobSettingsUpdate {
            paused: Some(false),
            ..Default::default()
        },
    );
    again.update(&resume);
    wait_for(|| log.lock().unwrap().len() == 2);
    again.stop();
}

#[test]
fn two_slots_run_two_jobs_at_once() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let a = Arc::new(Fake {
        sleep: Duration::from_millis(200),
        ..Arc::into_inner(Fake::new("a", 2, 1, log.clone())).unwrap()
    });
    let b = Arc::new(Fake {
        sleep: Duration::from_millis(200),
        ..Arc::into_inner(Fake::new("b", 1, 1, log.clone())).unwrap()
    });
    let jobs = Jobs::new(db(), vec![a, b]);
    jobs.update(&SettingsUpdate {
        slots: Some(2),
        ..Default::default()
    });
    let t = Instant::now();
    jobs.start();
    wait_for(|| log.lock().unwrap().len() == 2);
    jobs.stop();
    assert!(
        t.elapsed() < Duration::from_millis(390),
        "{:?}",
        t.elapsed()
    );
}
