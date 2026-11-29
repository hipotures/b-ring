//! Local HTTP API for the browser UI (`bring-moon serve`).
//!
//! The page talks only to this daemon, never to the Ring: the daemon pairs
//! (SPAKE2), pins the Ring's certificate and does all file work. Every route
//! maps onto the engine (`Moon`) methods.
//!
//! The listener is on `127.0.0.1`, which every local program and every web
//! page in the browser can reach, so each request must pass three checks:
//! - `Host` is `127.0.0.1:<port>` or `localhost:<port>` (DNS rebinding);
//! - state-changing requests carry a matching `Origin` (CSRF) or a bearer
//!   token (scripts);
//! - the session token, from the `bm` cookie or `Authorization: Bearer`.
//!   The browser gets the cookie once through `/login?t=<token>`, the link
//!   `bring-moon open` opens. A new token is drawn on every start.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;

use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::Uri;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use bring_uniffi::{MoonError, RingInfo, WatchedFolder};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::{Activity, App, SyncRun, Transfer, Wake, hostname};
use crate::autostart;
use crate::dirs;

mod files;
mod media;

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

/// Content security policy for every response: only this daemon's own files.
const CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; \
                   frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

/// Name of the session cookie.
const COOKIE: &str = "bm";

pub struct Web {
    app: Arc<App>,
    token: String,
    hosts: [String; 2],
    origins: [String; 2],
    wake: Sender<Wake>,
    /// What "start at login" would run; `None` hides the setting.
    autostart: Option<autostart::Setup>,
}

impl Web {
    pub fn new(app: Arc<App>, token: String, port: u16, wake: Sender<Wake>) -> Self {
        Self {
            app,
            token,
            hosts: [format!("127.0.0.1:{port}"), format!("localhost:{port}")],
            origins: [
                format!("http://127.0.0.1:{port}"),
                format!("http://localhost:{port}"),
            ],
            wake,
            autostart: None,
        }
    }

    pub fn with_autostart(mut self, setup: autostart::Setup) -> Self {
        self.autostart = Some(setup);
        self
    }

    fn token_ok(&self, given: &str) -> bool {
        constant_time_eq(given.as_bytes(), self.token.as_bytes())
    }

    fn wake(&self) {
        let _ = self.wake.send(Wake::Now);
    }
}

pub fn router(web: Arc<Web>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/login", get(login))
        .route("/api/status", get(status))
        .route("/api/pair/start", post(pair_start))
        .route("/api/pair/finish", post(pair_finish))
        .route("/api/pair/cancel", post(pair_cancel))
        .route("/api/folders", get(folders).post(add_folder))
        .route("/api/folders/{id}", delete(remove_folder))
        .route("/api/sync", post(sync_now))
        .route("/api/rings/{ring}/forget", post(forget_ring))
        .route("/api/rings/{ring}/rename", post(rename_ring))
        .route("/api/rings/{ring}/device-name", post(rename_device))
        .route("/api/activity", get(activity))
        .route("/api/rings/{ring}/browse", get(files::browse))
        .route("/api/rings/{ring}/thumbs/{thumb}", get(files::thumb))
        .route("/api/rings/{ring}/files/{id}/content", get(files::content))
        .route("/api/rings/{ring}/files/{id}/media", get(media::media))
        .route("/api/rings/{ring}/files/{id}/timing", get(timing))
        .route("/api/dirs", get(list_dirs))
        .route("/api/places", get(places))
        .route("/api/autostart", get(autostart_get).post(autostart_set))
        .fallback(get(asset))
        .layer(middleware::from_fn_with_state(web.clone(), guard))
        .with_state(web)
}

/// Host, Origin and session checks (see the module docs), plus headers that
/// keep the page out of frames and caches.
/// Requests slower than this are logged, to find what makes the UI lag.
pub(super) const SLOW: std::time::Duration = std::time::Duration::from_millis(300);

/// API requests whose response is still being sent: path and start. Browsers
/// open at most 6 connections per server, so when a file request arrives
/// while several are open, the log names them (they kept it waiting).
static OPEN: std::sync::Mutex<Vec<(u64, String, std::time::Instant)>> =
    std::sync::Mutex::new(Vec::new());
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The last file requests with wall-clock times, for the viewer's Playback
/// row: browser and daemon share the clock, so the page can tell how long
/// a request took to reach the daemon and to get its first bytes.
#[derive(Clone, serde::Serialize)]
pub(super) struct Timing {
    #[serde(skip)]
    id: u64,
    path: String,
    /// Unix ms when the request reached the daemon, and when its response
    /// was finished or dropped (None while open).
    arrived: f64,
    ended: Option<f64>,
    /// ms from arrival to the response head and to the first body bytes.
    head: Option<f64>,
    first_byte: Option<f64>,
    range: String,
    client: String,
}
static RECENT: std::sync::Mutex<std::collections::VecDeque<Timing>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn timing_update(id: u64, f: impl FnOnce(&mut Timing)) {
    if let Some(t) = RECENT
        .lock()
        .expect("timings")
        .iter_mut()
        .rev()
        .find(|t| t.id == id)
    {
        f(t);
    }
}

/// `GET /api/rings/{ring}/files/{id}/timing`: the recent requests for the
/// file's content, and every API request of the last minute (to see what
/// held the browser's connections while one waited).
async fn timing(Path((_ring, id)): Path<(String, i64)>) -> Json<serde_json::Value> {
    let suffix = format!("/files/{id}/content");
    let since = now_ms() - 60_000.0;
    let recent = RECENT.lock().expect("timings");
    let file: Vec<&Timing> = recent
        .iter()
        .filter(|t| t.path.ends_with(&suffix))
        .collect();
    let all: Vec<&Timing> = recent
        .iter()
        .filter(|t| t.ended.is_none_or(|e| e >= since) && !t.path.ends_with("/timing"))
        .collect();
    Json(serde_json::json!({ "file": file, "all": all }))
}

struct OpenGuard(u64);
impl Drop for OpenGuard {
    fn drop(&mut self) {
        let end = now_ms();
        timing_update(self.0, |t| t.ended = Some(end));
        OPEN.lock()
            .expect("open requests")
            .retain(|o| o.0 != self.0);
    }
}

fn track_open(path: &str) -> OpenGuard {
    let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut open = OPEN.lock().expect("open requests");
    // Only worth a line when something could hold the browser's
    // connections: 6 open (the per-server limit) or one open over a second.
    let now = std::time::Instant::now();
    let held = open.len() >= 6
        || open
            .iter()
            .any(|(_, _, t)| now - *t > std::time::Duration::from_secs(1));
    if path.ends_with("/content") && held {
        let list: Vec<String> = open
            .iter()
            .map(|(_, p, t)| {
                format!(
                    "{} ({} ms)",
                    p.trim_start_matches("/api/rings/"),
                    (now - *t).as_millis()
                )
            })
            .collect();
        eprintln!(
            "bring-moon: {} requests still open when {} arrived: {}",
            open.len(),
            path.trim_start_matches("/api/rings/"),
            list.join(", ")
        );
    }
    open.push((id, path.to_owned(), std::time::Instant::now()));
    OpenGuard(id)
}

async fn guard(State(web): State<Arc<Web>>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    if !host.is_some_and(|h| web.hosts.iter().any(|a| a == h)) {
        return (StatusCode::MISDIRECTED_REQUEST, "unexpected Host").into_response();
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "));
    let safe = matches!(*req.method(), Method::GET | Method::HEAD);
    if !safe {
        let origin = headers.get(header::ORIGIN).and_then(|h| h.to_str().ok());
        let origin_ok = origin.is_some_and(|o| web.origins.iter().any(|a| a == o));
        if !origin_ok && bearer.is_none() {
            return (StatusCode::FORBIDDEN, "cross-origin request").into_response();
        }
    }
    let authed = bearer.is_some_and(|t| web.token_ok(t))
        || cookie(headers, COOKIE).is_some_and(|t| web.token_ok(t));
    let path = req.uri().path().to_owned();
    let method = req.method().clone();
    let started = std::time::Instant::now();
    let mut resp = if authed && path.starts_with("/api/") {
        // Open until the whole body is sent or the browser drops it.
        let open = track_open(&path);
        let id = open.0;
        let file = path.ends_with("/content");
        {
            let h = |n: header::HeaderName| {
                req.headers()
                    .get(n)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned()
            };
            let mut recent = RECENT.lock().expect("timings");
            if recent.len() >= 1000 {
                recent.pop_front();
            }
            let agent = h(header::USER_AGENT);
            recent.push_back(Timing {
                id,
                path: path.clone(),
                arrived: now_ms(),
                ended: None,
                head: None,
                first_byte: None,
                range: h(header::RANGE),
                client: if agent.starts_with("Lavf") {
                    "ffprobe".into()
                } else {
                    "browser".into()
                },
            });
        }
        let (parts, body) = next.run(req).await.into_parts();
        if file {
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            timing_update(id, |t| t.head = Some(ms));
        }
        let mut first = file;
        let body = futures_util::StreamExt::map(body.into_data_stream(), move |chunk| {
            let _ = &open;
            if first {
                first = false;
                let ms = started.elapsed().as_secs_f64() * 1000.0;
                timing_update(id, |t| t.first_byte = Some(ms));
            }
            chunk
        });
        Response::from_parts(parts, Body::from_stream(body))
    } else if authed || path == "/login" {
        next.run(req).await
    } else if path.starts_with("/api/") {
        ApiError(StatusCode::UNAUTHORIZED, "not logged in".into()).into_response()
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Html("<!doctype html><title>B-Ring</title><p>Open this page with <code>bring-moon open</code>.</p>"),
        )
            .into_response()
    };
    // Time to the response head (a streamed body is not counted). The query
    // is left out: the login link carries the session token there.
    let took = started.elapsed();
    if took >= SLOW {
        eprintln!(
            "bring-moon: slow request: {method} {path} took {} ms",
            took.as_millis()
        );
    }
    let h = resp.headers_mut();
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    // Thumbnails and Ring files set their own caching and a stricter CSP.
    h.entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    h.entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(CSP));
    resp
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Deserialize)]
struct LoginQuery {
    t: String,
}

/// Trades the token from `bring-moon open` for the session cookie.
async fn login(State(web): State<Arc<Web>>, Query(q): Query<LoginQuery>) -> Response {
    if !web.token_ok(&q.t) {
        return (
            StatusCode::UNAUTHORIZED,
            "this link is no longer valid; run `bring-moon open` again",
        )
            .into_response();
    }
    // Kept for a year: the token survives daemon restarts (session.key).
    let cookie = format!(
        "{COOKIE}={}; HttpOnly; SameSite=Strict; Path=/; Max-Age=31536000",
        web.token
    );
    (
        StatusCode::SEE_OTHER,
        [
            (header::SET_COOKIE, cookie),
            (header::LOCATION, "/".to_owned()),
        ],
    )
        .into_response()
}

async fn index() -> Response {
    serve_asset("index.html")
}

/// The UI's own files (embedded by `build.rs`).
async fn asset(uri: Uri) -> Response {
    serve_asset(uri.path().trim_start_matches('/'))
}

fn serve_asset(path: &str) -> Response {
    let Some((_, bytes)) = assets::ASSETS.iter().find(|(p, _)| *p == path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let mime = match path.rsplit_once('.').map(|(_, e)| e) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("woff2") => "font/woff2",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        _ => "application/octet-stream",
    };
    ([(header::CONTENT_TYPE, mime)], *bytes).into_response()
}

// --- Errors -----------------------------------------------------------------

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<Box<dyn std::error::Error + Send + Sync>> for ApiError {
    fn from(e: Box<dyn std::error::Error + Send + Sync>) -> Self {
        match e.downcast::<MoonError>() {
            Ok(m) => (*m).into(),
            Err(e) => Self(StatusCode::BAD_REQUEST, e.to_string()),
        }
    }
}

impl From<MoonError> for ApiError {
    fn from(e: MoonError) -> Self {
        let status = match &e {
            MoonError::NotPaired => StatusCode::CONFLICT,
            MoonError::Network { .. } | MoonError::Server { .. } => StatusCode::BAD_GATEWAY,
            MoonError::PairingRejected => StatusCode::FORBIDDEN,
            MoonError::PairingExpired => StatusCode::GONE,
            MoonError::Pairing { .. } | MoonError::Invalid { .. } => StatusCode::BAD_REQUEST,
            MoonError::PairingPending => StatusCode::ACCEPTED,
            MoonError::Storage { .. } | MoonError::Cancelled => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self(status, e.to_string())
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

/// Runs blocking engine calls off the async workers.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
}

// --- Status -------------------------------------------------------------------

#[derive(Serialize)]
struct FolderDto {
    id: i64,
    ring_id: String,
    local_dir: String,
    ring_folder: String,
    enabled: bool,
}

impl From<WatchedFolder> for FolderDto {
    fn from(f: WatchedFolder) -> Self {
        Self {
            id: f.id,
            ring_id: f.ring_id,
            local_dir: f.local_dir,
            ring_folder: f.ring_folder,
            enabled: f.enabled,
        }
    }
}

#[derive(Serialize)]
struct RingDto {
    ring_id: String,
    name: String,
    lan_url: String,
    wan_url: Option<String>,
    device_slug: String,
    device_id: String,
    tls_cert_sha256: String,
    /// Route of the last connection: `lan` or `wan`.
    route: String,
    /// False when the token file lost this Ring's token: pair again.
    has_token: bool,
    queued_files: u64,
    queued_bytes: u64,
    transferred_files: u64,
    transferred_bytes: u64,
    folders: Vec<FolderDto>,
    last_sync: Option<SyncRun>,
}

#[derive(Serialize)]
struct StatusDto {
    version: &'static str,
    /// `linux`, `macos`, … (for platform-specific hints in the UI).
    platform: &'static str,
    hostname: String,
    /// The user's home folder, to shorten paths to `~/…`.
    home: Option<String>,
    /// Hex `ring_id` of the Ring being synced right now.
    syncing: Option<String>,
    current: Option<Transfer>,
    rings: Vec<RingDto>,
}

fn ring_dto(
    app: &App,
    r: RingInfo,
    tokens: &[String],
    act: &Activity,
) -> Result<RingDto, ApiError> {
    let q = app.moon.queued_for(r.ring_id.clone())?;
    let folders = app.moon.watched_folders_for(r.ring_id.clone())?;
    let route = format!("{:?}", app.moon.route_for(r.ring_id.clone())).to_lowercase();
    Ok(RingDto {
        route,
        device_id: r.device_id,
        tls_cert_sha256: r.tls_cert_sha256,
        has_token: tokens.contains(&r.ring_id),
        last_sync: act.last.get(&r.ring_id).cloned(),
        queued_files: q.files,
        queued_bytes: q.bytes,
        folders: folders.into_iter().map(FolderDto::from).collect(),
        ring_id: r.ring_id,
        name: r.name,
        lan_url: r.lan_url,
        wan_url: r.wan_url,
        device_slug: r.device_slug,
        transferred_files: r.transferred_files,
        transferred_bytes: r.transferred_bytes,
    })
}

async fn status(State(web): State<Arc<Web>>) -> ApiResult<StatusDto> {
    let app = web.app.clone();
    blocking(move || {
        let act = app.activity();
        let tokens: Vec<String> = app.tokens.load().map_err(boxed)?.into_keys().collect();
        let rings = app
            .moon
            .rings()?
            .into_iter()
            .map(|r| ring_dto(&app, r, &tokens, &act))
            .collect::<Result<_, _>>()?;
        Ok(Json(StatusDto {
            version: env!("CARGO_PKG_VERSION"),
            platform: std::env::consts::OS,
            hostname: hostname(),
            home: dirs::home().map(|h| h.to_string_lossy().into_owned()),
            syncing: act.syncing,
            current: act.current,
            rings,
        }))
    })
    .await
}

fn boxed(e: impl std::error::Error + Send + Sync + 'static) -> ApiError {
    ApiError::from(Box::new(e) as Box<dyn std::error::Error + Send + Sync>)
}

// --- Pairing ------------------------------------------------------------------

#[derive(Deserialize)]
struct PairStart {
    code: String,
    name: Option<String>,
}

async fn pair_start(
    State(web): State<Arc<Web>>,
    Json(req): Json<PairStart>,
) -> ApiResult<serde_json::Value> {
    let app = web.app.clone();
    blocking(move || {
        let code = req.code.trim().to_owned();
        if !bring_uniffi::is_valid_pairing_code(code.clone()) {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "this is not a valid pairing code (typo?)".into(),
            ));
        }
        let name = req
            .name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(hostname);
        let sas = app.moon.pair_start(code, name)?;
        Ok(Json(json!({ "sas": sas.sas, "ring_url": sas.ring_url })))
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PairFinish {
    /// Custom name for the new Ring, set once it is paired.
    ring_name: Option<String>,
}

/// Waits a few seconds for the approval on the Ring. `{"state":"pending"}`
/// means "ask again".
async fn pair_finish(
    State(web): State<Arc<Web>>,
    Json(req): Json<PairFinish>,
) -> ApiResult<serde_json::Value> {
    let w = web.clone();
    let paired = blocking(move || match w.app.moon.pair_finish(5) {
        Ok(mut p) => {
            w.app.finish_pairing(&p)?;
            if let Some(name) = req
                .ring_name
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
            {
                p.ring = w.app.moon.rename_ring(p.ring.ring_id.clone(), name)?;
            }
            Ok(Some(p))
        }
        Err(MoonError::PairingPending) => Ok(None),
        Err(e) => Err(e.into()),
    })
    .await?;
    Ok(Json(match paired {
        None => json!({ "state": "pending" }),
        Some(p) => {
            web.wake();
            json!({
                "state": "paired",
                "ring_id": p.ring.ring_id,
                "name": p.ring.name,
                "device_slug": p.ring.device_slug,
            })
        }
    }))
}

async fn pair_cancel(State(web): State<Arc<Web>>) -> StatusCode {
    web.app.moon.pair_cancel();
    StatusCode::NO_CONTENT
}

// --- Folders and sync ---------------------------------------------------------

async fn folders(State(web): State<Arc<Web>>) -> ApiResult<Vec<FolderDto>> {
    let app = web.app.clone();
    blocking(move || {
        let mut out = Vec::new();
        for r in app.moon.rings()? {
            out.extend(
                app.moon
                    .watched_folders_for(r.ring_id)?
                    .into_iter()
                    .map(FolderDto::from),
            );
        }
        Ok(Json(out))
    })
    .await
}

#[derive(Deserialize)]
struct AddFolder {
    dir: PathBuf,
    ring: Option<String>,
    ring_folder: Option<String>,
}

async fn add_folder(
    State(web): State<Arc<Web>>,
    Json(req): Json<AddFolder>,
) -> Result<(StatusCode, Json<FolderDto>), ApiError> {
    let app = web.app.clone();
    let f = blocking(move || {
        let (_, f) = app.add_folder(&req.dir, req.ring.as_deref(), req.ring_folder)?;
        Ok(f)
    })
    .await?;
    web.wake();
    Ok((StatusCode::CREATED, Json(f.into())))
}

async fn remove_folder(
    State(web): State<Arc<Web>>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let app = web.app.clone();
    blocking(move || Ok(app.moon.remove_watched_folder(id)?)).await?;
    web.wake();
    Ok(StatusCode::NO_CONTENT)
}

async fn sync_now(State(web): State<Arc<Web>>) -> StatusCode {
    web.wake();
    StatusCode::ACCEPTED
}

async fn forget_ring(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
) -> Result<StatusCode, ApiError> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        app.forget(&r)?;
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

/// This device's own name for the Ring.
async fn rename_ring(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
    Json(req): Json<Name>,
) -> Result<StatusCode, ApiError> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        let name = req.name.trim();
        if name.is_empty() {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "the name is empty".into(),
            ));
        }
        app.moon.rename_ring(r.ring_id, name.to_owned())?;
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// This device's name on the Ring (renames its folder there too).
async fn rename_device(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
    Json(req): Json<Name>,
) -> Result<StatusCode, ApiError> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        let name = req.name.trim();
        if name.is_empty() {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "the name is empty".into(),
            ));
        }
        app.moon.rename_device_for(r.ring_id, name.to_owned())?;
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Finished syncs, newest first.
async fn activity(State(web): State<Arc<Web>>) -> Json<Vec<SyncRun>> {
    Json(web.app.activity().history.into_iter().collect())
}

#[derive(Deserialize)]
struct DirsQuery {
    path: Option<String>,
}

async fn list_dirs(Query(q): Query<DirsQuery>) -> ApiResult<dirs::Listing> {
    blocking(move || {
        dirs::list(q.path.as_deref())
            .map(Json)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))
    })
    .await
}

async fn places() -> Json<Vec<dirs::Place>> {
    Json(dirs::places())
}

// --- Start at login -------------------------------------------------------------

fn autostart_setup(web: &Web) -> Result<autostart::Setup, ApiError> {
    web.autostart.clone().ok_or_else(|| {
        ApiError(
            StatusCode::NOT_IMPLEMENTED,
            "start at login is not available here".into(),
        )
    })
}

async fn autostart_get(State(web): State<Arc<Web>>) -> ApiResult<autostart::State> {
    let setup = autostart_setup(&web)?;
    blocking(move || Ok(Json(setup.state().map_err(ApiError::from)?))).await
}

#[derive(Deserialize)]
struct AutostartReq {
    enabled: bool,
}

async fn autostart_set(
    State(web): State<Arc<Web>>,
    Json(req): Json<AutostartReq>,
) -> ApiResult<autostart::State> {
    let setup = autostart_setup(&web)?;
    blocking(move || {
        let st = if req.enabled {
            setup.enable()
        } else {
            setup.disable()
        };
        Ok(Json(st.map_err(ApiError::from)?))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::temp_app;
    use axum::body::{Body, to_bytes};
    use tower::ServiceExt;

    const PORT: u16 = 7690;

    /// Runs `test` against the router on its own runtime. The engine owns a
    /// Tokio runtime too, which must not be dropped inside another one, so
    /// the last reference to the app is dropped here, outside.
    fn with_router<F, Fut>(test: F)
    where
        F: FnOnce(Router, std::sync::mpsc::Receiver<Wake>, std::path::PathBuf) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let (dir, app) = temp_app();
        let app = Arc::new(app);
        let (tx, rx) = std::sync::mpsc::channel();
        let web = Arc::new(Web::new(app.clone(), "secret".into(), PORT, tx));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(test(router(web), rx, dir.path().to_owned()));
        drop(rt);
        drop(app);
    }

    fn req(method: &str, uri: &str) -> axum::http::request::Builder {
        Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, format!("127.0.0.1:{PORT}"))
    }

    async fn call(r: &Router, req: Request<Body>) -> (StatusCode, HeaderMap, String) {
        let resp = r.clone().oneshot(req).await.unwrap();
        let (parts, body) = resp.into_parts();
        let body = to_bytes(body, 1 << 20).await.unwrap();
        (
            parts.status,
            parts.headers,
            String::from_utf8_lossy(&body).into(),
        )
    }

    #[test]
    fn foreign_host_is_refused() {
        with_router(|r, _rx, _dir| async move {
            let rq = Request::builder()
                .uri("/api/status")
                .header(header::HOST, format!("evil.example:{PORT}"))
                .header(header::COOKIE, "bm=secret")
                .body(Body::empty())
                .unwrap();
            assert_eq!(call(&r, rq).await.0, StatusCode::MISDIRECTED_REQUEST);
        });
    }

    #[test]
    fn api_needs_a_session() {
        with_router(|r, _rx, _dir| async move {
            let rq = req("GET", "/api/status").body(Body::empty()).unwrap();
            assert_eq!(call(&r, rq).await.0, StatusCode::UNAUTHORIZED);
            let rq = req("GET", "/api/status")
                .header(header::COOKIE, "x=1; bm=wrong")
                .body(Body::empty())
                .unwrap();
            assert_eq!(call(&r, rq).await.0, StatusCode::UNAUTHORIZED);
        });
    }

    #[test]
    fn login_sets_the_cookie_and_status_works() {
        with_router(|r, _rx, _dir| async move {
            let rq = req("GET", "/login?t=wrong").body(Body::empty()).unwrap();
            assert_eq!(call(&r, rq).await.0, StatusCode::UNAUTHORIZED);

            let rq = req("GET", "/login?t=secret").body(Body::empty()).unwrap();
            let (st, h, _) = call(&r, rq).await;
            assert_eq!(st, StatusCode::SEE_OTHER);
            let set = h[header::SET_COOKIE].to_str().unwrap();
            assert!(set.starts_with("bm=secret;"));
            assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict"));

            let rq = req("GET", "/api/status")
                .header(header::COOKIE, "bm=secret")
                .body(Body::empty())
                .unwrap();
            let (st, h, body) = call(&r, rq).await;
            assert_eq!(st, StatusCode::OK, "{body}");
            assert_eq!(h[header::X_FRAME_OPTIONS], "DENY");
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(v["rings"], json!([]));
            assert_eq!(v["syncing"], json!(null));

            // The UI and its files, embedded, with a strict CSP.
            for (path, mime) in [
                ("/", "text/html"),
                ("/app.js", "text/javascript"),
                ("/vendor/the-mechanics/the-mechanics.css", "text/css"),
            ] {
                let rq = req("GET", path)
                    .header(header::COOKIE, "bm=secret")
                    .body(Body::empty())
                    .unwrap();
                let (st, h, _) = call(&r, rq).await;
                assert_eq!(st, StatusCode::OK, "{path}");
                assert!(h[header::CONTENT_TYPE].to_str().unwrap().starts_with(mime));
                assert!(
                    h[header::CONTENT_SECURITY_POLICY]
                        .to_str()
                        .unwrap()
                        .contains("default-src 'self'")
                );
            }
            for path in [
                "/nope.js",
                "/vendor/the-mechanics/LICENSE",
                "/vendor/the-mechanics/the-mechanics.daisyui.css",
            ] {
                let rq = req("GET", path)
                    .header(header::COOKIE, "bm=secret")
                    .body(Body::empty())
                    .unwrap();
                assert_eq!(call(&r, rq).await.0, StatusCode::NOT_FOUND, "{path}");
            }

            let rq = req("GET", "/api/activity")
                .header(header::COOKIE, "bm=secret")
                .body(Body::empty())
                .unwrap();
            let (st, _, body) = call(&r, rq).await;
            assert_eq!((st, body.as_str()), (StatusCode::OK, "[]"));

            let rq = req("GET", "/api/dirs?path=relative")
                .header(header::COOKIE, "bm=secret")
                .body(Body::empty())
                .unwrap();
            assert_eq!(call(&r, rq).await.0, StatusCode::BAD_REQUEST);
        });
    }

    #[test]
    fn cross_origin_post_is_refused_even_with_the_cookie() {
        with_router(|r, rx, _dir| async move {
            for origin in [Some("https://evil.example"), None] {
                let mut b = req("POST", "/api/sync").header(header::COOKIE, "bm=secret");
                if let Some(o) = origin {
                    b = b.header(header::ORIGIN, o);
                }
                let (st, _, _) = call(&r, b.body(Body::empty()).unwrap()).await;
                assert_eq!(st, StatusCode::FORBIDDEN, "origin {origin:?}");
            }
            assert!(rx.try_recv().is_err(), "nothing was triggered");

            let rq = req("POST", "/api/sync")
                .header(header::COOKIE, "bm=secret")
                .header(header::ORIGIN, format!("http://localhost:{PORT}"))
                .body(Body::empty())
                .unwrap();
            assert_eq!(call(&r, rq).await.0, StatusCode::ACCEPTED);
            assert_eq!(rx.try_recv().unwrap(), Wake::Now);

            // Scripts use the bearer token instead of a browser Origin.
            let rq = req("POST", "/api/sync")
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::empty())
                .unwrap();
            assert_eq!(call(&r, rq).await.0, StatusCode::ACCEPTED);
        });
    }

    #[test]
    fn bad_pairing_code_and_unpaired_folder_are_client_errors() {
        with_router(|r, _rx, dir| async move {
            let post = |uri: &str, body: serde_json::Value| {
                req("POST", uri)
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap()
            };
            let (st, _, body) = call(&r, post("/api/pair/start", json!({"code": "nope"}))).await;
            assert_eq!(st, StatusCode::BAD_REQUEST);
            assert!(body.contains("not a valid pairing code"));

            let d = dir.to_str().unwrap();
            let (st, _, body) = call(&r, post("/api/folders", json!({ "dir": d }))).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
            assert!(body.contains("not paired"));
        });
    }
}
