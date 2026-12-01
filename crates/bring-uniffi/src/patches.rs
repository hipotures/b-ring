//! Metadata patches in watched folders (`bring_core::patch`): `<target>.xmp`
//! files another app (Subdicta) writes next to a file. The local scan never
//! makes them entries; once the target is on the Ring, the round sends the
//! patch's fields (`POST /files/{id}/meta-patch`) and deletes the patch file.

use std::fs;
use std::path::Path;

use bring_core::api::{MetaPatchRequest, MetaPatchResponse};
use bring_core::patch::{self, MetaPatch, PatchError};
use rusqlite::Connection;

use crate::error::MoonError;
use bring_core::FileState;
use bring_core::offload::LocalStat;

use crate::store;
use crate::sync::local_stat;
use crate::{Moon, Session, now_secs};

/// A patch whose target never shows up is deleted after this long.
pub(crate) const ORPHAN_AFTER_SECS: i64 = 7 * 24 * 3600;

/// A patch the scan found.
#[derive(Debug, Clone)]
pub(crate) struct FoundPatch {
    /// The patch file.
    pub local: String,
    pub stat: LocalStat,
    /// Its target, on this device and on the Ring.
    pub target_local: String,
    pub target_ring_path: String,
    pub patch: MetaPatch,
}

/// What the last scan found, per Ring.
#[derive(Debug, Default)]
pub(crate) struct ScanPatches {
    pub found: Vec<FoundPatch>,
    /// Files that look like patches but are not valid ones (left alone,
    /// neither uploaded nor applied).
    pub broken: u32,
}

/// What a sync round did with patches.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct PatchReport {
    /// Sent to the Ring and deleted here.
    pub applied: u32,
    /// Waiting for their target to be on the Ring.
    pub waiting: u32,
    /// Turned down by the Ring (not this device's file, gone, bad fields);
    /// deleted here.
    pub rejected: u32,
    /// Their target never showed up in a week; deleted here.
    pub dropped: u32,
    /// Look like patches but cannot be read; left alone.
    pub broken: u32,
}

/// Reads `path` if it may be a patch. `Ok(None)`: an ordinary file.
pub(crate) fn read(
    path: &Path,
    file_name: &str,
    size: u64,
) -> Result<Option<MetaPatch>, PatchError> {
    if !patch::is_patch_name(file_name) || size > patch::MAX_PATCH_BYTES {
        return Ok(None);
    }
    let Ok(bytes) = fs::read(path) else {
        return Ok(None);
    };
    let p = patch::parse(&bytes)?;
    match p {
        Some(p) if !p.matches_file_name(file_name) => Err(PatchError::BadTarget),
        p => Ok(p),
    }
}

enum Next {
    /// The target's Ring file id.
    Send(i64),
    Wait,
    Orphan,
}

/// Where a patch's target is: on the Ring (send), on its way (wait), or
/// nowhere this device knows (orphan).
fn next(c: &Connection, ring_db_id: i64, p: &FoundPatch) -> Result<Next, MoonError> {
    // By the local file first (its Ring path can change on a conflict),
    // then by the Ring path (offloaded: no local file any more).
    let row = match store::entry_by_local_path(c, ring_db_id, &p.target_local)? {
        Some(r) => Some(r),
        None => store::entry_by_ring_path(c, ring_db_id, &p.target_ring_path)?,
    };
    Ok(match row {
        Some(r) => match (r.state, r.remote_file_id) {
            (FileState::Synced | FileState::RemoteOnly, Some(id)) => Next::Send(id),
            (FileState::LocalOnly, _) if !r.suppressed => Next::Wait,
            _ => Next::Orphan,
        },
        None if Path::new(&p.target_local).exists() => Next::Wait,
        None => Next::Orphan,
    })
}

/// Deletes a spent patch unless it changed since the scan (then the next
/// round reads it again). True if deleted.
fn remove_if_unchanged(p: &FoundPatch) -> bool {
    matches!(local_stat(Path::new(&p.local)), Ok(Some(s)) if s == p.stat)
        && fs::remove_file(&p.local).is_ok()
}

impl Moon {
    /// Sends the patches the last scan found for this Ring, deleting each
    /// the Ring took (or turned down). A network error ends it for this
    /// round; the patches stay.
    pub(crate) async fn send_patches(&self, s: &Session) -> PatchReport {
        let scanned = self
            .patches
            .lock()
            .expect("patches lock")
            .remove(&s.ring.id)
            .unwrap_or_default();
        let mut report = PatchReport {
            broken: scanned.broken,
            ..PatchReport::default()
        };
        for p in scanned.found {
            if self.check_cancel().is_err() {
                break;
            }
            let next = match next(&self.db(), s.ring.id, &p) {
                Ok(n) => n,
                Err(_) => {
                    report.waiting += 1;
                    continue;
                }
            };
            match next {
                Next::Wait => report.waiting += 1,
                Next::Orphan => {
                    let age = now_secs() - p.stat.mtime_ns / 1_000_000_000;
                    if age > ORPHAN_AFTER_SECS && remove_if_unchanged(&p) {
                        report.dropped += 1;
                    } else {
                        report.waiting += 1;
                    }
                }
                Next::Send(id) => {
                    let req = MetaPatchRequest {
                        fields: p.patch.fields.clone(),
                        producer: p.patch.producer.clone(),
                    };
                    let sent: Result<MetaPatchResponse, MoonError> = s
                        .json(s.post(&format!("/files/{id}/meta-patch")).json(&req))
                        .await;
                    match sent {
                        Ok(_) if remove_if_unchanged(&p) => report.applied += 1,
                        // Changed meanwhile: the next round sends it again.
                        Ok(_) => report.waiting += 1,
                        // Turned down for good (an old Ring without the
                        // call answers without a code: keep waiting).
                        Err(MoonError::Server {
                            status: 400 | 403 | 404,
                            code,
                            ..
                        }) if !code.is_empty() => {
                            if remove_if_unchanged(&p) {
                                report.rejected += 1;
                            }
                        }
                        Err(MoonError::Network { .. }) => {
                            report.waiting += 1;
                            break;
                        }
                        Err(_) => report.waiting += 1,
                    }
                }
            }
        }
        report
    }
}

#[cfg(test)]
mod tests;
