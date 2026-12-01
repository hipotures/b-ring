//! Metadata patches applied to files (`bring_core::patch`): `description`
//! and `title` go to `file_notes`, each `subject` becomes a tag. The file's
//! bytes are never touched, so its hash, dedup and offload stay as they are.
//! Every patch, applied or turned down, is kept in `meta_patches`.

use std::path::Path;

use bring_core::api::MetaPatchResponse;
use bring_core::db::{self, DbError};
use bring_core::patch::{self, PatchField};
use rusqlite::{Connection, OptionalExtension, params};
use tracing::{info, warn};

use crate::store::Db;
use crate::tags;

#[derive(Debug, thiserror::Error)]
pub enum NoteError {
    #[error("no such file")]
    NotFound,
    #[error("the file came from another device")]
    NotYours,
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Db(#[from] DbError),
}

impl From<rusqlite::Error> for NoteError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.into())
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn record(
    c: &Connection,
    file_id: Option<i64>,
    path: &str,
    device: Option<i64>,
    producer: Option<&str>,
    fields: &[PatchField],
    outcome: &str,
) -> Result<(), DbError> {
    let json = serde_json::to_string(fields).unwrap_or_default();
    c.execute(
        "INSERT INTO meta_patches (file_id, path, device_id, producer, fields, outcome, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![file_id, path, device, producer, json, outcome, now()],
    )?;
    Ok(())
}

/// Applies `fields` to file `file_id`. With `device`, only to a file that
/// device uploaded. The file gets a new seq, so every Moon sees the change.
pub fn apply(
    c: &mut Connection,
    file_id: i64,
    device: Option<i64>,
    producer: Option<&str>,
    fields: &[PatchField],
) -> Result<MetaPatchResponse, NoteError> {
    let producer = producer.map(|p| p.chars().take(200).collect::<String>());
    let producer = producer.as_deref();
    let row: Option<(String, bool, Option<i64>)> = c
        .query_row(
            "SELECT path, deleted, origin_device_id FROM files WHERE id = ?1",
            [file_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let refuse =
        |c: &Connection, path: &str, e: NoteError| -> Result<MetaPatchResponse, NoteError> {
            record(
                c,
                Some(file_id),
                path,
                device,
                producer,
                fields,
                &e.to_string(),
            )?;
            Err(e)
        };
    let Some((path, deleted, origin)) = row else {
        return refuse(c, "", NoteError::NotFound);
    };
    if deleted {
        return refuse(c, &path, NoteError::NotFound);
    }
    if device.is_some() && origin != device {
        return refuse(c, &path, NoteError::NotYours);
    }
    if let Err(e) = patch::validate(fields) {
        return refuse(c, &path, NoteError::Invalid(e.to_string()));
    }

    let tx = c.transaction()?;
    let mut applied = 0;
    for f in fields.iter().filter(|f| f.name != "subject") {
        match f.value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            Some(v) => tx.execute(
                "INSERT INTO file_notes (file_id, field, value, at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (file_id, field) DO UPDATE SET value = excluded.value, at = excluded.at",
                params![file_id, f.name, v, now()],
            )?,
            None => tx.execute(
                "DELETE FROM file_notes WHERE file_id = ?1 AND field = ?2",
                params![file_id, f.name],
            )?,
        };
        applied += 1;
    }
    if applied > 0 {
        let seq = db::next_seq(&tx)?;
        tx.execute(
            "UPDATE files SET seq = ?1 WHERE id = ?2",
            params![seq, file_id],
        )?;
    }
    record(
        &tx,
        Some(file_id),
        &path,
        device,
        producer,
        fields,
        "applied",
    )?;
    tx.commit()?;

    // Keywords become tags (each its own batch, which bumps the seq again).
    let mut tagged = 0;
    for f in fields.iter().filter(|f| f.name == "subject") {
        let Some(tag) = f.value.as_deref() else {
            continue;
        };
        match tags::apply(c, tag, true, &[file_id]) {
            Ok(r) => tagged += r.changed as u32,
            Err(e) => warn!(file_id, tag, error = %e, "patch subject is not a tag"),
        }
    }
    info!(file_id, %path, producer, applied, tagged, "metadata patch applied");
    Ok(MetaPatchResponse { applied, tagged })
}

/// The note of a file's text that its search finds: what was dictated to a
/// screenshot and the text read off its screen (both in its own XMP).
pub const TEXT: &str = "text";
/// XMP properties searched with the name (by local name).
const SEARCHED_XMP: &[&str] = &["Dictation", "OcrText"];

/// The searchable text of a picture's XMP properties.
pub fn search_text(xmp: &[(String, String)]) -> Option<String> {
    let parts: Vec<&str> = SEARCHED_XMP
        .iter()
        .filter_map(|want| {
            xmp.iter()
                .find(|(n, _)| n.rsplit(':').next() == Some(*want))
                .map(|(_, v)| v.as_str())
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// Keeps a file's searchable text; a change gives the file a new seq, so
/// every Moon's index (and search) gets it.
pub fn set_text(c: &Connection, file_id: i64, text: Option<&str>) -> Result<(), DbError> {
    let old: Option<String> = c
        .query_row(
            "SELECT value FROM file_notes WHERE file_id = ?1 AND field = ?2",
            params![file_id, TEXT],
            |r| r.get(0),
        )
        .optional()?;
    if old.as_deref() == text {
        return Ok(());
    }
    // One transaction: the seq is taken and used under the same write lock,
    // so no Moon can see a later seq first and miss this one.
    let tx = c.unchecked_transaction()?;
    match text {
        Some(v) => tx.execute(
            "INSERT INTO file_notes (file_id, field, value, at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (file_id, field) DO UPDATE SET value = excluded.value, at = excluded.at",
            params![file_id, TEXT, v, now()],
        )?,
        None => tx.execute(
            "DELETE FROM file_notes WHERE file_id = ?1 AND field = ?2",
            params![file_id, TEXT],
        )?,
    };
    let seq = db::next_seq(&tx)?;
    tx.execute(
        "UPDATE files SET seq = ?1 WHERE id = ?2",
        params![seq, file_id],
    )?;
    tx.commit()?;
    Ok(())
}

/// A file's notes (`description`, `title`), for its details.
pub fn of_file(c: &Connection, file_id: i64) -> Result<Vec<(String, String)>, DbError> {
    let mut st = c.prepare(
        "SELECT field, value FROM file_notes WHERE file_id = ?1 AND field IN ('description', 'title')
         ORDER BY field",
    )?;
    let rows = st
        .query_map([file_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Patches that reached the Ring as ordinary files (from a Moon before
/// patches, or copied in by hand): each is applied to its target and then
/// deleted. One that cannot be applied stays an ordinary file.
pub fn sweep(root: &Path, db: &Db) -> usize {
    let found: Vec<(i64, String, Option<i64>)> = {
        let c = db.lock();
        let st = c.prepare(
            "SELECT id, path, origin_device_id FROM files
             WHERE deleted = 0 AND library_id IS NULL AND size <= ?1
               AND lower(path) LIKE '%.xmp'",
        );
        match st.and_then(|mut st| {
            st.query_map([patch::MAX_PATCH_BYTES as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<Result<Vec<_>, _>>()
        }) {
            Ok(v) => v,
            Err(e) => {
                warn!(error = %e, "patch sweep: cannot list .xmp files");
                return 0;
            }
        }
    };
    let mut done = 0;
    for (id, path, origin) in found {
        let disk = root.join(&path);
        let Ok(bytes) = std::fs::read(&disk) else {
            continue;
        };
        let Ok(Some(p)) = patch::parse(&bytes) else {
            continue;
        };
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
        if !p.matches_file_name(name) {
            continue;
        }
        let target = if dir.is_empty() {
            p.target.clone()
        } else {
            format!("{dir}/{}", p.target)
        };
        let mut c = db.lock();
        let target_id: Option<i64> = c
            .query_row(
                "SELECT id FROM files WHERE path = ?1 AND deleted = 0",
                [&target],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let Some(target_id) = target_id else { continue };
        if apply(&mut c, target_id, origin, p.producer.as_deref(), &p.fields).is_err() {
            continue;
        }
        // The patch is spent: off the disk and out of the index.
        if std::fs::remove_file(&disk).is_ok() {
            let tomb = db::next_seq(&c).and_then(|seq| {
                c.execute(
                    "UPDATE files SET deleted = 1, seq = ?1 WHERE id = ?2",
                    params![seq, id],
                )
                .map_err(DbError::from)
            });
            if let Err(e) = tomb {
                warn!(%path, error = %e, "patch sweep: cannot drop the patch from the index");
            }
            done += 1;
            info!(%path, "patch file applied and removed");
        }
    }
    done
}

#[cfg(test)]
mod tests;
