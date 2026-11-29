//! Start `bring-moon serve` at login.
//!
//! Linux: a systemd *user* unit, `$XDG_CONFIG_HOME/systemd/user/bring-moon.service`,
//! enabled the way `systemctl --user enable` does it (a symlink in
//! `default.target.wants/`), so it works and can be checked without talking
//! to systemd; a `daemon-reload` is attempted afterwards.
//! macOS: a LaunchAgent, `~/Library/LaunchAgents/io.github.hipotures.bring-moon.plist`,
//! which launchd loads at the next login.
//!
//! Turning it on never starts a second daemon next to the running one: the
//! unit/agent takes over from the next login. Both platforms' files are
//! generated on every platform (only the paths differ), so tests cover both.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::app::Result;

const UNIT: &str = "bring-moon.service";
const LABEL: &str = "io.github.hipotures.bring-moon";

/// What the autostart entry runs: this binary, with the same `--home`.
#[derive(Clone, Debug)]
pub struct Setup {
    pub exe: PathBuf,
    pub home: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct State {
    pub enabled: bool,
    /// "systemd" or "launchd".
    pub manager: &'static str,
    /// The unit or agent file.
    pub file: String,
    /// The binary it starts.
    pub exe: String,
}

impl Setup {
    /// This process's binary (resolved) and its `--home`.
    pub fn current(home: Option<&Path>) -> Result<Self> {
        let exe = std::env::current_exe()?;
        let exe = exe.canonicalize().unwrap_or(exe);
        let home = home.map(|h| h.canonicalize().unwrap_or_else(|_| h.to_owned()));
        Ok(Self { exe, home })
    }

    fn args(&self) -> Vec<String> {
        let mut a = vec![self.exe.to_string_lossy().into_owned()];
        if let Some(h) = &self.home {
            a.push("--home".into());
            a.push(h.to_string_lossy().into_owned());
        }
        a.push("serve".into());
        a
    }

    pub fn state(&self) -> Result<State> {
        let file = entry_file()?;
        let enabled = if macos() {
            file.exists()
        } else {
            wants_link()?.symlink_metadata().is_ok() && file.exists()
        };
        Ok(State {
            enabled,
            manager: if macos() { "launchd" } else { "systemd" },
            file: file.to_string_lossy().into_owned(),
            exe: self.exe.to_string_lossy().into_owned(),
        })
    }

    pub fn enable(&self) -> Result<State> {
        let file = entry_file()?;
        std::fs::create_dir_all(file.parent().expect("entry file has a parent"))?;
        if macos() {
            std::fs::write(&file, plist(&self.args(), &log_file()?))?;
        } else {
            std::fs::write(&file, unit(&self.args()))?;
            let link = wants_link()?;
            std::fs::create_dir_all(link.parent().expect("wants link has a parent"))?;
            if link.symlink_metadata().is_err() {
                std::os::unix::fs::symlink(format!("../{UNIT}"), &link)?;
            }
            daemon_reload();
        }
        self.state()
    }

    pub fn disable(&self) -> Result<State> {
        let file = entry_file()?;
        if macos() {
            // Unloads it if launchd has it loaded; a running daemon started
            // by hand is not affected (it has no launchd job).
            if let Some(uid) = uid() {
                let _ = std::process::Command::new("launchctl")
                    .args(["bootout", &format!("gui/{uid}/{LABEL}")])
                    .output();
            }
            remove(&file)?;
        } else {
            // The running service (if any) keeps running until logout.
            remove(&wants_link()?)?;
            remove(&file)?;
            daemon_reload();
        }
        self.state()
    }
}

fn macos() -> bool {
    cfg!(target_os = "macos")
}

fn home_dir() -> Result<PathBuf> {
    Ok(crate::dirs::home().ok_or("HOME is not set")?)
}

fn entry_file() -> Result<PathBuf> {
    if macos() {
        Ok(home_dir()?
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")))
    } else {
        Ok(systemd_user_dir()?.join(UNIT))
    }
}

fn wants_link() -> Result<PathBuf> {
    Ok(systemd_user_dir()?.join("default.target.wants").join(UNIT))
}

fn systemd_user_dir() -> Result<PathBuf> {
    let config = match std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        _ => home_dir()?.join(".config"),
    };
    Ok(config.join("systemd/user"))
}

fn log_file() -> Result<PathBuf> {
    Ok(home_dir()?.join("Library/Logs/bring-moon.log"))
}

fn remove(p: &Path) -> Result<()> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

fn daemon_reload() {
    let _ = std::process::Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

fn uid() -> Option<String> {
    let out = std::process::Command::new("id").arg("-u").output().ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!s.is_empty()).then_some(s)
}

/// systemd unit. `ExecStart` words are double-quoted, with `\`, `"` and `%`
/// escaped, so paths with spaces work.
fn unit(args: &[String]) -> String {
    let exec = args
        .iter()
        .map(|a| {
            let a = a
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('%', "%%");
            format!("\"{a}\"")
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "# Written by `bring-moon autostart on`; `bring-moon autostart off` removes it.
[Unit]
Description=B-Ring desktop Moon (uploads watched folders, web UI on 127.0.0.1)
After=network-online.target

[Service]
Type=simple
ExecStart={exec}
Restart=on-failure
RestartSec=30
NoNewPrivileges=yes
LockPersonality=yes
RestrictRealtime=yes

[Install]
WantedBy=default.target
"
    )
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// launchd agent: started at login, restarted if it crashes (not after a
/// clean exit), output to `~/Library/Logs/bring-moon.log`.
fn plist(args: &[String], log: &Path) -> String {
    let args = args
        .iter()
        .map(|a| format!("    <string>{}</string>\n", xml(a)))
        .collect::<String>();
    let log = xml(&log.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Written by `bring-moon autostart on`; `bring-moon autostart off` removes it. -->
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
{args}  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ThrottleInterval</key>
  <integer>30</integer>
  <key>ProcessType</key>
  <string>Background</string>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> Vec<String> {
        Setup {
            exe: "/opt/my apps/bring-moon".into(),
            home: Some("/data/50%/moon".into()),
        }
        .args()
    }

    #[test]
    fn unit_quotes_paths() {
        let u = unit(&args());
        assert!(
            u.contains(r#"ExecStart="/opt/my apps/bring-moon" "--home" "/data/50%%/moon" "serve""#)
        );
        assert!(u.contains("WantedBy=default.target"));
    }

    #[test]
    fn plist_escapes_and_lists_args() {
        let p = plist(
            &["/Apps/a&b/bring-moon".into(), "serve".into()],
            Path::new("/Users/x/Library/Logs/bring-moon.log"),
        );
        assert!(p.contains("<string>/Apps/a&amp;b/bring-moon</string>"));
        assert!(p.contains("<string>serve</string>"));
        assert!(p.contains(&format!("<string>{LABEL}</string>")));
        assert!(p.contains("<key>RunAtLoad</key>\n  <true/>"));
    }

    #[test]
    fn no_home_means_plain_serve() {
        let a = Setup {
            exe: "/usr/bin/bring-moon".into(),
            home: None,
        }
        .args();
        assert_eq!(a, ["/usr/bin/bring-moon", "serve"]);
    }
}
