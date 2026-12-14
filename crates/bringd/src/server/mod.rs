//! HTTP API (`/api/v1`).

pub mod auth;
mod device;
mod files;
mod health;
mod index;
mod jobs;
mod pair;
pub(crate) mod shares;
mod tags;
mod thumbs;
mod uploads;

use std::path::PathBuf;

use axum::Json;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use bring_core::api::{ErrorBody, ErrorCode};
use bring_core::transfer::MAX_CHUNK_SIZE;
use tracing::error;

use crate::hasher::HashQueue;
use crate::notify::Notifier;
use crate::pairing::Pairing;
use crate::store::Db;
use crate::thumbs::ThumbStore;
use crate::uploads::Uploads;

/// State shared by all handlers.
#[derive(Clone)]
pub struct AppState {
    pub root: PathBuf,
    pub db: Db,
    /// Hex-encoded Ring identity.
    pub ring_id: String,
    pub thumbs: ThumbStore,
    pub uploads: Uploads,
    pub hashq: HashQueue,
    pub jobs: crate::jobs::Jobs,
    pub meta: crate::meta::Meta,
    /// Key for signed stream URLs (`meta.stream_key`).
    pub stream_key: [u8; 32],
    pub pairing: Pairing,
    pub notifier: Notifier,
    pub libraries: crate::library::Libraries,
    pub zoom: crate::zoom::Zoom,
    pub(crate) sharing: shares::Sharing,
}

/// Builds the API router.
pub fn router(state: AppState) -> Router {
    let public = Router::new()
        .route("/api/v1/health", get(health::health))
        .route("/api/v1/share/catalog", get(shares::catalog))
        .route("/api/v1/share/view", get(shares::view))
        .route("/api/v1/share/calendar", get(shares::calendar))
        .route("/api/v1/share/day", get(shares::day))
        .route("/api/v1/share/points", get(shares::points))
        .route("/api/v1/share/files/by-id", get(shares::files_by_id))
        .route("/api/v1/share/files/{id}", get(shares::content))
        .route("/api/v1/share/files/{id}/thumbnail", get(shares::thumbnail))
        .route("/api/v1/share/files/{id}/preview", get(shares::preview))
        .route("/api/v1/share/files/{id}/meta", get(shares::file_meta))
        // Bearer *or* signed `?st=` token; checked in the handler.
        .route("/api/v1/files/{id}/content", get(files::content))
        // Authenticated by SPAKE2 + SAS, not by a device token.
        .route("/api/v1/pair/{id}/exchange", post(pair::exchange))
        .route("/api/v1/pair/{id}/confirm", post(pair::confirm))
        .route("/api/v1/pair/{id}/result", get(pair::result));
    let device = Router::new()
        .route("/api/v1/device", patch(device::rename))
        .route("/api/v1/shares", get(shares::list).post(shares::create))
        .route(
            "/api/v1/shares/gateway",
            axum::routing::put(shares::configure),
        )
        .route("/api/v1/shares/{id}", axum::routing::delete(shares::revoke))
        .route("/api/v1/shares/{id}/stats", get(shares::stats))
        .route("/api/v1/devices", get(device::list))
        .route("/api/v1/index", get(index::index))
        .route("/api/v1/index/wait", get(index::wait))
        .route("/api/v1/libraries", get(index::libraries))
        .route("/api/v1/libraries/rescan", post(index::rescan_libraries))
        .route("/api/v1/folders", axum::routing::put(index::folders))
        .route("/api/v1/files/{id}/zoom", post(thumbs::zoom_open))
        .route(
            "/api/v1/files/{id}/zoom/{level}/{x}/{y}",
            get(thumbs::zoom_tile),
        )
        .route("/api/v1/zoom", axum::routing::delete(thumbs::zoom_close))
        .route("/api/v1/files/{id}/thumb", get(thumbs::file_thumb))
        .route("/api/v1/files/{id}/preview", get(thumbs::file_preview))
        .route("/api/v1/rescan", post(index::rescan))
        .route(
            "/api/v1/settings",
            get(index::settings).put(index::set_settings),
        )
        .route("/api/v1/jobs", get(jobs::list).put(jobs::update))
        .route("/api/v1/jobs/{id}/errors", get(jobs::errors))
        .route("/api/v1/jobs/{id}/retry", post(jobs::retry))
        .route("/api/v1/jobs/{id}/rebuild", post(jobs::rebuild))
        .route("/api/v1/meta/schemas", get(jobs::schemas))
        .route(
            "/api/v1/meta/schemas/{id}",
            axum::routing::put(jobs::decide)
                .patch(jobs::label)
                .delete(jobs::forget),
        )
        .route("/api/v1/meta/schemas/{id}/merge", post(jobs::merge))
        .route("/api/v1/meta/schemas/{id}/seen", post(jobs::seen))
        .route("/api/v1/meta/schemas/ignore", post(jobs::ignore))
        .route("/api/v1/meta/calendar", get(jobs::calendar))
        .route("/api/v1/meta/day", get(jobs::day))
        .route("/api/v1/meta/points", get(jobs::points))
        .route("/api/v1/files/{id}/meta", get(jobs::file_meta))
        .route("/api/v1/files/{id}/meta-patch", post(jobs::meta_patch))
        .route("/api/v1/tags", get(tags::list))
        .route("/api/v1/tags/rules", get(tags::rules).post(tags::add_rule))
        .route(
            "/api/v1/tags/rules/{id}",
            axum::routing::delete(tags::delete_rule),
        )
        .route(
            "/api/v1/tags/files",
            // A million ids is ~10 MB of JSON.
            post(tags::files).layer(DefaultBodyLimit::max(16 << 20)),
        )
        .route("/api/v1/tags/batches/{id}/undo", post(tags::undo))
        .route("/api/v1/tags/delete", post(tags::delete))
        .route("/api/v1/thumbs/{hash}", get(thumbs::thumb))
        .route("/api/v1/files/{id}/stream-url", post(files::stream_url))
        .route("/api/v1/uploads", post(uploads::create))
        .route(
            "/api/v1/uploads/{id}",
            get(uploads::status).delete(uploads::abort),
        )
        .route(
            "/api/v1/uploads/{id}/chunks/{index}",
            post(uploads::put_chunk).layer(DefaultBodyLimit::max(MAX_CHUNK_SIZE as usize)),
        )
        .route("/api/v1/uploads/{id}/commit", post(uploads::commit))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_device,
        ));
    public.merge(device).with_state(state)
}

/// An error rendered as `{"error": code, "message": ...}`.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: ErrorCode,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, ErrorCode::BadRequest, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, ErrorCode::NotFound, message)
    }

    /// Logs the cause; the client only sees a generic message.
    pub fn internal(cause: impl std::fmt::Display) -> Self {
        error!(error = %cause, "internal error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::Internal,
            "internal error",
        )
    }
}

impl From<bring_core::db::DbError> for ApiError {
    fn from(e: bring_core::db::DbError) -> Self {
        Self::internal(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorBody {
            error: self.code,
            message: self.message,
        };
        (self.status, Json(body)).into_response()
    }
}
