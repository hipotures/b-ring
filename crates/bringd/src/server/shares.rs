//! Share management by paired devices, and scoped read-only access for recipients.

use std::net::SocketAddr;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bring_core::RelPath;
use bring_core::db::DbError;
use bring_core::shares::{self, RegisteredShare, Registration, SharedFile, View};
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

#[derive(Clone, Deserialize, Serialize)]
pub struct Settings {
    private_url: String,
    public_url: String,
    key: String,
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
    client: reqwest::Client,
    lock: std::sync::Arc<tokio::sync::Mutex<()>>,
    online: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Sharing {
    pub(crate) fn new(pin: [u8; 32]) -> Result<Self, reqwest::Error> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Ok(Self {
            pin,
            port: Default::default(),
            client: reqwest::Client::builder()
                .use_rustls_tls()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(3))
                .build()?,
            lock: Default::default(),
            online: Default::default(),
        })
    }

    pub(crate) async fn run(self, db: Db, address: SocketAddr) {
        self.port
            .store(address.port(), std::sync::atomic::Ordering::Relaxed);
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            self.refresh(&db).await;
        }
    }

    async fn refresh(&self, db: &Db) -> bool {
        let _guard = self.lock.lock().await;
        let port = self.port.load(std::sync::atomic::Ordering::Relaxed);
        let online = if port == 0 {
            false
        } else {
            self.sync(db, port).await.unwrap_or(false)
        };
        self.online
            .store(online, std::sync::atomic::Ordering::Relaxed);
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
        let mut message = Registration {
            sent_at: now_secs(),
            revision,
            port,
            pin: self.pin,
            shares: None,
        };
        let status = send(&self.client, &settings, &message).await?;
        if status == StatusCode::NO_CONTENT {
            return Some(true);
        }
        if status != StatusCode::CONFLICT {
            return Some(false);
        }
        let (revision, registered) = db
            .call(|c| {
                let revision = c.query_row(REVISION, [], |r| r.get(0)).ok()?;
                let mut query = c
                    .prepare(
                        "SELECT token, expires_at FROM shares WHERE revoked = 0
                AND (expires_at IS NULL OR expires_at > ?1)",
                    )
                    .ok()?;
                let registered = query
                    .query_map([now_secs()], |r| {
                        Ok(RegisteredShare {
                            hash: shares::hash_token(&r.get::<_, String>(0)?),
                            expires_at: r.get(1)?,
                        })
                    })
                    .ok()?
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                Some((revision, registered))
            })
            .await?;
        message.revision = revision;
        message.sent_at = now_secs();
        message.shares = Some(registered);
        Some(send(&self.client, &settings, &message).await? == StatusCode::NO_CONTENT)
    }
}

async fn send(
    client: &reqwest::Client,
    settings: &Settings,
    msg: &Registration,
) -> Option<StatusCode> {
    let bytes = serde_json::to_vec(msg).ok()?;
    let signature = shares::registration_mac(&settings.key, &bytes);
    Some(
        client
            .post(format!("{}/register", settings.private_url))
            .header("x-bring-signature", signature.to_hex().as_str())
            .body(bytes)
            .send()
            .await
            .ok()?
            .status(),
    )
}

fn settings(c: &Connection) -> Result<Option<Settings>, DbError> {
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
    Json(mut req): Json<Settings>,
) -> Result<StatusCode, ApiError> {
    req.public_url = base(&req.public_url, true)?;
    req.private_url = base(&req.private_url, false)?;
    if !shares::valid_token(&req.key) {
        return Err(ApiError::bad_request(
            "use the 64-character HomeStack registration key",
        ));
    }
    req.key = shares::ring_registration_key(&req.key, &state.sharing.pin);
    let json = serde_json::to_string(&req).map_err(ApiError::internal)?;
    state
        .db
        .call(move |c| -> Result<(), DbError> {
            let tx = c.transaction()?;
            tx.execute(
                "INSERT INTO meta(key,value) VALUES ('sharing_config',?1)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [json],
            )?;
            tx.execute(ADVANCE, [])?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    state.sharing.refresh(&state.db).await;
    Ok(StatusCode::NO_CONTENT)
}

fn read_share(row: &rusqlite::Row<'_>, db: &Connection, base: &str) -> rusqlite::Result<Share> {
    let path: String = row.get(1)?;
    let file_id = row.get(2)?;
    let file_count = count_files(db, &path, file_id)?;
    Ok(Share {
        id: row.get(0)?,
        path,
        file_id,
        file_count,
        expires_at: row.get(3)?,
        revoked: row.get(4)?,
        url: format!("{base}/s/{}", row.get::<_, String>(5)?),
    })
}

pub async fn list(State(state): State<AppState>) -> Result<impl IntoResponse, ApiError> {
    let online = state
        .sharing
        .online
        .load(std::sync::atomic::Ordering::Relaxed);
    let list = state.db.call(move |c| -> Result<_, DbError> {
        let config = settings(c)?;
        let shares = if let Some(config) = &config {
            c.prepare("SELECT id, path, file_id, expires_at, revoked, token FROM shares ORDER BY id DESC")?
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
    let token = bring_core::Blake3Hash(random).to_string();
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

pub async fn revoke(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state
        .db
        .call(move |c| -> Result<(), DbError> {
            let tx = c.transaction()?;
            if tx.execute(
                "UPDATE shares SET revoked=1 WHERE id=?1 AND revoked=0",
                [id],
            )? > 0
            {
                tx.execute(ADVANCE, [])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
    state.sharing.refresh(&state.db).await;
    Ok(StatusCode::NO_CONTENT)
}

fn active(c: &Connection, token: &str) -> Result<(String, Option<i64>), ApiError> {
    if !shares::valid_token(token) || settings(c)?.is_none() {
        return Err(missing());
    }
    c.query_row(
        "SELECT path,file_id FROM shares WHERE token=?1 AND revoked=0
        AND (expires_at IS NULL OR expires_at>?2)",
        params![token, now_secs()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(DbError::from)?
    .ok_or_else(missing)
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

fn shared_file(row: FileRow) -> SharedFile {
    SharedFile {
        id: row.id,
        name: row.path.file_name().to_owned(),
        mime: row.mime,
        size: row.size,
        thumbnail: row.thumb.is_some(),
    }
}

#[derive(Deserialize)]
pub struct FolderQuery {
    #[serde(default)]
    dir: String,
    #[serde(default)]
    page: u32,
}

pub async fn view(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<FolderQuery>,
) -> Result<Json<View>, ApiError> {
    let token = auth::bearer(&headers).ok_or_else(missing)?;
    Ok(Json(
        state
            .db
            .call(move |c| -> Result<_, ApiError> {
                let (path, file) = active(c, &token)?;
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
                        files: vec![shared_file(row)],
                        has_more: false,
                    });
                }
                let full = if query.dir.is_empty() {
                    path
                } else {
                    let child = RelPath::new(&query.dir)
                        .map_err(|e| ApiError::bad_request(e.to_string()))?;
                    format!("{path}/{child}")
                };
                let prefix = format!("{full}/");
                let end = format!("{full}0");
                let sql = format!(
                    "WITH entries AS (
            SELECT id, substr(f.path, length(?1)+1) AS rel FROM files f
            WHERE f.path>=?1 AND f.path<?2 AND {VISIBLE}
        ), items AS (
            SELECT id, rel AS name FROM entries WHERE instr(rel,'/')=0
            UNION ALL
            SELECT DISTINCT NULL, substr(rel,1,instr(rel,'/')-1) FROM entries WHERE instr(rel,'/')>0
        )
        SELECT id,name FROM items ORDER BY id IS NOT NULL, name LIMIT ?3 OFFSET ?4"
                );
                let mut stmt = c.prepare(&sql).map_err(DbError::from)?;
                let entries = stmt
                    .query_map(
                        params![prefix, end, SIZE + 1, i64::from(query.page) * SIZE],
                        |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, String>(1)?)),
                    )
                    .map_err(DbError::from)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(DbError::from)?;
                if entries.is_empty() && !query.dir.is_empty() {
                    return Err(missing());
                }
                let has_more = entries.len() as i64 > SIZE;
                let mut folders = Vec::new();
                let mut files = Vec::new();
                for (id, name) in entries.into_iter().take(SIZE as usize) {
                    if let Some(id) = id {
                        if let Some(row) = store::file_by_id(c, id)? {
                            files.push(shared_file(row));
                        }
                    } else {
                        folders.push(name);
                    }
                }
                Ok(View {
                    name,
                    folder: true,
                    folders,
                    files,
                    has_more,
                })
            })
            .await?,
    ))
}

async fn scoped_file(state: &AppState, id: i64, headers: &HeaderMap) -> Result<FileRow, ApiError> {
    let token = auth::bearer(headers).ok_or_else(missing)?;
    state
        .db
        .call(move |c| {
            let (path, file) = active(c, &token)?;
            let row = visible_file(c, id)?.ok_or_else(missing)?;
            let allowed = match file {
                Some(file) => file == id && row.path.as_str() == path,
                None => row
                    .path
                    .as_str()
                    .strip_prefix(&path)
                    .is_some_and(|p| p.starts_with('/')),
            };
            allowed.then_some(row).ok_or_else(missing)
        })
        .await
}

pub async fn content(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let row = scoped_file(&state, id, &headers).await?;
    let root = state.root.clone();
    let copy = row.clone();
    let path = state
        .db
        .call(move |c| crate::library::disk_path(c, &root, &copy))
        .await?
        .ok_or_else(missing)?;
    files::shared_content(row, path, &headers).await
}

pub async fn thumbnail(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let row = scoped_file(&state, id, &headers).await?;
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
