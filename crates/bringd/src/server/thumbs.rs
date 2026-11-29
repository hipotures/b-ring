use axum::extract::{Path, State};
use axum::http::header;
use axum::response::IntoResponse;
use bring_core::Blake3Hash;

use super::{ApiError, AppState};

/// `GET /thumbs/{thumb_blake3}` — immutable, content-addressed JPEG.
pub async fn thumb(
    State(state): State<AppState>,
    Path(hash): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let hash = Blake3Hash::from_hex(&hash)
        .map_err(|_| ApiError::bad_request("thumbnail id must be 64 hex characters"))?;
    let bytes = match tokio::fs::read(state.thumbs.path_of(&hash)).await {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ApiError::not_found("no such thumbnail"));
        }
        Err(e) => return Err(ApiError::internal(e)),
    };
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        bytes,
    ))
}

/// At most this many screen previews made at once.
static PREVIEWING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// `GET /files/{id}/preview` — a screen-size JPEG of a photo, made once and
/// kept on the Ring, so viewing (here, or later through a share) never sends
/// the whole original.
pub async fn file_preview(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<axum::response::Response, ApiError> {
    let (row, disk) = super::files::live_file_on_disk(&state, id).await?;
    let key = crate::thumbs::preview_key(id, &row.stat());
    let _permit = PREVIEWING.acquire().await.map_err(ApiError::internal)?;
    let thumbs = state.thumbs.clone();
    let mime = row.mime.clone();
    let path = tokio::task::spawn_blocking(move || thumbs.preview(&disk, mime.as_deref(), &key))
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::not_found("no preview for this file"))?;
    let bytes = tokio::fs::read(&path).await.map_err(ApiError::internal)?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "image/jpeg"),
            (axum::http::header::CACHE_CONTROL, "private, max-age=86400"),
        ],
        bytes,
    )
        .into_response())
}

/// At most this many thumbnails made on request at once (each may read a
/// big photo or run ffmpeg).
static MAKING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// `GET /files/{id}/thumb` — the file's thumbnail, made now if it has none
/// yet (files of external libraries get theirs when first looked at). The
/// row then carries it, so the Moons get it with their next index sync.
pub async fn file_thumb(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<axum::response::Response, ApiError> {
    let (row, disk) = super::files::live_file_on_disk(&state, id).await?;
    let hash = match row.thumb {
        Some(h) => h,
        None => {
            if !crate::thumbs::is_thumbable(row.mime.as_deref()) {
                return Err(ApiError::not_found("no thumbnail for this type"));
            }
            let _permit = MAKING.acquire().await.map_err(ApiError::internal)?;
            let thumbs = state.thumbs.clone();
            let mime = row.mime.clone();
            let made = tokio::task::spawn_blocking(move || thumbs.generate(&disk, mime.as_deref()))
                .await
                .map_err(ApiError::internal)?
                .ok_or_else(|| ApiError::not_found("cannot make a thumbnail of this file"))?;
            let stat = row.stat();
            state
                .db
                .call(move |c| -> Result<(), bring_core::db::DbError> {
                    // Only if the row still describes the file that was read.
                    let seq = bring_core::db::next_seq(c)?;
                    c.execute(
                        "UPDATE files SET thumb_blake3 = ?1, seq = ?2
                         WHERE id = ?3 AND deleted = 0 AND size = ?4 AND mtime_ns = ?5
                           AND thumb_blake3 IS NULL",
                        rusqlite::params![made, seq, id, stat.size, stat.mtime_ns],
                    )?;
                    Ok(())
                })
                .await?;
            made
        }
    };
    Ok(thumb(State(state), Path(hash.to_string()))
        .await?
        .into_response())
}

/// `POST /files/{id}/zoom` — start zooming into a picture: the Ring cuts it
/// into tiles held in memory, for this device only, in place of any picture
/// it zoomed into before.
pub async fn zoom_open(
    State(state): State<AppState>,
    axum::Extension(dev): axum::Extension<super::auth::AuthDevice>,
    Path(id): Path<i64>,
) -> Result<axum::Json<crate::zoom::ZoomInfo>, ApiError> {
    let (row, disk) = super::files::live_file_on_disk(&state, id).await?;
    if !crate::thumbs::has_preview_kind(row.mime.as_deref()) {
        return Err(ApiError::not_found("not a picture"));
    }
    let key = crate::thumbs::preview_key(id, &row.stat());
    let thumbs = state.thumbs.clone();
    match state
        .zoom
        .open(dev.id, key, move || {
            crate::zoom::Pyramid::build(&thumbs, &disk)
        })
        .await
    {
        Ok(info) => Ok(axum::Json(info)),
        Err(crate::zoom::ZoomError::Busy) => Err(ApiError::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            bring_core::api::ErrorCode::Busy,
            "the Ring is busy zooming into other pictures; try again in a moment",
        )),
        Err(crate::zoom::ZoomError::Undecodable) => {
            Err(ApiError::not_found("this picture cannot be decoded"))
        }
    }
}

/// `GET /files/{id}/zoom/{level}/{x}/{y}` — one tile of the picture this
/// device is zooming into.
pub async fn zoom_tile(
    State(state): State<AppState>,
    axum::Extension(dev): axum::Extension<super::auth::AuthDevice>,
    Path((id, level, x, y)): Path<(i64, u32, u32, u32)>,
) -> Result<axum::response::Response, ApiError> {
    let row = state
        .db
        .call(move |c| crate::store::file_by_id(c, id))
        .await?
        .filter(|r| !r.deleted)
        .ok_or_else(|| ApiError::not_found("no such file"))?;
    let key = crate::thumbs::preview_key(id, &row.stat());
    let pyramid = state
        .zoom
        .pyramid(dev.id, &key)
        .ok_or_else(|| ApiError::not_found("not zooming into this picture"))?;
    // Cut already, or cut now if the background has not got to it yet.
    let tile = match pyramid.ready_tile(level, x, y) {
        Some(t) => Some(t),
        None => tokio::task::spawn_blocking(move || pyramid.tile(level, x, y))
            .await
            .map_err(ApiError::internal)?,
    }
    .ok_or_else(|| ApiError::not_found("no such tile"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, max-age=3600"),
        ],
        tile,
    )
        .into_response())
}

/// `DELETE /zoom` — this device left the picture: free it.
pub async fn zoom_close(
    State(state): State<AppState>,
    axum::Extension(dev): axum::Extension<super::auth::AuthDevice>,
) -> axum::http::StatusCode {
    state.zoom.close(dev.id);
    axum::http::StatusCode::NO_CONTENT
}
