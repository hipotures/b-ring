//! HTTP API DTOs (`/api/v1`). The single source of truth for the wire format,
//! shared by `bringd` (server) and `bring-uniffi` (client).

use serde::{Deserialize, Serialize};

use crate::model::{Blake3Hash, RelPath};

/// Prefix of every API route.
pub const API_PREFIX: &str = "/api/v1";

/// Machine-readable error codes (`{"error": "<code>"}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    Unauthorized,
    NotFound,
    HashMismatch,
    MissingChunks,
    BadChunkLength,
    Conflict,
    Expired,
    Rejected,
    TooManyAttempts,
    RangeNotSatisfiable,
    InsufficientStorage,
    /// Too much going on right now; try again in a moment.
    Busy,
    Internal,
}

/// Body of every error response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ErrorCode,
    pub message: String,
}

/// `GET /health`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    /// Hex-encoded 16-byte Ring identity.
    pub ring_id: String,
    /// `bringd` version.
    pub version: String,
    /// Wire protocol version.
    pub protocol: u32,
}

/// Maximum page size of `GET /index`.
pub const INDEX_MAX_LIMIT: u32 = 1000;

/// One file record in the delta sync stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub id: i64,
    pub path: RelPath,
    pub folder: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub mime: Option<String>,
    /// `None` while the Ring is still hashing the file.
    pub blake3: Option<Blake3Hash>,
    /// Slug of the uploading device; `None` = added on the Ring desktop.
    pub origin: Option<String>,
    pub thumb: Option<Blake3Hash>,
    pub deleted: bool,
    pub seq: i64,
    /// Where the file came from (see [`CreateUploadRequest::source`]).
    /// Older Rings do not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// When the file reached the Ring (Unix seconds). Older Rings do not
    /// send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_at: Option<i64>,
    /// The file's tags (none for a deleted file). Older Rings do not send
    /// them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<FileTag>,
    /// Set by a metadata patch (see [`crate::patch`]); kept on the Ring next
    /// to the file, never written into it. Older Rings do not send them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Text the file carries that its search finds (a screenshot's dictated
    /// note and the text read off its screen, from its XMP). Only searched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Indexed metadata: the fields picked in the file's schema (`taken_at`,
    /// `make`, … or a field kept under its own name) and the stream's facts
    /// (`duration_ms`, `width`, …). Numbers stay numbers. Older Rings do not
    /// send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<serde_json::Map<String, serde_json::Value>>,
}

/// `POST /files/{id}/meta-patch`: fields of a metadata patch for a file the
/// calling device uploaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaPatchRequest {
    pub fields: Vec<crate::patch::PatchField>,
    /// The app that wrote the patch (`bring:createdBy`).
    #[serde(default)]
    pub producer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaPatchResponse {
    /// Fields set or taken off.
    pub applied: u32,
    /// Tags given from `subject`.
    pub tagged: u32,
}

/// Where a file's tag came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagVia {
    /// Given by hand.
    User,
    /// From a tagged folder the file is in.
    Folder,
    /// From a rule the file matches.
    Rule,
    /// From where the file came from (`source/<app or site>`).
    Source,
}

impl TagVia {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Folder => "folder",
            Self::Rule => "rule",
            Self::Source => "source",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "user" => Self::User,
            "folder" => Self::Folder,
            "rule" => Self::Rule,
            "source" => Self::Source,
            _ => return None,
        })
    }
}

/// One tag of a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTag {
    pub name: String,
    pub via: TagVia,
    /// The tag's color, 0..7 (one of the eight chart colors), given by the
    /// Ring; none from a Ring older than tag colors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u8>,
    /// `None` for a common tag; [`TAG_KIND_TRASH`] for the Ring's Trash,
    /// [`TAG_KIND_HIDDEN`] for Hidden.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// [`FileTag::kind`] of the tag that puts a file in the Ring's Trash.
pub const TAG_KIND_TRASH: &str = "trash";

/// The name of the Trash tag: `POST /tags/files` with it puts files in the
/// Trash (and takes them out), undone like any tag change.
pub const TRASH_TAG: &str = "Trash";

/// [`FileTag::kind`] of the tag that hides files until a device shows them.
pub const TAG_KIND_HIDDEN: &str = "hidden";

/// The name of the Hidden tag: given and taken off like the Trash, by hand
/// (`POST /tags/files`) or on whole folders, never by rule.
pub const HIDDEN_TAG: &str = "Hidden";

/// What a Ring's devices show, `GET /settings` (and with every index page).
/// Only what they show: tags are still given while they are off, and files
/// in the Trash stay in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RingSettings {
    pub show_tags: bool,
    pub show_trash: bool,
}

impl Default for RingSettings {
    fn default() -> Self {
        Self {
            show_tags: true,
            show_trash: true,
        }
    }
}

/// `PUT /settings`: the switches to change (others stay).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RingSettingsUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_tags: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_trash: Option<bool>,
}

/// Longest tag name, in bytes.
pub const TAG_MAX_LEN: usize = 120;

/// A tag name as given: each '/'-separated part trimmed, no empty part, no
/// control characters, at most [`TAG_MAX_LEN`] bytes. `None` when nothing
/// usable is left.
pub fn clean_tag(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.split('/').map(str::trim).collect();
    if parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let out = parts.join("/");
    (out.len() <= TAG_MAX_LEN && !out.chars().any(char::is_control)).then_some(out)
}

/// `GET /tags`: a tag and how many live files have it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagInfo {
    pub name: String,
    pub files: u64,
}

/// What a rule matches; a tagged folder sets only `dir` (and `deep`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TagMatch {
    /// A Ring folder without a trailing '/' (`""` = all of the Ring).
    pub dir: String,
    /// Subfolders too.
    pub deep: bool,
    /// `image`, `video`, `audio`, `document`, `archive` or `other`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Lower-case extension without the dot (`""`: names without one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    /// A piece of the file name, any case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// `GET /tags/rules`: a tagged folder or a rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagRuleInfo {
    pub id: i64,
    pub tag: String,
    /// [`TagVia::Folder`] or [`TagVia::Rule`].
    pub via: TagVia,
    #[serde(flatten)]
    pub matches: TagMatch,
    /// Live files it tags now.
    pub files: u64,
    pub created_at: i64,
}

/// `POST /tags/rules`: tag a folder (`folder: true`, only `dir`/`deep`
/// count) or add a rule. The files that match now get the tag at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagRuleRequest {
    pub tag: String,
    #[serde(default)]
    pub folder: bool,
    #[serde(flatten)]
    pub matches: TagMatch,
}

/// Most files one `POST /tags/files` may name.
pub const TAG_FILES_MAX: usize = 1_000_000;

/// `POST /tags/files`: give a tag to (or take it off) these files, as one
/// change that can be undone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagFilesRequest {
    pub tag: String,
    /// `false`: take it off.
    pub add: bool,
    pub file_ids: Vec<i64>,
}

/// What a tag change did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagChangeResponse {
    /// Files whose tags changed.
    pub changed: u64,
    /// The change, for `POST /tags/batches/{id}/undo`; `None` when nothing
    /// changed or it cannot be undone that way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<i64>,
    /// The rule made by `POST /tags/rules`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<i64>,
}

/// `POST /tags/delete`: the tag goes away from every file, with its rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagDeleteRequest {
    pub tag: String,
}

/// First path segment of external libraries: `external/<library>/…`.
pub const EXTERNAL_DIR: &str = "external";

/// `GET /libraries`: one external library and its indexing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryInfo {
    pub name: String,
    /// Where its files are on the Ring: `<device>/<path>` (or
    /// `external/<name>` for one attached before that).
    pub ring_path: String,
    /// The folder on the Ring's computer.
    pub root: String,
    /// `scanning`, `done`, `failed` or `removed`.
    pub state: String,
    pub created_at: i64,
    pub scan_started_at: Option<i64>,
    pub scan_finished_at: Option<i64>,
    /// Of the running (or last) scan.
    pub dirs: u64,
    pub files: u64,
    pub bytes: u64,
    pub added: u64,
    pub changed: u64,
    pub removed: u64,
    pub errors: u64,
    pub last_error: Option<String>,
}

/// A folder a Moon uploads from (and frees after uploading).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceFolder {
    /// Absolute folder on the device.
    pub local_dir: String,
    /// Where its files go on the Ring.
    pub ring_folder: String,
}

/// `PUT /folders`: the device's folders, all of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldersReport {
    pub folders: Vec<DeviceFolder>,
}

/// Where a library is attached: its place on the Ring and its folder on
/// the Ring's computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryMount {
    pub name: String,
    pub ring_path: String,
    pub root: String,
}

/// Reply to `PUT /folders`: the libraries, which no folder may overlap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldersReply {
    pub libraries: Vec<LibraryMount>,
}

/// Whether two paths (`/`-separated, no trailing `/`) are the same, or one
/// is inside the other.
pub fn paths_overlap(a: &str, b: &str) -> bool {
    let within = |inner: &str, outer: &str| {
        inner == outer
            || (inner.starts_with(outer) && inner.as_bytes().get(outer.len()) == Some(&b'/'))
            || outer.is_empty()
            || outer == "/"
    };
    within(a, b) || within(b, a)
}

/// A file or folder of a library that could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryError {
    pub path: String,
    pub error: String,
    pub at: i64,
}

/// `GET /index/wait?since=&timeout=`: answers as soon as the index has
/// changes after `since`, or after `timeout` seconds without any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexWaitResponse {
    /// More than `since` when the Ring has changes for this device.
    pub seq: i64,
}

/// The longest `timeout` `GET /index/wait` accepts (seconds).
pub const INDEX_WAIT_MAX_SECS: u64 = 60;

/// `GET /index?since=&limit=`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexResponse {
    pub entries: Vec<IndexEntry>,
    /// Cursor for the next request (`since` if there were no entries).
    pub next_since: i64,
    pub has_more: bool,
    /// Calling device's current slug on the Ring (lets CLI `bring rename`
    /// propagate back to the Moon on its next sync).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_slug: Option<String>,
    /// What the Ring's devices show. Older Rings do not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<RingSettings>,
}

/// `POST /rescan`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RescanResponse {
    /// Files queued for hashing or thumbnail generation.
    pub queued: u32,
}

/// `PATCH /device`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameDeviceRequest {
    pub name: String,
}

/// Response of `PATCH /device`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceResponse {
    pub name: String,
    pub slug: String,
}

/// One device of a Ring, in `GET /devices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RingDevice {
    pub name: String,
    pub slug: String,
    /// Unix seconds.
    pub paired_at: i64,
    pub last_seen_at: Option<i64>,
    /// The device asking.
    pub you: bool,
}

/// Response of `GET /devices`: the Ring's paired devices (not revoked ones).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RingDevicesResponse {
    pub devices: Vec<RingDevice>,
}

// ---------------------------------------------------------------------------
// Uploads
// ---------------------------------------------------------------------------

/// Header carrying the BLAKE3 of a chunk body (lowercase hex).
pub const CHUNK_HASH_HEADER: &str = "x-bring-chunk-blake3";

/// `POST /uploads`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateUploadRequest {
    /// Requested location in the Ring.
    pub path: RelPath,
    pub size: u64,
    /// Modification time to preserve on the Ring, if known.
    pub mtime_ns: Option<i64>,
    /// BLAKE3 of the whole file, computed by the Moon before uploading.
    pub blake3: Blake3Hash,
    /// Defaults to 8 MiB.
    pub chunk_size: Option<u64>,
    /// Where the file came from, if the Moon knows: the Android app that
    /// created it ("com.twitter.android") or the address it was downloaded
    /// from ("https://…"). Older Moons do not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Lifecycle of an upload on the Ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadState {
    Open,
    Committing,
    Committed,
    Failed,
}

impl UploadState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Committing => "committing",
            Self::Committed => "committed",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "open" => Some(Self::Open),
            "committing" => Some(Self::Committing),
            "committed" => Some(Self::Committed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// The Ring's proof that a file is durably stored with a verified hash.
/// A Moon may only delete its local copy after receiving a matching ACK.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadAck {
    /// `None` when the file was already present (dedupe, no upload needed).
    pub upload_id: Option<String>,
    pub file_id: i64,
    /// Final location (may differ from the requested path on conflicts).
    pub path: RelPath,
    pub size: u64,
    pub blake3: Blake3Hash,
    pub seq: i64,
}

/// Response of `POST /uploads`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CreateUploadResponse {
    /// `201` (new) or `200` (resumed): send the chunks not yet `received`.
    Open {
        upload_id: String,
        chunk_size: u64,
        chunk_count: u32,
        received: Vec<u32>,
    },
    /// `200`: the Ring already has this exact content; nothing to send.
    Exists { ack: UploadAck },
}

/// `GET /uploads/{id}`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadStatus {
    pub upload_id: String,
    pub state: UploadState,
    pub chunk_size: u64,
    pub chunk_count: u32,
    pub received: Vec<u32>,
}

// ---------------------------------------------------------------------------
// Streaming
// ---------------------------------------------------------------------------

/// Query parameter carrying a signed stream token.
pub const STREAM_TOKEN_PARAM: &str = "st";

/// `POST /files/{id}/stream-url`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamUrlResponse {
    /// Path and query, relative to the Ring base URL the client used
    /// (`/api/v1/files/{id}/content?st=...`). Works without headers.
    pub url: String,
    /// Unix seconds after which the URL stops working.
    pub expires_at: i64,
}

// ---------------------------------------------------------------------------
// Pairing
// ---------------------------------------------------------------------------

/// `POST /pair/{pairing_id}/exchange`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairExchangeRequest {
    /// Hex, 16 bytes, generated once per Moon installation.
    pub device_uuid: String,
    pub device_name: String,
    /// base64url SPAKE2 message (side A).
    pub spake_msg: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairExchangeResponse {
    /// base64url SPAKE2 message (side B).
    pub spake_msg: String,
    /// base64url HMAC proving the Ring derived the same key.
    pub ring_confirm: String,
}

/// `POST /pair/{pairing_id}/confirm`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairConfirmRequest {
    pub moon_confirm: String,
}

/// `202` body of `/confirm` and of a pending `/result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairPending {
    /// Always `"awaiting_user"`.
    pub status: String,
}

/// `200` body of `GET /pair/{pairing_id}/result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairResultResponse {
    /// base64url(nonce || ChaCha20-Poly1305 ciphertext of [`PairingResult`]).
    pub sealed: String,
}

/// What the Ring hands a newly paired Moon (encrypted inside `sealed`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingResult {
    pub device_token: String,
    pub device_slug: String,
    /// Hex.
    pub ring_id: String,
    /// Hex SHA-256 of the Ring's LAN certificate: the TLS pin.
    pub tls_cert_sha256: String,
    pub lan_url: String,
    pub wan_url: Option<String>,
}

impl std::fmt::Debug for PairingResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingResult")
            .field("device_token", &"<redacted>")
            .field("device_slug", &self.device_slug)
            .field("ring_id", &self.ring_id)
            .field("tls_cert_sha256", &self.tls_cert_sha256)
            .field("lan_url", &self.lan_url)
            .field("wan_url", &self.wan_url)
            .finish()
    }
}
