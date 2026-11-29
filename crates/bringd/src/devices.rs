//! Paired devices (Moons) and their bearer tokens.
//!
//! Tokens are 32 random bytes, base64url-encoded; only `blake3(token)` is
//! stored, so a leaked database does not leak usable credentials.

use std::fs;
use std::io;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bring_core::db::DbError;
use bring_core::hash::hash_bytes;
use rusqlite::{Connection, OptionalExtension, params};

/// Seconds since the Unix epoch.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: i64,
    pub device_uuid: [u8; 16],
    pub name: String,
    pub slug: String,
    pub created_at: i64,
    pub last_seen_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

const COLS: &str = "id, device_uuid, name, slug, created_at, last_seen_at, revoked_at";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Device> {
    let uuid: Vec<u8> = r.get(1)?;
    Ok(Device {
        id: r.get(0)?,
        device_uuid: uuid.try_into().unwrap_or([0; 16]),
        name: r.get(2)?,
        slug: r.get(3)?,
        created_at: r.get(4)?,
        last_seen_at: r.get(5)?,
        revoked_at: r.get(6)?,
    })
}

/// A path-safe identifier derived from a device name: `"Pixel 8 Pro"` →
/// `"pixel-8-pro"`. Non-ASCII letters are dropped; never empty.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 32 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-').to_owned();
    if slug.is_empty() {
        "device".to_owned()
    } else {
        slug
    }
}

fn token_hash(token: &str) -> [u8; 32] {
    *hash_bytes(token.as_bytes()).as_bytes()
}

fn new_token() -> Result<String, DbError> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw)?;
    Ok(URL_SAFE_NO_PAD.encode(raw))
}

/// Registers a device (or re-pairs an existing one with the same UUID, which
/// keeps its id and slug) and returns it with a fresh bearer token.
pub fn register(
    conn: &Connection,
    device_uuid: [u8; 16],
    name: &str,
    now: i64,
) -> Result<(Device, String), DbError> {
    let token = new_token()?;
    let hash = token_hash(&token);
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM devices WHERE device_uuid = ?1",
            [&device_uuid[..]],
            |r| r.get(0),
        )
        .optional()?;
    let id = match existing {
        Some(id) => {
            conn.execute(
                "UPDATE devices SET name = ?1, token_hash = ?2, revoked_at = NULL WHERE id = ?3",
                params![name, &hash[..], id],
            )?;
            id
        }
        None => {
            let slug = unique_slug(conn, name, None)?;
            conn.execute(
                "INSERT INTO devices (device_uuid, name, slug, token_hash, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![&device_uuid[..], name, slug, &hash[..], now],
            )?;
            conn.last_insert_rowid()
        }
    };
    let device = by_id(conn, id)?.expect("device just written");
    Ok((device, token))
}

pub fn by_id(conn: &Connection, id: i64) -> Result<Option<Device>, DbError> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLS} FROM devices WHERE id = ?1"),
            [id],
            row,
        )
        .optional()?)
}

/// The non-revoked device owning `token`.
pub fn by_token(conn: &Connection, token: &str) -> Result<Option<Device>, DbError> {
    let hash = token_hash(token);
    Ok(conn
        .query_row(
            &format!("SELECT {COLS} FROM devices WHERE token_hash = ?1 AND revoked_at IS NULL"),
            [&hash[..]],
            row,
        )
        .optional()?)
}

pub fn list(conn: &Connection) -> Result<Vec<Device>, DbError> {
    let mut stmt = conn.prepare(&format!("SELECT {COLS} FROM devices ORDER BY id"))?;
    let out = stmt.query_map([], row)?.collect::<Result<_, _>>()?;
    Ok(out)
}

/// Finds a device by slug, unique hex UUID prefix (at least 4 hex chars), or
/// numeric row id.
pub fn find(conn: &Connection, key: &str) -> Result<Option<Device>, DbError> {
    if let Some(d) = conn
        .query_row(
            &format!("SELECT {COLS} FROM devices WHERE slug = ?1"),
            [key],
            row,
        )
        .optional()?
    {
        return Ok(Some(d));
    }
    let hex = key.trim().to_ascii_lowercase();
    if hex.len() >= 4 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM devices WHERE lower(hex(device_uuid)) LIKE ?1"
        ))?;
        let mut matches: Vec<Device> = stmt
            .query_map([format!("{hex}%")], row)?
            .collect::<Result<_, _>>()?;
        if matches.len() == 1 {
            return Ok(matches.pop());
        }
    }
    if let Ok(id) = key.parse::<i64>() {
        return by_id(conn, id);
    }
    Ok(None)
}

/// Validates a device display name (trimmed, 1..=64 bytes, no control chars).
pub fn validate_name(name: &str) -> Result<&str, &'static str> {
    let clean = name.trim();
    if clean.is_empty() {
        return Err("device name cannot be empty");
    }
    if clean.len() > bring_core::pairing::handshake::MAX_DEVICE_NAME {
        return Err("device name is too long (max 64 bytes)");
    }
    if clean.chars().any(char::is_control) {
        return Err("device name cannot contain control characters");
    }
    Ok(clean)
}

fn unique_slug(conn: &Connection, name: &str, exclude_id: Option<i64>) -> Result<String, DbError> {
    let base = slugify(name);
    let mut slug = base.clone();
    let mut n = 2;
    loop {
        // `external/` holds the external libraries, not a device's files.
        let taken = slug == bring_core::api::EXTERNAL_DIR
            || match exclude_id {
                Some(id) => conn
                    .query_row(
                        "SELECT 1 FROM devices WHERE slug = ?1 AND id != ?2",
                        params![&slug, id],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some(),
                None => conn
                    .query_row("SELECT 1 FROM devices WHERE slug = ?1", [&slug], |_| Ok(()))
                    .optional()?
                    .is_some(),
            };
        if !taken {
            return Ok(slug);
        }
        slug = format!("{base}-{n}");
        n += 1;
    }
}

/// Renames a paired device and updates its slug to a unique slug for the new
/// name. Existing files and watched folders are unaffected; future defaults
/// and conflict suffixes use the new slug.
pub fn rename(conn: &Connection, id: i64, name: &str) -> Result<Option<Device>, DbError> {
    if by_id(conn, id)?.is_none() {
        return Ok(None);
    }
    let slug = unique_slug(conn, name, Some(id))?;
    conn.execute(
        "UPDATE devices SET name = ?1, slug = ?2 WHERE id = ?3",
        params![name, slug, id],
    )?;
    by_id(conn, id)
}

/// Moves or merges `<root>/<old_slug>` into `<root>/<new_slug>` on disk when a
/// device is renamed. Never overwrites an existing destination file. Returns
/// `true` if anything on disk was moved.
pub fn move_device_dir(root: &Path, old_slug: &str, new_slug: &str) -> io::Result<bool> {
    if old_slug == new_slug || old_slug.is_empty() || new_slug.is_empty() {
        return Ok(false);
    }
    let src = root.join(old_slug);
    if !src.is_dir() {
        return Ok(false);
    }
    let dst = root.join(new_slug);
    if !dst.exists() {
        fs::rename(&src, &dst)?;
        return Ok(true);
    }
    if !dst.is_dir() {
        return Ok(false);
    }
    let moved = merge_dir(&src, &dst)?;
    let _ = fs::remove_dir(&src);
    Ok(moved)
}

fn merge_dir(src: &Path, dst: &Path) -> io::Result<bool> {
    fs::create_dir_all(dst)?;
    let mut moved = false;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let from = entry.path();
        let to = dst.join(&name);
        let ft = entry.file_type()?;
        if ft.is_dir() {
            if !to.exists() {
                fs::rename(&from, &to)?;
                moved = true;
            } else if to.is_dir() {
                if merge_dir(&from, &to)? {
                    moved = true;
                }
                let _ = fs::remove_dir(&from);
            }
        } else if !to.exists() {
            fs::rename(&from, &to)?;
            moved = true;
        }
    }
    Ok(moved)
}

/// Revokes a device's token. Returns `false` if it was already revoked.
pub fn revoke(conn: &Connection, id: i64, now: i64) -> Result<bool, DbError> {
    Ok(conn.execute(
        "UPDATE devices SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL",
        params![now, id],
    )? > 0)
}

/// Records activity, at most once a minute per device (avoids a write per request).
pub fn touch(conn: &Connection, id: i64, now: i64) -> Result<(), DbError> {
    conn.execute(
        "UPDATE devices SET last_seen_at = ?1
         WHERE id = ?2 AND (last_seen_at IS NULL OR last_seen_at < ?1 - 60)",
        params![now, id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bring_core::db::{Role, open_in_memory};

    #[test]
    fn slugs() {
        assert_eq!(slugify("Pixel 8 Pro"), "pixel-8-pro");
        assert_eq!(slugify("  Mój Quest 3!! "), "m-j-quest-3");
        assert_eq!(slugify("ąę"), "device");
        assert_eq!(slugify(&"x".repeat(100)).len(), 32);
    }

    #[test]
    fn register_lookup_revoke() {
        let c = open_in_memory(Role::Ring).unwrap();
        let (a, ta) = register(&c, [1; 16], "Pixel 8", 100).unwrap();
        let (b, tb) = register(&c, [2; 16], "Pixel 8", 100).unwrap();
        assert_eq!((a.slug.as_str(), b.slug.as_str()), ("pixel-8", "pixel-8-2"));
        assert_eq!(ta.len(), 43);
        assert_ne!(ta, tb);
        assert_eq!(by_token(&c, &ta).unwrap().unwrap().id, a.id);
        assert_eq!(by_token(&c, "nope").unwrap(), None);

        assert!(revoke(&c, a.id, 200).unwrap());
        assert!(!revoke(&c, a.id, 201).unwrap());
        assert_eq!(by_token(&c, &ta).unwrap(), None);

        // Re-pairing the same phone keeps id/slug, issues a new token.
        let (a2, ta2) = register(&c, [1; 16], "Pixel 8 (new)", 300).unwrap();
        assert_eq!((a2.id, a2.slug.as_str()), (a.id, "pixel-8"));
        assert_eq!(a2.revoked_at, None);
        assert_eq!(by_token(&c, &ta).unwrap(), None, "old token stays dead");
        assert_eq!(by_token(&c, &ta2).unwrap().unwrap().id, a.id);
        assert_eq!(find(&c, "pixel-8-2").unwrap().unwrap().id, b.id);
        assert_eq!(find(&c, &b.id.to_string()).unwrap().unwrap().id, b.id);
    }

    #[test]
    fn touch_is_throttled() {
        let c = open_in_memory(Role::Ring).unwrap();
        let (d, _) = register(&c, [1; 16], "p", 0).unwrap();
        touch(&c, d.id, 1000).unwrap();
        touch(&c, d.id, 1030).unwrap();
        assert_eq!(by_id(&c, d.id).unwrap().unwrap().last_seen_at, Some(1000));
        touch(&c, d.id, 1061).unwrap();
        assert_eq!(by_id(&c, d.id).unwrap().unwrap().last_seen_at, Some(1061));
    }

    #[test]
    fn rename_updates_name_and_keeps_slug_unique() {
        let c = open_in_memory(Role::Ring).unwrap();
        let (a, _) = register(&c, [1; 16], "SM-S918B", 100).unwrap();
        let (b, _) = register(&c, [2; 16], "SM-S918B", 100).unwrap();
        assert_eq!(
            (a.slug.as_str(), b.slug.as_str()),
            ("sm-s918b", "sm-s918b-2")
        );

        // Renaming to the same slug (different case) keeps our own slug.
        let a = rename(&c, a.id, "sm-s918b").unwrap().unwrap();
        assert_eq!(a.slug, "sm-s918b");

        // Renaming to a distinct name updates both name and slug.
        let b = rename(&c, b.id, "S23 Work").unwrap().unwrap();
        assert_eq!((b.name.as_str(), b.slug.as_str()), ("S23 Work", "s23-work"));

        // Colliding with another device's slug appends a numeric suffix.
        let a = rename(&c, a.id, "S23 Work").unwrap().unwrap();
        assert_eq!(a.slug, "s23-work-2");

        // Lookup works by 8-char hex UUID prefix too.
        let short = bring_core::codec::hex_encode(&b.device_uuid)[..8].to_owned();
        assert_eq!(find(&c, &short).unwrap().unwrap().id, b.id);

        assert!(validate_name("   ").is_err());
        assert!(validate_name("bad\nname").is_err());
        assert!(validate_name(&"a".repeat(65)).is_err());
        assert_eq!(validate_name("  My Phone  "), Ok("My Phone"));
    }

    #[test]
    fn move_device_dir_renames_and_merges_without_overwriting() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // Simple atomic rename when destination doesn't exist.
        fs::create_dir_all(root.join("old/Download")).unwrap();
        fs::write(root.join("old/Download/a.txt"), b"a").unwrap();
        assert!(move_device_dir(root, "old", "new").unwrap());
        assert!(!root.join("old").exists());
        assert_eq!(fs::read(root.join("new/Download/a.txt")).unwrap(), b"a");

        // Merge when both exist: moves non-clashing files, never overwrites existing.
        fs::create_dir_all(root.join("legacy/Download")).unwrap();
        fs::write(root.join("legacy/Download/a.txt"), b"old-a").unwrap();
        fs::write(root.join("legacy/Download/b.txt"), b"b").unwrap();
        assert!(move_device_dir(root, "legacy", "new").unwrap());
        assert_eq!(fs::read(root.join("new/Download/a.txt")).unwrap(), b"a");
        assert_eq!(fs::read(root.join("new/Download/b.txt")).unwrap(), b"b");
        assert!(root.join("legacy/Download/a.txt").exists());
    }
}
