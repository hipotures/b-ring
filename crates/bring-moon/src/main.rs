//! `bring-moon` — a desktop Moon: uploads watched folders to a Ring.
//!
//! It drives the same engine as the Android app (`bring-uniffi`, used here as
//! a plain Rust library), so scanning, hashing, the upload queue, routing and
//! pairing behave exactly as on the phone. Only the Android shell is
//! replaced: tokens live in a `0600` file instead of the Keystore, a sync
//! loop (inotify + a timer) replaces WorkManager, and the UI is a web page
//! served by `bring-moon serve` on `127.0.0.1`.
//!
//! A desktop never deletes its own files: every Ring's offload threshold is
//! forced to "never" on each start.

mod app;
mod autostart;
mod dirs;
mod tokens;
mod web;
mod window;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use bring_uniffi::MoonError;
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};

use crate::app::{App, Result, human};

/// Default port of the local web UI.
const DEFAULT_PORT: u16 = 7690;

#[derive(Parser)]
#[command(
    name = "bring-moon",
    version,
    about = "Upload desktop folders to a B-Ring"
)]
struct Cli {
    /// Keep the database and tokens here instead of the XDG directories
    /// (`$XDG_DATA_HOME/bring-moon`, `$XDG_CONFIG_HOME/bring-moon`; on macOS
    /// `~/Library/Application Support/bring-moon`).
    #[arg(long, global = true, env = "BRING_MOON_HOME", value_name = "DIR")]
    home: Option<PathBuf>,
    /// Which browser `serve` and `open` start, in a window with its own
    /// profile (kept under the data directory): firefox (default), chrome,
    /// chromium, brave, edge, vivaldi, a program path, `default` (the
    /// desktop's default browser with your own profile) or `none`.
    #[arg(
        long,
        global = true,
        env = "BRING_MOON_BROWSER",
        value_name = "BROWSER"
    )]
    browser: Option<window::Choice>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon: sync loop plus the web UI on 127.0.0.1.
    Serve {
        #[arg(long, default_value_t = DEFAULT_PORT)]
        port: u16,
        #[command(flatten)]
        timing: Timing,
        /// Open the web UI window even when not started from a terminal
        /// (it opens by default when started from one on a desktop).
        #[arg(long)]
        open: bool,
    },
    /// Open the running daemon's web UI in its own browser window.
    Open,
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
    /// Like `serve` without the web UI, printing every upload.
    Watch {
        #[command(flatten)]
        timing: Timing,
    },
    /// Forget a Ring (its index and token). Local files are not touched.
    Forget { ring: String },
    /// Start `serve` at login (systemd user unit on Linux, LaunchAgent on macOS).
    Autostart {
        #[arg(value_enum, default_value = "status")]
        action: AutostartAction,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum AutostartAction {
    On,
    Off,
    Status,
}

#[derive(clap::Args)]
struct Timing {
    /// Sync at least this often (seconds).
    #[arg(long, default_value_t = 900)]
    interval: u64,
    /// Quiet time after the last file change before syncing (seconds).
    #[arg(long, default_value_t = 10)]
    debounce: u64,
}

impl Timing {
    fn durations(&self) -> (Duration, Duration) {
        (
            Duration::from_secs(self.interval.max(10)),
            Duration::from_secs(self.debounce.max(1)),
        )
    }
}

/// Where `serve` tells `open` how to reach it (`0600`, removed on exit).
#[derive(Serialize, Deserialize)]
struct WebInfo {
    url: String,
    token: String,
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

fn run(cli: Cli) -> Result<()> {
    let (data_dir, config_dir) = dirs(cli.home.as_deref())?;
    let web_info = config_dir.join("web.json");

    if let Command::Open = cli.command {
        return open_ui(&web_info, &data_dir, &cli.browser.unwrap_or_default());
    }
    if let Command::Autostart { action } = cli.command {
        return autostart_cmd(action, cli.home.as_deref());
    }

    let verbose = !matches!(cli.command, Command::Serve { .. });
    let app = App::open(&data_dir, &config_dir, verbose)?;

    match cli.command {
        Command::Open | Command::Autostart { .. } => unreachable!("handled above"),
        Command::Serve { port, timing, open } => {
            let _lock = sync_lock(&data_dir)?;
            let setup = autostart::Setup::current(cli.home.as_deref())?;
            let browser = cli.browser.unwrap_or_default();
            let open = (open || interactive_desktop()).then_some((browser, data_dir.clone()));
            serve(Arc::new(app), port, &timing, open, &web_info, setup)
        }
        Command::Pair { code, name } => pair(&app, &code, name),
        Command::Status => status(&app),
        Command::Add {
            dir,
            ring,
            ring_folder,
        } => {
            let (r, f) = app.add_folder(&dir, ring.as_deref(), ring_folder)?;
            println!(
                "[{}] {} -> {} on {}",
                f.id, f.local_dir, f.ring_folder, r.name
            );
            println!("It is picked up by a running `bring-moon serve`, or run `bring-moon sync`.");
            Ok(())
        }
        Command::Remove { id } => {
            app.moon.remove_watched_folder(id)?;
            println!("Stopped watching folder {id}.");
            Ok(())
        }
        Command::Sync { ring } => {
            let _lock = sync_lock(&data_dir)?;
            let rings = match ring {
                Some(r) => vec![app.pick_ring(Some(&r))?],
                None => app.moon.rings()?,
            };
            if rings.is_empty() {
                return Err("not paired; run `bring-moon pair <code>`".into());
            }
            let mut failed = false;
            for r in &rings {
                if let Err(e) = app.sync(r, app::Trigger::Manual) {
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
        Command::Watch { timing } => {
            let _lock = sync_lock(&data_dir)?;
            if app.moon.rings()?.is_empty() {
                return Err("not paired; run `bring-moon pair <code>`".into());
            }
            let (interval, debounce) = timing.durations();
            let (tx, rx) = mpsc::channel();
            app.run_loop(interval, debounce, tx, rx)
        }
        Command::Forget { ring } => {
            let r = app.pick_ring(Some(&ring))?;
            app.forget(&r)?;
            println!("Forgot {}.", r.name);
            Ok(())
        }
    }
}

/// `(data, config)` directories: `--home`, else the XDG directories, else
/// on macOS `~/Library/Application Support/bring-moon` for both.
fn dirs(home: Option<&Path>) -> Result<(PathBuf, PathBuf)> {
    if let Some(h) = home {
        return Ok((h.to_owned(), h.to_owned()));
    }
    let set = |var: &str| std::env::var_os(var).is_some_and(|p| Path::new(&p).is_absolute());
    if cfg!(target_os = "macos") && !set("XDG_DATA_HOME") && !set("XDG_CONFIG_HOME") {
        let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
        let d = PathBuf::from(home).join("Library/Application Support/bring-moon");
        return Ok((d.clone(), d));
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

/// Only one process may sync a database at a time (the engine serialises
/// syncs inside one process only). Held until the returned file is dropped.
fn sync_lock(data_dir: &Path) -> Result<File> {
    let f = File::create(data_dir.join("moon.lock"))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err(
            "another bring-moon is already syncing (is `bring-moon serve` running? use its web UI)"
                .into(),
        ),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

fn autostart_cmd(action: AutostartAction, home: Option<&Path>) -> Result<()> {
    let setup = autostart::Setup::current(home)?;
    let st = match action {
        AutostartAction::On => setup.enable()?,
        AutostartAction::Off => setup.disable()?,
        AutostartAction::Status => setup.state()?,
    };
    if st.enabled {
        println!("Autostart is on ({}): {}", st.manager, st.file);
        println!("It runs {} at login.", st.exe);
        if matches!(action, AutostartAction::On) {
            println!(
                "A daemon you started by hand keeps running; from the next login the {} entry starts it.",
                st.manager
            );
        }
    } else {
        println!("Autostart is off. Turn it on with `bring-moon autostart on`.");
    }
    Ok(())
}

fn serve(
    app: Arc<App>,
    port: u16,
    timing: &Timing,
    open: Option<(window::Choice, PathBuf)>,
    info_path: &Path,
    autostart: autostart::Setup,
) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("bring-moon-web")
        .enable_all()
        .build()?;
    let listener = rt
        .block_on(tokio::net::TcpListener::bind(("127.0.0.1", port)))
        .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
    let port = listener.local_addr()?.port();
    let url = format!("http://127.0.0.1:{port}");

    let token = session_token(&info_path.with_file_name("session.key"))?;
    let info = WebInfo {
        url: url.clone(),
        token: token.clone(),
    };
    tokens::write_private(info_path, &serde_json::to_vec(&info)?)?;

    let (tx, rx) = mpsc::channel();
    let web =
        Arc::new(web::Web::new(app.clone(), token, port, tx.clone()).with_autostart(autostart));
    let page_seen = web.page_seen();
    let (interval, debounce) = timing.durations();
    app.watch_rings();
    let looper = app.clone();
    std::thread::Builder::new()
        .name("bring-moon-sync".into())
        .spawn(move || {
            if let Err(e) = looper.run_loop(interval, debounce, tx, rx) {
                eprintln!("sync loop stopped: {e}");
                std::process::exit(1);
            }
        })?;

    eprintln!(
        "bring-moon: running. Open this link in your browser:\n\n    {}\n",
        login_url(&info)
    );
    eprintln!("(the browser stays signed in across restarts; Ctrl+C stops the daemon)");
    if let Some((browser, data_dir)) = open {
        // A window left open from the last run polls every second while we
        // are down; it reconnects (and reloads on a new version) by itself.
        // Only open one when no page turns up within a few seconds.
        let url = login_url(&info);
        std::thread::Builder::new()
            .name("bring-moon-window".into())
            .spawn(move || {
                let until = std::time::Instant::now() + std::time::Duration::from_millis(3500);
                while std::time::Instant::now() < until {
                    if page_seen.load(std::sync::atomic::Ordering::Relaxed) {
                        eprintln!("bring-moon: the open window reconnected; not opening another");
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                match window::open(&url, &data_dir, &browser) {
                    // The window is sized in the background while serve runs on.
                    Ok(o) => eprintln!("bring-moon: opened {}", o.what),
                    Err(e) => eprintln!("bring-moon: no window: {e}"),
                }
            })?;
    }
    let served = rt.block_on(async move {
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = axum::serve(listener, web::router(web))
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .into_future();
        tokio::pin!(server);
        tokio::select! {
            r = &mut server => return r,
            () = shutdown() => {}
        }
        let _ = stop.send(());
        // Open responses (a paused video keeps one open forever) get a few
        // seconds to finish; a second Ctrl+C does not wait at all.
        eprintln!("bring-moon: stopping (Ctrl+C again to stop now)");
        tokio::select! {
            r = &mut server => r,
            () = tokio::time::sleep(Duration::from_secs(3)) => Ok(()),
            () = shutdown() => Ok(()),
        }
    });
    // Stop a running upload at the next chunk; the engine resumes it later.
    app.moon.cancel();
    // Another `serve` (other port) may have written its own since.
    if std::fs::read(info_path)
        .ok()
        .and_then(|b| serde_json::from_slice::<WebInfo>(&b).ok())
        .is_some_and(|w| w.url == url)
    {
        let _ = std::fs::remove_file(info_path);
    }
    rt.shutdown_timeout(Duration::from_secs(2));
    served?;
    Ok(())
}

/// The web session token, kept (mode 0600) across restarts so open tabs and
/// bookmarks stay signed in. Deleting the file signs every browser out at
/// the next start.
fn session_token(path: &Path) -> Result<String> {
    if let Ok(s) = std::fs::read_to_string(path) {
        let s = s.trim();
        if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(s.to_owned());
        }
    }
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| format!("no randomness: {e}"))?;
    let token = bring_core::codec::hex_encode(&raw);
    tokens::write_private(path, token.as_bytes())?;
    Ok(token)
}

async fn shutdown() {
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = term => {}
    }
}

fn login_url(info: &WebInfo) -> String {
    format!("{}/login?t={}", info.url, info.token)
}

fn open_ui(info_path: &Path, data_dir: &Path, browser: &window::Choice) -> Result<()> {
    let bytes = std::fs::read(info_path).map_err(
        |_| "the daemon is not running; start it with `bring-moon serve` (or the systemd unit)",
    )?;
    let info: WebInfo = serde_json::from_slice(&bytes)?;
    let url = login_url(&info);
    println!("Link: {url}");
    let o = window::open(&url, data_dir, browser)?;
    println!("Opened {}", o.what);
    if let Some(p) = o.placing {
        let _ = p.join();
    }
    Ok(())
}

/// Started by hand on a desktop (not by systemd or launchd), so a window
/// can be opened.
fn interactive_desktop() -> bool {
    use std::io::IsTerminal;
    std::io::stderr().is_terminal()
        && (cfg!(target_os = "macos")
            || std::env::var_os("DISPLAY").is_some()
            || std::env::var_os("WAYLAND_DISPLAY").is_some())
}

fn pair(app: &App, code: &str, name: Option<String>) -> Result<()> {
    let code = code.trim();
    if !bring_uniffi::is_valid_pairing_code(code.to_owned()) {
        return Err("this is not a valid pairing code (typo?)".into());
    }
    let name = name.unwrap_or_else(app::hostname);
    let sas = app.moon.pair_start(code.to_owned(), name)?;
    println!("Ring:  {}", sas.ring_url);
    println!("Check: {}", sas.sas);
    println!("Approve on the Ring if it shows the same six digits…");
    let paired = loop {
        match app.moon.pair_finish(10) {
            Ok(p) => break p,
            Err(MoonError::PairingPending) => continue,
            Err(e) => {
                app.moon.pair_cancel();
                return Err(e.into());
            }
        }
    };
    app.finish_pairing(&paired)?;
    println!(
        "Paired with {} as {:?}. Next: bring-moon add <folder>",
        paired.ring.name, paired.ring.device_slug
    );
    Ok(())
}

fn status(app: &App) -> Result<()> {
    let rings = app.moon.rings()?;
    if rings.is_empty() {
        println!("Not paired. Run `bring-moon pair <code>` with the code from `bring pair`.");
        return Ok(());
    }
    let tokens = app.tokens.load()?;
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
        let q = app.moon.queued_for(r.ring_id.clone())?;
        println!("  queued: {} files, {}", q.files, human(q.bytes));
        println!(
            "  sent so far: {} files, {}",
            r.transferred_files,
            human(r.transferred_bytes)
        );
        let folders = app.moon.watched_folders_for(r.ring_id.clone())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_overrides_xdg() {
        let (d, c) = dirs(Some(Path::new("/x"))).unwrap();
        assert_eq!(d, PathBuf::from("/x"));
        assert_eq!(c, PathBuf::from("/x"));
    }

    #[test]
    fn second_syncer_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let first = sync_lock(dir.path()).unwrap();
        let err = sync_lock(dir.path()).unwrap_err().to_string();
        assert!(err.contains("already syncing"), "{err}");
        drop(first);
        sync_lock(dir.path()).unwrap();
    }
}
