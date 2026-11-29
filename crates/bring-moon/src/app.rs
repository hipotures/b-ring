//! The Moon engine plus what the desktop adds around it: tokens on disk,
//! "never offload", one sync loop and the state the web UI reads.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bring_uniffi::{
    Moon, PairedRing, RingInfo, Route, SyncReport, TransferListener, WatchedFolder,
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

/// Outcome of the last sync of one Ring.
#[derive(Debug, Clone, Serialize)]
pub struct LastSync {
    /// Unix seconds when it finished.
    pub at: u64,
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
}

/// What the daemon is doing; read by the web UI.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Activity {
    pub syncing: bool,
    pub current: Option<Transfer>,
    /// Keyed by hex `ring_id`.
    pub last: BTreeMap<String, LastSync>,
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
        self.activity_lock().last.remove(&ring.ring_id);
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
        let local = dir.to_str().ok_or("non-UTF-8 path")?.to_owned();
        let f = self
            .moon
            .add_watched_folder_for(r.ring_id.clone(), local, ring_folder)?;
        Ok((r, f))
    }

    /// One sync of one Ring; the outcome is also kept for the web UI.
    pub fn sync(&self, r: &RingInfo) -> Result<SyncReport> {
        let started = Instant::now();
        self.activity_lock().syncing = true;
        let res = self.sync_inner(r);
        let (route, outcome) = match res {
            Ok((route, rep)) => (Some(route), Ok(rep)),
            Err(e) => (None, Err(e)),
        };
        let last = match &outcome {
            Ok(rep) => LastSync {
                at: now_secs(),
                ok: rep.outbox.failed == 0,
                error: None,
                route: route.map(|r| format!("{r:?}").to_lowercase()),
                new_files: rep.scan.new_files,
                changed: rep.scan.changed,
                gone: rep.scan.gone,
                uploaded: rep.outbox.uploaded,
                deduplicated: rep.outbox.deduplicated,
                failed: rep.outbox.failed,
                remaining: rep.outbox.remaining,
                unavailable_folders: rep.scan.unavailable_folders,
            },
            Err(e) => LastSync {
                at: now_secs(),
                ok: false,
                error: Some(e.to_string()),
                route: None,
                new_files: 0,
                changed: 0,
                gone: 0,
                uploaded: 0,
                deduplicated: 0,
                failed: 0,
                remaining: 0,
                unavailable_folders: 0,
            },
        };
        {
            let mut a = self.activity_lock();
            a.syncing = false;
            a.current = None;
            a.last.insert(r.ring_id.clone(), last);
        }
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

    pub fn sync_all(&self) {
        match self.moon.rings() {
            Ok(rings) => {
                for r in &rings {
                    if let Err(e) = self.sync(r) {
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

            self.sync_all();
            // Changes made while syncing are already uploaded or will be seen
            // by the next scan; only an explicit request forces another round.
            let mut again = false;
            while let Ok(w) = wake.try_recv() {
                again |= w == Wake::Now;
            }
            if again {
                continue;
            }

            match wake.recv_timeout(interval) {
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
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
        self.activity
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .current = Some(Transfer {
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

pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|s| s.trim().to_owned())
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
        assert!(!app.activity().syncing);
    }
}
