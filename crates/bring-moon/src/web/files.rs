//! The Ring's files for the browser: folder listings, thumbnails and file
//! content with HTTP Range (image preview, download, video seeking).
//!
//! Content comes from the local copy when this computer has it (same size as
//! the index says), otherwise from the Ring in chunks through the engine's
//! pinned session. The browser never talks to the Ring itself.
//!
//! Ring files are untrusted: an HTML or SVG file served from this origin could
//! run script with the session cookie. So every content response carries
//! `Content-Security-Policy: sandbox` (opaque origin, no script), and only
//! images, audio, video and PDFs are sent inline; everything else is an
//! `application/octet-stream` attachment.

use std::io::SeekFrom;
use std::sync::Arc;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bring_uniffi::{
    Entry, EntryState, FacetCount, FieldFacet, FieldFilter, FieldInfo, FileQuery, FileSort,
    FolderSummary, StateCounts, TagVia,
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::{ApiError, ApiResult, Web, blocking};

/// Bytes fetched from the Ring per request when streaming a file.
/// Ring reads start small so the first bytes arrive fast (a video player
/// often reads a little, jumps to the end for the MP4 index and back), then
/// grow to `CHUNK` for throughput.
const FIRST_CHUNK: u64 = 256 << 10;
const CHUNK: u64 = 4 << 20;
/// Files per listing page at most.
const MAX_PAGE: u32 = 500;
const CONTENT_CSP: &str = "sandbox; default-src 'none'; img-src 'self'; media-src 'self'; \
                           style-src 'unsafe-inline'";

#[derive(Deserialize)]
pub(super) struct BrowseQuery {
    #[serde(default)]
    dir: String,
    /// `local`, `synced` or `remote`; all when absent.
    state: Option<String>,
    #[serde(default)]
    offset: u32,
    limit: Option<u32>,
    /// `image`, `video`, `audio`, `document`, `archive` or `other`.
    kind: Option<String>,
    /// An extension within `kind` (`""`: names without one).
    ext: Option<String>,
    /// Words in the file name.
    q: Option<String>,
    /// `newest` (default), `oldest`, `name`, `name-desc`, `largest`, `smallest`, `type`,
    /// or `field:<name>` (a metadata field, smallest first unless `desc`).
    sort: Option<String>,
    #[serde(default)]
    desc: bool,
    /// Order of the list at the top of a Ring: `added` (default, when the
    /// files reached the Ring) or `newest` (the files' own dates).
    recent: Option<String>,
    /// Tags the files must have, one per line.
    tags: Option<String>,
    /// Tags the files must not have, one per line.
    not: Option<String>,
    /// Metadata the files must have, `name=value` per line.
    fields: Option<String>,
    /// Only the files in the Ring's Trash.
    #[serde(default)]
    trash: bool,
}

impl BrowseQuery {
    fn filter(&self) -> Filter {
        Filter {
            dir: self.dir.clone(),
            state: self.state.clone(),
            kind: self.kind.clone(),
            ext: self.ext.clone(),
            q: self.q.clone(),
            tags: self.tags.clone(),
            not: self.not.clone(),
            fields: self.fields.clone(),
            trash: self.trash,
        }
    }
}

/// What the page filters by (also the body of the tag-all requests).
#[derive(Deserialize, Default, Clone)]
pub(super) struct Filter {
    #[serde(default)]
    pub dir: String,
    pub state: Option<String>,
    pub kind: Option<String>,
    pub ext: Option<String>,
    pub q: Option<String>,
    pub tags: Option<String>,
    pub not: Option<String>,
    /// Metadata the files must have, `name=value` per line (values of one
    /// field: any of them).
    pub fields: Option<String>,
    /// Only the files in the Trash (all of the Ring).
    #[serde(default)]
    pub trash: bool,
}

fn lines(s: Option<&str>) -> Vec<String> {
    s.unwrap_or("")
        .lines()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Filter {
    /// The engine query, and whether it searches (the whole subtree)
    /// rather than lists one folder.
    pub fn query(
        &self,
        sort: FileSort,
        offset: u32,
        limit: u32,
    ) -> Result<(FileQuery, bool), ApiError> {
        let state = parse_state(self.state.as_deref())?;
        let kind = self.kind.clone().filter(|k| !k.is_empty() && k != "all");
        let ext = self.ext.clone().filter(|_| kind.is_some());
        let name = self.q.clone().filter(|s| !s.trim().is_empty());
        let tags = lines(self.tags.as_deref());
        let without_tags = lines(self.not.as_deref());
        let fields: Vec<FieldFilter> = lines(self.fields.as_deref())
            .into_iter()
            .filter_map(|l| {
                let (n, v) = l.split_once('=')?;
                Some(FieldFilter {
                    name: n.trim().to_owned(),
                    value: v.trim().to_owned(),
                })
            })
            .collect();
        let found = self.trash
            || kind.is_some()
            || name.is_some()
            || !tags.is_empty()
            || !without_tags.is_empty()
            || !fields.is_empty();
        Ok((
            FileQuery {
                dir: if self.trash {
                    String::new()
                } else {
                    self.dir.trim_matches('/').to_owned()
                },
                deep: found,
                state,
                kind,
                ext,
                name,
                tags,
                without_tags,
                trash: self.trash,
                sort,
                offset,
                limit,
                fields,
                sort_field: None,
                sort_desc: false,
            },
            found,
        ))
    }
}

#[derive(Serialize)]
pub(super) struct FileDto {
    id: i64,
    /// The file's id on the Ring (its metadata is asked for by it).
    ring_file_id: Option<i64>,
    name: String,
    ring_path: String,
    size: u64,
    /// Unix seconds.
    mtime: i64,
    mime: Option<String>,
    thumb: Option<String>,
    /// `local`, `synced` or `remote`.
    state: &'static str,
    local_path: Option<String>,
    upload_pending: bool,
    last_error: Option<String>,
    /// Android app package or download address (see `Entry::source`).
    source: Option<String>,
    /// When it reached the Ring (Unix seconds), if known.
    added: Option<i64>,
    /// `[name, via]`: via is `user`, `folder`, `rule` or `source`.
    tags: Vec<(String, &'static str)>,
    /// In the Ring's Trash.
    trashed: bool,
    /// From a metadata patch (a dictated description).
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
}

#[derive(Serialize)]
pub(super) struct FolderDto {
    name: String,
    path: String,
    files: u64,
    bytes: u64,
    /// A library of the Ring (or a folder in one): shown with a full folder.
    library: bool,
}

impl From<FolderSummary> for FolderDto {
    fn from(f: FolderSummary) -> Self {
        Self {
            name: f.name,
            path: f.path,
            files: f.files,
            bytes: f.bytes,
            library: f.library,
        }
    }
}

#[derive(Serialize)]
pub(super) struct CountsDto {
    all: u64,
    local: u64,
    synced: u64,
    remote: u64,
}

#[derive(Serialize)]
pub(super) struct BrowseDto {
    dir: String,
    folders: Vec<FolderDto>,
    files: Vec<FileDto>,
    total_files: u64,
    /// Files under `dir`, subfolders included, per state (for the filter).
    counts: CountsDto,
    /// Files under `dir`, subfolders included, per type: `[type, count]`.
    kinds: Vec<(String, u64)>,
    /// Per extension within the type asked for: `[ext, count]`.
    exts: Vec<(String, u64)>,
    /// Tags of the matches (of the subtree when not searching), most used
    /// first: `[tag, count]`.
    tags: Vec<(String, u64)>,
    /// Every tag's color the Ring gave it (0..7): `[tag, color]`.
    tag_colors: Vec<(String, u8)>,
    /// Metadata fields of the matches (of the subtree when not searching),
    /// most files first.
    fields: Vec<FieldDto>,
    /// A type, extension or name was asked for: `files` are matches from the
    /// whole subtree and there are no `folders`.
    found: bool,
    /// At the top of a Ring only: the files that reached it last.
    recent: Vec<FileDto>,
    /// Files in the Ring's Trash.
    trash_count: u64,
}

#[derive(Serialize)]
pub(super) struct FieldDto {
    name: String,
    files: u64,
    numeric: bool,
}

impl From<FieldInfo> for FieldDto {
    fn from(f: FieldInfo) -> Self {
        Self {
            name: f.name,
            files: f.files,
            numeric: f.numeric,
        }
    }
}

/// A field with its most used values: `values` are `[value, count]`.
#[derive(Serialize)]
pub(super) struct FieldFacetDto {
    name: String,
    files: u64,
    numeric: bool,
    distinct: u64,
    values: Vec<(String, u64)>,
    min: Option<String>,
    max: Option<String>,
}

impl From<FieldFacet> for FieldFacetDto {
    fn from(f: FieldFacet) -> Self {
        Self {
            name: f.name,
            files: f.files,
            numeric: f.numeric,
            distinct: f.distinct,
            values: pairs(f.values),
            min: f.min,
            max: f.max,
        }
    }
}

/// How many "recently added" files the top of a Ring shows.
const RECENT: u32 = 9;

/// The sort asked for: a metadata field's name, or one of the fixed ones.
fn parse_sort(s: Option<&str>) -> Result<(FileSort, Option<String>), ApiError> {
    if let Some(name) = s.and_then(|s| s.strip_prefix("field:")) {
        return Ok((FileSort::Newest, Some(name.to_owned())));
    }
    Ok((parse_fixed_sort(s)?, None))
}

fn parse_fixed_sort(s: Option<&str>) -> Result<FileSort, ApiError> {
    Ok(match s.unwrap_or("newest") {
        "" | "newest" => FileSort::Newest,
        "oldest" => FileSort::Oldest,
        "name" => FileSort::NameAsc,
        "name-desc" => FileSort::NameDesc,
        "largest" => FileSort::Largest,
        "smallest" => FileSort::Smallest,
        "type" => FileSort::Type,
        "added" => FileSort::Added,
        other => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("unknown sort {other:?}"),
            ));
        }
    })
}

pub(super) fn pairs(v: Vec<FacetCount>) -> Vec<(String, u64)> {
    v.into_iter().map(|c| (c.value, c.files)).collect()
}

fn state_name(s: EntryState) -> &'static str {
    match s {
        EntryState::LocalOnly => "local",
        EntryState::Synced => "synced",
        EntryState::RemoteOnly => "remote",
    }
}

pub(super) fn parse_state(s: Option<&str>) -> Result<Option<EntryState>, ApiError> {
    Ok(match s {
        None | Some("" | "all") => None,
        Some("local") => Some(EntryState::LocalOnly),
        Some("synced") => Some(EntryState::Synced),
        Some("remote") => Some(EntryState::RemoteOnly),
        Some(other) => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("unknown state {other:?}"),
            ));
        }
    })
}

impl From<Entry> for FileDto {
    fn from(e: Entry) -> Self {
        Self {
            name: e
                .ring_path
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned(),
            id: e.id,
            ring_file_id: e.remote_file_id,
            size: e.size,
            mtime: e.mtime_ns.div_euclid(1_000_000_000),
            mime: e.mime,
            thumb: e.thumb,
            state: state_name(e.state),
            local_path: e.local_path,
            upload_pending: e.upload_pending,
            last_error: e.last_error,
            source: e.source,
            added: e.added_at,
            tags: e
                .tags
                .into_iter()
                .map(|t| {
                    let via = match t.via {
                        TagVia::User => "user",
                        TagVia::Folder => "folder",
                        TagVia::Rule => "rule",
                        TagVia::Source => "source",
                    };
                    (t.name, via)
                })
                .collect(),
            trashed: e.trashed,
            description: e.description,
            title: e.title,
            ring_path: e.ring_path,
        }
    }
}

impl From<StateCounts> for CountsDto {
    fn from(c: StateCounts) -> Self {
        Self {
            all: c.all,
            local: c.local_only,
            synced: c.synced,
            remote: c.remote_only,
        }
    }
}

/// One folder: subfolders, a page of its files and counts. With a type,
/// extension or name asked for, the matching files of the whole subtree instead.
pub(super) async fn browse(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
    Query(q): Query<BrowseQuery>,
) -> ApiResult<BrowseDto> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        let (sort, sort_field) = parse_sort(q.sort.as_deref())?;
        let limit = q.limit.unwrap_or(200).clamp(1, MAX_PAGE);
        let filter = q.filter();
        let (mut query, found) = filter.query(sort, q.offset, limit)?;
        query.sort_field = sort_field;
        query.sort_desc = q.desc;
        let (state, dir) = (query.state, query.dir.clone());
        let page = app.moon.find_files_for(r.ring_id.clone(), query.clone())?;
        let tag_colors = app.moon.tag_colors_for(r.ring_id.clone())?;
        // The type and tag counts are always for the whole subtree (the
        // chips search it); a plain folder page only lists its own files.
        let (kinds, exts, tags, fields) = if found {
            (page.kinds, page.exts, page.tags, page.fields)
        } else {
            let deep = app.moon.find_files_for(
                r.ring_id.clone(),
                FileQuery {
                    deep: true,
                    limit: 0,
                    ..query.clone()
                },
            )?;
            (deep.kinds, deep.exts, deep.tags, deep.fields)
        };
        let folders = if found {
            Vec::new()
        } else {
            app.moon
                .folders_for(r.ring_id.clone(), dir.clone(), state)?
        };
        let recent_sort = match q.recent.as_deref() {
            None | Some("" | "added") => FileSort::Added,
            Some("newest") => FileSort::Newest,
            Some(other) => {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    format!("unknown recent {other:?}"),
                ));
            }
        };
        let recent = if dir.is_empty() && !found && q.offset == 0 {
            app.moon
                .find_files_for(
                    r.ring_id.clone(),
                    FileQuery {
                        deep: true,
                        sort: recent_sort,
                        offset: 0,
                        limit: RECENT,
                        ..query
                    },
                )?
                .files
                .into_iter()
                .filter(|e| e.remote_file_id.is_some())
                .map(FileDto::from)
                .collect()
        } else {
            Vec::new()
        };
        let trash_count = app.moon.trash_count_for(r.ring_id.clone())?;
        let counts = app.moon.dir_counts_for(r.ring_id, dir.clone())?;
        Ok(Json(BrowseDto {
            dir,
            folders: folders.into_iter().map(FolderDto::from).collect(),
            files: page.files.into_iter().map(FileDto::from).collect(),
            total_files: page.total,
            counts: counts.into(),
            kinds: pairs(kinds),
            exts: pairs(exts),
            tags: pairs(tags),
            tag_colors: tag_colors.into_iter().map(|t| (t.name, t.color)).collect(),
            fields: fields.into_iter().map(FieldDto::from).collect(),
            found,
            recent,
            trash_count,
        }))
    })
    .await
}

/// The metadata fields of what the filter finds, each with its most used
/// values among the files found without that field's own filter.
pub(super) async fn fields(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
    Query(req): Query<BrowseQuery>,
) -> ApiResult<Vec<FieldFacetDto>> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        let (mut q, _) = req.filter().query(FileSort::Newest, 0, 0)?;
        q.deep = true;
        // `limit`: values per field at most.
        let limit = req.limit.unwrap_or(12).clamp(1, 200);
        let facets = app.moon.field_facets_for(r.ring_id, q, limit)?;
        Ok(Json(facets.into_iter().map(FieldFacetDto::from).collect()))
    })
    .await
}

/// A thumbnail from the Ring. Its id is a content hash, so it never changes.
pub(super) async fn thumb(
    State(web): State<Arc<Web>>,
    Path((ring, thumb)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let app = web.app.clone();
    let bytes = blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        Ok(app.moon.thumbnail_for(r.ring_id, thumb)?)
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (
                header::CACHE_CONTROL,
                "private, max-age=31536000, immutable",
            ),
        ],
        bytes,
    )
        .into_response())
}

/// A photo's screen-size preview from the Ring; the browser keeps it, so
/// going back and forth does not ask the Ring again.
pub(super) async fn file_preview(
    State(web): State<Arc<Web>>,
    Path((ring, id)): Path<(String, i64)>,
) -> Result<Response, ApiError> {
    let app = web.app.clone();
    let bytes = blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        let e = app.moon.entry(id)?;
        let file_id = e
            .remote_file_id
            .filter(|_| e.ring_id == r.ring_id)
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "not on the Ring".into()))?;
        Ok(app.moon.file_preview_for(r.ring_id, file_id)?)
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, max-age=86400"),
        ],
        bytes,
    )
        .into_response())
}

/// The Ring file behind a Moon entry of `ring`.
fn ring_file(app: &crate::app::App, ring: &str, id: i64) -> Result<(String, i64), ApiError> {
    let r = app.pick_ring(Some(ring))?;
    let e = app.moon.entry(id)?;
    let file_id = e
        .remote_file_id
        .filter(|_| e.ring_id == r.ring_id)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "not on the Ring".into()))?;
    Ok((r.ring_id, file_id))
}

/// Start zooming into a picture at full resolution (the Ring keeps its
/// tiles for this Moon until it leaves the picture).
pub(super) async fn zoom_open(
    State(web): State<Arc<Web>>,
    Path((ring, id)): Path<(String, i64)>,
) -> Result<Response, ApiError> {
    let app = web.app.clone();
    let json = blocking(move || {
        let (ring_id, file_id) = ring_file(&app, &ring, id)?;
        Ok(app.moon.zoom_open_for(ring_id, file_id)?)
    })
    .await?;
    Ok(([(header::CONTENT_TYPE, "application/json")], json).into_response())
}

pub(super) async fn zoom_tile(
    State(web): State<Arc<Web>>,
    Path((ring, id, level, x, y)): Path<(String, i64, u32, u32, u32)>,
) -> Result<Response, ApiError> {
    let app = web.app.clone();
    let bytes = blocking(move || {
        let (ring_id, file_id) = ring_file(&app, &ring, id)?;
        Ok(app.moon.zoom_tile_for(ring_id, file_id, level, x, y)?)
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, max-age=3600"),
        ],
        bytes,
    )
        .into_response())
}

/// Left the picture: the Ring frees its tiles.
pub(super) async fn zoom_close(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
) -> Result<StatusCode, ApiError> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        Ok(app.moon.zoom_close_for(r.ring_id)?)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A Ring file's thumbnail by the file (for files without one yet: the Ring
/// makes it now).
pub(super) async fn file_thumb(
    State(web): State<Arc<Web>>,
    Path((ring, id)): Path<(String, i64)>,
) -> Result<Response, ApiError> {
    let app = web.app.clone();
    let bytes = blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        let e = app.moon.entry(id)?;
        let file_id = e
            .remote_file_id
            .filter(|_| e.ring_id == r.ring_id)
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such file".into()))?;
        Ok(app.moon.file_thumbnail_for(r.ring_id, file_id)?)
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "private, max-age=86400"),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
pub(super) struct ByRingIdQuery {
    /// Ring file ids, comma separated.
    ids: String,
}

/// Files by their ids on the Ring (a schema's files, say), in that order.
pub(super) async fn by_ring_id(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
    Query(q): Query<ByRingIdQuery>,
) -> ApiResult<Vec<FileDto>> {
    let app = web.app.clone();
    let ids = q
        .ids
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.trim().parse::<i64>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| {
            ApiError(
                StatusCode::BAD_REQUEST,
                "ids: numbers separated by commas".into(),
            )
        })?;
    if ids.len() > 5000 {
        return Err(ApiError(StatusCode::BAD_REQUEST, "at most 5000 ids".into()));
    }
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        let found = app.moon.entries_by_ring_file_ids(r.ring_id, ids)?;
        Ok(Json(found.into_iter().map(FileDto::from).collect()))
    })
    .await
}

/// The Ring's external libraries (empty from a Ring without them).
pub(super) async fn libraries(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
) -> Result<Response, ApiError> {
    let app = web.app.clone();
    let json = blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        Ok(app
            .moon
            .libraries_json_for(r.ring_id)
            .unwrap_or_else(|_| "[]".into()))
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        json,
    )
        .into_response())
}

#[derive(Deserialize)]
pub(super) struct ContentQuery {
    /// Any value: send as an attachment (Save as…).
    download: Option<String>,
}

#[derive(Clone)]
pub(super) enum Source {
    Local(std::path::PathBuf),
    Ring { ring_id: String, file_id: i64 },
}

/// The starts of recently streamed Ring files (first chunks, MP4 index
/// reads), so going back to a video, or a preview prefetched by the viewer,
/// starts without a Ring round trip. At most `HEADS` × `FIRST_CHUNK` (16 MiB).
static HEAD_CACHE: std::sync::Mutex<std::collections::VecDeque<(HeadKey, Bytes)>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
const HEADS: usize = 64;
type HeadKey = (String, i64, u64, u64);

/// One range from the Ring; small reads go through `HEAD_CACHE`. A dropped
/// response cancels nothing here, the read finishes (one chunk at most).
async fn ring_read(
    moon: Arc<bring_uniffi::Moon>,
    ring_id: String,
    file_id: i64,
    pos: u64,
    n: u64,
) -> std::io::Result<Bytes> {
    let key: HeadKey = (ring_id.clone(), file_id, pos, n);
    let cacheable = n <= FIRST_CHUNK;
    if cacheable {
        let cache = HEAD_CACHE.lock().expect("head cache");
        if let Some((_, b)) = cache.iter().find(|(k, _)| *k == key) {
            return Ok(b.clone());
        }
    }
    let t0 = std::time::Instant::now();
    let chunk = tokio::task::spawn_blocking(move || moon.read_range_for(ring_id, file_id, pos, n))
        .await
        .map_err(std::io::Error::other)?
        .map_err(std::io::Error::other)?;
    if chunk.is_empty() {
        return Err(std::io::Error::other("the Ring sent no data"));
    }
    let took = t0.elapsed();
    if took >= super::SLOW {
        eprintln!(
            "bring-moon: slow Ring read: file {file_id}, {} KiB at {pos} took {} ms ({:.1} MB/s)",
            chunk.len() >> 10,
            took.as_millis(),
            chunk.len() as f64 / took.as_secs_f64() / 1e6
        );
    }
    let chunk = Bytes::from(chunk);
    if cacheable {
        let mut cache = HEAD_CACHE.lock().expect("head cache");
        if !cache.iter().any(|(k, _)| *k == key) {
            if cache.len() >= HEADS {
                cache.pop_front();
            }
            cache.push_back((key, chunk.clone()));
        }
    }
    Ok(chunk)
}

/// The file's entry and where its bytes are: the local copy when it is
/// intact, else the Ring.
pub(super) async fn resolve(web: &Web, ring: String, id: i64) -> Result<(Entry, Source), ApiError> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        let e = app.moon.entry(id)?;
        if e.ring_id != r.ring_id {
            return Err(ApiError(StatusCode::NOT_FOUND, "no such file".into()));
        }
        let local = e
            .local_path
            .as_ref()
            .map(std::path::PathBuf::from)
            .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == e.size));
        let source = match (local, e.remote_file_id) {
            (Some(p), _) => Source::Local(p),
            (None, Some(file_id)) => Source::Ring {
                ring_id: r.ring_id,
                file_id,
            },
            (None, None) => {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    "the local copy is gone and the file is not on the Ring yet".into(),
                ));
            }
        };
        Ok((e, source))
    })
    .await
}

/// The whole file or the one byte range asked for.
pub(super) async fn content(
    State(web): State<Arc<Web>>,
    Path((ring, id)): Path<(String, i64)>,
    Query(q): Query<ContentQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (entry, source) = resolve(&web, ring, id).await?;

    let size = entry.size;
    let range = match headers.get(header::RANGE).map(|v| v.to_str().unwrap_or("")) {
        None => None,
        Some(v) => match parse_range(v, size) {
            Some(r) => Some(r),
            None => {
                return Ok((
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [(header::CONTENT_RANGE, format!("bytes */{size}"))],
                )
                    .into_response());
            }
        },
    };
    let (start, end) = range.unwrap_or((0, size.saturating_sub(1)));
    let len = if size == 0 { 0 } else { end - start + 1 };

    let body = match source {
        Source::Local(path) => {
            let mut f = tokio::fs::File::open(&path)
                .await
                .map_err(|e| ApiError(StatusCode::NOT_FOUND, format!("{}: {e}", path.display())))?;
            f.seek(SeekFrom::Start(start))
                .await
                .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            Body::from_stream(tokio_util::io::ReaderStream::new(f.take(len)))
        }
        Source::Ring { ring_id, file_id } => {
            let moon = web.app.moon.clone();
            // Read-ahead: while one chunk goes to the browser, the next is
            // already being read from the Ring.
            type Pending = tokio::task::JoinHandle<std::io::Result<Bytes>>;
            let read = move |pos: u64, n: u64| -> Pending {
                let (moon, ring_id) = (moon.clone(), ring_id.clone());
                tokio::spawn(ring_read(moon, ring_id, file_id, pos, n))
            };
            let first = (len > 0).then(|| read(start, FIRST_CHUNK.min(len)));
            let stream = futures_util::stream::try_unfold(
                (start, FIRST_CHUNK, first),
                move |(pos, step, pending): (u64, u64, Option<Pending>)| {
                    let read = read.clone();
                    async move {
                        let Some(pending) = pending else {
                            return Ok(None);
                        };
                        let chunk = pending.await.map_err(std::io::Error::other)??;
                        let next = pos + chunk.len() as u64;
                        let step = (step * 2).min(CHUNK);
                        let ahead = (next <= end).then(|| read(next, step.min(end - next + 1)));
                        Ok::<_, std::io::Error>(Some((chunk, (next, step, ahead))))
                    }
                },
            );
            Body::from_stream(stream)
        }
    };

    let name = entry.ring_path.rsplit('/').next().unwrap_or("file");
    let mime = entry.mime.as_deref().unwrap_or("application/octet-stream");
    let inline = q.download.is_none() && is_inline(mime);
    let mut resp = Response::new(body);
    *resp.status_mut() = if range.is_some() {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let h = resp.headers_mut();
    let ct = if inline {
        mime
    } else {
        "application/octet-stream"
    };
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(ct).unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if range.is_some() {
        h.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")).expect("ascii"),
        );
    }
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition(inline, name)).expect("ascii"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_CSP),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    Ok(resp)
}

/// Types the browser may show in place. Not SVG or HTML: they can carry script.
fn is_inline(mime: &str) -> bool {
    let m = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        m.as_str(),
        "image/jpeg"
            | "image/png"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "image/bmp"
            | "application/pdf"
            | "text/plain"
    ) || m.starts_with("video/")
        || m.starts_with("audio/")
}

/// `inline`/`attachment` with an ASCII fallback and the UTF-8 name (RFC 6266).
fn disposition(inline: bool, name: &str) -> String {
    let kind = if inline { "inline" } else { "attachment" };
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut enc = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            enc.push(b as char);
        } else {
            enc.push_str(&format!("%{b:02X}"));
        }
    }
    format!("{kind}; filename=\"{ascii}\"; filename*=UTF-8''{enc}")
}

/// One `bytes=` range within `size`, as inclusive `(start, end)`. `None` if it
/// is malformed, has several ranges or cannot be satisfied.
fn parse_range(v: &str, size: u64) -> Option<(u64, u64)> {
    let spec = v.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || size == 0 {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 {
            return None;
        }
        (size.saturating_sub(n), size - 1)
    } else {
        let start: u64 = a.parse().ok()?;
        let end = if b.is_empty() {
            size - 1
        } else {
            b.parse::<u64>().ok()?.min(size - 1)
        };
        (start, end)
    };
    (start <= end && start < size).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_range("bytes=900-", 1000), Some((900, 999)));
        assert_eq!(parse_range("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(parse_range("bytes=-5000", 1000), Some((0, 999)));
        assert_eq!(parse_range("bytes=500-5000", 1000), Some((500, 999)));
        assert_eq!(parse_range("bytes=1000-", 1000), None);
        assert_eq!(parse_range("bytes=5-1", 1000), None);
        assert_eq!(parse_range("bytes=0-1,5-6", 1000), None);
        assert_eq!(parse_range("items=0-1", 1000), None);
        assert_eq!(parse_range("bytes=0-0", 0), None);
    }

    #[test]
    fn only_safe_types_inline() {
        assert!(is_inline("image/jpeg"));
        assert!(is_inline("video/mp4"));
        assert!(is_inline("Image/PNG"));
        assert!(!is_inline("image/svg+xml"));
        assert!(!is_inline("text/html"));
        assert!(!is_inline("application/octet-stream"));
    }

    #[test]
    fn disposition_keeps_utf8_names() {
        assert_eq!(
            disposition(false, "zdjęcie \"1\".jpg"),
            "attachment; filename=\"zdj_cie _1_.jpg\"; filename*=UTF-8''zdj%C4%99cie%20%221%22.jpg"
        );
    }
}
