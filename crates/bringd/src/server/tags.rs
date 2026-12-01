//! Tags: `/tags…` (see [`crate::tags`]).

use axum::Json;
use axum::extract::{Extension, Path, State};
use bring_core::api::{
    TagChangeResponse, TagDeleteRequest, TagFilesRequest, TagInfo, TagRuleInfo, TagRuleRequest,
};
use tracing::info;

use super::auth::AuthDevice;
use super::{ApiError, AppState};
use crate::tags::{self, TagError};

impl From<TagError> for ApiError {
    fn from(e: TagError) -> Self {
        match e {
            TagError::Invalid(m) => ApiError::bad_request(m),
            TagError::NotFound(m) => ApiError::not_found(m),
            TagError::Db(e) => ApiError::internal(e),
        }
    }
}

/// `GET /tags` — every tag in use, with its count of files.
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<TagInfo>>, ApiError> {
    Ok(Json(state.db.call(|c| tags::list(c)).await?))
}

/// `GET /tags/rules` — tagged folders and rules.
pub async fn rules(State(state): State<AppState>) -> Result<Json<Vec<TagRuleInfo>>, ApiError> {
    Ok(Json(state.db.call(|c| tags::rules(c)).await?))
}

/// `POST /tags/rules` — tag a folder, or add a rule.
pub async fn add_rule(
    State(state): State<AppState>,
    Extension(dev): Extension<AuthDevice>,
    Json(req): Json<TagRuleRequest>,
) -> Result<Json<TagChangeResponse>, ApiError> {
    let r = state
        .db
        .call(move |c| tags::add_rule(c, &req.tag, req.folder, &req.matches))
        .await?;
    info!(device = %dev.slug, changed = r.changed, "tag rule added");
    Ok(Json(r))
}

/// `DELETE /tags/rules/{id}`
pub async fn delete_rule(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<TagChangeResponse>, ApiError> {
    Ok(Json(
        state.db.call(move |c| tags::delete_rule(c, id)).await?,
    ))
}

/// `POST /tags/files` — give a tag to files, or take it off them.
pub async fn files(
    State(state): State<AppState>,
    Extension(dev): Extension<AuthDevice>,
    Json(req): Json<TagFilesRequest>,
) -> Result<Json<TagChangeResponse>, ApiError> {
    let r = state
        .db
        .call(move |c| tags::apply(c, &req.tag, req.add, &req.file_ids))
        .await?;
    info!(device = %dev.slug, changed = r.changed, "tags changed by hand");
    Ok(Json(r))
}

/// `POST /tags/batches/{id}/undo`
pub async fn undo(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<TagChangeResponse>, ApiError> {
    Ok(Json(state.db.call(move |c| tags::undo(c, id)).await?))
}

/// `POST /tags/delete` — a tag off every file, with its folders and rules.
pub async fn delete(
    State(state): State<AppState>,
    Json(req): Json<TagDeleteRequest>,
) -> Result<Json<TagChangeResponse>, ApiError> {
    Ok(Json(
        state
            .db
            .call(move |c| tags::delete_tag(c, &req.tag))
            .await?,
    ))
}
