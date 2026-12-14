//! UniFFI bindings: the Moon's sync engine, called from Kotlin.
//!
//! Proc-macro mode (no UDL). The API is **blocking**: Kotlin calls it from
//! `Dispatchers.IO` or a `Worker`; internally one Tokio runtime drives
//! `reqwest`. Long operations check a cancel flag ([`Moon::cancel`]) between
//! files and chunks.
//!
//! Device tokens are never stored here: Kotlin keeps them in the Android
//! Keystore and hands them over with [`Moon::set_ring_token`] after start.

uniffi::setup_scaffolding!();

mod channels;
mod client;
mod error;
mod pairing;
mod patches;
mod sharing;
mod store;
mod sync;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bring_core::api::{HealthResponse, IndexWaitResponse, StreamUrlResponse};
use bring_core::codec::hex_encode;
use bring_core::db::{self, Role};
use bring_core::offload::OffloadPolicy;
use bring_core::{FileState, RelPath, transfer};
use reqwest::header::RANGE;
use reqwest::{Client, RequestBuilder, StatusCode};
use rusqlite::{Connection, params};
use serde::de::DeserializeOwned;

pub use channels::SoundReceiver;
pub use error::MoonError;
pub use pairing::{PairedRing, PairingSas};
pub use sharing::SharingSetup;
pub use store::WatchedFolder;
pub use sync::{FreeReport, IndexReport, OutboxReport, ScanReport, SyncReport, VerifyReport};

/// The version of the core library (shown in the app's "about" screen).
#[uniffi::export]
pub fn core_version() -> String {
    bring_core::VERSION.to_owned()
}

/// True if `code` is a well-formed pairing code (checksum included). Lets the
/// manual-entry field flag typos before they burn a pairing attempt.
#[uniffi::export]
pub fn is_valid_pairing_code(code: String) -> bool {
    bring_core::pairing::BootstrapPayload::from_text(&code).is_ok()
}

/// A paired Ring as the Rings overview shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RingOverview {
    pub ring: RingInfo,
    /// It answered just now.
    pub reachable: bool,
    /// Its `bringd` version, when it answered.
    pub version: Option<String>,
    /// Older than this device's engine: some things may be missing (update it).
    pub outdated: bool,
    /// Files of the Ring in this device's index.
    pub files_on_ring: u64,
    /// The Ring's devices (empty when it is unreachable or too old to tell).
    pub devices: Vec<RingDeviceInfo>,
    /// Why it could not be asked.
    pub error: Option<String>,
}

/// One device of a Ring.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RingDeviceInfo {
    pub name: String,
    pub slug: String,
    /// Unix seconds.
    pub paired_at: i64,
    pub last_seen_at: Option<i64>,
    /// This device.
    pub you: bool,
}

/// `a` is an older version than `b` ("0.1.217+8cb0314" < "0.1.224"); the
/// build after `+` does not count.
pub fn version_older(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.split('+')
            .next()
            .unwrap_or("")
            .split('.')
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    parts(a) < parts(b)
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Which listener requests go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Route {
    /// `lan_url`, pinned self-signed certificate.
    Lan,
    /// `wan_url` behind a reverse proxy with a real certificate.
    Wan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum EntryState {
    LocalOnly,
    Synced,
    RemoteOnly,
}

impl From<FileState> for EntryState {
    fn from(s: FileState) -> Self {
        match s {
            FileState::LocalOnly => Self::LocalOnly,
            FileState::Synced => Self::Synced,
            FileState::RemoteOnly => Self::RemoteOnly,
        }
    }
}

/// One paired Ring.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RingInfo {
    pub id: i64,
    pub ring_id: String,
    /// User-defined custom name (falls back to the LAN host if unset).
    pub name: String,
    pub lan_url: String,
    pub wan_url: Option<String>,
    /// Hex SHA-256 pin of the LAN certificate (also for Media3's OkHttp).
    pub tls_cert_sha256: String,
    pub device_slug: String,
    /// Hex-encoded 16-byte random device UUID assigned to this Moon for this Ring.
    pub device_id: String,
    /// Per-Ring offload threshold in bytes (`None` = default 100 MiB, `u64::MAX` = Never).
    pub offload_threshold_bytes: Option<u64>,
    /// Cumulative files transferred to this Ring (aggregate counter, survives pruning).
    pub transferred_files: u64,
    /// Cumulative bytes transferred to this Ring (aggregate counter, survives pruning).
    pub transferred_bytes: u64,
    /// The Ring shows tags (its switch, for all its devices).
    pub show_tags: bool,
    /// The Ring has a Trash: files in it are left out of folders and search.
    pub show_trash: bool,
}

impl From<&store::RingRow> for RingInfo {
    fn from(r: &store::RingRow) -> Self {
        Self {
            id: r.id,
            ring_id: r.ring_id_hex(),
            name: r.display_name(),
            lan_url: r.lan_url.clone(),
            wan_url: r.wan_url.clone(),
            tls_cert_sha256: hex_encode(&r.pin),
            device_slug: r.device_slug.clone(),
            device_id: hex_encode(&r.device_uuid),
            offload_threshold_bytes: r.offload_threshold_bytes,
            transferred_files: r.transferred_files,
            transferred_bytes: r.transferred_bytes,
            show_tags: r.show_tags,
            show_trash: r.show_trash,
        }
    }
}

/// One file as the browser shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Entry {
    pub id: i64,
    pub ring_id: String,
    pub ring_path: String,
    pub local_path: Option<String>,
    pub remote_file_id: Option<i64>,
    pub size: u64,
    pub mtime_ns: i64,
    pub mime: Option<String>,
    pub blake3: Option<String>,
    /// Pass to [`Moon::thumbnail_for`].
    pub thumb: Option<String>,
    pub state: EntryState,
    /// Never uploaded automatically again (§5.1).
    pub suppressed: bool,
    pub upload_pending: bool,
    pub last_error: Option<String>,
    /// Where the file came from: the Android app that created it (a package
    /// name) or the address it was downloaded from (`https://…`).
    pub source: Option<String>,
    /// When the file reached the Ring (Unix seconds), if the Ring said.
    pub added_at: Option<i64>,
    /// Its tags, as the Ring sent them last (the Trash not among them).
    pub tags: Vec<EntryTag>,
    /// In its Ring's Trash.
    pub trashed: bool,
    /// From a metadata patch (a dictated description), kept on the Ring.
    pub description: Option<String>,
    pub title: Option<String>,
}

/// Where a file's tag came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TagVia {
    /// Given by hand.
    User,
    /// From a tagged folder the file is in.
    Folder,
    /// From a rule the file matches.
    Rule,
    /// From where the file came from (`source/…`).
    Source,
}

impl TagVia {
    fn parse(s: &str) -> Self {
        match s {
            "folder" => Self::Folder,
            "rule" => Self::Rule,
            "source" => Self::Source,
            _ => Self::User,
        }
    }
}

/// One tag of an entry.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EntryTag {
    pub name: String,
    pub via: TagVia,
}

/// A tag's color as its Ring gave it: 0..7, one of the eight chart colors.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TagColor {
    pub name: String,
    pub color: u8,
}

/// A tagged folder or a rule of a Ring.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TagRule {
    pub id: i64,
    pub tag: String,
    /// A tagged folder (`dir` and below); else a rule.
    pub folder: bool,
    pub dir: String,
    pub deep: bool,
    pub kind: Option<String>,
    pub ext: Option<String>,
    pub name: Option<String>,
    /// Files it tags now.
    pub files: u64,
}

/// What a tag change did on the Ring.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TagChange {
    /// Files whose tags changed.
    pub changed: u64,
    /// Pass to [`Moon::undo_tags_for`]; `None` when there is nothing to undo.
    pub batch: Option<i64>,
    /// The rule a folder tag or rule became.
    pub rule: Option<i64>,
    /// Files asked for that are only on this device: they get tags once
    /// they are on the Ring.
    pub not_on_ring: u64,
}

impl TagChange {
    fn from_api(r: bring_core::api::TagChangeResponse, not_on_ring: u64) -> Self {
        Self {
            changed: r.changed,
            batch: r.batch,
            rule: r.rule,
            not_on_ring,
        }
    }
}

/// Tags packed as `tag \x1f via`, joined by `\x1e` (see `query_entries_tail`).
fn unpack_tags(packed: Option<String>) -> Vec<EntryTag> {
    let mut tags: Vec<EntryTag> = packed
        .as_deref()
        .unwrap_or("")
        .split('\x1e')
        .filter_map(|t| {
            let (name, via) = t.split_once('\x1f')?;
            Some(EntryTag {
                name: name.to_owned(),
                via: TagVia::parse(via),
            })
        })
        .collect();
    tags.sort_by_cached_key(|t| t.name.to_lowercase());
    tags
}

/// A subfolder in a folder listing, with the totals of everything beneath it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FolderSummary {
    /// The last path segment.
    pub name: String,
    /// The full Ring path, no trailing slash.
    pub path: String,
    pub files: u64,
    pub bytes: u64,
    /// A library attached on the Ring, or a folder in one: indexed in
    /// place, never uploaded to or freed.
    pub library: bool,
}

/// One folder of the Ring: its subfolders plus one page of the files directly in it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirPage {
    pub folders: Vec<FolderSummary>,
    /// Newest first; at most `limit` of them, from `offset`.
    pub files: Vec<Entry>,
    /// All files directly in this folder (for the state filter asked), not just this page.
    pub total_files: u64,
}

/// A page of the files directly in a folder.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FilesPage {
    pub files: Vec<Entry>,
    /// All files directly in the folder (for the state filter asked), not just this page.
    pub total_files: u64,
}

/// Order of [`Moon::find_files_for`] results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FileSort {
    Newest,
    Oldest,
    NameAsc,
    NameDesc,
    Largest,
    Smallest,
    /// By type, then extension, then name.
    Type,
    /// The files that reached the Ring last first (by the Ring's file
    /// number); files only on this device come after them.
    Added,
}

/// What [`Moon::find_files_for`] looks for. Every filter left `None` matches all.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileQuery {
    /// A Ring folder such as `DCIM/2024`, `""` the root.
    pub dir: String,
    /// Subfolders too, not just the files directly in `dir`.
    pub deep: bool,
    pub state: Option<EntryState>,
    /// `image`, `video`, `audio`, `document`, `archive` or `other`.
    pub kind: Option<String>,
    /// Lower-case extension without the dot; `""` for names without one.
    pub ext: Option<String>,
    /// Words that must all appear in the file name (case-insensitive).
    pub name: Option<String>,
    /// Tags the files must all have (any case).
    pub tags: Vec<String>,
    /// Tags the files must not have.
    pub without_tags: Vec<String>,
    /// Only the files in the Trash (otherwise they are left out, while the
    /// Ring shows a Trash); not the ones a folder in the Trash holds, which
    /// [`Moon::trashed_folders_for`] lists as their folder.
    pub trash: bool,
    pub sort: FileSort,
    pub offset: u32,
    pub limit: u32,
    /// Metadata the files must have: each field named with one of the
    /// values given for it.
    #[uniffi(default)]
    pub fields: Vec<FieldFilter>,
    /// Sorts by this metadata field instead of `sort` (files without it
    /// last): numbers by value, other values as text.
    #[uniffi(default)]
    pub sort_field: Option<String>,
    #[uniffi(default)]
    pub sort_desc: bool,
}

/// One value of a metadata field a file must have.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FieldFilter {
    pub name: String,
    pub value: String,
}

/// A metadata field the matches have, and how many of them.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FieldInfo {
    pub name: String,
    pub files: u64,
    /// Some value is a number.
    pub numeric: bool,
}

/// A metadata field of the matches with its values; the matches are found
/// without the field's own filter, so its other values stay to pick.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FieldFacet {
    pub name: String,
    pub files: u64,
    pub numeric: bool,
    /// Different values.
    pub distinct: u64,
    /// The most used values first (at most the limit asked for).
    pub values: Vec<FacetCount>,
    /// Smallest and largest: numbers by value, otherwise as text.
    pub min: Option<String>,
    pub max: Option<String>,
}

/// How many files have one value of a facet (a type or an extension).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FacetCount {
    pub value: String,
    pub files: u64,
}

/// One page of [`Moon::find_files_for`] with the counts for its filters.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FoundFiles {
    pub files: Vec<Entry>,
    /// All matches, not just this page.
    pub total: u64,
    /// Matches per type, ignoring the type and extension asked for.
    pub kinds: Vec<FacetCount>,
    /// Matches per extension within the type asked for (empty when none was).
    pub exts: Vec<FacetCount>,
    /// The tags of the matches, most used first (at most 100).
    pub tags: Vec<FacetCount>,
    /// Metadata fields of the matches, most files first (first page only).
    pub fields: Vec<FieldInfo>,
}

/// File counts under a folder (subfolders included) per state.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StateCounts {
    pub all: u64,
    pub local_only: u64,
    pub synced: u64,
    pub remote_only: u64,
}

/// Files waiting in the upload queue.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueuedSummary {
    pub files: u64,
    pub bytes: u64,
}

/// What Media3 needs to play a file over its own (pinned) OkHttp client.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MediaSource {
    pub url: String,
    /// Value of the `Authorization` header.
    pub authorization: String,
    /// Certificate pin (hex SHA-256) on the LAN route; `None` on WAN.
    pub tls_cert_sha256: Option<String>,
}

/// Tells where a local file came from, asked right before it is uploaded.
/// Android answers from MediaStore (the app that created the file).
#[uniffi::export(with_foreign)]
pub trait SourceLookup: Send + Sync {
    /// The package name of the app that created `local_path`, or `None`.
    fn source_of(&self, local_path: String) -> Option<String>;
}

/// Progress of the current upload; called from the syncing thread.
#[uniffi::export(with_foreign)]
pub trait TransferListener: Send + Sync {
    fn on_upload_progress(&self, ring_path: String, sent_bytes: u64, total_bytes: u64);
}

/// Everything one authenticated request needs.
pub(crate) struct Session {
    pub ring: store::RingRow,
    base: String,
    token: String,
    http: Client,
}

impl Session {
    fn url(&self, path: &str) -> String {
        format!("{}/api/v1{path}", self.base)
    }

    pub(crate) fn get(&self, path: &str) -> RequestBuilder {
        self.http.get(self.url(path)).bearer_auth(&self.token)
    }

    pub(crate) fn post(&self, path: &str) -> RequestBuilder {
        self.http.post(self.url(path)).bearer_auth(&self.token)
    }

    pub(crate) fn patch(&self, path: &str) -> RequestBuilder {
        self.http.patch(self.url(path)).bearer_auth(&self.token)
    }

    pub(crate) fn put(&self, path: &str) -> RequestBuilder {
        self.http.put(self.url(path)).bearer_auth(&self.token)
    }

    pub(crate) fn http_delete(&self, path: &str) -> RequestBuilder {
        self.http.delete(self.url(path)).bearer_auth(&self.token)
    }

    pub(crate) async fn send(&self, req: RequestBuilder) -> Result<reqwest::Response, MoonError> {
        client::send(req).await
    }

    pub(crate) async fn json<T: DeserializeOwned>(
        &self,
        req: RequestBuilder,
    ) -> Result<T, MoonError> {
        client::json(req).await
    }
}

/// HTTP clients, rebuilt when the pin changes (re-pairing).
struct Clients {
    pin: [u8; 32],
    lan: Client,
    wan: Option<Client>,
}

/// Budget for the LAN `/health` probe. A cold probe (new TCP connection,
/// TLS handshake, first use of the crypto provider) on a phone whose Wi-Fi
/// is in power save can take well over 500 ms even at home; a missed probe
/// skips background sync, so the budget is generous.
const LAN_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// The Moon: local index, sync engine and multi-Ring client.
#[derive(uniffi::Object)]
pub struct Moon {
    db: Mutex<Connection>,
    rt: tokio::runtime::Runtime,
    /// Device tokens keyed by hex `ring_id`.
    tokens: Mutex<HashMap<String, String>>,
    /// Active route keyed by hex `ring_id`.
    routes: Mutex<HashMap<String, Route>>,
    /// HTTP clients keyed by hex `ring_id`.
    clients: Mutex<HashMap<String, Clients>>,
    pending: Mutex<Option<pairing::PendingPairing>>,
    sharing_apply: tokio::sync::Mutex<()>,
    /// Fallback policy when a Ring has no per-Ring threshold saved.
    policy: Mutex<OffloadPolicy>,
    /// Serialises sync operations (scan, index, outbox).
    work: Mutex<()>,
    cancel: AtomicBool,
    sources: Mutex<Option<Arc<dyn SourceLookup>>>,
    /// Until when (unix ms) hidden files show; 0, or a time gone by, hides them.
    hidden_until: std::sync::atomic::AtomicI64,
    /// Metadata patches the last scan found, by Ring row id.
    patches: Mutex<HashMap<i64, patches::ScanPatches>>,
}

impl Moon {
    /// Whether hidden files are left out now (they show only until `hidden_until`).
    fn hides_hidden(&self) -> bool {
        now_ms() >= self.hidden_until.load(Ordering::Relaxed)
    }

    pub(crate) fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().expect("db lock poisoned")
    }

    pub(crate) fn policy_for(&self, ring: &store::RingRow) -> OffloadPolicy {
        match ring.offload_threshold_bytes {
            Some(threshold_bytes) => OffloadPolicy { threshold_bytes },
            None => *self.policy.lock().expect("policy lock"),
        }
    }

    fn work(&self) -> MutexGuard<'_, ()> {
        self.work.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn default_ring_row(&self) -> Result<store::RingRow, MoonError> {
        store::ring(&self.db())?.ok_or(MoonError::NotPaired)
    }

    fn ring_row(&self, ring_id: &str) -> Result<store::RingRow, MoonError> {
        store::ring_by_hex(&self.db(), ring_id)?.ok_or(MoonError::NotPaired)
    }

    fn session_for(&self, ring_id: &str) -> Result<Session, MoonError> {
        let ring = self.ring_row(ring_id)?;
        let key = ring.ring_id_hex();
        let token = self
            .tokens
            .lock()
            .expect("tokens lock")
            .get(&key)
            .cloned()
            .ok_or(MoonError::NotPaired)?;
        let route = self
            .routes
            .lock()
            .expect("routes lock")
            .get(&key)
            .copied()
            .unwrap_or(Route::Lan);
        let mut clients = self.clients.lock().expect("clients lock");
        let rebuild = clients.get(&key).is_none_or(|c| c.pin != ring.pin);
        if rebuild {
            clients.insert(
                key.clone(),
                Clients {
                    pin: ring.pin,
                    lan: client::pinned(ring.pin)?,
                    wan: None,
                },
            );
        }
        let c = clients.get_mut(&key).expect("just inserted");
        let (base, http) = match route {
            Route::Lan => (ring.lan_url.clone(), c.lan.clone()),
            Route::Wan => {
                let url = ring
                    .wan_url
                    .clone()
                    .ok_or_else(|| MoonError::invalid("this Ring has no wan_url"))?;
                if c.wan.is_none() {
                    c.wan = Some(client::webpki()?);
                }
                (url, c.wan.clone().expect("just set"))
            }
        };
        Ok(Session {
            ring,
            base: base.trim_end_matches('/').to_owned(),
            token,
            http,
        })
    }

    fn query_entries(
        &self,
        cond: &str,
        args: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<Entry>, MoonError> {
        self.query_entries_tail(cond, "ORDER BY e.ring_path", args)
    }

    /// Like [`Self::query_entries`] with an explicit `ORDER BY ... LIMIT ...` tail.
    fn query_entries_tail(
        &self,
        cond: &str,
        tail: &str,
        args: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<Entry>, MoonError> {
        let db = self.db();
        let cols = store::ENTRY_COLS
            .split(", ")
            .map(|c| format!("e.{c}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut stmt = db.prepare(&format!(
            "SELECT {cols}, r.ring_id, o.entry_id IS NOT NULL, o.last_error,
                    (SELECT group_concat(t.tag || char(31) || t.via, char(30))
                     FROM entry_tags t WHERE t.entry_id = e.id AND (t.kind IS NULL OR (t.kind = 'hidden' AND NOT {hide}))),
                    EXISTS (SELECT 1 FROM entry_tags t WHERE t.entry_id = e.id AND t.kind = 'trash'),
                    e.description, e.title
             FROM entries e
             JOIN rings r ON r.id = e.ring_id
             LEFT JOIN outbox o ON o.entry_id = e.id
             WHERE {cond} {tail}",
            hide = self.hides_hidden(),
        ))?;
        let rows = stmt.query_map(args, |r| {
            let e = store::entry_from_row(r)?;
            let rid: [u8; 16] = r.get(15)?;
            Ok(Entry {
                id: e.id,
                ring_id: hex_encode(&rid),
                ring_path: e.ring_path,
                local_path: e.local_path,
                remote_file_id: e.remote_file_id,
                size: e.size,
                mtime_ns: e.mtime_ns,
                mime: e.mime,
                blake3: e.blake3.map(|h| h.to_hex()),
                thumb: e.thumb.map(|h| h.to_hex()),
                state: e.state.into(),
                suppressed: e.suppressed,
                upload_pending: r.get(16)?,
                last_error: r.get(17)?,
                source: e.source,
                added_at: e.added_at,
                tags: unpack_tags(r.get(18)?),
                trashed: r.get(19)?,
                description: r.get(20)?,
                title: r.get(21)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `POST /tags/files`, then the same change here at once (the index
    /// brings the Ring's view of it right after).
    fn tag_files(
        &self,
        ring_id: &str,
        file_ids: Vec<i64>,
        tag: String,
        add: bool,
        not_on_ring: u64,
    ) -> Result<TagChange, MoonError> {
        let tag = bring_core::api::clean_tag(&tag)
            .ok_or_else(|| MoonError::invalid(format!("not a usable tag name: {tag:?}")))?;
        if file_ids.is_empty() {
            return Ok(TagChange {
                changed: 0,
                batch: None,
                rule: None,
                not_on_ring,
            });
        }
        let s = self.session_for(ring_id)?;
        if is_trash(&tag) || is_hidden(&tag) {
            // An older Ring has no Trash and would make "Trash" an ordinary tag.
            // send() inside the runtime: reqwest starts its timeout timer right away.
            let r = self.rt.block_on(async {
                s.get("/settings")
                    .timeout(Duration::from_secs(30))
                    .send()
                    .await
                    .map(|r| r.status())
            });
            if matches!(r, Ok(reqwest::StatusCode::NOT_FOUND)) {
                return Err(MoonError::invalid(
                    "this Ring has no Trash yet: update its bringd (dist/update-ring.sh)",
                ));
            }
        }
        let req = bring_core::api::TagFilesRequest {
            tag: tag.clone(),
            add,
            file_ids,
        };
        let r: bring_core::api::TagChangeResponse = self.rt.block_on(
            s.json(
                s.post("/tags/files")
                    .json(&req)
                    .timeout(Duration::from_secs(300)),
            ),
        )?;
        {
            let mut db = self.db();
            let tx = db.transaction()?;
            {
                let mut stmt = tx.prepare_cached(if add {
                    "INSERT INTO entry_tags (entry_id, tag, via, color, kind)
                     SELECT id, ?3, 'user', (SELECT max(color) FROM entry_tags WHERE tag = ?3),
                            CASE WHEN ?3 = 'Trash' COLLATE NOCASE THEN 'trash'
                                 WHEN ?3 = 'Hidden' COLLATE NOCASE THEN 'hidden' END
                     FROM entries WHERE ring_id = ?1 AND remote_file_id = ?2
                     ON CONFLICT (entry_id, tag) DO UPDATE SET via = 'user'"
                } else {
                    "DELETE FROM entry_tags WHERE tag = ?3 AND entry_id IN
                       (SELECT id FROM entries WHERE ring_id = ?1 AND remote_file_id = ?2)"
                })?;
                for f in &req.file_ids {
                    stmt.execute(params![s.ring.id, f, tag])?;
                }
            }
            tx.commit()?;
        }
        self.after_tag_change(&s);
        Ok(TagChange::from_api(r, not_on_ring))
    }

    fn tag_rule_request(
        &self,
        ring_id: &str,
        req: &bring_core::api::TagRuleRequest,
    ) -> Result<TagChange, MoonError> {
        let s = self.session_for(ring_id)?;
        let r: bring_core::api::TagChangeResponse =
            self.rt.block_on(s.json(s.post("/tags/rules").json(req)))?;
        self.after_tag_change(&s);
        Ok(TagChange::from_api(r, 0))
    }

    /// Fetches the Ring's changes now, unless a sync is running (it will).
    fn after_tag_change(&self, s: &Session) {
        let Ok(_w) = self.work.try_lock() else {
            return;
        };
        // Best effort: the next sync fetches it anyway.
        let _ = self.rt.block_on(self.sync_index_inner(s));
    }

    fn probe_ring(&self, ring: &store::RingRow, timeout: Duration) -> Result<bool, MoonError> {
        let http = client::pinned(ring.pin)?;
        let url = format!("{}/api/v1/health", ring.lan_url.trim_end_matches('/'));
        let expected = ring.ring_id_hex();
        Ok(self.rt.block_on(async {
            let resp = tokio::time::timeout(timeout, async {
                client::json::<HealthResponse>(http.get(&url).timeout(timeout)).await
            })
            .await;
            matches!(resp, Ok(Ok(h)) if h.ring_id == expected)
        }))
    }
}

/// An entry `e` in its Ring's Trash.
fn is_trash(tag: &str) -> bool {
    tag.eq_ignore_ascii_case(bring_core::api::TRASH_TAG)
}

const IN_TRASH: &str =
    "EXISTS (SELECT 1 FROM entry_tags x WHERE x.entry_id = e.id AND x.kind = 'trash')";

/// An entry `e` that is hidden.
const IS_HIDDEN: &str =
    "EXISTS (SELECT 1 FROM entry_tags x WHERE x.entry_id = e.id AND x.kind = 'hidden')";

fn is_hidden(tag: &str) -> bool {
    tag.eq_ignore_ascii_case(bring_core::api::HIDDEN_TAG)
}

/// The tag kinds whose entries folders leave out: the Trash when the Ring shows it (its
/// files are listed there), Hidden while hidden files are hidden.
fn kinds_out(show_trash: bool, hide: bool) -> Option<&'static str> {
    match (show_trash, hide) {
        (true, true) => Some("'trash', 'hidden'"),
        (true, false) => Some("'trash'"),
        (false, true) => Some("'hidden'"),
        (false, false) => None,
    }
}

fn sql_refs(a: &[rusqlite::types::Value]) -> Vec<&dyn rusqlite::ToSql> {
    a.iter().map(|v| v as &dyn rusqlite::ToSql).collect()
}

/// The `WHERE` condition (on `entries e`) and its arguments for `q`; the type and extension
/// filters only when asked, so the same query can count per type or per extension.
fn find_condition(
    ring: &store::RingRow,
    q: &FileQuery,
    with_kind: bool,
    with_ext: bool,
    hide: bool,
) -> (String, Vec<rusqlite::types::Value>) {
    find_condition_but(ring, q, with_kind, with_ext, hide, None)
}

/// [`find_condition`] without the filter of the metadata field `skip`.
fn find_condition_but(
    ring: &store::RingRow,
    q: &FileQuery,
    with_kind: bool,
    with_ext: bool,
    hide: bool,
    skip: Option<&str>,
) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;
    let mut cond = vec!["e.ring_id = ?".to_owned(), "e.suppressed = 0".to_owned()];
    if hide {
        cond.push(format!("NOT {IS_HIDDEN}"));
    }
    let mut args = vec![Value::Integer(ring.id)];
    if q.trash {
        // By hand: a folder's are under its folder.
        cond.push(
            "EXISTS (SELECT 1 FROM entry_tags x WHERE x.entry_id = e.id AND x.kind = 'trash' AND x.via <> 'folder')"
                .to_owned(),
        );
    } else if ring.show_trash {
        cond.push(format!("NOT {IN_TRASH}"));
    }
    let (prefix, upper) = dir_bounds(&q.dir);
    if !q.deep {
        cond.push("e.dir = ?".into());
        args.push(Value::Text(prefix));
    } else if let Some(upper) = upper {
        cond.push("e.dir >= ? AND e.dir < ?".into());
        args.push(Value::Text(prefix));
        args.push(Value::Text(upper));
    }
    if let Some(s) = q.state {
        cond.push("e.state = ?".into());
        args.push(Value::Text(
            match s {
                EntryState::LocalOnly => "local-only",
                EntryState::Synced => "synced",
                EntryState::RemoteOnly => "remote-only",
            }
            .into(),
        ));
    }
    if let (true, Some(k)) = (with_kind, &q.kind) {
        cond.push("e.kind = ?".into());
        args.push(Value::Text(k.clone()));
    }
    if let (true, Some(x)) = (with_ext, &q.ext) {
        cond.push("e.ext = ?".into());
        args.push(Value::Text(x.to_lowercase()));
    }
    // Words of 3+ characters go to the trigram index; shorter ones (which it
    // cannot match) are a LIKE on the name.
    let mut phrases = Vec::new();
    for w in q.name.as_deref().unwrap_or("").split_whitespace() {
        if w.chars().count() >= 3 {
            phrases.push(format!("\"{}\"", w.replace('"', "\"\"")));
        } else {
            cond.push("e.name LIKE ? ESCAPE '\\'".into());
            let esc = w
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            args.push(Value::Text(format!("%{esc}%")));
        }
    }
    if !phrases.is_empty() {
        cond.push("e.id IN (SELECT rowid FROM entries_fts WHERE entries_fts MATCH ?)".into());
        args.push(Value::Text(phrases.join(" ")));
    }
    for t in q.tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
        cond.push("e.id IN (SELECT entry_id FROM entry_tags WHERE tag = ?)".into());
        args.push(Value::Text(t.to_owned()));
    }
    for t in q
        .without_tags
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
    {
        cond.push("e.id NOT IN (SELECT entry_id FROM entry_tags WHERE tag = ?)".into());
        args.push(Value::Text(t.to_owned()));
    }
    // Values of one field: any of them; fields: all of them.
    let mut by_field: Vec<(&str, Vec<&str>)> = Vec::new();
    for f in &q.fields {
        if Some(f.name.as_str()) == skip {
            continue;
        }
        match by_field.iter_mut().find(|(n, _)| *n == f.name) {
            Some((_, vals)) => vals.push(&f.value),
            None => by_field.push((&f.name, vec![&f.value])),
        }
    }
    for (name, vals) in by_field {
        cond.push(format!(
            "e.id IN (SELECT entry_id FROM entry_meta WHERE name = ? AND text IN ({}))",
            vec!["?"; vals.len()].join(", ")
        ));
        args.push(Value::Text(name.to_owned()));
        args.extend(vals.into_iter().map(|v| Value::Text(v.to_owned())));
    }
    (cond.join(" AND "), args)
}

/// `dir_stats` as a table to select from, without the files in the Trash when the Ring shows
/// it (its folders hide them, so their totals must too): those come back negated and add up
/// to nothing. The Trash is small, the totals stay one read of the per-folder table.
fn live_dir_stats(show_trash: bool, hide: bool) -> String {
    let Some(kinds) = kinds_out(show_trash, hide) else {
        return "dir_stats".to_owned();
    };
    // Each left-out entry once, though it may be in the Trash and hidden.
    format!(
        "(SELECT ring_id, dir, n_local, n_synced, n_remote, b_local, b_synced, b_remote FROM dir_stats
          UNION ALL
          SELECT e.ring_id, e.dir,
                 -(e.state = 'local-only'), -(e.state = 'synced'), -(e.state = 'remote-only'),
                 -(CASE WHEN e.state = 'local-only'  THEN e.size ELSE 0 END),
                 -(CASE WHEN e.state = 'synced'      THEN e.size ELSE 0 END),
                 -(CASE WHEN e.state = 'remote-only' THEN e.size ELSE 0 END)
          FROM entries e
          WHERE e.suppressed = 0 AND e.id IN (SELECT entry_id FROM entry_tags WHERE kind IN ({kinds})))"
    )
}

/// The `dir_stats` columns that count and size the files in `state` (all states when `None`).
fn state_columns(state: Option<EntryState>) -> (&'static str, &'static str) {
    match state {
        None => (
            "n_local + n_synced + n_remote",
            "b_local + b_synced + b_remote",
        ),
        Some(EntryState::LocalOnly) => ("n_local", "b_local"),
        Some(EntryState::Synced) => ("n_synced", "b_synced"),
        Some(EntryState::RemoteOnly) => ("n_remote", "b_remote"),
    }
}

/// `dir` as the stored `dir` form (`a/b/`, `""` for the root) and the exclusive upper
/// bound of everything beneath it (`'0'` is the character after `'/'`), `None` for the root.
fn dir_bounds(dir: &str) -> (String, Option<String>) {
    let d = dir.trim_matches('/');
    if d.is_empty() {
        (String::new(), None)
    } else {
        (format!("{d}/"), Some(format!("{d}0")))
    }
}

#[uniffi::export]
impl Moon {
    /// Opens (creating and migrating) the Moon database.
    #[uniffi::constructor]
    pub fn open(db_path: String) -> Result<Arc<Self>, MoonError> {
        // reqwest is built without a default provider; harmless if already set.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let conn = db::open(Path::new(&db_path), Role::Moon)?;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("bring-moon")
            .enable_all()
            .build()?;
        Ok(Arc::new(Self {
            db: Mutex::new(conn),
            rt,
            tokens: Mutex::default(),
            routes: Mutex::default(),
            clients: Mutex::default(),
            pending: Mutex::default(),
            sharing_apply: tokio::sync::Mutex::default(),
            policy: Mutex::default(),
            work: Mutex::default(),
            cancel: AtomicBool::new(false),
            hidden_until: std::sync::atomic::AtomicI64::new(0),
            sources: Mutex::new(None),
            patches: Mutex::default(),
        }))
    }

    /// All paired Rings, oldest first.
    pub fn rings(&self) -> Result<Vec<RingInfo>, MoonError> {
        Ok(store::rings(&self.db())?
            .iter()
            .map(RingInfo::from)
            .collect())
    }

    /// Where a Ring is and how it is: asks it (a few seconds at most) for its
    /// version and its devices. A Ring that cannot be reached still gives
    /// what this device knows of it, with the error.
    pub fn ring_overview_for(&self, ring_id: String) -> Result<RingOverview, MoonError> {
        let ring = self.ring_row(&ring_id)?;
        let files: i64 = self.db().query_row(
            "SELECT count(*) FROM entries WHERE ring_id = ?1 AND suppressed = 0 AND remote_file_id IS NOT NULL",
            [ring.id],
            |r| r.get(0),
        )?;
        let mut o = RingOverview {
            ring: RingInfo::from(&ring),
            reachable: false,
            version: None,
            outdated: false,
            files_on_ring: files.max(0) as u64,
            devices: Vec::new(),
            error: None,
        };
        let s = match self.session_for(&ring_id) {
            Ok(s) => s,
            Err(e) => {
                o.error = Some(e.to_string());
                return Ok(o);
            }
        };
        let t = Duration::from_secs(5);
        match self
            .rt
            .block_on(s.json::<HealthResponse>(s.get("/health").timeout(t)))
        {
            Ok(h) => {
                o.reachable = true;
                o.outdated = version_older(&h.version, bring_core::VERSION);
                o.version = Some(h.version);
            }
            Err(e) => {
                o.error = Some(e.to_string());
                return Ok(o);
            }
        }
        // An older Ring has no list of devices.
        if let Ok(d) = self
            .rt
            .block_on(s.json::<bring_core::api::RingDevicesResponse>(s.get("/devices").timeout(t)))
        {
            o.devices = d
                .devices
                .into_iter()
                .map(|d| RingDeviceInfo {
                    name: d.name,
                    slug: d.slug,
                    paired_at: d.paired_at,
                    last_seen_at: d.last_seen_at,
                    you: d.you,
                })
                .collect();
        }
        Ok(o)
    }

    /// The first paired Ring, if any (convenience for single-Ring callers).
    pub fn ring(&self) -> Result<Option<RingInfo>, MoonError> {
        Ok(store::ring(&self.db())?.as_ref().map(RingInfo::from))
    }

    /// Hands over the device token for `ring_id` from the Android Keystore.
    pub fn set_ring_token(&self, ring_id: String, token: String) {
        self.tokens
            .lock()
            .expect("tokens lock")
            .insert(ring_id, token);
    }

    /// Single-Ring convenience: sets the token on the first paired Ring.
    pub fn set_device_token(&self, token: String) {
        if let Ok(Some(r)) = store::ring(&self.db()) {
            self.set_ring_token(r.ring_id_hex(), token);
        }
    }

    /// Gives a paired Ring a custom display name (e.g. "Videos", "Screenshots").
    pub fn rename_ring(&self, ring_id: String, name: String) -> Result<RingInfo, MoonError> {
        let row = self.ring_row(&ring_id)?;
        let updated = store::rename_ring(&self.db(), row.id, &name)?;
        Ok(RingInfo::from(&updated))
    }

    /// Renames this device on the Ring (`PATCH /api/v1/device`), stores the
    /// Ring-assigned slug locally, and rewrites `<old_slug>/` prefixes in
    /// watched folders and entries to match the renamed directory on the Ring.
    pub fn rename_device_for(&self, ring_id: String, name: String) -> Result<RingInfo, MoonError> {
        let s = self.session_for(&ring_id)?;
        let req = bring_core::api::RenameDeviceRequest { name };
        let resp: bring_core::api::DeviceResponse =
            self.rt.block_on(s.json(s.patch("/device").json(&req)))?;
        let updated =
            store::set_device_slug(&mut self.db(), s.ring.id, &s.ring.device_slug, &resp.slug)?;
        Ok(RingInfo::from(&updated))
    }

    /// Forgets one paired Ring and its index. Local files are not touched.
    pub fn forget_ring_by_id(&self, ring_id: String) -> Result<(), MoonError> {
        let _w = self.work();
        let Some(row) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(());
        };
        store::forget_ring_by_db_id(&mut self.db(), row.id)?;
        self.tokens.lock().expect("tokens lock").remove(&ring_id);
        self.routes.lock().expect("routes lock").remove(&ring_id);
        self.clients.lock().expect("clients lock").remove(&ring_id);
        Ok(())
    }

    /// Forgets all paired Rings and their indices. Local files are not touched.
    pub fn forget_ring(&self) -> Result<(), MoonError> {
        let _w = self.work();
        store::forget_ring(&mut self.db())?;
        self.tokens.lock().expect("tokens lock").clear();
        self.routes.lock().expect("routes lock").clear();
        self.clients.lock().expect("clients lock").clear();
        Ok(())
    }

    // --- Pairing ---------------------------------------------------------

    /// Starts pairing with the code from `bring pair` (QR or typed). Returns
    /// the SAS the user must compare with the one on the Ring.
    pub fn pair_start(&self, code: String, device_name: String) -> Result<PairingSas, MoonError> {
        self.pair_start_inner(&code, &device_name)
    }

    /// Waits up to `timeout_secs` for the user to approve on the Ring.
    /// [`MoonError::PairingPending`] means "not yet": call again.
    pub fn pair_finish(&self, timeout_secs: u32) -> Result<PairedRing, MoonError> {
        self.pair_finish_inner(Duration::from_secs(timeout_secs.into()))
    }

    pub fn pair_cancel(&self) {
        *self.pending.lock().expect("pending lock") = None;
    }

    // --- Routing ---------------------------------------------------------

    pub fn route_for(&self, ring_id: String) -> Route {
        self.routes
            .lock()
            .expect("routes lock")
            .get(&ring_id)
            .copied()
            .unwrap_or(Route::Lan)
    }

    pub fn route(&self) -> Route {
        self.default_ring_row()
            .map(|r| self.route_for(r.ring_id_hex()))
            .unwrap_or(Route::Lan)
    }

    pub fn set_route_for(&self, ring_id: String, route: Route) -> Result<(), MoonError> {
        let ring = self.ring_row(&ring_id)?;
        if route == Route::Wan && ring.wan_url.is_none() {
            return Err(MoonError::invalid("this Ring has no wan_url"));
        }
        self.routes
            .lock()
            .expect("routes lock")
            .insert(ring.ring_id_hex(), route);
        Ok(())
    }

    pub fn set_route(&self, route: Route) -> Result<(), MoonError> {
        let ring = self.default_ring_row()?;
        self.set_route_for(ring.ring_id_hex(), route)
    }

    /// `GET {lan_url}/health` over the pinned client, checking `ring_id`.
    pub fn probe_lan_for(&self, ring_id: String, timeout_ms: u32) -> Result<bool, MoonError> {
        let ring = self.ring_row(&ring_id)?;
        self.probe_ring(&ring, Duration::from_millis(timeout_ms.into()))
    }

    pub fn probe_lan(&self, timeout_ms: u32) -> Result<bool, MoonError> {
        let ring = self.default_ring_row()?;
        self.probe_ring(&ring, Duration::from_millis(timeout_ms.into()))
    }

    /// LAN detection (§4) for one Ring.
    pub fn select_route_for(
        &self,
        ring_id: String,
        unmetered_wifi: bool,
    ) -> Result<Option<Route>, MoonError> {
        let ring = self.ring_row(&ring_id)?;
        let route = if unmetered_wifi && self.probe_ring(&ring, LAN_PROBE_TIMEOUT)? {
            Some(Route::Lan)
        } else if ring.wan_url.is_some() {
            Some(Route::Wan)
        } else {
            None
        };
        if let Some(r) = route {
            self.routes
                .lock()
                .expect("routes lock")
                .insert(ring.ring_id_hex(), r);
        }
        Ok(route)
    }

    pub fn select_route(&self, unmetered_wifi: bool) -> Result<Option<Route>, MoonError> {
        let ring = self.default_ring_row()?;
        self.select_route_for(ring.ring_id_hex(), unmetered_wifi)
    }

    // --- Configuration -----------------------------------------------------

    /// Fallback offload threshold when a Ring has no per-Ring override.
    pub fn set_offload_threshold(&self, bytes: u64) {
        self.policy.lock().expect("policy lock").threshold_bytes = bytes;
    }

    /// Per-Ring offload threshold (`u64::MAX` = never delete local copies).
    pub fn set_ring_offload_threshold(&self, ring_id: String, bytes: u64) -> Result<(), MoonError> {
        let ring = self.ring_row(&ring_id)?;
        store::set_ring_offload(&self.db(), ring.id, bytes)
    }

    /// Watches `local_dir` for `ring_id`. Multiple Rings may watch the same
    /// `local_dir`. The default Ring folder is `<device_slug>/<relative_path>`
    /// (stripping standard Android shared-storage roots such as
    /// `/storage/emulated/0/`, or falling back to `<device_slug>/<basename>`).
    pub fn add_watched_folder_for(
        &self,
        ring_id: String,
        local_dir: String,
        ring_folder: Option<String>,
    ) -> Result<WatchedFolder, MoonError> {
        let ring = self.ring_row(&ring_id)?;
        let local_dir = local_dir.trim_end_matches('/').to_owned();
        let dir = Path::new(&local_dir);
        if !dir.is_absolute() {
            return Err(MoonError::invalid("local_dir must be absolute"));
        }
        let ring_folder = match ring_folder {
            Some(f) => f,
            None => default_ring_folder(&ring.device_slug, &local_dir)?,
        };
        let ring_folder = RelPath::new(&ring_folder)
            .map_err(|e| MoonError::invalid(format!("ring folder {ring_folder:?}: {e}")))?;
        if ring_folder.folder() == ".bring" {
            return Err(MoonError::invalid(".bring is reserved"));
        }
        // The Ring's libraries, fresh when it can be reached: a folder that
        // overlaps one would be emptied (uploading frees the files) or mix
        // with it.
        let mounts = match self.session_for(&ring_id) {
            Ok(s) => self.rt.block_on(self.report_folders(&s)),
            Err(e) => Err(e),
        }
        .or_else(|_| store::ring_mounts(&self.db(), ring.id))?;
        if let Some(m) = store::mount_overlap(&mounts, &local_dir, ring_folder.as_str()) {
            return Err(MoonError::invalid(format!(
                "{local_dir} (to {ring_folder}) overlaps library {:?}: {} on the Ring's computer, {} on the Ring; a library is never uploaded or freed",
                m.name, m.root, m.ring_path
            )));
        }
        let db = self.db();
        db.execute(
            "INSERT INTO watched_folders (ring_id, local_dir, ring_folder, enabled)
             VALUES (?1, ?2, ?3, 1)
             ON CONFLICT (ring_id, local_dir) DO UPDATE SET
               ring_folder = excluded.ring_folder, enabled = 1",
            params![ring.id, local_dir, ring_folder.as_str()],
        )?;
        let added = store::watched_folders(&db, ring.id)?
            .into_iter()
            .find(|f| f.local_dir == local_dir)
            .ok_or_else(|| MoonError::storage("watched folder vanished"))?;
        drop(db);
        // Tell the Ring now, so a library is not attached over it.
        if let Ok(s) = self.session_for(&ring_id) {
            let _ = self.rt.block_on(self.report_folders(&s));
        }
        Ok(added)
    }

    pub fn add_watched_folder(
        &self,
        local_dir: String,
        ring_folder: Option<String>,
    ) -> Result<WatchedFolder, MoonError> {
        let ring = self.default_ring_row()?;
        self.add_watched_folder_for(ring.ring_id_hex(), local_dir, ring_folder)
    }

    pub fn remove_watched_folder(&self, id: i64) -> Result<(), MoonError> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let removed: Option<(i64, String)> = {
            use rusqlite::OptionalExtension;
            tx.query_row(
                "SELECT ring_id, local_dir FROM watched_folders WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
        };
        tx.execute("DELETE FROM watched_folders WHERE id = ?1", [id])?;
        if let Some((ring_db_id, local_dir)) = removed {
            let remaining: Vec<String> = store::watched_folders(&tx, ring_db_id)?
                .into_iter()
                .filter(|f| f.enabled)
                .map(|f| f.local_dir)
                .collect();
            let candidates: Vec<(i64, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, local_path FROM entries
                     WHERE ring_id = ?1 AND state = 'local-only' AND local_path IS NOT NULL",
                )?;
                stmt.query_map([ring_db_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<_, _>>()?
            };
            let removed_root = Path::new(&local_dir);
            for (entry_id, local_path) in candidates {
                if sync::is_under(&local_path, removed_root)
                    && !remaining
                        .iter()
                        .any(|dir| sync::is_under(&local_path, Path::new(dir)))
                {
                    // Auto-prune local-only/held/queued entries from the
                    // unwatched folder without touching local files on disk.
                    tx.execute("DELETE FROM entries WHERE id = ?1", [entry_id])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn watched_folders_for(&self, ring_id: String) -> Result<Vec<WatchedFolder>, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(Vec::new());
        };
        store::watched_folders(&self.db(), ring.id)
    }

    pub fn watched_folders(&self) -> Result<Vec<WatchedFolder>, MoonError> {
        let Some(ring) = store::ring(&self.db())? else {
            return Ok(Vec::new());
        };
        store::watched_folders(&self.db(), ring.id)
    }

    // --- Sync ----------------------------------------------------------------

    fn enqueue_upload_inner(
        &self,
        ring_id: &str,
        local_path: &str,
        ring_path: &str,
        offload_after_upload: bool,
        source: Option<String>,
    ) -> Result<Entry, MoonError> {
        let _w = self.work();
        let ring = self.ring_row(ring_id)?;
        let target = RelPath::new(ring_path)
            .map_err(|e| MoonError::invalid(format!("{ring_path:?}: {e}")))?;
        if target.folder() == ".bring" {
            return Err(MoonError::invalid(".bring is reserved"));
        }
        let stat = sync::local_stat(Path::new(local_path))?
            .ok_or_else(|| MoonError::invalid(format!("{local_path} is not a file")))?;
        let id = {
            let db = self.db();
            match store::entry_by_local_path(&db, ring.id, local_path)? {
                Some(e) => e.id,
                None => {
                    let mut free = None;
                    for cand in transfer::conflict_candidates(&target, &ring.device_slug) {
                        if store::entry_by_ring_path(&db, ring.id, cand.as_str())?.is_none() {
                            free = Some(cand);
                            break;
                        }
                    }
                    let path = free.ok_or_else(|| MoonError::invalid("no free name"))?;
                    let id = store::insert_local(
                        &db,
                        ring.id,
                        path.as_str(),
                        local_path,
                        stat.size,
                        stat.mtime_ns,
                        None,
                    )?;
                    if offload_after_upload {
                        db.execute(
                            "UPDATE entries SET offload_after_upload = 1 WHERE id = ?1",
                            [id],
                        )?;
                    }
                    if let Some(s) = sync::clean_source(source.as_deref()) {
                        db.execute(
                            "UPDATE entries SET source = ?1 WHERE id = ?2",
                            params![s, id],
                        )?;
                    }
                    id
                }
            }
        };
        self.entry(id)
    }

    /// Queues one file outside watched folders for `ring_id`.
    pub fn enqueue_upload_for(
        &self,
        ring_id: String,
        local_path: String,
        ring_path: String,
    ) -> Result<Entry, MoonError> {
        self.enqueue_upload_inner(&ring_id, &local_path, &ring_path, false, None)
    }

    /// Queues one file outside watched folders (e.g. Share Sheet) for `ring_id`
    /// and deletes its staged local copy right after a verified ACK so it stays
    /// `remote-only` on the Ring regardless of file size. `source` is where
    /// it came from (the app that shared it), if known.
    pub fn enqueue_upload_remote_for(
        &self,
        ring_id: String,
        local_path: String,
        ring_path: String,
        source: Option<String>,
    ) -> Result<Entry, MoonError> {
        self.enqueue_upload_inner(&ring_id, &local_path, &ring_path, true, source)
    }

    /// Sets (or clears) who answers "where did this file come from" before
    /// an upload. Without one, only extended attributes are read.
    pub fn set_source_lookup(&self, lookup: Option<Arc<dyn SourceLookup>>) {
        *self.sources.lock().expect("sources lock") = lookup;
    }

    pub fn enqueue_upload(
        &self,
        local_path: String,
        ring_path: String,
    ) -> Result<Entry, MoonError> {
        let ring = self.default_ring_row()?;
        self.enqueue_upload_for(ring.ring_id_hex(), local_path, ring_path)
    }

    /// One entry by id.
    pub fn entry(&self, id: i64) -> Result<Entry, MoonError> {
        self.query_entries("e.id = ?1", &[&id])?
            .pop()
            .ok_or_else(|| MoonError::invalid(format!("no entry {id}")))
    }

    /// Entries of `ring_id` by their file ids on the Ring, in the order asked
    /// (ids this Moon does not know are left out).
    pub fn entries_by_ring_file_ids(
        &self,
        ring_id: String,
        ids: Vec<i64>,
    ) -> Result<Vec<Entry>, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(Vec::new());
        };
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        if list.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = self.query_entries(
            &format!("e.ring_id = ?1 AND e.remote_file_id IN ({list})"),
            &[&ring.id],
        )?;
        let pos = |e: &Entry| ids.iter().position(|i| Some(*i) == e.remote_file_id);
        found.sort_by_key(pos);
        Ok(found)
    }

    /// Pulls index changes from `ring_id`.
    pub fn sync_index_for(&self, ring_id: String) -> Result<IndexReport, MoonError> {
        let _w = self.work();
        self.cancel.store(false, Ordering::Relaxed);
        let s = self.session_for(&ring_id)?;
        self.rt.block_on(async {
            let _ = self.apply_sharing_setup(&s).await;
            self.sync_index_inner(&s).await
        })
    }

    /// Waits up to `timeout_secs` (at most 60) for `ring_id` to have index
    /// changes this device has not fetched; true when it has. Does not wait
    /// for other work: call [`Moon::sync_index_for`] to fetch them. A Ring
    /// too old to wait answers 404 ([`MoonError::Server`]).
    pub fn wait_ring_change(&self, ring_id: String, timeout_secs: u64) -> Result<bool, MoonError> {
        let s = self.session_for(&ring_id)?;
        let since = store::cursor(&self.db(), s.ring.id)?;
        let timeout = timeout_secs.clamp(1, bring_core::api::INDEX_WAIT_MAX_SECS);
        let r: IndexWaitResponse = self.rt.block_on(async {
            let _ = self.apply_sharing_setup(&s).await;
            s.json(
                s.get(&format!("/index/wait?since={since}&timeout={timeout}"))
                    .timeout(Duration::from_secs(timeout + 20)),
            )
            .await
        })?;
        Ok(r.seq > since)
    }

    pub fn sync_index(&self) -> Result<IndexReport, MoonError> {
        let ring = self.default_ring_row()?;
        self.sync_index_for(ring.ring_id_hex())
    }

    /// Scans watched folders for `ring_id`.
    pub fn scan_local_for(&self, ring_id: String) -> Result<ScanReport, MoonError> {
        let _w = self.work();
        let ring = self.ring_row(&ring_id)?;
        self.scan_local_inner(ring.id)
    }

    pub fn scan_local(&self) -> Result<ScanReport, MoonError> {
        let ring = self.default_ring_row()?;
        self.scan_local_for(ring.ring_id_hex())
    }

    /// Hashes pending files, uploads them and applies the retention rule for `ring_id`.
    pub fn process_outbox_for(
        &self,
        ring_id: String,
        listener: Option<Arc<dyn TransferListener>>,
    ) -> Result<OutboxReport, MoonError> {
        let _w = self.work();
        self.cancel.store(false, Ordering::Relaxed);
        let s = self.session_for(&ring_id)?;
        self.rt
            .block_on(self.process_outbox_inner(&s, listener.as_ref()))
    }

    pub fn process_outbox(
        &self,
        listener: Option<Arc<dyn TransferListener>>,
    ) -> Result<OutboxReport, MoonError> {
        let ring = self.default_ring_row()?;
        self.process_outbox_for(ring.ring_id_hex(), listener)
    }

    /// Index → scan → outbox → index (to pick up our own uploads and thumbs) for `ring_id`.
    pub fn run_sync_for(
        &self,
        ring_id: String,
        listener: Option<Arc<dyn TransferListener>>,
    ) -> Result<SyncReport, MoonError> {
        let _w = self.work();
        self.cancel.store(false, Ordering::Relaxed);
        let s = self.session_for(&ring_id)?;
        self.rt.block_on(async {
            let _ = self.apply_sharing_setup(&s).await;
            // Best effort: a Ring before libraries in devices' folders has
            // no `/folders`; the mounts stored last stay.
            let _ = self.report_folders(&s).await;
            let mut index = self.sync_index_inner(&s).await?;
            let scan = self.scan_local_inner(s.ring.id)?;
            let (outbox, uploaded_ids) = self.process_outbox_tracked(&s, listener.as_ref()).await?;
            // After the uploads: their targets are on the Ring now.
            let patches = self.send_patches(&s).await;
            let after = self.sync_index_inner(&s).await?;
            index.absorb(after);
            self.wait_for_thumbs(&s, &uploaded_ids, &mut index).await;
            Ok(SyncReport {
                index,
                scan,
                outbox,
                patches,
            })
        })
    }

    pub fn run_sync(
        &self,
        listener: Option<Arc<dyn TransferListener>>,
    ) -> Result<SyncReport, MoonError> {
        let ring = self.default_ring_row()?;
        self.run_sync_for(ring.ring_id_hex(), listener)
    }

    /// Full check & repair for `ring_id`.
    pub fn verify_sync_for(&self, ring_id: String) -> Result<VerifyReport, MoonError> {
        let _w = self.work();
        self.cancel.store(false, Ordering::Relaxed);
        let s = self.session_for(&ring_id)?;
        self.rt.block_on(self.verify_sync_inner(&s))
    }

    pub fn verify_sync(&self) -> Result<VerifyReport, MoonError> {
        let ring = self.default_ring_row()?;
        self.verify_sync_for(ring.ring_id_hex())
    }

    /// Deletes the local copies of the given `synced` entries (the files
    /// stay on the Ring; the entries become `remote-only`). Entries that are
    /// not synced, wait for an upload, changed locally, or are still needed by
    /// another Ring are skipped. Does not wait for a running sync.
    pub fn free_local(&self, ids: Vec<i64>) -> Result<FreeReport, MoonError> {
        sync::free_local(&mut self.db(), &ids)
    }

    /// Asks a running sync to stop at the next file or chunk boundary.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    // --- Browsing & streaming ---------------------------------------------

    /// Entries of `ring_id` under `prefix` (a Ring folder such as `DCIM`), or all.
    pub fn entries_for(
        &self,
        ring_id: String,
        prefix: Option<String>,
    ) -> Result<Vec<Entry>, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(Vec::new());
        };
        let prefix = prefix.map(|p| p.trim_end_matches('/').to_owned());
        self.query_entries(
            "e.ring_id = ?1 AND (?2 IS NULL OR e.ring_path = ?2
             OR (e.ring_path >= ?2 || '/' AND e.ring_path < ?2 || '0'))",
            &[&ring.id, &prefix],
        )
    }

    /// Entries of the first paired Ring (single-Ring convenience).
    pub fn entries(&self, prefix: Option<String>) -> Result<Vec<Entry>, MoonError> {
        let Some(ring) = store::ring(&self.db())? else {
            return Ok(Vec::new());
        };
        self.entries_for(ring.ring_id_hex(), prefix)
    }

    /// One folder of `ring_id` in a single call: [`Self::folders_for`] plus [`Self::files_for`].
    pub fn browse_dir_for(
        &self,
        ring_id: String,
        dir: String,
        state: Option<EntryState>,
        offset: u32,
        limit: u32,
    ) -> Result<DirPage, MoonError> {
        let folders = self.folders_for(ring_id.clone(), dir.clone(), state)?;
        let page = self.files_for(ring_id, dir, state, offset, limit)?;
        Ok(DirPage {
            folders,
            files: page.files,
            total_files: page.total_files,
        })
    }

    /// The subfolders of `dir` (a Ring path such as `DCIM/2024`, `""` the root) with the totals
    /// of everything beneath them. `state` keeps only files in that state, and only folders
    /// that contain some. Reads the small per-folder table, never the entries.
    pub fn folders_for(
        &self,
        ring_id: String,
        dir: String,
        state: Option<EntryState>,
    ) -> Result<Vec<FolderSummary>, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(Vec::new());
        };
        let (prefix, upper) = dir_bounds(&dir);
        let (count, bytes) = state_columns(state);
        let stats = live_dir_stats(ring.show_trash, self.hides_hidden());
        let db = self.db();
        let mut stmt = db.prepare(&format!(
            "SELECT seg, SUM(c), SUM(b) FROM (
               SELECT substr(rest, 1, instr(rest, '/') - 1) AS seg, {count} AS c, {bytes} AS b
               FROM (SELECT substr(dir, ?2) AS rest, n_local, n_synced, n_remote,
                            b_local, b_synced, b_remote
                     FROM {stats}
                     WHERE ring_id = ?1 AND dir > ?3 AND (?4 IS NULL OR dir < ?4)))
             GROUP BY seg HAVING SUM(c) > 0 ORDER BY seg COLLATE NOCASE"
        ))?;
        let start = prefix.chars().count() as i64 + 1;
        let mounts = store::ring_mounts(&db, ring.id)?;
        let folders = stmt
            .query_map(params![ring.id, start, prefix, upper], |r| {
                let name: String = r.get(0)?;
                let path = format!("{prefix}{name}");
                Ok(FolderSummary {
                    library: mounts.iter().any(|m| {
                        path == m.ring_path || path.starts_with(&format!("{}/", m.ring_path))
                    }),
                    path,
                    name,
                    files: r.get::<_, i64>(1)?.max(0) as u64,
                    bytes: r.get::<_, i64>(2)?.max(0) as u64,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(folders)
    }

    /// `limit` of the files directly in `dir`, from `offset`, newest first, with how many there
    /// are (for the `state` asked). The files come from one index range.
    pub fn files_for(
        &self,
        ring_id: String,
        dir: String,
        state: Option<EntryState>,
        offset: u32,
        limit: u32,
    ) -> Result<FilesPage, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(FilesPage {
                files: Vec::new(),
                total_files: 0,
            });
        };
        let (prefix, _) = dir_bounds(&dir);
        let (count, _) = state_columns(state);
        let state_sql: Option<&str> = state.map(|s| match s {
            EntryState::LocalOnly => "local-only",
            EntryState::Synced => "synced",
            EntryState::RemoteOnly => "remote-only",
        });
        let mut total: i64 = self.db().query_row(
            &format!(
                "SELECT COALESCE(SUM({count}), 0) FROM dir_stats WHERE ring_id = ?1 AND dir = ?2"
            ),
            params![ring.id, prefix],
            |r| r.get(0),
        )?;
        let hide = if let Some(kinds) = kinds_out(ring.show_trash, self.hides_hidden()) {
            // The folder's totals count the files in the Trash and the hidden ones too.
            let out = format!(
                "EXISTS (SELECT 1 FROM entry_tags x WHERE x.entry_id = e.id AND x.kind IN ({kinds}))"
            );
            let left_out: i64 = self.db().query_row(
                &format!(
                    "SELECT count(*) FROM entries e WHERE e.ring_id = ?1 AND e.dir = ?2
                       AND e.suppressed = 0 AND (?3 IS NULL OR e.state = ?3) AND {out}"
                ),
                params![ring.id, prefix, state_sql],
                |r| r.get(0),
            )?;
            total -= left_out;
            format!(" AND NOT {out}")
        } else {
            String::new()
        };
        let files = self.query_entries_tail(
            &format!(
                "e.ring_id = ?1 AND e.dir = ?2 AND e.suppressed = 0 AND (?3 IS NULL OR e.state = ?3){hide}"
            ),
            "ORDER BY e.mtime_ns DESC, e.ring_path LIMIT ?4 OFFSET ?5",
            &[&ring.id, &prefix, &state_sql, &limit, &offset],
        )?;
        Ok(FilesPage {
            files,
            total_files: total.max(0) as u64,
        })
    }

    /// Files of `ring_id` by folder, type, extension, name and state, in the order asked,
    /// with how many match in all and per type and extension (for filter chips).
    pub fn find_files_for(&self, ring_id: String, q: FileQuery) -> Result<FoundFiles, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(FoundFiles {
                files: Vec::new(),
                total: 0,
                kinds: Vec::new(),
                exts: Vec::new(),
                tags: Vec::new(),
                fields: Vec::new(),
            });
        };
        let facet = |column: &str,
                     cond: &str,
                     args: &[rusqlite::types::Value]|
         -> Result<Vec<FacetCount>, MoonError> {
            let db = self.db();
            let mut stmt = db.prepare(&format!(
                "SELECT e.{column}, count(*) FROM entries e WHERE {cond}
                 GROUP BY e.{column} ORDER BY count(*) DESC, e.{column}"
            ))?;
            let rows = stmt.query_map(sql_refs(args).as_slice(), |r| {
                Ok(FacetCount {
                    value: r.get(0)?,
                    files: r.get::<_, i64>(1)?.max(0) as u64,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        };

        let (mut cond, args) = find_condition(&ring, &q, true, true, self.hides_hidden());
        if q.sort == FileSort::Added {
            // Files of external libraries (0): they never "reached" the
            // Ring, and millions of them would push out what did.
            cond.push_str(" AND e.added_at IS NOT 0");
        }
        let total: i64 = self.db().query_row(
            &format!("SELECT count(*) FROM entries e WHERE {cond}"),
            sql_refs(&args).as_slice(),
            |r| r.get(0),
        )?;
        let mut page_args = args.clone();
        let order = match &q.sort_field {
            Some(name) => {
                let dir = if q.sort_desc { "DESC" } else { "" };
                let pick = |col: &str| {
                    format!(
                        "(SELECT m.{col} FROM entry_meta m WHERE m.entry_id = e.id AND m.name = ?)"
                    )
                };
                for _ in 0..3 {
                    page_args.push(rusqlite::types::Value::Text(name.clone()));
                }
                format!(
                    "{} IS NULL, {} {dir}, {} {dir}, e.ring_path",
                    pick("text"),
                    pick("num"),
                    pick("text")
                )
            }
            None => match q.sort {
                FileSort::Newest => "e.mtime_ns DESC, e.ring_path",
                FileSort::Oldest => "e.mtime_ns, e.ring_path",
                FileSort::NameAsc => "e.name COLLATE NOCASE, e.ring_path",
                FileSort::NameDesc => "e.name COLLATE NOCASE DESC, e.ring_path DESC",
                FileSort::Largest => "e.size DESC, e.ring_path",
                FileSort::Smallest => "e.size, e.ring_path",
                FileSort::Type => "e.kind, e.ext, e.name COLLATE NOCASE, e.ring_path",
                // NULL (not on the Ring, or an old Ring) sorts last.
                FileSort::Added => "e.added_at DESC, e.remote_file_id DESC, e.id DESC",
            }
            .to_owned(),
        };
        page_args.push(rusqlite::types::Value::Integer(q.limit.into()));
        page_args.push(rusqlite::types::Value::Integer(q.offset.into()));
        let files = self.query_entries_tail(
            &cond,
            &format!("ORDER BY {order} LIMIT ? OFFSET ?"),
            sql_refs(&page_args).as_slice(),
        )?;

        let (c, a) = find_condition(&ring, &q, false, false, self.hides_hidden());
        let kinds = facet("kind", &c, &a)?;
        let exts = if q.kind.is_some() {
            let (c, a) = find_condition(&ring, &q, true, false, self.hides_hidden());
            facet("ext", &c, &a)?
        } else {
            Vec::new()
        };
        let tags = {
            let (c, a) = find_condition(&ring, &q, true, true, self.hides_hidden());
            let db = self.db();
            let mut stmt = db.prepare(&format!(
                "SELECT t.tag, count(*) FROM entry_tags t JOIN entries e ON e.id = t.entry_id
                 WHERE {c} AND (t.kind IS NULL OR t.kind = 'hidden') GROUP BY t.tag ORDER BY count(*) DESC, t.tag LIMIT 100"
            ))?;
            let rows = stmt.query_map(sql_refs(&a).as_slice(), |r| {
                Ok(FacetCount {
                    value: r.get(0)?,
                    files: r.get::<_, i64>(1)?.max(0) as u64,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let fields = if q.offset == 0 {
            let (c, a) = find_condition(&ring, &q, true, true, self.hides_hidden());
            let db = self.db();
            let mut stmt = db.prepare(&format!(
                "SELECT m.name, count(*), count(m.num) FROM entry_meta m JOIN entries e ON e.id = m.entry_id
                 WHERE {c} GROUP BY m.name ORDER BY count(*) DESC, m.name"
            ))?;
            let rows = stmt.query_map(sql_refs(&a).as_slice(), |r| {
                Ok(FieldInfo {
                    name: r.get(0)?,
                    files: r.get::<_, i64>(1)?.max(0) as u64,
                    numeric: r.get::<_, i64>(2)? > 0,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        Ok(FoundFiles {
            files,
            total: total.max(0) as u64,
            kinds,
            exts,
            tags,
            fields,
        })
    }

    /// The metadata fields of what `q` finds, each with its most used
    /// values (at most `limit`) among the files found without that field's
    /// own filter; fields filtered on come too.
    pub fn field_facets_for(
        &self,
        ring_id: String,
        q: FileQuery,
        limit: u32,
    ) -> Result<Vec<FieldFacet>, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(Vec::new());
        };
        let hide = self.hides_hidden();
        let mut names: Vec<String> = {
            let (c, a) = find_condition(&ring, &q, true, true, hide);
            let db = self.db();
            let mut stmt = db.prepare(&format!(
                "SELECT m.name FROM entry_meta m JOIN entries e ON e.id = m.entry_id
                 WHERE {c} GROUP BY m.name ORDER BY count(*) DESC, m.name"
            ))?;
            stmt.query_map(sql_refs(&a).as_slice(), |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        for f in &q.fields {
            if !names.contains(&f.name) {
                names.push(f.name.clone());
            }
        }
        let mut out = Vec::with_capacity(names.len());
        for name in names {
            let (c, mut a) = find_condition_but(&ring, &q, true, true, hide, Some(&name));
            a.insert(0, rusqlite::types::Value::Text(name.clone()));
            let db = self.db();
            let from = format!(
                "FROM entry_meta m JOIN entries e ON e.id = m.entry_id WHERE m.name = ? AND {c}"
            );
            let (files, numeric, distinct, nmin, nmax, tmin, tmax) = db.query_row(
                &format!(
                    "SELECT count(*), count(m.num), count(DISTINCT m.text), min(m.num), max(m.num),
                            min(m.text), max(m.text) {from}"
                ),
                sql_refs(&a).as_slice(),
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<f64>>(3)?,
                        r.get::<_, Option<f64>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<String>>(6)?,
                    ))
                },
            )?;
            let mut a2 = a.clone();
            a2.push(rusqlite::types::Value::Integer(limit.into()));
            let mut stmt = db.prepare(&format!(
                "SELECT m.text, count(*) {from} GROUP BY m.text ORDER BY count(*) DESC, m.text LIMIT ?"
            ))?;
            let values = stmt
                .query_map(sql_refs(&a2).as_slice(), |r| {
                    Ok(FacetCount {
                        value: r.get(0)?,
                        files: r.get::<_, i64>(1)?.max(0) as u64,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let num_text = |v: f64| {
                if v.fract() == 0.0 && v.abs() < 1e15 {
                    format!("{}", v as i64)
                } else {
                    format!("{v}")
                }
            };
            let numeric = numeric > 0;
            out.push(FieldFacet {
                name,
                files: files.max(0) as u64,
                numeric,
                distinct: distinct.max(0) as u64,
                values,
                min: if numeric { nmin.map(num_text) } else { tmin },
                max: if numeric { nmax.map(num_text) } else { tmax },
            });
        }
        Ok(out)
    }

    /// Shows hidden files (on every Ring) until `until_ms` (unix ms); 0 hides them now.
    pub fn set_hidden_shown_until(&self, until_ms: i64) {
        self.hidden_until.store(until_ms, Ordering::Relaxed);
    }

    /// Until when hidden files show (unix ms); 0 when they are hidden.
    pub fn hidden_shown_until(&self) -> i64 {
        if self.hides_hidden() {
            0
        } else {
            self.hidden_until.load(Ordering::Relaxed)
        }
    }

    /// How many files of `ring_id` are in its Trash.
    pub fn trash_count_for(&self, ring_id: String) -> Result<u64, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(0);
        };
        let n: i64 = self.db().query_row(
            &format!(
                "SELECT count(*) FROM entry_tags x JOIN entries e ON e.id = x.entry_id
                 WHERE x.kind = 'trash' AND e.ring_id = ?1 AND e.suppressed = 0
                   AND NOT (?2 AND {IS_HIDDEN})"
            ),
            params![ring.id, self.hides_hidden()],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u64)
    }

    /// Switches what `ring_id` shows, on the Ring (for all its devices) and
    /// here; `None` leaves a switch as it is.
    pub fn set_ring_settings_for(
        &self,
        ring_id: String,
        show_tags: Option<bool>,
        show_trash: Option<bool>,
    ) -> Result<RingInfo, MoonError> {
        let s = self.session_for(&ring_id)?;
        let upd = bring_core::api::RingSettingsUpdate {
            show_tags,
            show_trash,
        };
        let settings: bring_core::api::RingSettings =
            self.rt.block_on(s.json(s.put("/settings").json(&upd)))?;
        store::set_ring_settings(&self.db(), s.ring.id, &settings)?;
        Ok(RingInfo::from(&self.ring_row(&ring_id)?))
    }

    /// A Ring's background jobs, file metadata and sharing, as JSON both ways:
    /// `method` is GET, PUT, POST or DELETE; `path` (under `/api/v1`) is
    /// `/jobs…`, `/meta/…` or `/files/{id}/meta`; `body` is JSON or empty.
    /// Returns the answer's JSON (`null` for none).
    pub fn ring_jobs_api(
        &self,
        ring_id: String,
        method: String,
        path: String,
        body: Option<String>,
    ) -> Result<String, MoonError> {
        let file_meta = path
            .strip_prefix("/files/")
            .and_then(|r| r.strip_suffix("/meta"))
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
        let share_item = path
            .split_once('?')
            .map_or(path.as_str(), |(p, _)| p)
            .strip_prefix("/shares/")
            .map(|r| r.strip_suffix("/stats").unwrap_or(r))
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
        let allowed = path == "/jobs"
            || path.starts_with("/jobs/")
            || path.starts_with("/meta/")
            || path == "/shares"
            || share_item
            || file_meta;
        if !allowed || path.contains("..") {
            return Err(MoonError::Invalid {
                detail: format!("unsupported Ring API path: {path}"),
            });
        }
        let s = self.session_for(&ring_id)?;
        let req = match method.as_str() {
            "GET" => s.get(&path),
            "PUT" => s.put(&path),
            "PATCH" => s.http.patch(s.url(&path)).bearer_auth(&s.token),
            "POST" => s.post(&path),
            "DELETE" => s.http_delete(&path),
            m => {
                return Err(MoonError::Invalid {
                    detail: format!("method {m}"),
                });
            }
        };
        let req = match body {
            Some(b) if !b.is_empty() => req
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(b),
            _ => req,
        };
        self.rt.block_on(async {
            let resp = s.send(req).await?;
            let text = resp.text().await?;
            Ok(if text.trim().is_empty() {
                "null".to_owned()
            } else {
                text
            })
        })
    }

    /// Every tag of `ring_id` with its count of files, by name.
    pub fn tags_for(&self, ring_id: String) -> Result<Vec<FacetCount>, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(Vec::new());
        };
        let db = self.db();
        // Hidden is a tag to pick only while hidden files show.
        let mut stmt = db.prepare(&format!(
            "SELECT t.tag, count(*) FROM entry_tags t JOIN entries e ON e.id = t.entry_id
             WHERE e.ring_id = ?1 AND e.suppressed = 0 AND (t.kind IS NULL OR (t.kind = 'hidden' AND NOT ?3))
               AND NOT (?2 AND EXISTS (SELECT 1 FROM entry_tags x WHERE x.entry_id = e.id AND x.kind = 'trash'))
               AND NOT (?3 AND {IS_HIDDEN})
             GROUP BY t.tag ORDER BY t.tag COLLATE NOCASE"
        ))?;
        let rows = stmt.query_map(
            params![ring.id, ring.show_trash, self.hides_hidden()],
            |r| {
                Ok(FacetCount {
                    value: r.get(0)?,
                    files: r.get::<_, i64>(1)?.max(0) as u64,
                })
            },
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The tags these entries have, each with how many of them have it, by name
    /// (Hidden only while hidden files show; never the Trash).
    pub fn tags_of_entries(&self, ids: Vec<i64>) -> Result<Vec<FacetCount>, MoonError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let db = self.db();
        let list = ids
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let mut stmt = db.prepare(&format!(
            "SELECT tag, count(DISTINCT entry_id) FROM entry_tags
             WHERE entry_id IN ({list}) AND (kind IS NULL OR (kind = 'hidden' AND NOT ?1))
             GROUP BY tag ORDER BY tag COLLATE NOCASE"
        ))?;
        let rows = stmt.query_map([self.hides_hidden()], |r| {
            Ok(FacetCount {
                value: r.get(0)?,
                files: r.get::<_, i64>(1)?.max(0) as u64,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The color (0..7) of each tag of `ring_id` the Ring has given one.
    pub fn tag_colors_for(&self, ring_id: String) -> Result<Vec<TagColor>, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(Vec::new());
        };
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT t.tag, max(t.color) FROM entry_tags t JOIN entries e ON e.id = t.entry_id
             WHERE e.ring_id = ?1 AND t.color IS NOT NULL AND t.kind IS NULL GROUP BY t.tag",
        )?;
        let rows = stmt.query_map([ring.id], |r| {
            Ok(TagColor {
                name: r.get(0)?,
                color: r.get::<_, i64>(1)?.clamp(0, 7) as u8,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Gives `tag` to these entries of `ring_id` (or takes it off), as one
    /// change [`Moon::undo_tags_for`] can take back. Entries only on this
    /// device are skipped (counted in `not_on_ring`).
    pub fn tag_entries_for(
        &self,
        ring_id: String,
        entry_ids: Vec<i64>,
        tag: String,
        add: bool,
    ) -> Result<TagChange, MoonError> {
        let ring = self.ring_row(&ring_id)?;
        let mut file_ids = Vec::with_capacity(entry_ids.len());
        let mut local = 0;
        {
            let db = self.db();
            let mut stmt = db.prepare_cached(
                "SELECT remote_file_id FROM entries WHERE id = ?1 AND ring_id = ?2",
            )?;
            for id in &entry_ids {
                match stmt
                    .query_row(params![id, ring.id], |r| r.get::<_, Option<i64>>(0))
                    .map(Some)
                    .or_else(|e| match e {
                        rusqlite::Error::QueryReturnedNoRows => Ok(None),
                        e => Err(e),
                    })? {
                    Some(Some(f)) => file_ids.push(f),
                    Some(None) => local += 1,
                    None => {}
                }
            }
        }
        self.tag_files(&ring_id, file_ids, tag, add, local)
    }

    /// Gives `tag` to these Ring files (Ring file ids, listed here or not),
    /// or takes it off, as one change [`Moon::undo_tags_for`] can take back.
    pub fn tag_ring_files_for(
        &self,
        ring_id: String,
        file_ids: Vec<i64>,
        tag: String,
        add: bool,
    ) -> Result<TagChange, MoonError> {
        self.ring_row(&ring_id)?;
        self.tag_files(&ring_id, file_ids, tag, add, 0)
    }

    /// Gives `tag` to every file `q` finds (all of them, not one page), or
    /// takes it off them, as one change that can be undone.
    pub fn tag_found_for(
        &self,
        ring_id: String,
        q: FileQuery,
        tag: String,
        add: bool,
    ) -> Result<TagChange, MoonError> {
        let ring = self.ring_row(&ring_id)?;
        let (cond, args) = find_condition(&ring, &q, true, true, self.hides_hidden());
        let (file_ids, local) = {
            let db = self.db();
            let mut stmt = db.prepare(&format!(
                "SELECT e.remote_file_id FROM entries e WHERE {cond}"
            ))?;
            let mut ids = Vec::new();
            let mut local = 0u64;
            for f in stmt.query_map(sql_refs(&args).as_slice(), |r| r.get::<_, Option<i64>>(0))? {
                match f? {
                    Some(f) => ids.push(f),
                    None => local += 1,
                }
            }
            (ids, local)
        };
        self.tag_files(&ring_id, file_ids, tag, add, local)
    }

    /// Tags a Ring folder: every file in it and below, now and later.
    pub fn tag_folder_for(
        &self,
        ring_id: String,
        dir: String,
        tag: String,
    ) -> Result<TagChange, MoonError> {
        let req = bring_core::api::TagRuleRequest {
            tag,
            folder: true,
            matches: bring_core::api::TagMatch {
                dir,
                deep: true,
                ..Default::default()
            },
        };
        self.tag_rule_request(&ring_id, &req)
    }

    /// Turns what `q` looks for into a rule: every file that matches, now
    /// and later, gets `tag`. Only the folder, type, extension and one piece
    /// of the name can make a rule.
    pub fn tag_rule_for(
        &self,
        ring_id: String,
        q: FileQuery,
        tag: String,
    ) -> Result<TagChange, MoonError> {
        if q.state.is_some()
            || !q.tags.is_empty()
            || !q.without_tags.is_empty()
            || !q.fields.is_empty()
        {
            return Err(MoonError::invalid(
                "a rule can look only at the folder, the type, the extension and the name",
            ));
        }
        let name = q.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
        if name.is_some_and(|n| n.split_whitespace().count() > 1) {
            return Err(MoonError::invalid(
                "a rule can look for one word of the name",
            ));
        }
        let req = bring_core::api::TagRuleRequest {
            tag,
            folder: false,
            matches: bring_core::api::TagMatch {
                dir: q.dir,
                deep: q.deep,
                kind: q.kind,
                ext: q.ext,
                name: name.map(str::to_owned),
            },
        };
        self.tag_rule_request(&ring_id, &req)
    }

    /// Tagged folders and rules of `ring_id` (not the folders in its Trash).
    pub fn tag_rules_for(&self, ring_id: String) -> Result<Vec<TagRule>, MoonError> {
        let hide = self.hides_hidden();
        Ok(self
            .rules(&ring_id)?
            .into_iter()
            .filter(|r| !is_trash(&r.tag) && !(hide && is_hidden(&r.tag)))
            .collect())
    }

    /// The folders of `ring_id` in its Trash, whole: all in them and below,
    /// also what comes later. [`Moon::delete_tag_rule_for`] restores one.
    pub fn trashed_folders_for(&self, ring_id: String) -> Result<Vec<TagRule>, MoonError> {
        Ok(self
            .rules(&ring_id)?
            .into_iter()
            .filter(|r| r.folder && is_trash(&r.tag))
            .collect())
    }

    /// Puts the folder `dir` of `ring_id` in the Trash, whole; the change's
    /// `rule` restores it.
    pub fn trash_folder_for(&self, ring_id: String, dir: String) -> Result<TagChange, MoonError> {
        self.tag_folder_for(ring_id, dir, bring_core::api::TRASH_TAG.to_owned())
    }

    fn rules(&self, ring_id: &str) -> Result<Vec<TagRule>, MoonError> {
        let s = self.session_for(ring_id)?;
        let rules: Vec<bring_core::api::TagRuleInfo> =
            self.rt.block_on(s.json(s.get("/tags/rules")))?;
        Ok(rules
            .into_iter()
            .map(|r| TagRule {
                id: r.id,
                tag: r.tag,
                folder: r.via == bring_core::api::TagVia::Folder,
                dir: r.matches.dir,
                deep: r.matches.deep,
                kind: r.matches.kind,
                ext: r.matches.ext,
                name: r.matches.name,
                files: r.files,
            })
            .collect())
    }

    /// Removes a tagged folder or a rule.
    pub fn delete_tag_rule_for(&self, ring_id: String, id: i64) -> Result<TagChange, MoonError> {
        let s = self.session_for(&ring_id)?;
        let r: bring_core::api::TagChangeResponse = self
            .rt
            .block_on(s.json(s.http_delete(&format!("/tags/rules/{id}"))))?;
        self.after_tag_change(&s);
        Ok(TagChange::from_api(r, 0))
    }

    /// Takes back a change made by [`Moon::tag_entries_for`] or
    /// [`Moon::tag_found_for`].
    pub fn undo_tags_for(&self, ring_id: String, batch: i64) -> Result<TagChange, MoonError> {
        let s = self.session_for(&ring_id)?;
        let r: bring_core::api::TagChangeResponse = self
            .rt
            .block_on(s.json(s.post(&format!("/tags/batches/{batch}/undo"))))?;
        self.after_tag_change(&s);
        Ok(TagChange::from_api(r, 0))
    }

    /// Deletes a tag: off every file of `ring_id`, with its folders and rules.
    pub fn delete_tag_for(&self, ring_id: String, tag: String) -> Result<TagChange, MoonError> {
        let s = self.session_for(&ring_id)?;
        let req = bring_core::api::TagDeleteRequest { tag };
        let r: bring_core::api::TagChangeResponse = self
            .rt
            .block_on(s.json(s.post("/tags/delete").json(&req)))?;
        self.after_tag_change(&s);
        Ok(TagChange::from_api(r, 0))
    }

    /// File counts per state under `dir` of `ring_id`, subfolders included.
    pub fn dir_counts_for(&self, ring_id: String, dir: String) -> Result<StateCounts, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(StateCounts {
                all: 0,
                local_only: 0,
                synced: 0,
                remote_only: 0,
            });
        };
        let (prefix, upper) = dir_bounds(&dir);
        let (l, s, r): (i64, i64, i64) = self.db().query_row(
            &format!(
                "SELECT COALESCE(SUM(n_local), 0), COALESCE(SUM(n_synced), 0), COALESCE(SUM(n_remote), 0)
                 FROM {} WHERE ring_id = ?1 AND (?3 IS NULL OR (dir >= ?2 AND dir < ?3))",
                live_dir_stats(ring.show_trash, self.hides_hidden())
            ),
            params![ring.id, prefix, upper],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let (l, s, r) = (l.max(0) as u64, s.max(0) as u64, r.max(0) as u64);
        Ok(StateCounts {
            all: l + s + r,
            local_only: l,
            synced: s,
            remote_only: r,
        })
    }

    /// Files of `ring_id` waiting to be uploaded, and their size.
    pub fn queued_for(&self, ring_id: String) -> Result<QueuedSummary, MoonError> {
        let Some(ring) = store::ring_by_hex(&self.db(), &ring_id)? else {
            return Ok(QueuedSummary { files: 0, bytes: 0 });
        };
        let (n, b): (i64, i64) = self.db().query_row(
            "SELECT COUNT(*), COALESCE(SUM(e.size), 0)
             FROM outbox o JOIN entries e ON e.id = o.entry_id
             WHERE e.ring_id = ?1 AND e.suppressed = 0",
            [ring.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(QueuedSummary {
            files: n.max(0) as u64,
            bytes: b.max(0) as u64,
        })
    }

    /// JPEG thumbnail bytes for an entry's `thumb` from `ring_id`.
    pub fn thumbnail_for(&self, ring_id: String, thumb: String) -> Result<Vec<u8>, MoonError> {
        if thumb.len() != 64 || !thumb.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(MoonError::invalid("bad thumbnail id"));
        }
        let s = self.session_for(&ring_id)?;
        self.rt.block_on(async {
            Ok(s.send(s.get(&format!("/thumbs/{thumb}")))
                .await?
                .bytes()
                .await?
                .to_vec())
        })
    }

    /// JPEG thumbnail of a Ring file, made by the Ring now if it has none
    /// yet (files of external libraries).
    pub fn file_thumbnail_for(&self, ring_id: String, file_id: i64) -> Result<Vec<u8>, MoonError> {
        let s = self.session_for(&ring_id)?;
        self.rt.block_on(async {
            Ok(s.send(s.get(&format!("/files/{file_id}/thumb")))
                .await?
                .bytes()
                .await?
                .to_vec())
        })
    }

    /// Screen-size JPEG preview of a Ring photo (made once, kept on the Ring).
    pub fn file_preview_for(&self, ring_id: String, file_id: i64) -> Result<Vec<u8>, MoonError> {
        let s = self.session_for(&ring_id)?;
        self.rt.block_on(async {
            Ok(s.send(s.get(&format!("/files/{file_id}/preview")))
                .await?
                .bytes()
                .await?
                .to_vec())
        })
    }

    /// The Ring's external libraries and their indexing, as the Ring's JSON
    /// (`GET /libraries`).
    pub fn libraries_json_for(&self, ring_id: String) -> Result<String, MoonError> {
        let s = self.session_for(&ring_id)?;
        self.rt
            .block_on(async { Ok(s.send(s.get("/libraries")).await?.text().await?) })
    }

    /// Starts zooming into a Ring picture: the Ring cuts it into tiles kept
    /// for this device. The Ring's JSON (size, tile size, levels).
    pub fn zoom_open_for(&self, ring_id: String, file_id: i64) -> Result<String, MoonError> {
        let s = self.session_for(&ring_id)?;
        self.rt.block_on(async {
            Ok(s.send(s.post(&format!("/files/{file_id}/zoom")))
                .await?
                .text()
                .await?)
        })
    }

    /// One tile of the picture this device is zooming into.
    pub fn zoom_tile_for(
        &self,
        ring_id: String,
        file_id: i64,
        level: u32,
        x: u32,
        y: u32,
    ) -> Result<Vec<u8>, MoonError> {
        let s = self.session_for(&ring_id)?;
        self.rt.block_on(async {
            Ok(
                s.send(s.get(&format!("/files/{file_id}/zoom/{level}/{x}/{y}")))
                    .await?
                    .bytes()
                    .await?
                    .to_vec(),
            )
        })
    }

    /// Done zooming: the Ring frees the picture.
    pub fn zoom_close_for(&self, ring_id: String) -> Result<(), MoonError> {
        let s = self.session_for(&ring_id)?;
        self.rt.block_on(async {
            s.send(s.http_delete("/zoom")).await?;
            Ok(())
        })
    }

    /// Asks `ring_id` to look again at the libraries this device gets.
    pub fn rescan_libraries_for(&self, ring_id: String) -> Result<(), MoonError> {
        let s = self.session_for(&ring_id)?;
        self.rt.block_on(async {
            s.send(s.post("/libraries/rescan")).await?;
            Ok(())
        })
    }

    pub fn thumbnail(&self, thumb: String) -> Result<Vec<u8>, MoonError> {
        if thumb.len() != 64 || !thumb.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(MoonError::invalid("bad thumbnail id"));
        }
        let ring = self.default_ring_row()?;
        self.thumbnail_for(ring.ring_id_hex(), thumb)
    }

    /// `length` bytes of a Ring file from `offset` (HTTP Range) on `ring_id`.
    pub fn read_range_for(
        &self,
        ring_id: String,
        file_id: i64,
        offset: u64,
        length: u64,
    ) -> Result<Vec<u8>, MoonError> {
        if length == 0 {
            return Ok(Vec::new());
        }
        let s = self.session_for(&ring_id)?;
        let end = offset
            .checked_add(length - 1)
            .ok_or_else(|| MoonError::invalid("range overflows"))?;
        self.rt.block_on(async {
            let resp = s
                .send(
                    s.get(&format!("/files/{file_id}/content"))
                        .header(RANGE, format!("bytes={offset}-{end}")),
                )
                .await?;
            let status = resp.status();
            let body = resp.bytes().await?;
            match status {
                StatusCode::PARTIAL_CONTENT => Ok(body.to_vec()),
                // Whole file returned (tiny file, range covered all of it).
                StatusCode::OK if offset == 0 => {
                    Ok(body[..body.len().min(length as usize)].to_vec())
                }
                s => Err(MoonError::invalid(format!("unexpected {s} for a range"))),
            }
        })
    }

    pub fn read_range(&self, file_id: i64, offset: u64, length: u64) -> Result<Vec<u8>, MoonError> {
        if length == 0 {
            return Ok(Vec::new());
        }
        let ring = self.default_ring_row()?;
        self.read_range_for(ring.ring_id_hex(), file_id, offset, length)
    }

    /// URL + headers + pin for Media3 (`OkHttpDataSource`) on `ring_id`.
    pub fn media_source_for(
        &self,
        ring_id: String,
        file_id: i64,
    ) -> Result<MediaSource, MoonError> {
        let s = self.session_for(&ring_id)?;
        let lan = self.route_for(s.ring.ring_id_hex()) == Route::Lan;
        Ok(MediaSource {
            url: s.url(&format!("/files/{file_id}/content")),
            authorization: format!("Bearer {}", s.token),
            tls_cert_sha256: lan.then(|| hex_encode(&s.ring.pin)),
        })
    }

    pub fn media_source(&self, file_id: i64) -> Result<MediaSource, MoonError> {
        let ring = self.default_ring_row()?;
        self.media_source_for(ring.ring_id_hex(), file_id)
    }

    /// A signed URL for players that cannot send headers (WAN route).
    pub fn stream_url_for(&self, ring_id: String, file_id: i64) -> Result<String, MoonError> {
        let s = self.session_for(&ring_id)?;
        let r: StreamUrlResponse = self
            .rt
            .block_on(s.json(s.post(&format!("/files/{file_id}/stream-url"))))?;
        Ok(format!("{}{}", s.base, r.url))
    }

    pub fn stream_url(&self, file_id: i64) -> Result<String, MoonError> {
        let ring = self.default_ring_row()?;
        self.stream_url_for(ring.ring_id_hex(), file_id)
    }
}

/// Strips standard Android shared-storage prefixes so watched paths mirror the
/// phone's relative directory tree under `<device_slug>/...`.
fn strip_android_storage_root(local_dir: &str) -> Option<&str> {
    if let Some(rest) = local_dir.strip_prefix("/storage/emulated/") {
        let (user, tail) = rest.split_once('/')?;
        if !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()) {
            return Some(tail.trim_matches('/'));
        }
    }
    for prefix in ["/storage/self/primary/", "/sdcard/"] {
        if let Some(tail) = local_dir.strip_prefix(prefix) {
            return Some(tail.trim_matches('/'));
        }
    }
    None
}

fn default_ring_folder(device_slug: &str, local_dir: &str) -> Result<String, MoonError> {
    let suffix = match strip_android_storage_root(local_dir) {
        Some(rel) if !rel.is_empty() => rel,
        _ => Path::new(local_dir)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| MoonError::invalid("local_dir has no name"))?,
    };
    Ok(format!("{device_slug}/{suffix}"))
}

#[cfg(test)]
mod default_folder_tests {
    use super::*;

    #[test]
    fn device_first_default_ring_folders() {
        assert_eq!(
            default_ring_folder("sm-s918b", "/storage/emulated/0/Download").unwrap(),
            "sm-s918b/Download"
        );
        assert_eq!(
            default_ring_folder(
                "sm-s918b",
                "/storage/emulated/0/DCIM/BackgroundVideoRecorder/Videos"
            )
            .unwrap(),
            "sm-s918b/DCIM/BackgroundVideoRecorder/Videos"
        );
        assert_eq!(
            default_ring_folder("sm-g781b", "/sdcard/Download/0test").unwrap(),
            "sm-g781b/Download/0test"
        );
        assert_eq!(
            default_ring_folder("fake-moon", "/tmp/phone/DCIM").unwrap(),
            "fake-moon/DCIM"
        );
    }

    #[test]
    fn versions_compare_without_the_build() {
        assert!(version_older("0.1.217+8cb0314", "0.1.224+6b8e917"));
        assert!(version_older("0.1.9", "0.1.10"));
        assert!(!version_older("0.1.224+aaaaaaa", "0.1.224+bbbbbbb"));
        assert!(!version_older("0.2.0", "0.1.300"));
    }
}

#[cfg(test)]
mod browse_tests {
    use super::*;

    fn moon_with_files() -> (tempfile::TempDir, Arc<Moon>, String) {
        let dir = tempfile::tempdir().unwrap();
        let moon = Moon::open(dir.path().join("moon.db").to_string_lossy().into_owned()).unwrap();
        let rid = {
            let db = moon.db();
            db.execute(
                "INSERT INTO rings (id, ring_id, lan_url, tls_cert_sha256, device_uuid, device_slug)
                 VALUES (1, zeroblob(16), 'u', zeroblob(32), zeroblob(16), 's')",
                [],
            )
            .unwrap();
            for (i, (path, size, state, mtime)) in [
                ("top.txt", 1, "synced", 5),
                ("DCIM/a.jpg", 10, "remote-only", 1),
                ("DCIM/b.jpg", 20, "synced", 3),
                ("DCIM/2024/c.jpg", 40, "remote-only", 2),
                ("DCIM/2024/05/d.jpg", 80, "local-only", 4),
                ("DCIM-not/e.jpg", 160, "remote-only", 6),
                ("dcim2/f.jpg", 320, "remote-only", 7),
            ]
            .into_iter()
            .enumerate()
            {
                db.execute(
                    "INSERT INTO entries (id, ring_id, ring_path, size, mtime_ns, state)
                     VALUES (?1, 1, ?2, ?3, ?4, ?5)",
                    params![i as i64 + 1, path, size, mtime, state],
                )
                .unwrap();
            }
            db.execute(
                "INSERT INTO outbox (entry_id, hashed_size, hashed_mtime_ns) VALUES (5, 80, 4)",
                [],
            )
            .unwrap();
            hex_encode(&[0u8; 16])
        };
        (dir, moon, rid)
    }

    #[test]
    fn root_lists_folders_with_totals_and_top_files() {
        let (_d, m, rid) = moon_with_files();
        let page = m
            .browse_dir_for(rid.clone(), String::new(), None, 0, 50)
            .unwrap();
        let folders: Vec<_> = page
            .folders
            .iter()
            .map(|f| (f.name.as_str(), f.path.as_str(), f.files, f.bytes))
            .collect();
        assert_eq!(
            folders,
            [
                ("DCIM", "DCIM", 4, 150),
                ("DCIM-not", "DCIM-not", 1, 160),
                ("dcim2", "dcim2", 1, 320)
            ]
        );
        assert_eq!(
            page.files
                .iter()
                .map(|e| e.ring_path.as_str())
                .collect::<Vec<_>>(),
            ["top.txt"]
        );
        assert_eq!(page.total_files, 1);
    }

    #[test]
    fn subfolder_lists_children_and_pages_newest_first() {
        let (_d, m, rid) = moon_with_files();
        let page = m
            .browse_dir_for(rid.clone(), "DCIM".into(), None, 0, 1)
            .unwrap();
        assert_eq!(page.folders.len(), 1);
        assert_eq!(
            (page.folders[0].path.as_str(), page.folders[0].files),
            ("DCIM/2024", 2)
        );
        assert_eq!(page.total_files, 2);
        assert_eq!(
            page.files
                .iter()
                .map(|e| e.ring_path.as_str())
                .collect::<Vec<_>>(),
            ["DCIM/b.jpg"]
        );
        let next = m.browse_dir_for(rid, "DCIM".into(), None, 1, 1).unwrap();
        assert_eq!(
            next.files
                .iter()
                .map(|e| e.ring_path.as_str())
                .collect::<Vec<_>>(),
            ["DCIM/a.jpg"]
        );
    }

    #[test]
    fn find_filters_by_type_extension_name_and_sorts() {
        let (_d, m, rid) = moon_with_files();
        {
            let db = m.db();
            db.execute(
                "INSERT INTO entries (id, ring_id, ring_path, size, mtime_ns, state)
                 VALUES (20, 1, 'DCIM/2024/Wakacje.MP4', 500, 9, 'synced'),
                        (21, 1, 'DCIM/clip.mov', 30, 8, 'remote-only')",
                [],
            )
            .unwrap();
        }
        let q = |dir: &str, deep: bool| FileQuery {
            dir: dir.into(),
            deep,
            state: None,
            kind: None,
            ext: None,
            name: None,
            tags: Vec::new(),
            without_tags: Vec::new(),
            trash: false,
            sort: FileSort::Newest,
            offset: 0,
            limit: 50,
            fields: Vec::new(),
            sort_field: None,
            sort_desc: false,
        };
        let paths = |f: &FoundFiles| {
            f.files
                .iter()
                .map(|e| e.ring_path.clone())
                .collect::<Vec<_>>()
        };
        let facets = |v: &[FacetCount]| {
            v.iter()
                .map(|c| (c.value.clone(), c.files))
                .collect::<Vec<_>>()
        };

        // Videos anywhere under DCIM, with the extension counts within videos.
        let mut v = q("DCIM", true);
        v.kind = Some("video".into());
        let r = m.find_files_for(rid.clone(), v.clone()).unwrap();
        assert_eq!(paths(&r), ["DCIM/2024/Wakacje.MP4", "DCIM/clip.mov"]);
        assert_eq!(r.total, 2);
        assert_eq!(facets(&r.kinds), [("image".into(), 4), ("video".into(), 2)]);
        assert_eq!(facets(&r.exts), [("mov".into(), 1), ("mp4".into(), 1)]);
        v.ext = Some("mp4".into());
        assert_eq!(
            paths(&m.find_files_for(rid.clone(), v).unwrap()),
            ["DCIM/2024/Wakacje.MP4"]
        );

        // Only the folder itself unless deep; 'DCIM-not' is never under 'DCIM'.
        assert_eq!(
            m.find_files_for(rid.clone(), q("DCIM", false))
                .unwrap()
                .total,
            3
        );
        assert_eq!(
            m.find_files_for(rid.clone(), q("DCIM", true))
                .unwrap()
                .total,
            6
        );

        // Name words: a trigram one and a short one, case-insensitive.
        let mut n = q("", true);
        n.name = Some("wakac P4".into());
        assert_eq!(
            paths(&m.find_files_for(rid.clone(), n).unwrap()),
            ["DCIM/2024/Wakacje.MP4"]
        );
        let mut n = q("", true);
        n.name = Some("100%".into());
        assert!(m.find_files_for(rid.clone(), n).unwrap().files.is_empty());

        let mut s = q("DCIM", false);
        s.sort = FileSort::Largest;
        assert_eq!(
            paths(&m.find_files_for(rid.clone(), s.clone()).unwrap()),
            ["DCIM/clip.mov", "DCIM/b.jpg", "DCIM/a.jpg"]
        );
        s.sort = FileSort::NameAsc;
        assert_eq!(
            paths(&m.find_files_for(rid, s).unwrap()),
            ["DCIM/a.jpg", "DCIM/b.jpg", "DCIM/clip.mov"]
        );
    }

    #[test]
    fn find_filters_and_sorts_by_metadata_fields() {
        let (_d, m, rid) = moon_with_files();
        {
            let db = m.db();
            db.execute_batch(
                "INSERT INTO entries (id, ring_id, ring_path, size, mtime_ns, state)
                 VALUES (40, 1, 'M/a.jpg', 1, 4, 'synced'),
                        (41, 1, 'M/b.jpg', 1, 3, 'synced'),
                        (42, 1, 'M/c.jpg', 1, 2, 'synced'),
                        (43, 1, 'M/d.mp4', 1, 1, 'synced');
                 INSERT INTO entry_tags (entry_id, tag, via) VALUES (40, 'mine', 'user'), (41, 'mine', 'user');",
            )
            .unwrap();
            for (id, name, v) in [
                (40, "make", "Canon"),
                (40, "iso", "800"),
                (40, "taken_at", "2024-05-01 10:00:00"),
                (41, "make", "Canon"),
                (41, "iso", "100"),
                (41, "taken_at", "2025-01-01 10:00:00"),
                (42, "make", "samsung"),
                (42, "iso", "3200"),
                (43, "duration_ms", "61000"),
            ] {
                let meta = serde_json::Map::from_iter([(
                    name.to_owned(),
                    v.parse::<i64>().map_or_else(|_| v.into(), Into::into),
                )]);
                let old: Vec<(String, String)> = db
                    .prepare("SELECT name, text FROM entry_meta WHERE entry_id = ?1")
                    .unwrap()
                    .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                let mut all = meta;
                for (n, t) in old {
                    all.insert(n, t.parse::<i64>().map_or_else(|_| t.into(), Into::into));
                }
                crate::sync::set_entry_meta(&db, id, Some(&all)).unwrap();
            }
        }
        let q = |fields: &[(&str, &str)], tags: &[&str], sort: Option<(&str, bool)>| FileQuery {
            dir: "M".into(),
            deep: true,
            state: None,
            kind: None,
            ext: None,
            name: None,
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            without_tags: Vec::new(),
            trash: false,
            sort: FileSort::Newest,
            offset: 0,
            limit: 50,
            fields: fields
                .iter()
                .map(|(n, v)| FieldFilter {
                    name: (*n).into(),
                    value: (*v).into(),
                })
                .collect(),
            sort_field: sort.map(|s| s.0.to_owned()),
            sort_desc: sort.is_some_and(|s| s.1),
        };
        fn names(r: &FoundFiles) -> Vec<&str> {
            r.files.iter().map(|e| e.ring_path.as_str()).collect()
        }

        // Fields of what is shown only: the tag leaves the video out.
        let r = m
            .find_files_for(rid.clone(), q(&[], &["mine"], None))
            .unwrap();
        let f: Vec<_> = r
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f.files, f.numeric))
            .collect();
        assert_eq!(
            f,
            [("iso", 2, true), ("make", 2, false), ("taken_at", 2, false)]
        );

        // A filter; two values of one field are either.
        let r = m
            .find_files_for(rid.clone(), q(&[("make", "Canon")], &[], None))
            .unwrap();
        assert_eq!(names(&r), ["M/a.jpg", "M/b.jpg"]);
        let r = m
            .find_files_for(
                rid.clone(),
                q(
                    &[("make", "Canon"), ("make", "samsung"), ("iso", "100")],
                    &[],
                    None,
                ),
            )
            .unwrap();
        assert_eq!(names(&r), ["M/b.jpg"]);

        // Numbers sort as numbers; files without the field come last.
        let r = m
            .find_files_for(rid.clone(), q(&[], &[], Some(("iso", false))))
            .unwrap();
        assert_eq!(names(&r), ["M/b.jpg", "M/a.jpg", "M/c.jpg", "M/d.mp4"]);
        let r = m
            .find_files_for(rid.clone(), q(&[], &[], Some(("iso", true))))
            .unwrap();
        assert_eq!(names(&r), ["M/c.jpg", "M/a.jpg", "M/b.jpg", "M/d.mp4"]);
        let r = m
            .find_files_for(rid.clone(), q(&[], &[], Some(("taken_at", true))))
            .unwrap();
        assert_eq!(&names(&r)[..2], ["M/b.jpg", "M/a.jpg"]);

        // Values: a field's own filter does not hide its other values, the
        // others' do.
        let facets = m
            .field_facets_for(rid.clone(), q(&[("make", "Canon")], &[], None), 10)
            .unwrap();
        let make = facets.iter().find(|f| f.name == "make").unwrap();
        let vals: Vec<_> = make
            .values
            .iter()
            .map(|v| (v.value.as_str(), v.files))
            .collect();
        assert_eq!(vals, [("Canon", 2), ("samsung", 1)]);
        let iso = facets.iter().find(|f| f.name == "iso").unwrap();
        assert_eq!(
            (iso.min.as_deref(), iso.max.as_deref(), iso.distinct),
            (Some("100"), Some("800"), 2)
        );
        assert!(facets.iter().all(|f| f.name != "duration_ms"));
    }

    #[test]
    fn find_filters_by_tags_and_entries_carry_them() {
        let (_d, m, rid) = moon_with_files();
        {
            let db = m.db();
            db.execute_batch(
                "INSERT INTO entries (id, ring_id, ring_path, size, mtime_ns, state)
                 VALUES (30, 1, 'T/a.jpg', 1, 3, 'synced'),
                        (31, 1, 'T/b.jpg', 1, 2, 'synced'),
                        (32, 1, 'T/c.jpg', 1, 1, 'synced');
                 INSERT INTO entry_tags (entry_id, tag, via) VALUES
                   (30, 'beach', 'user'), (30, 'people/Anna', 'folder'),
                   (31, 'beach', 'rule'), (32, 'people/Anna', 'user');",
            )
            .unwrap();
        }
        let q = |tags: &[&str], without: &[&str]| FileQuery {
            dir: "T".into(),
            deep: true,
            state: None,
            kind: None,
            ext: None,
            name: None,
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            without_tags: without.iter().map(|t| (*t).to_owned()).collect(),
            trash: false,
            sort: FileSort::Newest,
            offset: 0,
            limit: 50,
            fields: Vec::new(),
            sort_field: None,
            sort_desc: false,
        };
        let names = |r: FoundFiles| r.files.into_iter().map(|e| e.ring_path).collect::<Vec<_>>();
        assert_eq!(
            names(m.find_files_for(rid.clone(), q(&["BEACH"], &[])).unwrap()),
            ["T/a.jpg", "T/b.jpg"]
        );
        assert_eq!(
            names(
                m.find_files_for(rid.clone(), q(&["beach", "people/anna"], &[]))
                    .unwrap()
            ),
            ["T/a.jpg"]
        );
        assert_eq!(
            names(m.find_files_for(rid.clone(), q(&[], &["beach"])).unwrap()),
            ["T/c.jpg"]
        );
        let all = m.find_files_for(rid.clone(), q(&[], &[])).unwrap();
        assert_eq!(
            all.tags
                .iter()
                .map(|c| (c.value.as_str(), c.files))
                .collect::<Vec<_>>(),
            [("beach", 2), ("people/Anna", 2)]
        );
        assert_eq!(
            all.files[0].tags,
            [
                EntryTag {
                    name: "beach".into(),
                    via: TagVia::User
                },
                EntryTag {
                    name: "people/Anna".into(),
                    via: TagVia::Folder
                },
            ]
        );
        assert_eq!(m.tags_for(rid.clone()).unwrap().len(), 2);
        let of = |m: &Moon, ids: Vec<i64>| {
            m.tags_of_entries(ids)
                .unwrap()
                .into_iter()
                .map(|c| (c.value, c.files))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            of(&m, all.files.iter().map(|e| e.id).collect()),
            [("beach".to_owned(), 2), ("people/Anna".to_owned(), 2)]
        );

        // The Trash: out of folders, search and tag counts; only in its own list.
        m.db()
            .execute(
                "INSERT INTO entry_tags (entry_id, tag, via, kind) VALUES (31, 'Trash', 'user', 'trash')",
                [],
            )
            .unwrap();
        assert_eq!(
            names(m.find_files_for(rid.clone(), q(&[], &[])).unwrap()),
            ["T/a.jpg", "T/c.jpg"]
        );
        let trash = m
            .find_files_for(
                rid.clone(),
                FileQuery {
                    trash: true,
                    ..q(&[], &[])
                },
            )
            .unwrap();
        assert_eq!(names(trash.clone()), ["T/b.jpg"]);
        assert!(trash.files[0].trashed);
        assert!(trash.tags.iter().all(|t| t.value != "Trash"));
        assert_eq!(m.trash_count_for(rid.clone()).unwrap(), 1);
        let page = m.files_for(rid.clone(), "T".into(), None, 0, 50).unwrap();
        assert_eq!((page.files.len(), page.total_files), (2, 2));
        assert_eq!(
            m.tags_for(rid.clone())
                .unwrap()
                .iter()
                .map(|t| t.files)
                .sum::<u64>(),
            3
        );
        // Folder totals and state counts leave it out too.
        let in_t = |m: &Moon| {
            let f = m.folders_for(rid.clone(), String::new(), None).unwrap();
            let t = f.iter().find(|f| f.name == "T").map_or(0, |f| f.files);
            (t, m.dir_counts_for(rid.clone(), "T".into()).unwrap().all)
        };
        assert_eq!(in_t(&m), (2, 2));
        // A Ring without a Trash shows them where they are.
        m.db()
            .execute("UPDATE rings SET show_trash = 0", [])
            .unwrap();
        assert_eq!(
            m.find_files_for(rid.clone(), q(&[], &[]))
                .unwrap()
                .files
                .len(),
            3
        );
        assert_eq!(in_t(&m), (3, 3));
        // A file a folder in the Trash holds is out of folders, but listed as its folder.
        m.db()
            .execute("UPDATE rings SET show_trash = 1", [])
            .unwrap();
        m.db()
            .execute(
                "INSERT INTO entry_tags (entry_id, tag, via, kind) VALUES (32, 'Trash', 'folder', 'trash')",
                [],
            )
            .unwrap();
        assert_eq!(
            names(m.find_files_for(rid.clone(), q(&[], &[])).unwrap()),
            ["T/a.jpg"]
        );
        let trash = m
            .find_files_for(
                rid.clone(),
                FileQuery {
                    trash: true,
                    ..q(&[], &[])
                },
            )
            .unwrap();
        assert_eq!(names(trash), ["T/b.jpg"]);
        assert_eq!(in_t(&m), (1, 1));
        // A hidden file is out of everything until hidden files show for a while.
        let a_id: i64 = m
            .db()
            .query_row(
                "SELECT id FROM entries WHERE ring_path = 'T/a.jpg'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        m.db()
            .execute("INSERT INTO entry_tags (entry_id, tag, via, kind) VALUES (?1, 'Hidden', 'user', 'hidden')", [a_id])
            .unwrap();
        assert!(
            m.find_files_for(rid.clone(), q(&[], &[]))
                .unwrap()
                .files
                .is_empty()
        );
        assert_eq!(in_t(&m), (0, 0));
        assert!(
            m.tags_for(rid.clone())
                .unwrap()
                .iter()
                .all(|t| t.value != "Hidden")
        );
        assert!(of(&m, vec![a_id]).iter().all(|t| t.0 != "Hidden"));
        m.set_hidden_shown_until(now_ms() + 60_000);
        let shown = m.find_files_for(rid.clone(), q(&[], &[])).unwrap();
        assert_eq!(names(shown.clone()), ["T/a.jpg"]);
        assert!(shown.files[0].tags.iter().any(|t| t.name == "Hidden"));
        assert!(
            m.tags_for(rid.clone())
                .unwrap()
                .iter()
                .any(|t| t.value == "Hidden")
        );
        assert!(of(&m, vec![a_id]).iter().any(|t| t.0 == "Hidden"));
        assert_eq!(in_t(&m), (1, 1));
        m.set_hidden_shown_until(now_ms() - 1);
        assert_eq!(m.hidden_shown_until(), 0);
        assert_eq!(in_t(&m), (0, 0));
    }

    #[test]
    fn state_filter_keeps_only_matching_files_and_folders() {
        let (_d, m, rid) = moon_with_files();
        let page = m
            .browse_dir_for(rid.clone(), "DCIM".into(), Some(EntryState::Synced), 0, 50)
            .unwrap();
        assert!(page.folders.is_empty());
        assert_eq!(page.files.len(), 1);
        let page = m
            .browse_dir_for(rid, String::new(), Some(EntryState::LocalOnly), 0, 50)
            .unwrap();
        assert_eq!(
            page.folders
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            ["DCIM"]
        );
        assert!(page.files.is_empty());
    }

    #[test]
    fn counts_and_queue() {
        let (_d, m, rid) = moon_with_files();
        let c = m.dir_counts_for(rid.clone(), "DCIM".into()).unwrap();
        assert_eq!((c.all, c.local_only, c.synced, c.remote_only), (4, 1, 1, 2));
        let all = m.dir_counts_for(rid.clone(), String::new()).unwrap();
        assert_eq!(all.all, 7);
        let q = m.queued_for(rid).unwrap();
        assert_eq!((q.files, q.bytes), (1, 80));
    }
}

/// Client for reading a Ring's shares over its pinned LAN HTTPS endpoint.
pub fn share_proxy_client(pin: [u8; 32]) -> Result<reqwest::Client, MoonError> {
    client::pinned_streaming(pin)
}
