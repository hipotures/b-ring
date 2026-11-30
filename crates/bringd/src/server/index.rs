use axum::Json;
use axum::extract::{Extension, Query, State};
use std::time::{Duration, Instant};

use bring_core::api::{
    INDEX_MAX_LIMIT, INDEX_WAIT_MAX_SECS, IndexResponse, IndexWaitResponse, RescanResponse,
};
use serde::Deserialize;
use tracing::info;

use super::auth::AuthDevice;
use super::{ApiError, AppState};
use crate::{scanner, store};

#[derive(Debug, Deserialize)]
pub struct IndexQuery {
    #[serde(default)]
    since: i64,
    limit: Option<u32>,
}

/// `GET /index?since=&limit=` — delta sync.
pub async fn index(
    State(state): State<AppState>,
    Extension(dev): Extension<AuthDevice>,
    Query(q): Query<IndexQuery>,
) -> Result<Json<IndexResponse>, ApiError> {
    if q.since < 0 {
        return Err(ApiError::bad_request("since must be >= 0"));
    }
    let limit = q.limit.unwrap_or(INDEX_MAX_LIMIT).clamp(1, INDEX_MAX_LIMIT);
    let device = dev.id;
    let (entries, has_more, next_since, settings) = state
        .db
        .call(move |c| -> Result<_, bring_core::db::DbError> {
            let (entries, has_more) = store::index_since(c, q.since, limit, device)?;
            // Past the rows this device does not get (libraries not shared
            // with it) too, so they are not looked at again next time.
            let next = if has_more {
                entries.last().map_or(q.since, |e| e.seq)
            } else {
                store::max_seq(c)?.max(q.since)
            };
            Ok((entries, has_more, next, store::settings(c)?))
        })
        .await?;
    Ok(Json(IndexResponse {
        entries,
        next_since,
        has_more,
        device_slug: Some(dev.slug),
        settings: Some(settings),
    }))
}

#[derive(Debug, Deserialize)]
pub struct WaitQuery {
    #[serde(default)]
    since: i64,
    timeout: Option<u64>,
}

/// How often a waiting request looks at the index again.
const WAIT_STEP: Duration = Duration::from_millis(500);

/// `GET /index/wait?since=&timeout=` — answers as soon as the index has
/// anything after `since` (an upload committed, a file found by a scan, a
/// thumbnail made), else after `timeout` seconds. Lets a Moon fetch new
/// files within a second instead of on its next timed sync.
pub async fn wait(
    State(state): State<AppState>,
    Extension(dev): Extension<AuthDevice>,
    Query(q): Query<WaitQuery>,
) -> Result<Json<IndexWaitResponse>, ApiError> {
    let timeout = Duration::from_secs(q.timeout.unwrap_or(30).clamp(1, INDEX_WAIT_MAX_SECS));
    let until = Instant::now() + timeout;
    let (since, device) = (q.since, dev.id);
    loop {
        let changed = state
            .db
            .call(move |c| store::has_changes(c, since, device))
            .await?;
        if changed || Instant::now() + WAIT_STEP > until {
            let seq = if changed { since + 1 } else { since };
            return Ok(Json(IndexWaitResponse { seq }));
        }
        tokio::time::sleep(WAIT_STEP).await;
    }
}

/// `GET /libraries` — external libraries and how their indexing goes.
pub async fn libraries(
    State(state): State<AppState>,
) -> Result<Json<Vec<bring_core::api::LibraryInfo>>, ApiError> {
    Ok(Json(state.db.call(|c| crate::library::list(c)).await?))
}

/// `PUT /folders` — the folders this device uploads from (and frees after
/// uploading), all of them; the reply says where the libraries are, which
/// none of them may overlap. A library is not attached over any of them.
pub async fn folders(
    State(state): State<AppState>,
    Extension(dev): Extension<AuthDevice>,
    Json(req): Json<bring_core::api::FoldersReport>,
) -> Result<Json<bring_core::api::FoldersReply>, ApiError> {
    let libraries = state
        .db
        .call(move |c| {
            crate::library::set_device_folders(c, dev.id, &req.folders)?;
            crate::library::mounts(c)
        })
        .await?;
    Ok(Json(bring_core::api::FoldersReply { libraries }))
}

/// `POST /libraries/rescan` — look again at the libraries' folders (a
/// device's "Sync now"); the scans run in the background and their changes
/// reach the devices through `/index/wait`.
pub async fn rescan_libraries(
    State(state): State<AppState>,
    Extension(dev): Extension<AuthDevice>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let started = state
        .db
        .call(|c| crate::library::rescan_all(c))
        .await?;
    if started > 0 {
        state.libraries.wake();
        info!(device = %dev.slug, started, "library rescan on request");
    }
    Ok(Json(serde_json::json!({ "started": started })))
}

/// `POST /rescan` — reconcile the Ring root with the index and queue any
/// missing hashes or thumbnails for generation.
pub async fn rescan(State(state): State<AppState>) -> Result<Json<RescanResponse>, ApiError> {
    let root = state.root.clone();
    let db = state.db.clone();
    let to_hash = tokio::task::spawn_blocking(move || scanner::reconcile(&root, &db, None))
        .await
        .map_err(ApiError::internal)??;
    let queued = to_hash.len() as u32;
    state.hashq.enqueue_all(to_hash);
    info!(queued, "on-demand rescan queued");
    Ok(Json(RescanResponse { queued }))
}

/// `GET /settings` — what the Ring's devices show.
pub async fn settings(
    State(state): State<AppState>,
) -> Result<Json<bring_core::api::RingSettings>, ApiError> {
    Ok(Json(state.db.call(|c| store::settings(c)).await?))
}

/// `PUT /settings` — switch what the Ring's devices show.
pub async fn set_settings(
    State(state): State<AppState>,
    Extension(dev): Extension<AuthDevice>,
    Json(upd): Json<bring_core::api::RingSettingsUpdate>,
) -> Result<Json<bring_core::api::RingSettings>, ApiError> {
    let s = state.db.call(move |c| store::set_settings(c, &upd)).await?;
    tracing::info!(device = %dev.slug, ?s, "settings changed");
    Ok(Json(s))
}
