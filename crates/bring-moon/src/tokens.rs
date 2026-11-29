//! Device tokens on disk: the Linux stand-in for the Android Keystore.
//!
//! One JSON object `{ "<ring_id hex>": "<token>" }` in a `0600` file inside a
//! `0700` directory. The engine never stores tokens itself (see
//! `bring-uniffi`), so they are handed over with `Moon::set_ring_token` on
//! every start.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub struct TokenFile {
    path: PathBuf,
}

impl TokenFile {
    /// `dir` is created `0700` if missing.
    pub fn new(dir: &Path) -> io::Result<Self> {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        Ok(Self {
            path: dir.join("tokens.json"),
        })
    }

    pub fn load(&self) -> io::Result<BTreeMap<String, String>> {
        match fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e),
        }
    }

    pub fn set(&self, ring_id: &str, token: &str) -> io::Result<()> {
        let mut all = self.load()?;
        all.insert(ring_id.to_owned(), token.to_owned());
        self.save(&all)
    }

    pub fn remove(&self, ring_id: &str) -> io::Result<()> {
        let mut all = self.load()?;
        if all.remove(ring_id).is_some() {
            self.save(&all)?;
        }
        Ok(())
    }

    fn save(&self, all: &BTreeMap<String, String>) -> io::Result<()> {
        write_private(
            &self.path,
            &serde_json::to_vec_pretty(all).map_err(io::Error::other)?,
        )
    }
}

/// Writes a `0600` temp file next to `path` and renames it over `path`.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    // `mode` only applies on creation; tighten a leftover temp file too.
    f.set_permissions(Permissions::from_mode(0o600))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_private_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("cfg");
        let t = TokenFile::new(&cfg).unwrap();
        assert!(t.load().unwrap().is_empty());
        t.set("aa", "tok1").unwrap();
        t.set("bb", "tok2").unwrap();
        t.remove("aa").unwrap();
        let all = t.load().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all["bb"], "tok2");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&cfg), 0o700);
        assert_eq!(mode(&cfg.join("tokens.json")), 0o600);
    }
}
