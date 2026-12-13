use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::{
    Json, Router,
    routing::{get, post},
};
use bring_core::shares::{self, Registration, View};
use serde::Deserialize;

const LEASE: Duration = Duration::from_secs(180);
const MAX_SHARES: usize = 10_000;

#[derive(Clone)]
struct StateData {
    key: Arc<str>,
    rings: Arc<RwLock<HashMap<[u8; 32], Ring>>>,
    heartbeat: Arc<RwLock<(Instant, u64)>>,
    heartbeat_interval: Duration,
}

struct Ring {
    revision: i64,
    address: SocketAddr,
    last_seen: Instant,
    client: reqwest::Client,
    shares: HashMap<String, Option<i64>>,
}

#[derive(Clone)]
struct Target {
    client: reqwest::Client,
    address: SocketAddr,
}

fn unix_time() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

async fn register(
    State(state): State<StateData>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    bytes: Bytes,
) -> StatusCode {
    let Some(mac) = headers
        .get("x-bring-signature")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| blake3::Hash::from_hex(v).ok())
    else {
        return StatusCode::UNAUTHORIZED;
    };
    let Ok(reg) = serde_json::from_slice::<Registration>(&bytes) else {
        return StatusCode::BAD_REQUEST;
    };
    let key = shares::ring_registration_key(&state.key, &reg.pin);
    if mac != shares::registration_mac(&key, &bytes) {
        return StatusCode::UNAUTHORIZED;
    }
    if reg.revision < 1 || reg.port == 0 || unix_time().abs_diff(reg.sent_at) > 180 {
        return StatusCode::BAD_REQUEST;
    }

    let address = SocketAddr::new(peer.ip(), reg.port);
    let mut rings = state.rings.write().expect("rings lock");
    rings.retain(|_, ring| ring.last_seen.elapsed() < LEASE);
    let previous = rings.get_mut(&reg.pin);
    let Some(registration) = reg.shares else {
        return match previous {
            Some(ring) if ring.revision == reg.revision && ring.address == address => {
                ring.last_seen = Instant::now();
                StatusCode::NO_CONTENT
            }
            _ => StatusCode::CONFLICT,
        };
    };
    if registration.len() > MAX_SHARES
        || registration
            .iter()
            .any(|entry| !shares::valid_token(&entry.hash))
    {
        return StatusCode::BAD_REQUEST;
    }
    let Ok(client) = bring_uniffi::share_proxy_client(reg.pin) else {
        return StatusCode::INTERNAL_SERVER_ERROR;
    };
    rings.insert(
        reg.pin,
        Ring {
            revision: reg.revision,
            address,
            last_seen: Instant::now(),
            client,
            shares: registration
                .into_iter()
                .map(|entry| (entry.hash, entry.expires_at))
                .collect(),
        },
    );
    StatusCode::NO_CONTENT
}

fn target(state: &StateData, token: &str) -> Option<Target> {
    if !shares::valid_token(token) {
        return None;
    }
    let hash = shares::hash_token(token);
    let rings = state.rings.read().expect("rings lock");
    let mut matches = rings.values().filter(|ring| {
        ring.last_seen.elapsed() < LEASE
            && ring
                .shares
                .get(&hash)
                .is_some_and(|expiry| expiry.is_none_or(|t| t > unix_time()))
    });
    let ring = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(Target {
        client: ring.client.clone(),
        address: ring.address,
    })
}

#[derive(Deserialize, serde::Serialize, Default)]
struct Location {
    #[serde(default)]
    dir: String,
    #[serde(default)]
    page: u32,
}

async fn browse(
    State(state): State<StateData>,
    Path(token): Path<String>,
    Query(location): Query<Location>,
) -> Response {
    let Some(upstream) = target(&state, &token) else {
        return unavailable(StatusCode::NOT_FOUND);
    };
    let response = upstream
        .client
        .get(format!("https://{}/api/v1/share/view", upstream.address))
        .bearer_auth(&token)
        .query(&location)
        .send()
        .await;
    let Ok(response) = response else {
        return unavailable(StatusCode::SERVICE_UNAVAILABLE);
    };
    if !response.status().is_success() {
        return unavailable(upstream_status(response.status()));
    }
    let Ok(view) = response.json::<View>().await else {
        return unavailable(StatusCode::SERVICE_UNAVAILABLE);
    };
    guest_headers(Html(render(&token, location, view)).into_response())
}

async fn file(
    State(state): State<StateData>,
    Path((token, id, action)): Path<(String, i64, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let path = match action.as_str() {
        "view" | "download" => format!("files/{id}"),
        "thumbnail" => format!("files/{id}/thumbnail"),
        _ => return unavailable(StatusCode::NOT_FOUND),
    };
    let Some(upstream) = target(&state, &token) else {
        return unavailable(StatusCode::NOT_FOUND);
    };
    let mut request = upstream
        .client
        .request(
            method,
            format!("https://{}/api/v1/share/{path}", upstream.address),
        )
        .bearer_auth(&token);
    for name in [header::RANGE, header::IF_RANGE] {
        if let Some(value) = headers.get(&name) {
            request = request.header(name, value);
        }
    }
    let Ok(response) = request.send().await else {
        return unavailable(StatusCode::SERVICE_UNAVAILABLE);
    };
    let status = response.status();
    if !status.is_success() && status != StatusCode::RANGE_NOT_SATISFIABLE {
        return unavailable(upstream_status(status));
    }
    let mut reply = Response::builder().status(status);
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
        header::ETAG,
        header::CONTENT_DISPOSITION,
    ] {
        if name == header::CONTENT_DISPOSITION && action == "download" {
            reply = reply.header(name, "attachment");
        } else if let Some(value) = response.headers().get(&name) {
            reply = reply.header(name, value);
        }
    }
    let mut reply = guest_headers(
        reply
            .body(Body::from_stream(response.bytes_stream()))
            .expect("valid upstream headers"),
    );
    reply
        .headers_mut()
        .insert("content-security-policy", "sandbox".parse().unwrap());
    reply
}

fn upstream_status(status: StatusCode) -> StatusCode {
    if status.is_client_error() {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

fn unavailable(status: StatusCode) -> Response {
    let message = if status == StatusCode::NOT_FOUND {
        "This share or file is unavailable."
    } else {
        "The Ring is temporarily unavailable. Try again shortly."
    };
    guest_headers((status, message).into_response())
}

fn guest_headers(mut response: Response) -> Response {
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        (
            "content-security-policy",
            "default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'",
        ),
    ] {
        response.headers_mut().insert(name, value.parse().unwrap());
    }
    response
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn folder_url(root: &str, dir: &str, page: u32) -> String {
    let mut url =
        reqwest::Url::parse(&format!("https://share.invalid{root}")).expect("validated token");
    if !dir.is_empty() {
        url.query_pairs_mut().append_pair("dir", dir);
    }
    if page > 0 {
        url.query_pairs_mut().append_pair("page", &page.to_string());
    }
    match url.query() {
        Some(query) => escape(&format!("{}?{query}", url.path())),
        None => escape(url.path()),
    }
}

fn render(token: &str, location: Location, view: View) -> String {
    let root = format!("/s/{token}");
    let title = escape(if location.dir.is_empty() {
        &view.name
    } else {
        location.dir.rsplit('/').next().unwrap_or(&view.name)
    });
    let mut html = format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1"><title>{title} · B-Ring</title>
<style>body{{margin:2rem auto;padding:0 1rem;max-width:70rem;font:1rem system-ui;color:#222;background:#fafafa}}a{{color:#2456ab}}ul{{list-style:none;padding:0}}.row{{display:flex;align-items:center;gap:1rem;padding:.65rem .2rem;border-bottom:1px solid #ddd;overflow-wrap:anywhere}}img{{width:64px;height:48px;object-fit:cover;border-radius:.25rem}}.name{{flex:1}}nav{{display:flex;gap:1rem;margin:1rem 0}}small{{color:#505050}}</style>
<h1>{title}</h1>"#
    );
    if !location.dir.is_empty() {
        let parent = location
            .dir
            .rsplit_once('/')
            .map_or("", |(parent, _)| parent);
        let back = folder_url(&root, parent, 0);
        let _ = write!(html, r#"<nav><a href="{back}">Parent folder</a></nav>"#);
    }
    if !view.folder
        && let Some(file) = view.files.first()
    {
        let media = format!("{root}/file/{}/view", file.id);
        match file.mime.as_deref() {
            Some("image/jpeg" | "image/png" | "image/gif" | "image/webp" | "image/avif") => {
                let _ = write!(
                    html,
                    r#"<img style="width:auto;height:auto;max-width:100%;max-height:70vh" alt="{title}" src="{media}">"#
                );
            }
            Some(mime) if mime.starts_with("video/") => {
                let _ = write!(
                    html,
                    r#"<video style="max-width:100%" controls preload="metadata" src="{media}"></video>"#
                );
            }
            Some(mime) if mime.starts_with("audio/") => {
                let _ = write!(
                    html,
                    r#"<audio controls preload="metadata" src="{media}"></audio>"#
                );
            }
            _ => {}
        }
    }
    html.push_str("<ul>");
    for name in view.folders {
        let dir = if location.dir.is_empty() {
            name.clone()
        } else {
            format!("{}/{name}", location.dir)
        };
        let href = folder_url(&root, &dir, 0);
        let _ = write!(
            html,
            r#"<li class="row"><a class="name" href="{href}">{}/</a></li>"#,
            escape(&name)
        );
    }
    for file in view.files {
        let id = file.id;
        let name = escape(&file.name);
        let _ = write!(
            html,
            r#"<li class="row"><a class="name" href="{root}/file/{id}/view">{name}</a>"#
        );
        if file.thumbnail {
            let _ = write!(
                html,
                r#"<a href="{root}/file/{id}/view"><img loading="lazy" alt="" src="{root}/file/{id}/thumbnail"></a>"#
            );
        }
        let _ = write!(
            html,
            r#"<a href="{root}/file/{id}/download" download="{name}">Download</a></li>"#
        );
    }
    html.push_str("</ul><nav>");
    if location.page > 0 {
        let previous = folder_url(&root, &location.dir, location.page - 1);
        let _ = write!(html, r#"<a href="{previous}">Previous</a>"#);
    }
    if view.has_more
        && let Some(page) = location.page.checked_add(1)
    {
        let next = folder_url(&root, &location.dir, page);
        let _ = write!(html, r#"<a href="{next}">Next</a>"#);
    }
    html.push_str("</nav></html>");
    html
}

async fn pulse(State(state): State<StateData>) -> impl IntoResponse {
    let (last, count) = *state.heartbeat.read().expect("heartbeat lock");
    let healthy = last.elapsed() <= state.heartbeat_interval.saturating_mul(3);
    let status = if healthy {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let verdict = if healthy { "pass" } else { "fail" };
    (
        status,
        Json(serde_json::json!({"status":verdict,"checks":{
            "heartbeat:age":[{"status":verdict,"observedValue":last.elapsed().as_secs(),"observedUnit":"s"}],
            "heartbeat:count":[{"status":verdict,"observedValue":count}]
        }})),
    )
}

async fn telemetry(State(state): State<StateData>) -> impl IntoResponse {
    let status = if state.heartbeat.read().expect("heartbeat lock").0.elapsed()
        <= state.heartbeat_interval.saturating_mul(3)
    {
        "pass"
    } else {
        "fail"
    };
    let rss = tokio::fs::read_to_string("/proc/self/status")
        .await
        .ok()
        .and_then(|s| {
            s.lines().find_map(|line| {
                line.strip_prefix("VmRSS:").and_then(|v| {
                    v.split_whitespace()
                        .next()?
                        .parse::<u64>()
                        .ok()?
                        .checked_mul(1024)
                })
            })
        });
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({"schema":3,"status":status,"process_rss_bytes":rss})),
    )
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let key = std::env::var("BRING_SHARE_REGISTRATION_KEY")?;
    if !shares::valid_token(&key) {
        return Err("invalid registration key".into());
    }
    let heartbeat_interval = Duration::from_secs(
        std::env::var("HOMESTACK_HEARTBEAT_SECONDS")
            .unwrap_or_else(|_| "60".into())
            .parse()?,
    );
    if heartbeat_interval.is_zero() {
        return Err("invalid heartbeat interval".into());
    }
    let state = StateData {
        key: Arc::from(key),
        rings: Default::default(),
        heartbeat: Arc::new(RwLock::new((Instant::now(), 0))),
        heartbeat_interval,
    };
    let public = Router::new()
        .route("/health/ready", get(pulse))
        .route("/health/live", get(pulse))
        .route("/.well-known/homestack/status", get(telemetry))
        .route("/s/{token}", get(browse))
        .route("/s/{token}/file/{id}/{action}", get(file))
        .with_state(state.clone());
    let private = Router::new()
        .route("/register", post(register))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .with_state(state.clone());
    let web = tokio::net::TcpListener::bind(
        std::env::var("BRING_SHARE_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".into()),
    )
    .await?;
    let registration = tokio::net::TcpListener::bind(
        std::env::var("BRING_SHARE_PRIVATE_LISTEN").unwrap_or_else(|_| "0.0.0.0:8081".into()),
    )
    .await?;
    let port = web.local_addr()?.port();
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let mut tick = tokio::time::interval(state.heartbeat_interval);
        loop {
            tick.tick().await;
            let probe = async {
                let mut socket =
                    tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
                socket.write_all(b"GET /health/live HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await?;
                let mut response = Vec::new();
                tokio::io::AsyncReadExt::read_to_end(&mut socket, &mut response).await?;
                Ok::<_, std::io::Error>(response.starts_with(b"HTTP/1.1 "))
            };
            if matches!(
                tokio::time::timeout(Duration::from_secs(3), probe).await,
                Ok(Ok(true))
            ) {
                let mut heartbeat = state.heartbeat.write().expect("heartbeat lock");
                *heartbeat = (Instant::now(), heartbeat.1 + 1);
            }
        }
    });
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let listeners = async {
        tokio::try_join!(
            axum::serve(web, public).into_future(),
            axum::serve(
                registration,
                private.into_make_service_with_connect_info::<SocketAddr>()
            )
            .into_future()
        )
    };
    tokio::select! {
        result = listeners => { result?; }
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
    Ok(())
}
