use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::{
    Json, Router,
    routing::{get, post},
};
use bring_core::shares::{self, Announcement, GatewayDiscovery, ShareCatalog, View};
use serde::Deserialize;

include!(concat!(env!("OUT_DIR"), "/assets.rs"));

const LEASE: Duration = Duration::from_secs(180);
const MAX_SHARES: usize = 10_000;
const MAX_RINGS: usize = 1024;
const MAX_RINGS_PER_ADDRESS: usize = 8;

#[derive(Clone)]
struct StateData {
    rings: Arc<RwLock<HashMap<[u8; 32], Ring>>>,
    discovery_key: [u8; 32],
    heartbeat: Arc<RwLock<(Instant, u64)>>,
    heartbeat_interval: Duration,
}

struct Ring {
    revision: i64,
    address: SocketAddr,
    last_seen: Instant,
    client: reqwest::Client,
    shares: HashMap<String, String>,
}

#[derive(Clone)]
struct Target {
    client: reqwest::Client,
    address: SocketAddr,
}

async fn register(
    State(state): State<StateData>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(reg): Json<Announcement>,
) -> StatusCode {
    if !shares::lan_address(peer.ip())
        || reg.revision < 1
        || reg.port == 0
        || !shares::valid_token(&reg.nonce)
    {
        return StatusCode::BAD_REQUEST;
    }

    let address = SocketAddr::new(peer.ip(), reg.port);
    {
        let mut rings = state.rings.write().expect("rings lock");
        rings.retain(|_, ring| ring.last_seen.elapsed() < LEASE);
        if let Some(ring) = rings.get_mut(&reg.pin)
            && ring.address == address
            && ring.revision == reg.revision
        {
            ring.last_seen = Instant::now();
            return StatusCode::NO_CONTENT;
        }
    }

    // Only the address of the connection is dialled, and only over the
    // existing Ring certificate. No path, token or upstream URL arrives here.
    let Ok(client) = bring_uniffi::share_proxy_client(reg.pin) else {
        return StatusCode::INTERNAL_SERVER_ERROR;
    };
    let request = client
        .get(format!("https://{address}/api/v1/share/catalog"))
        .header("x-bring-catalog", reg.nonce)
        .timeout(Duration::from_secs(3));
    let Ok(response) = request
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
    else {
        return StatusCode::BAD_GATEWAY;
    };
    // Read a bounded catalog even if a LAN peer omits Content-Length.
    let mut response = response;
    let mut body = Vec::new();
    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(_) => return StatusCode::BAD_GATEWAY,
        };
        if body.len() + chunk.len() > 2 * 1024 * 1024 {
            return StatusCode::PAYLOAD_TOO_LARGE;
        }
        body.extend_from_slice(&chunk);
    }
    let Ok(catalog) = serde_json::from_slice::<ShareCatalog>(&body) else {
        return StatusCode::BAD_GATEWAY;
    };
    if catalog.revision < reg.revision
        || catalog.shares.len() > MAX_SHARES
        || catalog
            .shares
            .iter()
            .any(|entry| !shares::valid_token(&entry.hash) || !shares::valid_token(&entry.proof))
    {
        return StatusCode::BAD_GATEWAY;
    }

    let mut rings = state.rings.write().expect("rings lock");
    if rings
        .get(&reg.pin)
        .is_some_and(|ring| ring.revision > catalog.revision)
    {
        return StatusCode::CONFLICT;
    }
    if !rings.contains_key(&reg.pin)
        && (rings.len() >= MAX_RINGS
            || rings
                .values()
                .filter(|ring| ring.address.ip() == address.ip())
                .count()
                >= MAX_RINGS_PER_ADDRESS)
    {
        return StatusCode::TOO_MANY_REQUESTS;
    }
    rings.insert(
        reg.pin,
        Ring {
            revision: catalog.revision,
            address,
            last_seen: Instant::now(),
            client,
            shares: catalog
                .shares
                .into_iter()
                .map(|route| (route.hash, route.proof))
                .collect(),
        },
    );
    StatusCode::NO_CONTENT
}

fn target(state: &StateData, token: &str) -> Option<Target> {
    if token.len() > 129 {
        return None;
    }
    let hash = shares::hash_token(token);
    let rings = state.rings.read().expect("rings lock");
    let mut matches = rings.iter().filter(|(pin, ring)| {
        ring.last_seen.elapsed() < LEASE
            && shares::token_matches_ring(token, pin)
            && ring
                .shares
                .get(&hash)
                .is_some_and(|proof| *proof == shares::route_proof(token, pin))
    });
    let (_, ring) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(Target {
        client: ring.client.clone(),
        address: ring.address,
    })
}

/// Only a caller that can reach this public gateway learns the proof key for
/// its discovery request. This endpoint returns no address or Ring information.
async fn discovery_key(
    State(state): State<StateData>,
    Path(challenge): Path<String>,
) -> impl IntoResponse {
    if !shares::valid_token(&challenge) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let key = blake3::keyed_hash(&state.discovery_key, challenge.as_bytes());
    (
        [(header::CACHE_CONTROL, "no-store")],
        key.to_hex().to_string(),
    )
        .into_response()
}

async fn discover(socket: tokio::net::UdpSocket, key: [u8; 32], port: u16) -> std::io::Result<()> {
    let mut packet = [0; 128];
    loop {
        let (size, peer) = socket.recv_from(&mut packet).await?;
        if !shares::lan_address(peer.ip()) {
            continue;
        }
        let Ok(challenge) = std::str::from_utf8(&packet[..size]) else {
            continue;
        };
        if !shares::valid_token(challenge) {
            continue;
        }
        let route = tokio::net::UdpSocket::bind("0.0.0.0:0").await?;
        if route.connect(peer).await.is_err() {
            continue;
        }
        let address = SocketAddr::new(route.local_addr()?.ip(), port);
        let proof_key = blake3::keyed_hash(&key, challenge.as_bytes());
        let reply = GatewayDiscovery {
            address,
            proof: shares::discovery_proof(proof_key.as_bytes(), address),
        };
        if let Ok(reply) = serde_json::to_vec(&reply) {
            let _ = socket.send_to(&reply, peer).await;
        }
    }
}

#[derive(Deserialize, serde::Serialize, Default)]
struct Location {
    #[serde(default)]
    dir: String,
    #[serde(default)]
    page: u32,
}

fn visitor_ip(headers: &HeaderMap, peer: SocketAddr) -> String {
    if let Some(ip) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
    {
        return ip.to_owned();
    }
    if let Some(ip) = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
    {
        return ip.to_owned();
    }
    peer.ip().to_string()
}

async fn browse(
    State(state): State<StateData>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    Query(location): Query<Location>,
    headers: HeaderMap,
) -> Response {
    let Some(upstream) = target(&state, &token) else {
        return unavailable(StatusCode::NOT_FOUND);
    };
    let response = upstream
        .client
        .get(format!("https://{}/api/v1/share/view", upstream.address))
        .bearer_auth(&token)
        .header("x-bring-visitor", visitor_ip(&headers, peer))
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

async fn asset(Path(path): Path<String>) -> Response {
    let Some((_, bytes)) = ASSETS.iter().find(|(p, _)| *p == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = match path.rsplit('.').next().unwrap_or_default() {
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "woff2" => "font/woff2",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "html" => "text/html; charset=utf-8",
        _ => "application/octet-stream",
    };
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "public, max-age=86400"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        *bytes,
    )
        .into_response()
}

async fn proxy_json(
    state: &StateData,
    token: &str,
    upstream_path: &str,
    raw_query: Option<String>,
    visitor: Option<&str>,
) -> Response {
    let Some(upstream) = target(state, token) else {
        return unavailable(StatusCode::NOT_FOUND);
    };
    let mut url = format!("https://{}/api/v1/share/{upstream_path}", upstream.address);
    if let Some(q) = raw_query
        && !q.is_empty()
    {
        url.push('?');
        url.push_str(&q);
    }
    let mut req = upstream.client.get(url).bearer_auth(token);
    if let Some(v) = visitor {
        req = req.header("x-bring-visitor", v);
    }
    let Ok(response) = req.send().await else {
        return unavailable(StatusCode::SERVICE_UNAVAILABLE);
    };
    let status = response.status();
    if !status.is_success() {
        return unavailable(upstream_status(status));
    }
    let Ok(bytes) = response.bytes().await else {
        return unavailable(StatusCode::SERVICE_UNAVAILABLE);
    };
    guest_headers(
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            bytes,
        )
            .into_response(),
    )
}

async fn api_view(
    State(state): State<StateData>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    RawQuery(q): RawQuery,
    headers: HeaderMap,
) -> Response {
    let v = visitor_ip(&headers, peer);
    proxy_json(&state, &token, "view", q, Some(&v)).await
}

async fn api_calendar(State(state): State<StateData>, Path(token): Path<String>) -> Response {
    proxy_json(&state, &token, "calendar", None, None).await
}

async fn api_day(
    State(state): State<StateData>,
    Path(token): Path<String>,
    RawQuery(q): RawQuery,
) -> Response {
    proxy_json(&state, &token, "day", q, None).await
}

async fn api_points(State(state): State<StateData>, Path(token): Path<String>) -> Response {
    proxy_json(&state, &token, "points", None, None).await
}

async fn api_files_by_id(
    State(state): State<StateData>,
    Path(token): Path<String>,
    RawQuery(q): RawQuery,
) -> Response {
    proxy_json(&state, &token, "files/by-id", q, None).await
}

async fn api_file_meta(
    State(state): State<StateData>,
    Path((token, id)): Path<(String, i64)>,
) -> Response {
    proxy_json(&state, &token, &format!("files/{id}/meta"), None, None).await
}

async fn file(
    State(state): State<StateData>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((token, id, action)): Path<(String, i64, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let path = match action.as_str() {
        "view" | "download" => format!("files/{id}"),
        "thumbnail" => format!("files/{id}/thumbnail"),
        "preview" => format!("files/{id}/preview"),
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
        .bearer_auth(&token)
        .header("x-bring-visitor", visitor_ip(&headers, peer));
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
            "default-src 'self'; img-src 'self' data: blob: https://tile.openstreetmap.org https://server.arcgisonline.com; media-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self'; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'",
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
    let boot = serde_json::json!({
        "base": root,
        "name": view.name,
        "folder": view.folder,
        "initial_dir": location.dir,
        "initial": view,
    });
    let boot_json = serde_json::to_string(&boot)
        .unwrap_or_else(|_| "{}".into())
        .replace("</", "<\\/");

    let mut noscript = String::new();
    let _ = write!(noscript, "<h1>{title}</h1><ul>");
    for name in &view.folders {
        let dir = if location.dir.is_empty() {
            name.clone()
        } else {
            format!("{}/{name}", location.dir)
        };
        let href = folder_url(&root, &dir, 0);
        let _ = write!(
            noscript,
            r#"<li><a href="{href}">{}/</a></li>"#,
            escape(name)
        );
    }
    for file in &view.files {
        let id = file.id;
        let name = escape(&file.name);
        let _ = write!(
            noscript,
            r#"<li><a href="{root}/file/{id}/view">{name}</a> <a href="{root}/file/{id}/download" download="{name}">Download</a></li>"#
        );
    }
    noscript.push_str("</ul>");

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} · B-Ring</title>
<link rel="icon" href="/s/_assets/icon.svg" type="image/svg+xml">
<link rel="stylesheet" href="/s/_assets/vendor/the-mechanics/fonts.css">
<link rel="stylesheet" href="/s/_assets/vendor/the-mechanics/the-mechanics.css">
<link rel="stylesheet" href="/s/_assets/share.css">
<script src="/s/_assets/theme.js"></script>
</head>
<body class="tm-root">
<main id="app" class="bs-shell"><noscript>{noscript}</noscript></main>
<script id="share-boot" type="application/json">{boot_json}</script>
<script type="module" src="/s/_assets/share.js"></script>
</body>
</html>"#
    )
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
    let heartbeat_interval = Duration::from_secs(
        std::env::var("HOMESTACK_HEARTBEAT_SECONDS")
            .unwrap_or_else(|_| "60".into())
            .parse()?,
    );
    if heartbeat_interval.is_zero() {
        return Err("invalid heartbeat interval".into());
    }
    let mut key = [0; 32];
    getrandom::fill(&mut key)?;
    let state = StateData {
        discovery_key: key,
        rings: Default::default(),
        heartbeat: Arc::new(RwLock::new((Instant::now(), 0))),
        heartbeat_interval,
    };
    let public = Router::new()
        .route("/health/ready", get(pulse))
        .route("/health/live", get(pulse))
        .route("/.well-known/homestack/status", get(telemetry))
        .route("/s/_assets/{*path}", get(asset))
        .route("/s/_discover/{challenge}", get(discovery_key))
        .route("/s/{token}", get(browse))
        .route("/s/{token}/api/view", get(api_view))
        .route("/s/{token}/api/calendar", get(api_calendar))
        .route("/s/{token}/api/day", get(api_day))
        .route("/s/{token}/api/points", get(api_points))
        .route("/s/{token}/api/files/by-id", get(api_files_by_id))
        .route("/s/{token}/api/files/{id}/meta", get(api_file_meta))
        .route("/s/{token}/file/{id}/{action}", get(file))
        .with_state(state.clone());
    let private = Router::new()
        .route("/register", post(register))
        .layer(DefaultBodyLimit::max(4096))
        .with_state(state.clone());
    let web = tokio::net::TcpListener::bind(
        std::env::var("BRING_SHARE_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".into()),
    )
    .await?;
    let registration = tokio::net::TcpListener::bind(
        std::env::var("BRING_SHARE_PRIVATE_LISTEN").unwrap_or_else(|_| "0.0.0.0:8081".into()),
    )
    .await?;
    let registration_port = registration.local_addr()?.port();
    let discovery = tokio::net::UdpSocket::bind(("0.0.0.0", registration_port)).await?;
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
            axum::serve(
                web,
                public.into_make_service_with_connect_info::<SocketAddr>()
            )
            .into_future(),
            discover(discovery, key, registration_port),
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
