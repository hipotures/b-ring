//! The web UI in its own browser window.
//!
//! An everyday browser profile (hundreds of tabs, extensions) can make video
//! starts take seconds, while the same browser with a clean profile starts
//! them in under 100 ms. So `serve --open` and `open` start an installed
//! browser on a profile of its own under the data directory: an app window
//! without tabs or address bar (Chromium family, and Firefox with its bars
//! hidden by a userChrome.css). The profile is kept, so the sign-in cookie and the UI settings
//! in `localStorage` (theme, layout, filters) survive restarts.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Window class / Wayland app id of the bring-moon window.
pub const APP_ID: &str = "bring-moon";

/// First window size; afterwards the browser remembers what the user chose.
const WIDTH: u32 = 1400;
const HEIGHT: u32 = 900;

/// The browsers `--browser` can name, with where they are looked for.
const BROWSERS: &[(&str, Kind, &[&str])] = &[
    (
        "firefox",
        Kind::Firefox,
        &[
            "firefox",
            "firefox-esr",
            "/Applications/Firefox.app/Contents/MacOS/firefox",
        ],
    ),
    (
        "chrome",
        Kind::Chromium,
        &[
            "google-chrome-stable",
            "google-chrome",
            "/opt/google/chrome/chrome",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ],
    ),
    (
        "chromium",
        Kind::Chromium,
        &[
            "chromium",
            "chromium-browser",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ],
    ),
    (
        "brave",
        Kind::Chromium,
        &[
            "brave-browser",
            "brave",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        ],
    ),
    (
        "edge",
        Kind::Chromium,
        &[
            "microsoft-edge-stable",
            "microsoft-edge",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ],
    ),
    (
        "vivaldi",
        Kind::Chromium,
        &[
            "vivaldi-stable",
            "vivaldi",
            "/Applications/Vivaldi.app/Contents/MacOS/Vivaldi",
        ],
    ),
];

/// Names accepted by `--browser` besides a program path.
pub const NAMES: &str = "firefox (default), chrome, chromium, brave, edge, vivaldi, default (the desktop's default browser, your own profile), none (only print the link)";

/// Which browser `--browser` asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// One of [`BROWSERS`] by name; Firefox when not given.
    Named(&'static str),
    /// The desktop's default browser with the user's own profile.
    Default,
    /// Do not open anything; `serve` only prints the link.
    None,
    /// This program, treated as Chromium unless its name says Firefox.
    Path(PathBuf),
}

impl Default for Choice {
    fn default() -> Self {
        Self::Named("firefox")
    }
}

impl std::str::FromStr for Choice {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let alias = match s.to_lowercase().as_str() {
            "google-chrome" => "chrome".to_owned(),
            "msedge" | "microsoft-edge" => "edge".to_owned(),
            other => other.to_owned(),
        };
        if let Some((n, _, _)) = BROWSERS.iter().find(|(n, _, _)| *n == alias) {
            return Ok(Self::Named(n));
        }
        Ok(match alias.as_str() {
            "default" => Self::Default,
            "none" | "no" | "off" => Self::None,
            _ if s.contains('/') => Self::Path(PathBuf::from(s)),
            _ => return Err(format!("unknown browser {s:?}; use {NAMES}, or a path")),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Chromium,
    Firefox,
}

fn which(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_owned());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|c| c.is_file())
}

fn kind_of(p: &Path) -> Kind {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name.contains("firefox") || name.contains("librewolf") || name.contains("waterfox") {
        Kind::Firefox
    } else {
        Kind::Chromium
    }
}

/// The program for `choice`, its kind, and the profile folder name.
fn pick(choice: &Choice) -> Result<(PathBuf, Kind, String), String> {
    match choice {
        Choice::Named(name) => {
            let (_, kind, paths) = BROWSERS.iter().find(|(n, _, _)| n == name).expect("known");
            paths
                .iter()
                .find_map(|p| which(p))
                .map(|p| (p, *kind, format!("browser-{name}")))
                .ok_or_else(|| {
                    let found: Vec<&str> = BROWSERS
                        .iter()
                        .filter(|(_, _, ps)| ps.iter().any(|p| which(p).is_some()))
                        .map(|(n, _, _)| *n)
                        .collect();
                    format!(
                        "{name} is not installed (found: {}); pick another with --browser",
                        if found.is_empty() {
                            "none".to_owned()
                        } else {
                            found.join(", ")
                        }
                    )
                })
        }
        Choice::Path(p) => {
            let bin =
                which(&p.to_string_lossy()).ok_or_else(|| format!("{} not found", p.display()))?;
            let kind = kind_of(&bin);
            Ok((bin, kind, "browser-custom".into()))
        }
        Choice::Default | Choice::None => unreachable!("no own window"),
    }
}

/// Command-line arguments for `kind` on `profile`. `first` is true when the
/// profile does not exist yet (then the window gets its first size).
fn args(kind: Kind, url: &str, profile: &Path, first: bool) -> Vec<String> {
    let profile = profile.to_string_lossy().into_owned();
    match kind {
        Kind::Chromium => {
            let mut a = vec![
                format!("--user-data-dir={profile}"),
                format!("--app={url}"),
                "--no-first-run".into(),
                "--no-default-browser-check".into(),
                format!("--class={APP_ID}"),
            ];
            if first {
                a.push(format!("--window-size={WIDTH},{HEIGHT}"));
            }
            a
        }
        // Firefox keeps one instance per profile: a second `open` adds a
        // window to the bring-moon instance and never touches the user's
        // everyday Firefox, which runs on another profile.
        // `--name` gives the window its own class / Wayland app id
        // ("bring-moon"), so window managers can size or float it apart
        // from the everyday Firefox.
        Kind::Firefox => vec![
            "--name".into(),
            APP_ID.into(),
            "--profile".into(),
            profile,
            "--new-window".into(),
            url.into(),
        ],
    }
}

/// Firefox settings for the bring-moon profile: no welcome pages, no
/// default-browser question, and the last window size kept.
const USER_JS: &str = r#"user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("startup.homepage_welcome_url", "");
user_pref("datareporting.policy.dataSubmissionPolicyBypassNotification", true);
user_pref("trailhead.firstrun.didSeeAboutWelcome", true);
user_pref("browser.tabs.warnOnClose", false);
user_pref("browser.warnOnQuitShortcut", false);
user_pref("browser.warnOnQuit", false);
user_pref("browser.startup.page", 0);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("toolkit.legacyUserProfileCustomizations.stylesheets", true);
user_pref("browser.tabs.inTitlebar", 0);
user_pref("browser.link.open_newwindow", 2);
user_pref("browser.toolbars.bookmarks.visibility", "never");
"#;

/// Firefox has no app-window mode: hide the tab strip and the address and
/// bookmark bars instead (the window keeps the system title bar; Alt+←/→
/// and F5 still go back, forward and reload). Links that would open a tab
/// open a new window (see `USER_JS`).
const USER_CHROME: &str =
    "#TabsToolbar, #nav-bar, #PersonalToolbar, #titlebar { visibility: collapse !important; }\n";

/// Firefox has no window-size flag for normal windows; its saved window
/// state is seeded instead (only for a new profile).
fn firefox_size() -> String {
    format!(
        r#"{{"chrome://browser/content/browser.xhtml":{{"main-window":{{"width":"{WIDTH}","height":"{HEIGHT}","screenX":"80","screenY":"60","sizemode":"normal"}}}}}}"#
    )
}

/// Opens `url` as `choice` says: a window of the named browser on its own
/// profile under `data_dir`, the default browser, or nothing. Returns what
/// was started, for the log.
pub fn open(url: &str, data_dir: &Path, choice: &Choice) -> Result<Opened, String> {
    let plain = |what: &str| Opened {
        what: what.into(),
        placing: None,
    };
    match choice {
        Choice::None => return Ok(plain("nothing (--browser none)")),
        Choice::Default => {
            return default_browser(url).map(|()| plain("the default browser"));
        }
        _ => {}
    }
    let (bin, kind, dir) = pick(choice)?;
    let profile = data_dir.join(dir);
    let first = !profile.exists();
    std::fs::create_dir_all(&profile).map_err(|e| format!("{}: {e}", profile.display()))?;
    if kind == Kind::Firefox {
        let _ = std::fs::write(profile.join("user.js"), USER_JS);
        let chrome = profile.join("chrome");
        let _ = std::fs::create_dir_all(&chrome);
        let _ = std::fs::write(chrome.join("userChrome.css"), USER_CHROME);
        if first {
            let _ = std::fs::write(profile.join("xulstore.json"), firefox_size());
        }
        forget_session(&profile);
    }
    let before = niri::windows();
    // Already open (niri can tell): bring that window forward instead of a
    // second one, which the same Ctrl+Q would close together anyway.
    if let Some(id) = niri::existing() {
        niri::focus(id);
        return Ok(Opened {
            what: "the bring-moon window that was already open".into(),
            placing: None,
        });
    }
    spawn(Command::new(&bin).args(args(kind, url, &profile, first)))
        .map_err(|e| format!("{}: {e}", bin.display()))?;
    Ok(Opened {
        what: format!(
            "{} with its own profile in {}",
            bin.display(),
            profile.display()
        ),
        placing: before.map(|b| std::thread::spawn(move || niri::place(&b))),
    })
}

/// What [`open`] started; `placing` sizes the window in the background (on
/// niri), join it before exiting.
pub struct Opened {
    pub what: String,
    pub placing: Option<std::thread::JoinHandle<()>>,
}

/// niri (a scrolling tiling Wayland compositor) sizes windows itself and
/// ignores what the browser asks for: the new window is found over niri's
/// IPC and made a floating 1400x900 window in the middle of the screen.
mod niri {
    use super::{APP_ID, HEIGHT, WIDTH};
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[derive(serde::Deserialize)]
    struct Window {
        id: u64,
        app_id: Option<String>,
    }

    #[derive(serde::Deserialize)]
    struct Logical {
        width: u32,
        height: u32,
    }
    #[derive(serde::Deserialize)]
    struct Output {
        logical: Option<Logical>,
    }

    /// Logical size of the focused screen (where the window opens).
    fn output_size() -> Option<(u32, u32)> {
        let out = Command::new("niri")
            .args(["msg", "--json", "focused-output"])
            .output()
            .ok()?;
        let o: Output = serde_json::from_slice(&out.stdout).ok()?;
        o.logical.map(|l| (l.width, l.height))
    }

    fn list() -> Option<Vec<Window>> {
        let out = Command::new("niri")
            .args(["msg", "--json", "windows"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        serde_json::from_slice(&out.stdout).ok()
    }

    /// Ids of the windows open now, when running under niri.
    pub fn windows() -> Option<Vec<u64>> {
        std::env::var_os("NIRI_SOCKET")?;
        Some(list()?.into_iter().map(|w| w.id).collect())
    }

    /// The bring-moon window that is open now, if any.
    pub fn existing() -> Option<u64> {
        std::env::var_os("NIRI_SOCKET")?;
        list()?
            .into_iter()
            .find(|w| w.app_id.as_deref().is_some_and(ours))
            .map(|w| w.id)
    }

    pub fn focus(id: u64) {
        let _ = Command::new("niri")
            .args(["msg", "action", "focus-window", "--id", &id.to_string()])
            .output();
    }

    /// The bring-moon window: our app id (Firefox), or a Chromium app
    /// window, whose id Chromium derives from the page address.
    pub(super) fn ours(app_id: &str) -> bool {
        app_id == APP_ID || (app_id.starts_with("chrome-") && app_id.contains("127.0.0.1"))
    }

    /// Waits up to 20 s for a new bring-moon window, then floats, sizes and
    /// centres it. A window that already existed (a second `open` while one
    /// is up) is left as the user arranged it.
    pub fn place(before: &[u64]) {
        let until = Instant::now() + Duration::from_secs(20);
        let id = loop {
            if let Some(w) = list().and_then(|ws| {
                ws.into_iter()
                    .find(|w| !before.contains(&w.id) && w.app_id.as_deref().is_some_and(ours))
            }) {
                break w.id;
            }
            if Instant::now() > until {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let id = id.to_string();
        let (w, h) = (WIDTH.to_string(), HEIGHT.to_string());
        let mut actions = vec![
            vec![
                "move-window-to-floating".to_owned(),
                "--id".into(),
                id.clone(),
            ],
            vec!["set-window-width".into(), "--id".into(), id.clone(), w],
            vec!["set-window-height".into(), "--id".into(), id.clone(), h],
        ];
        // Middle of the screen; niri's center-window centres columns, not
        // floating windows.
        if let Some((sw, sh)) = output_size() {
            let x = sw.saturating_sub(WIDTH) / 2;
            let y = sh.saturating_sub(HEIGHT) / 2;
            actions.push(vec![
                "move-floating-window".into(),
                "--id".into(),
                id.clone(),
                "-x".into(),
                x.to_string(),
                "-y".into(),
                y.to_string(),
            ]);
        }
        for action in actions {
            let ok = Command::new("niri")
                .args(["msg", "action"])
                .args(&action)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if !ok {
                eprintln!("bring-moon: niri msg action {} failed", action.join(" "));
            }
        }
    }
}

/// Before Firefox starts on the profile, drop its saved session: each start
/// opens just the bring-moon page, without "Open previous tabs?". Left
/// alone while that Firefox runs (on Linux its `lock` link exists then; on
/// macOS that cannot be told from the files, so nothing is removed there).
fn forget_session(profile: &Path) {
    if cfg!(target_os = "macos") || std::fs::symlink_metadata(profile.join("lock")).is_ok() {
        return;
    }
    for f in ["sessionstore.jsonlz4", "sessionCheckpoints.json"] {
        let _ = std::fs::remove_file(profile.join(f));
    }
    let _ = std::fs::remove_dir_all(profile.join("sessionstore-backups"));
}

fn default_browser(url: &str) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    spawn(Command::new(opener).arg(url)).map_err(|e| format!("{opener}: {e}"))
}

/// Starts the browser detached: its own process group, so Ctrl+C on
/// `serve` does not close the window, and no output in the daemon log.
fn spawn(cmd: &mut Command) -> std::io::Result<()> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_app_window_sized_only_first_time() {
        let p = Path::new("/d/browser");
        let a = args(Kind::Chromium, "http://x/login?t=1", p, true);
        assert!(a.contains(&"--app=http://x/login?t=1".to_owned()));
        assert!(a.contains(&"--user-data-dir=/d/browser".to_owned()));
        assert!(a.iter().any(|s| s.starts_with("--window-size=")));
        let a = args(Kind::Chromium, "http://x/", p, false);
        assert!(!a.iter().any(|s| s.starts_with("--window-size=")));
    }

    #[test]
    fn firefox_own_profile_url_last() {
        let a = args(Kind::Firefox, "http://x/", Path::new("/d/ff"), true);
        assert_eq!(
            a,
            [
                "--name",
                "bring-moon",
                "--profile",
                "/d/ff",
                "--new-window",
                "http://x/"
            ]
        );
        let v: serde_json::Value = serde_json::from_str(&firefox_size()).unwrap();
        assert_eq!(
            v["chrome://browser/content/browser.xhtml"]["main-window"]["width"],
            "1400"
        );
    }

    #[test]
    fn niri_finds_our_window() {
        assert!(niri::ours("bring-moon"));
        assert!(niri::ours("chrome-127.0.0.1__-Default"));
        assert!(!niri::ours("firefox"));
        assert!(!niri::ours("chrome-example.com__-Default"));
    }

    #[test]
    fn choice_parses() {
        assert_eq!(Choice::default(), Choice::Named("firefox"));
        assert_eq!("Chrome".parse::<Choice>().unwrap(), Choice::Named("chrome"));
        assert_eq!(
            "google-chrome".parse::<Choice>().unwrap(),
            Choice::Named("chrome")
        );
        assert_eq!("brave".parse::<Choice>().unwrap(), Choice::Named("brave"));
        assert_eq!("default".parse::<Choice>().unwrap(), Choice::Default);
        assert_eq!("none".parse::<Choice>().unwrap(), Choice::None);
        assert_eq!(
            "/opt/x/chrome".parse::<Choice>().unwrap(),
            Choice::Path("/opt/x/chrome".into())
        );
        assert!("opera".parse::<Choice>().is_err());
        assert_eq!(kind_of(Path::new("/usr/bin/firefox-esr")), Kind::Firefox);
        assert_eq!(kind_of(Path::new("/usr/bin/brave")), Kind::Chromium);
    }
}
