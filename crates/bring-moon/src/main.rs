//! `bring-moon` — a Linux Moon: uploads watched desktop folders to a Ring.
//!
//! It drives the same engine as the Android app (`bring-uniffi`, used here as
//! a plain Rust library), so scanning, hashing, the upload queue, routing and
//! pairing behave exactly as on the phone. Only the Android shell is
//! replaced: tokens live in a `0600` file instead of the Keystore, `watch`
//! (inotify + a timer) replaces WorkManager, and pairing is by typed code.
//!
//! A desktop never deletes its own files: every Ring's offload threshold is
//! forced to "never" on each start.

mod tokens;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use bring_uniffi::{Moon, MoonError, RingInfo, TransferListener};
use clap::{Parser, Subcommand};
use notify_debouncer_full::new_debouncer;
use notify_debouncer_full::notify::RecursiveMode;

use crate::tokens::TokenFile;

type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;

/// Offload threshold meaning "never delete local copies".
const NEVER_OFFLOAD: u64 = u64::MAX;

#[derive(Parser)]
#[command(
    name = "bring-moon",
    version,
    about = "Upload desktop folders to a B-Ring"
)]
struct Cli {
    /// Keep the database and tokens here instead of the XDG directories
    /// (`$XDG_DATA_HOME/bring-moon`, `$XDG_CONFIG_HOME/bring-moon`).
    #[arg(long, global = true, env = "BRING_MOON_HOME", value_name = "DIR")]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Pair with a Ring using the code printed by `bring pair` on the Ring.
    Pair {
        code: String,
        /// Device name shown on the Ring (default: hostname).
        #[arg(long)]
        name: Option<String>,
    },
    /// Paired Rings, watched folders and the upload queue.
    Status,
    /// Watch a local folder (uploaded to `<device_slug>/<folder name>` by default).
    Add {
        dir: PathBuf,
        /// Ring (id prefix or name); needed when more than one is paired.
        #[arg(long)]
        ring: Option<String>,
        /// Folder on the Ring instead of `<device_slug>/<folder name>`.
        #[arg(long = "as", value_name = "RING_FOLDER")]
        ring_folder: Option<String>,
    },
    /// Stop watching a folder (by id from `status`). Nothing is deleted.
    Remove { id: i64 },
    /// Run one sync now: pull the index, scan, upload.
    Sync {
        #[arg(long)]
        ring: Option<String>,
    },
    /// Sync, then keep syncing on file changes and every `--interval` seconds.
    Watch {
        #[arg(long, default_value_t = 900)]
        interval: u64,
        /// Quiet time after the last change before syncing.
        #[arg(long, default_value_t = 10)]
        debounce: u64,
    },
    /// Forget a Ring (its index and token). Local files are not touched.
    Forget { ring: String },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bring-moon: {e}");
            ExitCode::FAILURE
        }
    }
}

struct App {
    moon: Arc<Moon>,
    tokens: TokenFile,
}

fn run(cli: Cli) -> Result<()> {
    let (data_dir, config_dir) = dirs(cli.home.as_deref())?;
    std::fs::create_dir_all(&data_dir)?;
    let db = data_dir.join("moon.db");
    let moon = Moon::open(db.to_str().ok_or("non-UTF-8 data dir")?.to_owned())?;
    let app = App {
        moon,
        tokens: TokenFile::new(&config_dir)?,
    };
    app.prepare()?;

    match cli.command {
        Command::Pair { code, name } => app.pair(&code, name),
        Command::Status => app.status(),
        Command::Add {
            dir,
            ring,
            ring_folder,
        } => app.add(&dir, ring.as_deref(), ring_folder),
        Command::Remove { id } => {
            app.moon.remove_watched_folder(id)?;
            println!("Stopped watching folder {id}.");
            Ok(())
        }
        Command::Sync { ring } => {
            let rings = match ring {
                Some(r) => vec![app.pick_ring(Some(&r))?],
                None => app.moon.rings()?,
            };
            if rings.is_empty() {
                return Err("not paired; run `bring-moon pair <code>`".into());
            }
            let mut failed = false;
            for r in &rings {
                if let Err(e) = app.sync(r) {
                    eprintln!("{}: {e}", r.name);
                    failed = true;
                }
            }
            if failed {
                Err("sync failed".into())
            } else {
                Ok(())
            }
        }
        Command::Watch { interval, debounce } => app.watch(
            Duration::from_secs(interval.max(10)),
            Duration::from_secs(debounce.max(1)),
        ),
        Command::Forget { ring } => {
            let r = app.pick_ring(Some(&ring))?;
            app.moon.forget_ring_by_id(r.ring_id.clone())?;
            app.tokens.remove(&r.ring_id)?;
            println!("Forgot {}.", r.name);
            Ok(())
        }
    }
}

/// `(data, config)` directories.
fn dirs(home: Option<&Path>) -> Result<(PathBuf, PathBuf)> {
    if let Some(h) = home {
        return Ok((h.to_owned(), h.to_owned()));
    }
    let xdg = |var: &str, fallback: &str| -> Result<PathBuf> {
        match std::env::var_os(var).map(PathBuf::from) {
            Some(p) if p.is_absolute() => Ok(p),
            _ => {
                let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
                Ok(PathBuf::from(home).join(fallback))
            }
        }
    };
    Ok((
        xdg("XDG_DATA_HOME", ".local/share")?.join("bring-moon"),
        xdg("XDG_CONFIG_HOME", ".config")?.join("bring-moon"),
    ))
}

impl App {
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

    /// One Ring by id prefix or name; the only Ring when `sel` is `None`.
    fn pick_ring(&self, sel: Option<&str>) -> Result<RingInfo> {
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
            _ => Err("several Rings paired; choose one with --ring".into()),
        }
    }

    fn pair(&self, code: &str, name: Option<String>) -> Result<()> {
        let code = code.trim();
        if !bring_uniffi::is_valid_pairing_code(code.to_owned()) {
            return Err("this is not a valid pairing code (typo?)".into());
        }
        let name = name.unwrap_or_else(hostname);
        let sas = self.moon.pair_start(code.to_owned(), name)?;
        println!("Ring:  {}", sas.ring_url);
        println!("Check: {}", sas.sas);
        println!("Approve on the Ring if it shows the same six digits…");
        let paired = loop {
            match self.moon.pair_finish(10) {
                Ok(p) => break p,
                Err(MoonError::PairingPending) => continue,
                Err(e) => {
                    self.moon.pair_cancel();
                    return Err(e.into());
                }
            }
        };
        let id = paired.ring.ring_id.clone();
        self.tokens.set(&id, &paired.device_token)?;
        self.moon.set_ring_token(id.clone(), paired.device_token);
        self.moon.set_ring_offload_threshold(id, NEVER_OFFLOAD)?;
        println!(
            "Paired with {} as {:?}. Next: bring-moon add <folder>",
            paired.ring.name, paired.ring.device_slug
        );
        Ok(())
    }

    fn status(&self) -> Result<()> {
        let rings = self.moon.rings()?;
        if rings.is_empty() {
            println!("Not paired. Run `bring-moon pair <code>` with the code from `bring pair`.");
            return Ok(());
        }
        let tokens = self.tokens.load()?;
        for r in &rings {
            let short = &r.ring_id[..r.ring_id.len().min(8)];
            println!("Ring {} ({short})", r.name);
            println!("  LAN {}", r.lan_url);
            if let Some(w) = &r.wan_url {
                println!("  WAN {w}");
            }
            println!("  this device: {}", r.device_slug);
            if !tokens.contains_key(&r.ring_id) {
                println!("  ! no token stored: pair again");
            }
            let q = self.moon.queued_for(r.ring_id.clone())?;
            println!("  queued: {} files, {}", q.files, human(q.bytes));
            println!(
                "  sent so far: {} files, {}",
                r.transferred_files,
                human(r.transferred_bytes)
            );
            let folders = self.moon.watched_folders_for(r.ring_id.clone())?;
            if folders.is_empty() {
                println!("  no watched folders (bring-moon add <folder>)");
            }
            for f in folders {
                let off = if f.enabled { "" } else { " (disabled)" };
                println!("  [{}] {} -> {}{off}", f.id, f.local_dir, f.ring_folder);
            }
        }
        Ok(())
    }

    fn add(&self, dir: &Path, ring: Option<&str>, ring_folder: Option<String>) -> Result<()> {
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
            .add_watched_folder_for(r.ring_id, local, ring_folder)?;
        println!(
            "[{}] {} -> {} on {}",
            f.id, f.local_dir, f.ring_folder, r.name
        );
        println!("Run `bring-moon sync` (or keep `bring-moon watch` running).");
        Ok(())
    }

    fn sync(&self, r: &RingInfo) -> Result<()> {
        // A desktop has no metered link to protect: always try the LAN first.
        let route = self.moon.select_route_for(r.ring_id.clone(), true)?;
        let Some(route) = route else {
            return Err("Ring not reachable on LAN and it has no WAN address".into());
        };
        let started = Instant::now();
        let listener: Arc<dyn TransferListener> = Arc::new(Progress);
        let rep = self.moon.run_sync_for(r.ring_id.clone(), Some(listener))?;
        println!(
            "{} via {route:?}: scan +{} ~{} -{}, uploaded {} (dedup {}), failed {}, left {}, index +{} ({:.1}s)",
            r.name,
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
        if rep.scan.unavailable_folders > 0 {
            eprintln!(
                "{}: {} watched folder(s) missing or unreadable",
                r.name, rep.scan.unavailable_folders
            );
        }
        Ok(())
    }

    fn sync_all(&self) {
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

    /// Sync on start, after file changes settle, and every `interval`.
    fn watch(&self, interval: Duration, debounce: Duration) -> Result<()> {
        if self.moon.rings()?.is_empty() {
            return Err("not paired; run `bring-moon pair <code>`".into());
        }
        let (tx, rx) = mpsc::channel();
        let mut debouncer = new_debouncer(debounce, None, tx)?;
        let mut watching = BTreeSet::new();
        loop {
            // Pick up folders added or removed by another `bring-moon` call.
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
            // Changes made while syncing are already uploaded or will be
            // seen by the next scan; drop them so they don't trigger a rerun.
            while rx.try_recv().is_ok() {}

            let deadline = Instant::now() + interval;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(left) {
                    Ok(Ok(events)) if events.is_empty() => continue,
                    Ok(_) | Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err("file watcher stopped".into());
                    }
                }
            }
        }
    }
}

/// Prints one line per finished upload.
struct Progress;

impl TransferListener for Progress {
    fn on_upload_progress(&self, ring_path: String, sent_bytes: u64, total_bytes: u64) {
        if sent_bytes == total_bytes {
            println!("  ↑ {ring_path} ({})", human(total_bytes));
        }
    }
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "linux".to_owned())
}

fn human(bytes: u64) -> String {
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
mod tests {
    use super::*;

    #[test]
    fn human_sizes() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1023), "1023 B");
        assert_eq!(human(1536), "1.5 KiB");
        assert_eq!(human(5 * 1024 * 1024 * 1024), "5.0 GiB");
    }

    #[test]
    fn home_overrides_xdg() {
        let (d, c) = dirs(Some(Path::new("/x"))).unwrap();
        assert_eq!(d, PathBuf::from("/x"));
        assert_eq!(c, PathBuf::from("/x"));
    }

    #[test]
    fn fresh_moon_has_no_rings_and_offload_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let moon = Moon::open(dir.path().join("m.db").to_str().unwrap().to_owned()).unwrap();
        let app = App {
            moon,
            tokens: TokenFile::new(&dir.path().join("cfg")).unwrap(),
        };
        app.prepare().unwrap();
        assert!(app.pick_ring(None).is_err());
        assert!(app.watched_dirs().is_empty());
    }
}
