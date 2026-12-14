//! Share management by paired devices, and scoped read-only access for recipients.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use bring_core::RelPath;
use bring_core::db::DbError;
use bring_core::shares::{
    self, Announcement, GatewaySettings, ShareCatalog, ShareRoute, SharedFile, SharedFolder, View,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{ApiError, AppState, auth, files};
use crate::devices::now_secs;
use crate::store::{self, Db, FileRow};

const REVISION: &str = "SELECT value FROM meta WHERE key = 'shares_revision'";
const ADVANCE: &str = "UPDATE meta SET value = value + 1 WHERE key = 'shares_revision'";
const VISIBLE: &str = "f.deleted = 0 AND
    NOT EXISTS (SELECT 1 FROM file_tags ft JOIN tags t ON t.id = ft.tag_id
        WHERE ft.file_id = f.id AND ft.via <> 'off'
          AND (t.kind = 'trash' OR t.id = (SELECT value FROM meta WHERE key = 'hidden_tag')))";
const SIZE: i64 = 100;
const ANNOUNCE_TIMEOUT: Duration = Duration::from_secs(5);

struct PendingCatalog {
    nonce: String,
    peers: Vec<IpAddr>,
    expires: Instant,
}

#[derive(Deserialize)]
pub struct Create {
    path: String,
    file_id: Option<i64>,
    valid_for_seconds: Option<i64>,
}

#[derive(Serialize)]
pub struct Share {
    id: i64,
    path: String,
    file_id: Option<i64>,
    expires_at: Option<i64>,
    revoked: bool,
    file_count: i64,
    url: String,
    views: i64,
    downloads: i64,
    bytes_sent: i64,
    visitors: i64,
    first_accessed_at: Option<i64>,
    last_accessed_at: Option<i64>,
}

#[derive(Serialize)]
pub struct ShareFileStat {
    file_id: i64,
    name: String,
    rel_dir: String,
    views: i64,
    downloads: i64,
    bytes_sent: i64,
    last_accessed_at: i64,
}

#[derive(Serialize)]
pub struct List {
    private_url: Option<String>,
    public_url: Option<String>,
    online: bool,
    shares: Vec<Share>,
}

#[derive(Clone)]
pub(crate) struct Sharing {
    pin: [u8; 32],
    port: std::sync::Arc<std::sync::atomic::AtomicU16>,
    catalog_nonce: std::sync::Arc<std::sync::Mutex<Option<PendingCatalog>>>,
    lock: std::sync::Arc<tokio::sync::Mutex<()>>,
    online: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Sharing {
    pub(crate) fn new(pin: [u8; 32]) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Self {
            pin,
            port: Default::default(),
            catalog_nonce: Default::default(),
            lock: Default::default(),
            online: Default::default(),
        }
    }

    pub(crate) async fn run(self, db: Db, address: SocketAddr) {
        self.port.store(address.port(), Ordering::Relaxed);
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            self.refresh(&db).await;
        }
    }

    async fn refresh(&self, db: &Db) -> bool {
        let _guard = self.lock.lock().await;
        let port = self.port.load(Ordering::Relaxed);
        let online = if port == 0 {
            false
        } else {
            self.sync(db, port).await.unwrap_or(false)
        };
        self.online.store(online, Ordering::Relaxed);
        online
    }

    async fn sync(&self, db: &Db, port: u16) -> Option<bool> {
        let (settings, revision) = db
            .call(|c| {
                let settings = settings(c).ok()??;
                let revision = c.query_row(REVISION, [], |r| r.get(0)).ok()?;
                Some((settings, revision))
            })
            .await?;
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).ok()?;
        let nonce = bring_core::codec::hex_encode(&bytes);
        let message = Announcement {
            revision,
            port,
            pin: self.pin,
            nonce: nonce.clone(),
        };
        let request = tokio::time::timeout(ANNOUNCE_TIMEOUT, self.announce(&settings, &message));
        let status = request.await;
        *self.catalog_nonce.lock().expect("catalog nonce lock") = None;
        Some(status.ok().flatten() == Some(StatusCode::NO_CONTENT))
    }
    async fn announce(
        &self,
        settings: &GatewaySettings,
        message: &Announcement,
    ) -> Option<StatusCode> {
        let url = reqwest::Url::parse(&format!("{}/register", settings.private_url)).ok()?;
        let host = url.host_str()?.trim_matches(['[', ']']);
        let port = url.port_or_known_default()?;
        let addresses: Vec<_> = tokio::net::lookup_host((host, port))
            .await
            .ok()?
            .filter(|address| shares::lan_address(address.ip()))
            .collect();
        if addresses.is_empty() {
            return None;
        }
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(host, &addresses)
            .build()
            .ok()?;
        *self.catalog_nonce.lock().expect("catalog nonce lock") = Some(PendingCatalog {
            nonce: message.nonce.clone(),
            peers: addresses.iter().map(|address| address.ip()).collect(),
            expires: Instant::now() + ANNOUNCE_TIMEOUT,
        });
        Some(client.post(url).json(message).send().await.ok()?.status())
    }
}

/// The gateway fetches the catalog over the existing Ring HTTPS listener.
pub async fn catalog(
    State(state): State<AppState>,
    lan: Option<Extension<crate::serve::LanHttps>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let (Some(_), Some(Extension(ConnectInfo(peer)))) = (lan, peer) else {
        return Err(missing());
    };
    let received = headers.get("x-bring-catalog").and_then(|v| v.to_str().ok());
    let permitted = {
        let mut pending = state
            .sharing
            .catalog_nonce
            .lock()
            .expect("catalog nonce lock");
        if pending.as_ref().is_some_and(|catalog| {
            Some(catalog.nonce.as_str()) == received
                && catalog.expires > Instant::now()
                && catalog
                    .peers
                    .iter()
                    .any(|ip| ip.to_canonical() == peer.ip().to_canonical())
        }) {
            pending.take();
            true
        } else {
            false
        }
    };
    if !permitted {
        return Err(missing());
    }
    let pin = state.sharing.pin;
    let catalog = state.db.call(move |c| -> Result<_, DbError> {
        let tx = c.transaction()?;
        let revision = tx.query_row(REVISION, [], |row| row.get(0))?;
        let shares = tx.prepare(
            "SELECT token FROM shares WHERE revoked = 0 AND (expires_at IS NULL OR expires_at > ?1)",
        )?
        .query_map([now_secs()], |row| {
            let token: String = row.get(0)?;
            Ok(ShareRoute {
                hash: shares::hash_token(&token),
                proof: shares::route_proof(&token, &pin),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
        tx.commit()?;
        Ok(ShareCatalog { revision, shares })
    }).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(catalog)))
}

fn settings(c: &Connection) -> Result<Option<GatewaySettings>, DbError> {
    let json: Option<String> = c
        .query_row(
            "SELECT value FROM meta WHERE key = 'sharing_config'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    json.map(|s| serde_json::from_str(&s).map_err(|_| DbError::CorruptMeta("sharing_config")))
        .transpose()
}

fn base(raw: &str, public: bool) -> Result<String, ApiError> {
    let u =
        reqwest::Url::parse(raw).map_err(|_| ApiError::bad_request("invalid service address"))?;
    if (public && u.scheme() != "https")
        || !matches!(u.scheme(), "http" | "https")
        || u.host().is_none()
        || u.path() != "/"
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err(ApiError::bad_request("expected a service origin"));
    }
    Ok(u.as_str().trim_end_matches('/').to_owned())
}

pub async fn configure(
    State(state): State<AppState>,
    Json(mut req): Json<GatewaySettings>,
) -> Result<StatusCode, ApiError> {
    req.public_url = base(&req.public_url, true)?;
    req.private_url = base(&req.private_url, false)?;
    let json = serde_json::to_string(&req).map_err(ApiError::internal)?;
    state
        .db
        .call(move |c| -> Result<(), DbError> {
            let tx = c.transaction()?;
            let changed = tx.execute(
                "INSERT INTO meta(key,value) VALUES ('sharing_config',?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value
                 WHERE meta.value <> excluded.value",
                [json],
            )?;
            if changed > 0 {
                tx.execute(ADVANCE, [])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    state.sharing.refresh(&state.db).await;
    Ok(StatusCode::NO_CONTENT)
}

fn read_share(row: &rusqlite::Row<'_>, db: &Connection, base: &str) -> rusqlite::Result<Share> {
    let id: i64 = row.get(0)?;
    let path: String = row.get(1)?;
    let file_id = row.get(2)?;
    let file_count = count_files(db, &path, file_id)?;
    let visitors: i64 = db.query_row(
        "SELECT COUNT(*) FROM share_visitors WHERE share_id = ?1",
        [id],
        |r| r.get(0),
    )?;
    Ok(Share {
        id,
        path,
        file_id,
        file_count,
        expires_at: row.get(3)?,
        revoked: row.get(4)?,
        url: format!("{base}/s/{}", row.get::<_, String>(5)?),
        views: row.get(6)?,
        downloads: row.get(7)?,
        bytes_sent: row.get(8)?,
        visitors,
        first_accessed_at: row.get(9)?,
        last_accessed_at: row.get(10)?,
    })
}

pub async fn list(State(state): State<AppState>) -> Result<impl IntoResponse, ApiError> {
    let online = state.sharing.online.load(Ordering::Relaxed);
    let list = state.db.call(move |c| -> Result<_, DbError> {
        let config = settings(c)?;
        let shares = if let Some(config) = &config {
            c.prepare("SELECT id, path, file_id, expires_at, revoked, token, views, downloads, bytes_sent, first_accessed_at, last_accessed_at FROM shares ORDER BY id DESC")?
                .query_map([], |r| read_share(r, c, &config.public_url))?
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        Ok(List {
            private_url: config.as_ref().map(|s| s.private_url.clone()),
            public_url: config.map(|s| s.public_url),
            online,
            shares,
        })
    }).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(list)))
}

pub async fn stats(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let rows = state
        .db
        .call(move |c| -> Result<_, ApiError> {
            let (share_path, single_file): (String, Option<i64>) = c
                .query_row(
                    "SELECT path, file_id FROM shares WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)?
                .ok_or_else(missing)?;
            let mut stmt = c
                .prepare(
                    "SELECT s.file_id, f.path, s.views, s.downloads, s.bytes_sent, s.last_accessed_at
                     FROM share_file_stats s
                     JOIN files f ON f.id = s.file_id
                     WHERE s.share_id = ?1 AND f.deleted = 0
                     ORDER BY s.last_accessed_at DESC, s.downloads DESC, s.views DESC
                     LIMIT 500",
                )
                .map_err(DbError::from)?;
            let out = stmt
                .query_map([id], |r| {
                    let full_path: String = r.get(1)?;
                    let name = full_path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&full_path)
                        .to_owned();
                    let rel_dir = if single_file.is_some() {
                        String::new()
                    } else {
                        full_path
                            .strip_prefix(&share_path)
                            .and_then(|rest| rest.strip_prefix('/'))
                            .and_then(|rel| rel.rsplit_once('/').map(|(d, _)| d.to_owned()))
                            .unwrap_or_default()
                    };
                    Ok(ShareFileStat {
                        file_id: r.get(0)?,
                        name,
                        rel_dir,
                        views: r.get(2)?,
                        downloads: r.get(3)?,
                        bytes_sent: r.get(4)?,
                        last_accessed_at: r.get(5)?,
                    })
                })
                .map_err(DbError::from)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(DbError::from)?;
            Ok(out)
        })
        .await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(rows)))
}

fn missing() -> ApiError {
    ApiError::not_found("share or item is unavailable")
}

pub async fn create(
    State(state): State<AppState>,
    Json(req): Json<Create>,
) -> Result<impl IntoResponse, ApiError> {
    let path = RelPath::new(&req.path).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let expires = match req.valid_for_seconds {
        None => None,
        Some(seconds) if seconds > 0 => Some(
            now_secs()
                .checked_add(seconds)
                .ok_or_else(|| ApiError::bad_request("invalid expiry"))?,
        ),
        _ => return Err(ApiError::bad_request("invalid expiry")),
    };
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(ApiError::internal)?;
    let token = shares::share_token(&random, &state.sharing.pin);
    let share = state
        .db
        .call(move |c| -> Result<_, ApiError> {
            let tx = c.transaction().map_err(DbError::from)?;
            let config =
                settings(&tx)?.ok_or_else(|| ApiError::bad_request("sharing is not configured"))?;
            if let Some(id) = req.file_id {
                let file = visible_file(&tx, id)?.ok_or_else(missing)?;
                if file.path != path {
                    return Err(missing());
                }
            }
            let file_count = count_files(&tx, path.as_str(), req.file_id).map_err(DbError::from)?;
            if file_count == 0 {
                return Err(missing());
            }
            tx.execute(
                "INSERT INTO shares(token,path,file_id,expires_at) VALUES (?1,?2,?3,?4)",
                params![token, path, req.file_id, expires],
            )
            .map_err(DbError::from)?;
            let id = tx.last_insert_rowid();
            tx.execute(ADVANCE, []).map_err(DbError::from)?;
            tx.commit().map_err(DbError::from)?;
            Ok(Share {
                id,
                path: path.to_string(),
                file_id: req.file_id,
                expires_at: expires,
                revoked: false,
                file_count,
                url: format!("{}/s/{token}", config.public_url),
                views: 0,
                downloads: 0,
                bytes_sent: 0,
                visitors: 0,
                first_accessed_at: None,
                last_accessed_at: None,
            })
        })
        .await?;
    let online = state.sharing.refresh(&state.db).await;
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({
            "id": share.id, "url": share.url, "online": online
        })),
    ))
}

#[derive(Deserialize, Default)]
pub struct DeleteQuery {
    #[serde(default)]
    purge: bool,
}

pub async fn revoke(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<DeleteQuery>,
) -> Result<StatusCode, ApiError> {
    state
        .db
        .call(move |c| -> Result<(), DbError> {
            let tx = c.transaction()?;
            let changed = if q.purge {
                tx.execute("DELETE FROM shares WHERE id=?1", [id])?
            } else {
                tx.execute(
                    "UPDATE shares SET revoked=1 WHERE id=?1 AND revoked=0",
                    [id],
                )?
            };
            if changed > 0 {
                tx.execute(ADVANCE, [])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    state.sharing.refresh(&state.db).await;
    Ok(StatusCode::NO_CONTENT)
}

fn active(c: &Connection, token: &str) -> Result<(i64, String, Option<i64>), ApiError> {
    if token.len() > 129 || settings(c)?.is_none() {
        return Err(missing());
    }
    c.query_row(
        "SELECT id, path, file_id FROM shares WHERE token=?1 AND revoked=0
        AND (expires_at IS NULL OR expires_at>?2)",
        params![token, now_secs()],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(DbError::from)?
    .ok_or_else(missing)
}

fn visitor_hash(stream_key: &[u8; 32], share_id: i64, headers: &HeaderMap) -> Option<String> {
    let raw = headers
        .get("x-bring-visitor")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)?;
    let input = format!("{share_id}:{raw}");
    let hash = blake3::keyed_hash(stream_key, input.as_bytes());
    Some(bring_core::codec::hex_encode(&hash.as_bytes()[..16]))
}

fn record_access_in_conn(
    c: &Connection,
    share_id: i64,
    file_id: Option<i64>,
    visitor: Option<&str>,
    add_views: i64,
    add_downloads: i64,
    add_bytes: i64,
) {
    let now = now_secs();
    let _ = c.execute(
        "UPDATE shares
         SET views = views + ?2,
             downloads = downloads + ?3,
             bytes_sent = bytes_sent + ?4,
             first_accessed_at = COALESCE(first_accessed_at, ?5),
             last_accessed_at = ?5
         WHERE id = ?1",
        params![share_id, add_views, add_downloads, add_bytes, now],
    );
    if let Some(fid) = file_id {
        let _ = c.execute(
            "INSERT INTO share_file_stats(share_id, file_id, views, downloads, bytes_sent, last_accessed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(share_id, file_id) DO UPDATE SET
               views = share_file_stats.views + excluded.views,
               downloads = share_file_stats.downloads + excluded.downloads,
               bytes_sent = share_file_stats.bytes_sent + excluded.bytes_sent,
               last_accessed_at = excluded.last_accessed_at",
            params![share_id, fid, add_views, add_downloads, add_bytes, now],
        );
    }
    if let Some(vhash) = visitor {
        let _ = c.execute(
            "INSERT INTO share_visitors(share_id, visitor_hash, first_seen_at, last_seen_at, views, downloads, bytes_sent)
             VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6)
             ON CONFLICT(share_id, visitor_hash) DO UPDATE SET
               last_seen_at = excluded.last_seen_at,
               views = share_visitors.views + excluded.views,
               downloads = share_visitors.downloads + excluded.downloads,
               bytes_sent = share_visitors.bytes_sent + excluded.bytes_sent",
            params![share_id, vhash, now, add_views, add_downloads, add_bytes],
        );
    }
}

async fn record_access(
    db: &Db,
    share_id: i64,
    file_id: Option<i64>,
    visitor: Option<String>,
    add_views: i64,
    add_downloads: i64,
    add_bytes: i64,
) {
    let _ = db
        .call(move |c| {
            record_access_in_conn(
                c,
                share_id,
                file_id,
                visitor.as_deref(),
                add_views,
                add_downloads,
                add_bytes,
            );
        })
        .await;
}

fn visible_file(c: &Connection, id: i64) -> Result<Option<FileRow>, DbError> {
    let visible: bool = c.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM files f WHERE f.id=?1 AND {VISIBLE})"),
        [id],
        |r| r.get(0),
    )?;
    if visible {
        store::file_by_id(c, id)
    } else {
        Ok(None)
    }
}

fn count_files(c: &Connection, path: &str, file_id: Option<i64>) -> rusqlite::Result<i64> {
    match file_id {
        Some(id) => c.query_row(
            &format!("SELECT COUNT(*) FROM files f WHERE f.id=?1 AND f.path=?2 AND {VISIBLE}"),
            params![id, path],
            |r| r.get(0),
        ),
        None => c.query_row(
            &format!("SELECT COUNT(*) FROM files f WHERE f.path>=?1 AND f.path<?2 AND {VISIBLE}"),
            params![format!("{path}/"), format!("{path}0")],
            |r| r.get(0),
        ),
    }
}

fn shared_file(row: FileRow, share_root: &str, single_file: bool) -> SharedFile {
    let rel_dir = if single_file {
        String::new()
    } else {
        row.path
            .as_str()
            .strip_prefix(share_root)
            .and_then(|rest| rest.strip_prefix('/'))
            .and_then(|rel| rel.rsplit_once('/').map(|(d, _)| d.to_owned()))
            .unwrap_or_default()
    };
    SharedFile {
        id: row.id,
        name: row.path.file_name().to_owned(),
        rel_dir,
        mime: row.mime,
        size: row.size,
        mtime: row.mtime_ns.div_euclid(1_000_000_000),
        thumbnail: row.thumb.is_some(),
    }
}

fn kind_filter_value(kind: Option<&str>) -> Option<&'static str> {
    match kind {
        Some("image") => Some("image"),
        Some("video") => Some("video"),
        Some("audio") => Some("audio"),
        Some("document" | "pdf") => Some("document"),
        Some("archive") => Some("archive"),
        Some("other") => Some("other"),
        _ => None,
    }
}

#[derive(Deserialize)]
pub struct FolderQuery {
    #[serde(default)]
    dir: String,
    #[serde(default)]
    page: u32,
    #[serde(default)]
    sort: Option<String>,
    #[serde(default)]
    desc: Option<bool>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    kind: Option<String>,
}

pub async fn view(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FolderQuery>,
) -> Result<Json<View>, ApiError> {
    let token = auth::bearer(&headers).ok_or_else(missing)?;
    let is_initial = query.page == 0
        && query.dir.is_empty()
        && query.q.as_deref().map(str::trim).unwrap_or("").is_empty()
        && query.kind.is_none();
    let stream_key = state.stream_key;
    let visitor_raw = headers
        .get("x-bring-visitor")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    Ok(Json(
        state
            .db
            .call(move |c| -> Result<_, ApiError> {
                let (share_id, path, file) = active(c, &token)?;
                if is_initial {
                    let vhash = visitor_raw
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && s.len() <= 128)
                        .map(|raw| {
                            let h = blake3::keyed_hash(&stream_key, format!("{share_id}:{raw}").as_bytes());
                            bring_core::codec::hex_encode(&h.as_bytes()[..16])
                        });
                    record_access_in_conn(c, share_id, file, vhash.as_deref(), 1, 0, 0);
                }
                let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                if let Some(id) = file {
                    if !query.dir.is_empty() || query.page != 0 {
                        return Err(missing());
                    }
                    let row = visible_file(c, id)?
                        .filter(|r| r.path.as_str() == path)
                        .ok_or_else(missing)?;
                    return Ok(View {
                        name,
                        folder: false,
                        folders: Vec::new(),
                        folder_stats: Vec::new(),
                        kinds: Vec::new(),
                        files: vec![shared_file(row, &path, true)],
                        total_files: 1,
                        has_more: false,
                    });
                }
                let full = if query.dir.is_empty() {
                    path.clone()
                } else {
                    let child = RelPath::new(&query.dir)
                        .map_err(|e| ApiError::bad_request(e.to_string()))?;
                    format!("{path}/{child}")
                };
                let prefix = format!("{full}/");
                let end = format!("{full}0");
                let search = query
                    .q
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let kind_filter = kind_filter_value(query.kind.as_deref());
                let searching = search.is_some() || kind_filter.is_some();

                // Verify the requested subfolder exists inside the share.
                if !query.dir.is_empty() {
                    let exists: bool = c
                        .query_row(
                            &format!(
                                "SELECT EXISTS(SELECT 1 FROM files f WHERE f.path>=?1 AND f.path<?2 AND {VISIBLE})"
                            ),
                            params![prefix, end],
                            |r| r.get(0),
                        )
                        .map_err(DbError::from)?;
                    if !exists {
                        return Err(missing());
                    }
                }

                // Kind distribution for this folder and its subfolders (page 0).
                let kinds = if query.page == 0 {
                    let k_sql = if search.is_some() {
                        format!(
                            "SELECT f.kind, COUNT(*) FROM files f
                             WHERE f.path>=?1 AND f.path<?2 AND {VISIBLE}
                               AND instr(lower(substr(f.path, length(?1)+1)), lower(?3)) > 0
                             GROUP BY f.kind"
                        )
                    } else {
                        format!(
                            "SELECT f.kind, COUNT(*) FROM files f
                             WHERE f.path>=?1 AND f.path<?2 AND {VISIBLE}
                             GROUP BY f.kind"
                        )
                    };
                    let mut stmt = c.prepare(&k_sql).map_err(DbError::from)?;
                    if let Some(q_str) = search {
                        stmt.query_map(params![prefix, end, q_str], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
                        })
                        .map_err(DbError::from)?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(DbError::from)?
                    } else {
                        stmt.query_map(params![prefix, end], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
                        })
                        .map_err(DbError::from)?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(DbError::from)?
                    }
                } else {
                    Vec::new()
                };

                // Subfolders of `full` (only when not searching/filtering by kind, on page 0).
                let mut folders = Vec::new();
                let mut folder_stats = Vec::new();
                if !searching && query.page == 0 {
                    let mut stmt = c
                        .prepare(&format!(
                            "SELECT substr(rel, 1, instr(rel, '/') - 1) AS sub, COUNT(*), COALESCE(SUM(size), 0)
                             FROM (SELECT substr(f.path, length(?1)+1) AS rel, f.size FROM files f
                                   WHERE f.path>=?1 AND f.path<?2 AND {VISIBLE})
                             WHERE instr(rel, '/') > 0
                             GROUP BY sub
                             ORDER BY sub COLLATE NOCASE ASC"
                        ))
                        .map_err(DbError::from)?;
                    let rows = stmt
                        .query_map(params![prefix, end], |r| {
                            Ok(SharedFolder {
                                name: r.get(0)?,
                                files: r.get::<_, i64>(1)? as u64,
                                bytes: r.get::<_, i64>(2)? as u64,
                            })
                        })
                        .map_err(DbError::from)?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(DbError::from)?;
                    for sf in rows {
                        folders.push(sf.name.clone());
                        folder_stats.push(sf);
                    }
                }

                // Files in `full` (or in the subtree when searching/filtering).
                let sort_key = query.sort.as_deref().unwrap_or("date");
                let desc = query.desc.unwrap_or(sort_key != "name");
                let order = match (sort_key, desc) {
                    ("name", true) => "rel COLLATE NOCASE DESC, f.id DESC",
                    ("name", false) => "rel COLLATE NOCASE ASC, f.id ASC",
                    ("size", true) => "f.size DESC, f.id DESC",
                    ("size", false) => "f.size ASC, f.id ASC",
                    (_, false) => "f.mtime_ns ASC, f.id ASC",
                    (_, true) => "f.mtime_ns DESC, f.id DESC",
                };
                let mut conds = vec![
                    "f.path >= ?1".to_owned(),
                    "f.path < ?2".to_owned(),
                    VISIBLE.to_owned(),
                ];
                if !searching {
                    conds.push("instr(substr(f.path, length(?1)+1), '/') = 0".to_owned());
                }
                if let Some(kf) = kind_filter {
                    conds.push(format!("f.kind = '{kf}'"));
                }
                if search.is_some() {
                    conds.push("instr(lower(substr(f.path, length(?1)+1)), lower(?3)) > 0".to_owned());
                }
                let where_sql = conds.join(" AND ");
                let total_files: i64 = if let Some(q_str) = search {
                    c.query_row(
                        &format!("SELECT COUNT(*) FROM files f WHERE {where_sql}"),
                        params![prefix, end, q_str],
                        |r| r.get(0),
                    )
                    .map_err(DbError::from)?
                } else {
                    c.query_row(
                        &format!("SELECT COUNT(*) FROM files f WHERE {where_sql}"),
                        params![prefix, end],
                        |r| r.get(0),
                    )
                    .map_err(DbError::from)?
                };

                let ids_sql = if search.is_some() {
                    format!(
                        "SELECT f.id, substr(f.path, length(?1)+1) AS rel FROM files f
                         WHERE {where_sql}
                         ORDER BY {order}
                         LIMIT ?4 OFFSET ?5"
                    )
                } else {
                    format!(
                        "SELECT f.id, substr(f.path, length(?1)+1) AS rel FROM files f
                         WHERE {where_sql}
                         ORDER BY {order}
                         LIMIT ?3 OFFSET ?4"
                    )
                };
                let mut stmt = c.prepare(&ids_sql).map_err(DbError::from)?;
                let offset = i64::from(query.page) * SIZE;
                let file_ids: Vec<i64> = if let Some(q_str) = search {
                    stmt.query_map(params![prefix, end, q_str, SIZE + 1, offset], |r| r.get(0))
                        .map_err(DbError::from)?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(DbError::from)?
                } else {
                    stmt.query_map(params![prefix, end, SIZE + 1, offset], |r| r.get(0))
                        .map_err(DbError::from)?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(DbError::from)?
                };
                let has_more = file_ids.len() as i64 > SIZE;
                let mut files = Vec::new();
                for id in file_ids.into_iter().take(SIZE as usize) {
                    if let Some(row) = store::file_by_id(c, id)? {
                        files.push(shared_file(row, &path, false));
                    }
                }
                Ok(View {
                    name,
                    folder: true,
                    folders,
                    folder_stats,
                    kinds,
                    files,
                    total_files: total_files as u64,
                    has_more,
                })
            })
            .await?,
    ))
}

async fn share_scope(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(String, Option<i64>, crate::meta::Scope), ApiError> {
    let token = auth::bearer(headers).ok_or_else(missing)?;
    state
        .db
        .call(move |c| {
            let (_, path, file) = active(c, &token)?;
            let scope = match file {
                Some(id) => crate::meta::Scope::File(id),
                None => crate::meta::Scope::Prefix(format!("{path}/"), format!("{path}0")),
            };
            Ok((path, file, scope))
        })
        .await
}

pub async fn calendar(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<crate::meta::Calendar>, ApiError> {
    let (_, _, scope) = share_scope(&state, &headers).await?;
    let meta = state.meta.clone();
    let cal = tokio::task::spawn_blocking(move || meta.calendar_in(&scope))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(cal))
}

#[derive(Deserialize)]
pub struct DayQuery {
    date: String,
    #[serde(default)]
    kind: Option<crate::meta::Kind>,
    #[serde(default)]
    offset: i64,
    #[serde(default = "default_day_limit")]
    limit: i64,
}

fn default_day_limit() -> i64 {
    240
}

pub async fn day(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DayQuery>,
) -> Result<Json<Vec<SharedFile>>, ApiError> {
    if q.date.len() != 10
        || !q
            .date
            .bytes()
            .enumerate()
            .all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() })
    {
        return Err(ApiError::bad_request("expected YYYY-MM-DD"));
    }
    let (path, file, scope) = share_scope(&state, &headers).await?;
    let meta = state.meta.clone();
    let limit = q.limit.clamp(1, 500);
    let offset = q.offset.max(0);
    let date = q.date;
    let kind = q.kind;
    let ids = tokio::task::spawn_blocking(move || meta.taken_on_in(&date, kind, offset, limit, &scope))
        .await
        .map_err(ApiError::internal)??;
    let single = file.is_some();
    let files = state
        .db
        .call(move |c| -> Result<_, DbError> {
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(row) = store::file_by_id(c, id)? {
                    out.push(shared_file(row, &path, single));
                }
            }
            Ok(out)
        })
        .await?;
    Ok(Json(files))
}

pub async fn points(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<crate::meta::Points>, ApiError> {
    let (_, _, scope) = share_scope(&state, &headers).await?;
    let meta = state.meta.clone();
    let pts = tokio::task::spawn_blocking(move || meta.points_in(&scope))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(pts))
}

#[derive(Deserialize)]
pub struct ByIdQuery {
    ids: String,
}

pub async fn files_by_id(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ByIdQuery>,
) -> Result<Json<Vec<SharedFile>>, ApiError> {
    let token = auth::bearer(&headers).ok_or_else(missing)?;
    let ids = q
        .ids
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.trim().parse::<i64>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ApiError::bad_request("invalid ids"))?;
    if ids.len() > 500 {
        return Err(ApiError::bad_request("at most 500 ids"));
    }
    let files = state
        .db
        .call(move |c| -> Result<_, ApiError> {
            let (_, path, file) = active(c, &token)?;
            let single = file.is_some();
            let mut out = Vec::new();
            for id in ids {
                let Some(row) = visible_file(c, id)? else {
                    continue;
                };
                let allowed = match file {
                    Some(fid) => fid == id && row.path.as_str() == path,
                    None => row
                        .path
                        .as_str()
                        .strip_prefix(&path)
                        .is_some_and(|p| p.starts_with('/')),
                };
                if allowed {
                    out.push(shared_file(row, &path, single));
                }
            }
            Ok(out)
        })
        .await?;
    Ok(Json(files))
}

pub async fn preview(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (share_id, row) = scoped_file(&state, id, &headers).await?;
    let root = state.root.clone();
    let copy = row.clone();
    let disk = state
        .db
        .call(move |c| crate::library::disk_path(c, &root, &copy))
        .await?
        .ok_or_else(missing)?;
    let key = crate::thumbs::preview_key(id, &row.stat());
    let thumbs = state.thumbs.clone();
    let mime = row.mime.clone();
    let path = tokio::task::spawn_blocking(move || thumbs.preview(&disk, mime.as_deref(), &key))
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(missing)?;
    let bytes = tokio::fs::read(&path).await.map_err(|_| missing())?;
    let vhash = visitor_hash(&state.stream_key, share_id, &headers);
    record_access(&state.db, share_id, Some(id), vhash, 1, 0, bytes.len() as i64).await;
    let raw_name = row.path.file_name();
    let stem = raw_name.rsplit_once('.').map_or(raw_name, |(s, _)| s);
    let safe: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') { c } else { '_' })
        .collect();
    let disp = format!("inline; filename=\"{}.jpg\"", if safe.is_empty() { "preview" } else { &safe });
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg".to_owned()),
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (header::CONTENT_DISPOSITION, disp),
        ],
        bytes,
    )
        .into_response())
}

pub async fn file_meta(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Json<crate::meta::FileMeta>, ApiError> {
    let _ = scoped_file(&state, id, &headers).await?;
    let (meta, root) = (state.meta.clone(), state.root.clone());
    let found = tokio::task::spawn_blocking(move || meta.file(&root, id))
        .await
        .map_err(ApiError::internal)??;
    found.map(Json).ok_or_else(missing)
}

async fn scoped_file(
    state: &AppState,
    id: i64,
    headers: &HeaderMap,
) -> Result<(i64, FileRow), ApiError> {
    let token = auth::bearer(headers).ok_or_else(missing)?;
    state
        .db
        .call(move |c| {
            let (share_id, path, file) = active(c, &token)?;
            let row = visible_file(c, id)?.ok_or_else(missing)?;
            let allowed = match file {
                Some(file) => file == id && row.path.as_str() == path,
                None => row
                    .path
                    .as_str()
                    .strip_prefix(&path)
                    .is_some_and(|p| p.starts_with('/')),
            };
            allowed.then_some((share_id, row)).ok_or_else(missing)
        })
        .await
}

pub async fn content(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    method: axum::http::Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (share_id, row) = scoped_file(&state, id, &headers).await?;
    let root = state.root.clone();
    let copy = row.clone();
    let path = state
        .db
        .call(move |c| crate::library::disk_path(c, &root, &copy))
        .await?
        .ok_or_else(missing)?;
    let resp = files::shared_content(row, path, &headers).await?;
    if method == axum::http::Method::GET && resp.status().is_success() {
        let len = resp
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let first_range = resp.status() == StatusCode::OK
            || resp
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("bytes 0-"));
        let vhash = visitor_hash(&state.stream_key, share_id, &headers);
        record_access(
            &state.db,
            share_id,
            Some(id),
            vhash,
            0,
            i64::from(first_range),
            len,
        )
        .await;
    }
    Ok(resp)
}

pub async fn thumbnail(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (_, row) = scoped_file(&state, id, &headers).await?;
    let hash = row.thumb.ok_or_else(missing)?;
    let bytes = tokio::fs::read(state.thumbs.path_of(&hash))
        .await
        .map_err(|_| missing())?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}
