//! The Moon engine plus what the desktop adds around it: tokens on disk,
//! "never offload", one sync loop and the state the web UI reads.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bring_uniffi::{
    Moon, MoonError, PairedRing, RingInfo, Route, SyncReport, TransferListener, WatchedFolder,
};
use notify_debouncer_full::new_debouncer;
use notify_debouncer_full::notify::RecursiveMode;
use serde::Serialize;

use crate::tokens::TokenFile;

pub type Result<T, E = Box<dyn std::error::Error + Send + Sync>> = std::result::Result<T, E>;

/// Offload threshold meaning "never delete local copies".
pub const NEVER_OFFLOAD: u64 = u64::MAX;

/// Why the sync loop wakes up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    /// Files changed in a watched folder (already debounced).
    Files,
    /// Asked for by the user (CLI or web UI), or the folder list changed.
    Now,
}

/// The upload in flight.
#[derive(Debug, Clone, Serialize)]
pub struct Transfer {
    pub ring_path: String,
    pub sent_bytes: u64,
    pub total_bytes: u64,
}

/// What started a sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Trigger {
    /// The daemon (or `watch`) just started.
    Start,
    /// Files changed in a watched folder.
    Files,
    /// The periodic timer.
    Timer,
    /// The user asked (web UI, CLI, folder added).
    Manual,
}

/// How many finished syncs the activity log keeps.
const HISTORY: usize = 200;

/// Outcome of one sync of one Ring.
#[derive(Debug, Clone, Serialize)]
pub struct SyncRun {
    pub ring_id: String,
    pub ring_name: String,
    /// Unix seconds when it finished.
    pub at: u64,
    pub duration_ms: u64,
    pub trigger: Trigger,
    pub ok: bool,
    pub error: Option<String>,
    pub route: Option<String>,
    pub new_files: u32,
    pub changed: u32,
    pub gone: u32,
    pub uploaded: u32,
    pub deduplicated: u32,
    pub failed: u32,
    pub remaining: u32,
    pub unavailable_folders: u32,
    /// Bytes of the files uploaded in this sync.
    pub uploaded_bytes: u64,
}

/// What the daemon is doing; read by the web UI.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Activity {
    /// Hex `ring_id` of the Ring being synced right now.
    pub syncing: Option<String>,
    pub current: Option<Transfer>,
    /// Last sync per hex `ring_id`.
    pub last: BTreeMap<String, SyncRun>,
    /// Finished syncs, newest first.
    pub history: VecDeque<SyncRun>,
    /// Bytes of files finished in the sync running now.
    #[serde(skip)]
    run_bytes: u64,
    /// When new files were last fetched from each Ring between syncs (hex
    /// `ring_id` → Unix seconds), so the page reloads its lists.
    pub fetched: BTreeMap<String, u64>,
}

pub struct App {
    pub moon: Arc<Moon>,
    pub tokens: TokenFile,
    activity: Arc<Mutex<Activity>>,
    /// Print uploads and sync summaries (CLI); the daemon only logs errors.
    verbose: bool,
}

impl App {
    /// Opens the database in `data_dir` and hands tokens to the engine.
    pub fn open(data_dir: &Path, config_dir: &Path, verbose: bool) -> Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        let db = data_dir.join("moon.db");
        let moon = Moon::open(db.to_str().ok_or("non-UTF-8 data dir")?.to_owned())?;
        let app = Self {
            moon,
            tokens: TokenFile::new(config_dir)?,
            activity: Arc::default(),
            verbose,
        };
        app.prepare()?;
        Ok(app)
    }

    /// Hands tokens to the engine and makes sure nothing is ever offloaded.
    fn prepare(&self) -> Result<()> {
        self.moon.set_offload_threshold(NEVER_OFFLOAD);
        let tokens = self.tokens.load()?;
        for r in self.moon.rings()? {
            if r.offload_threshold_bytes != Some(NEVER_OFFLOAD) {
                self.moon
                    .set_ring_offload_threshold(r.ring_id.clone(), NEVER_OFFLOAD)?;
            }
            if let Some(t) = tokens.get(&r.ring_id) {
                self.moon.set_ring_token(r.ring_id.clone(), t.clone());
            }
        }
        Ok(())
    }

    pub fn activity(&self) -> Activity {
        self.activity_lock().clone()
    }

    fn activity_lock(&self) -> MutexGuard<'_, Activity> {
        self.activity.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// One Ring by id prefix or name; the only Ring when `sel` is `None`.
    pub fn pick_ring(&self, sel: Option<&str>) -> Result<RingInfo> {
        let rings = self.moon.rings()?;
        let found: Vec<_> = match sel {
            None => rings.iter().collect(),
            Some(s) => {
                let s_lower = s.to_lowercase();
                rings
                    .iter()
                    .filter(|r| r.ring_id.starts_with(&s_lower) || r.name == s)
                    .collect()
            }
        };
        match found.as_slice() {
            [one] => Ok((*one).clone()),
            [] if rings.is_empty() => Err("not paired; run `bring-moon pair <code>`".into()),
            [] => Err(format!("no Ring matches {:?}", sel.unwrap_or_default()).into()),
            _ => Err("several Rings paired; choose one".into()),
        }
    }

    /// Stores what a finished pairing returned.
    pub fn finish_pairing(&self, paired: &PairedRing) -> Result<()> {
        let id = paired.ring.ring_id.clone();
        self.tokens.set(&id, &paired.device_token)?;
        self.moon
            .set_ring_token(id.clone(), paired.device_token.clone());
        self.moon.set_ring_offload_threshold(id, NEVER_OFFLOAD)?;
        Ok(())
    }

    pub fn forget(&self, ring: &RingInfo) -> Result<()> {
        self.moon.forget_ring_by_id(ring.ring_id.clone())?;
        self.tokens.remove(&ring.ring_id)?;
        let mut a = self.activity_lock();
        a.last.remove(&ring.ring_id);
        a.history.retain(|h| h.ring_id != ring.ring_id);
        Ok(())
    }

    /// Watches `dir` (made absolute and canonical) for one Ring.
    pub fn add_folder(
        &self,
        dir: &Path,
        ring: Option<&str>,
        ring_folder: Option<String>,
    ) -> Result<(RingInfo, WatchedFolder)> {
        let r = self.pick_ring(ring)?;
        let dir = dir
            .canonicalize()
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        if !dir.is_dir() {
            return Err(format!("{} is not a directory", dir.display()).into());
        }
        // Fail now rather than on every sync (e.g. macOS privacy settings).
        std::fs::read_dir(&dir)
            .map_err(|e| format!("{}: {e}{}", dir.display(), crate::dirs::access_hint(&e)))?;
        let local = dir.to_str().ok_or("non-UTF-8 path")?.to_owned();
        let f = self
            .moon
            .add_watched_folder_for(r.ring_id.clone(), local, ring_folder)?;
        Ok((r, f))
    }

    /// One sync of one Ring; the outcome is also kept for the web UI.
    pub fn sync(&self, r: &RingInfo, trigger: Trigger) -> Result<SyncReport> {
        let started = Instant::now();
        {
            let mut a = self.activity_lock();
            a.syncing = Some(r.ring_id.clone());
            a.current = None;
            a.run_bytes = 0;
        }
        let (route, outcome) = match self.sync_inner(r) {
            Ok((route, rep)) => (Some(route), Ok(rep)),
            Err(e) => (None, Err(e)),
        };
        let mut a = self.activity_lock();
        let mut run = SyncRun {
            ring_id: r.ring_id.clone(),
            ring_name: r.name.clone(),
            at: now_secs(),
            duration_ms: started.elapsed().as_millis() as u64,
            trigger,
            ok: outcome.is_ok(),
            error: outcome.as_ref().err().map(|e| e.to_string()),
            route: route.map(|r| format!("{r:?}").to_lowercase()),
            new_files: 0,
            changed: 0,
            gone: 0,
            uploaded: 0,
            deduplicated: 0,
            failed: 0,
            remaining: 0,
            unavailable_folders: 0,
            uploaded_bytes: a.run_bytes,
        };
        if let Ok(rep) = &outcome {
            run.ok = rep.outbox.failed == 0;
            run.new_files = rep.scan.new_files;
            run.changed = rep.scan.changed;
            run.gone = rep.scan.gone;
            run.uploaded = rep.outbox.uploaded;
            run.deduplicated = rep.outbox.deduplicated;
            run.failed = rep.outbox.failed;
            run.remaining = rep.outbox.remaining;
            run.unavailable_folders = rep.scan.unavailable_folders;
        }
        a.syncing = None;
        a.current = None;
        a.last.insert(r.ring_id.clone(), run.clone());
        a.history.push_front(run);
        a.history.truncate(HISTORY);
        drop(a);
        let rep = outcome?;
        if self.verbose {
            println!(
                "{} via {:?}: scan +{} ~{} -{}, uploaded {} (dedup {}), failed {}, left {}, index +{} ({:.1}s)",
                r.name,
                route.expect("ok sync has a route"),
                rep.scan.new_files,
                rep.scan.changed,
                rep.scan.gone,
                rep.outbox.uploaded,
                rep.outbox.deduplicated,
                rep.outbox.failed,
                rep.outbox.remaining,
                rep.index.received,
                started.elapsed().as_secs_f32(),
            );
        }
        if rep.scan.unavailable_folders > 0 {
            eprintln!(
                "{}: {} watched folder(s) missing or unreadable",
                r.name, rep.scan.unavailable_folders
            );
        }
        Ok(rep)
    }

    fn sync_inner(&self, r: &RingInfo) -> Result<(Route, SyncReport)> {
        // A desktop has no metered link to protect: always try the LAN first.
        let Some(route) = self.moon.select_route_for(r.ring_id.clone(), true)? else {
            return Err("Ring not reachable on LAN and it has no WAN address".into());
        };
        let listener: Arc<dyn TransferListener> = Arc::new(Progress {
            activity: self.activity.clone(),
            print: self.verbose,
        });
        let rep = self.moon.run_sync_for(r.ring_id.clone(), Some(listener))?;
        Ok((route, rep))
    }

    pub fn sync_all(&self, trigger: Trigger) {
        match self.moon.rings() {
            Ok(rings) => {
                for r in &rings {
                    if let Err(e) = self.sync(r, trigger) {
                        eprintln!("{}: {e}", r.name);
                    }
                }
            }
            Err(e) => eprintln!("reading Rings: {e}"),
        }
    }

    fn watched_dirs(&self) -> BTreeSet<PathBuf> {
        let mut out = BTreeSet::new();
        for r in self.moon.rings().unwrap_or_default() {
            for f in self.moon.watched_folders_for(r.ring_id).unwrap_or_default() {
                if f.enabled {
                    out.insert(PathBuf::from(f.local_dir));
                }
            }
        }
        out
    }

    /// Keeps one thread per Ring waiting on the Ring for new files
    /// (`/index/wait`) and fetches them as soon as they arrive, instead of on
    /// the next timed sync. New Rings are picked up within seconds.
    pub fn watch_rings(self: &Arc<Self>) {
        let app = self.clone();
        let spawn = std::thread::Builder::new()
            .name("bring-moon-rings".into())
            .spawn(move || {
                let mut running = BTreeSet::new();
                loop {
                    for r in app.moon.rings().unwrap_or_default() {
                        if running.insert(r.ring_id.clone()) {
                            let app = app.clone();
                            let name =
                                format!("bring-moon-wait-{}", &r.ring_id[..8.min(r.ring_id.len())]);
                            let _ = std::thread::Builder::new()
                                .name(name)
                                .spawn(move || app.wait_loop(&r.ring_id));
                        }
                    }
                    // A local read; picks up a Ring paired a moment ago.
                    std::thread::sleep(Duration::from_secs(5));
                }
            });
        if let Err(e) = spawn {
            eprintln!("cannot watch Rings for new files: {e}");
        }
    }

    fn wait_loop(&self, ring_id: &str) {
        const WAIT_SECS: u64 = 50;
        let mut warned = false;
        loop {
            if !self
                .moon
                .rings()
                .unwrap_or_default()
                .iter()
                .any(|r| r.ring_id == ring_id)
            {
                return; // unpaired
            }
            match self.moon.wait_ring_change(ring_id.to_owned(), WAIT_SECS) {
                Ok(false) => {}
                Ok(true) => {
                    match self.moon.sync_index_for(ring_id.to_owned()) {
                        Ok(rep) => {
                            if rep.received > 0 && self.verbose {
                                println!("{} new from the Ring", rep.received);
                            }
                            self.activity_lock()
                                .fetched
                                .insert(ring_id.to_owned(), now_secs());
                        }
                        Err(e) => {
                            eprintln!("fetching new files: {e}");
                            std::thread::sleep(Duration::from_secs(30));
                        }
                    }
                    // Changes come in bursts (a phone sending a folder):
                    // fetch at most once a second.
                    std::thread::sleep(Duration::from_secs(1));
                }
                // A Ring whose bringd predates /index/wait: timed syncs only.
                Err(MoonError::Server { status: 404, .. }) => {
                    if !warned {
                        eprintln!(
                            "bring-moon: this Ring's bringd is too old to report new files right away; update it"
                        );
                        warned = true;
                    }
                    std::thread::sleep(Duration::from_secs(600));
                }
                // Offline, Ring down, not paired any more…: try again later.
                Err(_) => std::thread::sleep(Duration::from_secs(30)),
            }
        }
    }

    /// Syncs on start, after file changes settle, on [`Wake::Now`] and every
    /// `interval`. Returns only if every [`Sender`] of `wake` is gone.
    pub fn run_loop(
        &self,
        interval: Duration,
        debounce: Duration,
        wake_tx: Sender<Wake>,
        wake: Receiver<Wake>,
    ) -> Result<()> {
        let mut debouncer = new_debouncer(debounce, None, move |res| match res {
            Ok(events) if Vec::is_empty(&events) => {}
            _ => {
                let _ = wake_tx.send(Wake::Files);
            }
        })?;
        let mut watching = BTreeSet::new();
        let mut trigger = Trigger::Start;
        loop {
            // Pick up folders added or removed since the last round.
            let want = self.watched_dirs();
            for gone in watching.difference(&want) {
                let _ = debouncer.unwatch(gone);
            }
            for new in want.difference(&watching) {
                if let Err(e) = debouncer.watch(new, RecursiveMode::Recursive) {
                    eprintln!("cannot watch {}: {e}", new.display());
                }
            }
            watching = want;

            self.sync_all(trigger);
            // Changes made while syncing are already uploaded or will be seen
            // by the next scan; only an explicit request forces another round.
            let mut again = false;
            while let Ok(w) = wake.try_recv() {
                again |= w == Wake::Now;
            }
            if again {
                trigger = Trigger::Manual;
                continue;
            }

            trigger = match wake.recv_timeout(interval) {
                Ok(Wake::Files) => Trigger::Files,
                Ok(Wake::Now) => Trigger::Manual,
                Err(RecvTimeoutError::Timeout) => Trigger::Timer,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            };
        }
    }
}

/// Upload progress into [`Activity`]; one line per finished file if `print`.
struct Progress {
    activity: Arc<Mutex<Activity>>,
    print: bool,
}

impl TransferListener for Progress {
    fn on_upload_progress(&self, ring_path: String, sent_bytes: u64, total_bytes: u64) {
        if self.print && sent_bytes == total_bytes {
            println!("  ↑ {ring_path} ({})", human(total_bytes));
        }
        let mut a = self.activity.lock().unwrap_or_else(|p| p.into_inner());
        if sent_bytes == total_bytes {
            a.run_bytes += total_bytes;
        }
        a.current = Some(Transfer {
            ring_path,
            sent_bytes,
            total_bytes,
        });
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// This computer's name: on macOS the name from Sharing settings
/// ("Anna's MacBook Air"), on Linux the kernel hostname; `uname -n` without
/// `.local` as a fallback. Looked up once (the status poll asks often).
pub fn hostname() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(lookup_hostname).clone()
}

fn lookup_hostname() -> String {
    let run = |cmd: &str, args: &[&str]| -> Option<String> {
        let out = std::process::Command::new(cmd).args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8(out.stdout).ok()?.trim().to_owned())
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
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "desktop".to_owned())
}

pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn temp_app() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(&dir.path().join("data"), &dir.path().join("cfg"), false).unwrap();
        (dir, app)
    }

    #[test]
    fn human_sizes() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1023), "1023 B");
        assert_eq!(human(1536), "1.5 KiB");
        assert_eq!(human(5 * 1024 * 1024 * 1024), "5.0 GiB");
    }

    #[test]
    fn fresh_moon_has_no_rings() {
        let (_d, app) = temp_app();
        assert!(app.pick_ring(None).is_err());
        assert!(app.watched_dirs().is_empty());
        assert!(app.activity().syncing.is_none());
    }
}
