use axum::extract::{Extension, Query, State};
use axum::Json;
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
    let (entries, has_more) = state
        .db
        .call(move |c| store::index_since(c, q.since, limit))
        .await?;
    let next_since = entries.last().map_or(q.since, |e| e.seq);
    Ok(Json(IndexResponse {
        entries,
        next_since,
        has_more,
        device_slug: Some(dev.slug),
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
    Query(q): Query<WaitQuery>,
) -> Result<Json<IndexWaitResponse>, ApiError> {
    let timeout = Duration::from_secs(q.timeout.unwrap_or(30).clamp(1, INDEX_WAIT_MAX_SECS));
    let until = Instant::now() + timeout;
    loop {
        let seq = state.db.call(store::max_seq).await?;
        if seq > q.since || Instant::now() + WAIT_STEP > until {
            return Ok(Json(IndexWaitResponse { seq }));
        }
        tokio::time::sleep(WAIT_STEP).await;
    }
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
