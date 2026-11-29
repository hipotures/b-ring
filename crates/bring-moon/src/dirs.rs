//! Folder browser for the web UI.
//!
//! A browser never reveals the full path of a folder the user picks, and the
//! engine needs exactly that, so the daemon lists directories itself (like
//! the Android `FolderPicker`). Only directories are listed: no file names,
//! no dot-folders, no symlinks (the shared scanner skips symlinks anyway).

use std::path::{Path, PathBuf};

use serde::Serialize;

/// At most this many subfolders per listing.
const MAX_DIRS: usize = 2000;

#[derive(Debug, Serialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct Listing {
    pub path: String,
    pub parent: Option<String>,
    pub dirs: Vec<DirEntry>,
    /// More subfolders than [`MAX_DIRS`] exist.
    pub truncated: bool,
}

/// A shortcut such as "Pictures" (the user's own XDG folder names on Linux).
#[derive(Debug, Serialize)]
pub struct Place {
    pub label: String,
    pub path: String,
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn utf8(p: &Path) -> Result<String, String> {
    p.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{} is not valid UTF-8", p.display()))
}

/// Subfolders of `path` (the home folder when `None`).
pub fn list(path: Option<&str>) -> Result<Listing, String> {
    let dir = match path.filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => home().ok_or("HOME is not set")?,
    };
    if !dir.is_absolute() {
        return Err("the path must be absolute".into());
    }
    let dir = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}{}", dir.display(), access_hint(&e)))?;
    let rd = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}{}", dir.display(), access_hint(&e)))?;
    let mut dirs = Vec::new();
    let mut truncated = false;
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if dirs.len() == MAX_DIRS {
            truncated = true;
            break;
        }
        dirs.push(DirEntry {
            path: utf8(&entry.path())?,
            name,
        });
    }
    dirs.sort_by_key(|d| d.name.to_lowercase());
    Ok(Listing {
        parent: dir.parent().map(utf8).transpose()?,
        path: utf8(&dir)?,
        dirs,
        truncated,
    })
}

/// macOS asks before an app may read Desktop, Documents, Downloads and
/// removable volumes; a daemon cannot show that prompt, so access is simply
/// denied. Says where to grant it.
pub fn access_hint(e: &std::io::Error) -> &'static str {
    if cfg!(target_os = "macos") && e.kind() == std::io::ErrorKind::PermissionDenied {
        " (macOS blocks this folder: allow bring-moon in System Settings → Privacy & Security → Files and Folders, or Full Disk Access)"
    } else {
        ""
    }
}

/// Home plus the standard user folders that exist.
pub fn places() -> Vec<Place> {
    let Some(home) = home() else {
        return Vec::new();
    };
    let xdg = std::fs::read_to_string(
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("user-dirs.dirs"),
    )
    .unwrap_or_default();
    let mut out = vec![Place {
        label: "Home".into(),
        path: home.to_string_lossy().into_owned(),
    }];
    let wanted = [
        ("PICTURES", "Pictures", "Pictures"),
        ("DOCUMENTS", "Documents", "Documents"),
        ("DOWNLOAD", "Downloads", "Downloads"),
        (
            "VIDEOS",
            "Videos",
            if cfg!(target_os = "macos") {
                "Movies"
            } else {
                "Videos"
            },
        ),
        ("MUSIC", "Music", "Music"),
        ("DESKTOP", "Desktop", "Desktop"),
    ];
    for (key, label, fallback) in wanted {
        let path = xdg_dir(&xdg, key, &home).unwrap_or_else(|| home.join(fallback));
        if path != home && path.is_dir() {
            out.push(Place {
                label: label.into(),
                path: path.to_string_lossy().into_owned(),
            });
        }
    }
    out
}

/// `XDG_<key>_DIR="$HOME/…"` from `user-dirs.dirs`.
fn xdg_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let prefix = format!("XDG_{key}_DIR=");
    let line = text.lines().find(|l| l.trim_start().starts_with(&prefix))?;
    let value = line.trim_start()[prefix.len()..].trim().trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_only_visible_real_subfolders_sorted() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        for n in ["b", "A", ".hidden"] {
            std::fs::create_dir(root.join(n)).unwrap();
        }
        std::fs::write(root.join("file.txt"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("b"), root.join("link")).unwrap();
        let l = list(Some(root.to_str().unwrap())).unwrap();
        let names: Vec<_> = l.dirs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["A", "b"]);
        assert!(l.parent.is_some());
        assert!(!l.truncated);
        assert!(list(Some("relative/path")).is_err());
        assert!(list(Some(root.join("missing").to_str().unwrap())).is_err());
    }

    #[test]
    fn reads_localised_xdg_names() {
        let home = Path::new("/home/u");
        let text = "# comment\nXDG_PICTURES_DIR=\"$HOME/Obrazy\"\nXDG_MUSIC_DIR=\"/data/muzyka\"\n";
        assert_eq!(
            xdg_dir(text, "PICTURES", home),
            Some(PathBuf::from("/home/u/Obrazy"))
        );
        assert_eq!(
            xdg_dir(text, "MUSIC", home),
            Some(PathBuf::from("/data/muzyka"))
        );
        assert_eq!(xdg_dir(text, "VIDEOS", home), None);
    }
}
