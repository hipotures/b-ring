//! Background jobs and file metadata: `/jobs`, `/meta/schemas`,
//! `/files/{id}/meta`.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{ApiError, AppState};
use crate::jobs::{ErrorRow, JobsView, SettingsUpdate};
use crate::meta::{Decision, FileMeta, MetaError, SchemasView};

impl From<MetaError> for ApiError {
    fn from(e: MetaError) -> Self {
        match e {
            MetaError::NoSchema => ApiError::not_found("no such schema"),
            MetaError::Invalid(m) => ApiError::bad_request(m),
            MetaError::Db(e) => e.into(),
        }
    }
}

#[derive(Serialize)]
pub struct JobsResponse {
    #[serde(flatten)]
    pub view: JobsView,
    /// Metadata schemas waiting for a decision.
    pub new_schemas: u64,
}

async fn respond(state: &AppState, view: Option<JobsView>) -> Result<Json<JobsResponse>, ApiError> {
    let (jobs, meta) = (state.jobs.clone(), state.meta.clone());
    let (view, new_schemas) = tokio::task::spawn_blocking(move || {
        let view = view.unwrap_or_else(|| jobs.view());
        meta.new_schemas().map(|n| (view, n))
    })
    .await
    .map_err(ApiError::internal)??;
    Ok(Json(JobsResponse { view, new_schemas }))
}

/// `GET /jobs`
pub async fn list(State(state): State<AppState>) -> Result<Json<JobsResponse>, ApiError> {
    respond(&state, None).await
}

/// `PUT /jobs` — workers in all, and per job; pause.
pub async fn update(
    State(state): State<AppState>,
    Json(upd): Json<SettingsUpdate>,
) -> Result<Json<JobsResponse>, ApiError> {
    let jobs = state.jobs.clone();
    let view = tokio::task::spawn_blocking(move || jobs.update(&upd))
        .await
        .map_err(ApiError::internal)?;
    respond(&state, Some(view)).await
}

#[derive(Deserialize)]
pub struct Limit {
    limit: Option<usize>,
}

/// `GET /jobs/{id}/errors`
pub async fn errors(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<Limit>,
) -> Result<Json<Vec<ErrorRow>>, ApiError> {
    let job = state
        .jobs
        .job(&id)
        .ok_or_else(|| ApiError::not_found("no such job"))?;
    let limit = q.limit.unwrap_or(100).min(1000);
    let rows = tokio::task::spawn_blocking(move || job.errors(limit))
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(rows))
}

/// `POST /jobs/{id}/retry` — failed units are done again.
pub async fn retry(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let job = state
        .jobs
        .job(&id)
        .ok_or_else(|| ApiError::not_found("no such job"))?;
    let n = tokio::task::spawn_blocking(move || job.retry_errors())
        .await
        .map_err(ApiError::internal)?;
    state.jobs.wake();
    Ok(Json(serde_json::json!({ "retried": n })))
}

/// `POST /jobs/{id}/rebuild` — a metadata job starts from nothing.
pub async fn rebuild(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let meta = state.meta.clone();
    let done = tokio::task::spawn_blocking(move || meta.rebuild(&id))
        .await
        .map_err(ApiError::internal)??;
    if !done {
        return Err(ApiError::bad_request("only a metadata job can start again"));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /meta/schemas`
pub async fn schemas(State(state): State<AppState>) -> Result<Json<SchemasView>, ApiError> {
    let meta = state.meta.clone();
    let view = tokio::task::spawn_blocking(move || meta.schemas())
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(view))
}

/// `PUT /meta/schemas/{id}` — the owner's decision.
pub async fn decide(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(d): Json<Decision>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let meta = state.meta.clone();
    let n = tokio::task::spawn_blocking(move || meta.decide(id, &d))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(serde_json::json!({ "requeued": n })))
}

#[derive(Deserialize)]
pub struct IgnoreReq {
    ids: Vec<i64>,
    ignored: bool,
}

pub async fn ignore(
    State(state): State<AppState>,
    Json(r): Json<IgnoreReq>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let meta = state.meta.clone();
    let n = tokio::task::spawn_blocking(move || meta.ignore(&r.ids, r.ignored))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(serde_json::json!({ "changed": n })))
}

pub async fn label(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(l): Json<crate::meta::Label>,
) -> Result<axum::http::StatusCode, ApiError> {
    let meta = state.meta.clone();
    tokio::task::spawn_blocking(move || meta.label(id, &l))
        .await
        .map_err(ApiError::internal)??;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct MergeReq {
    into: i64,
}

/// `POST /meta/schemas/{id}/merge` — `{into}`.
pub async fn merge(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<MergeReq>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let meta = state.meta.clone();
    let n = tokio::task::spawn_blocking(move || meta.merge(id, req.into))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(serde_json::json!({ "requeued": n })))
}

/// `DELETE /meta/schemas/{id}`
pub async fn forget(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let meta = state.meta.clone();
    let n = tokio::task::spawn_blocking(move || meta.forget(id))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(serde_json::json!({ "requeued": n })))
}

/// `GET /files/{id}/meta`
pub async fn file_meta(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<FileMeta>, ApiError> {
    let (meta, root) = (state.meta.clone(), state.root.clone());
    let found = tokio::task::spawn_blocking(move || meta.file(&root, id))
        .await
        .map_err(ApiError::internal)??;
    found
        .map(Json)
        .ok_or_else(|| ApiError::not_found("no such file"))
}
