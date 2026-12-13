//! File metadata: what pictures, videos and audio files say about
//! themselves (when and with what a photo was taken, where; a song's title
//! and artist), read by background jobs and kept for search and sorting.
//!
//! Each kind has its own job and its own database, `meta/<kind>.db` next to
//! the Ring index, attached to a connection of its own. Those databases
//! hold only what can be read from the files again: deleting one makes the
//! job read every file of the kind once more. What the owner decided (the
//! schemas: which fields to index) lives in the Ring index.
//!
//! A job follows the index by `seq`: every file row changed since it last
//! looked becomes an item to (re)read, a deleted one loses its item. Each
//! item is read, its field set recognized as a schema ([`schema`]); files
//! of a schema nobody decided on yet wait for the decision.

pub mod extract;
pub mod schema;

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use bring_core::db::{self, DbError};
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::jobs::{Counts, ErrorRow, Item, Job, JobError, Jobs};
use crate::store::{self, Db, DiskStat};
use crate::thumbs::ThumbStore;
use extract::{ExtractError, Extracted, Props};
use schema::{EXTRA, Val};

/// Version of the layout of `meta/<kind>.db`; another one is made anew.
const META_VERSION: i64 = 1;
/// Index rows looked at per step of following the index.
const FEED_BATCH: i64 = 5000;
/// Pending items fetched at a time.
const TAKE_BATCH: i64 = 256;
/// How long counts shown on screens may be old.
const COUNTS_TTL: Duration = Duration::from_secs(3);
/// Free pages that make a job give space back to the disk.
const VACUUM_FREE: i64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Image,
    Video,
    Audio,
}

fn kind_slot(k: Kind) -> usize {
    match k {
        Kind::Image => 0,
        Kind::Video => 1,
        Kind::Audio => 2,
    }
}

/// Optional restriction for calendar / map queries (used for read-only shares).
#[derive(Debug, Clone)]
pub enum Scope {
    All,
    File(i64),
    Prefix(String, String),
}

impl Scope {
    fn sql(&self) -> (String, Option<SqlValue>, Option<SqlValue>) {
        self.sql_offset(1)
    }

    fn sql_offset(&self, start: usize) -> (String, Option<SqlValue>, Option<SqlValue>) {
        match self {
            Scope::All => (String::new(), None, None),
            Scope::File(id) => (format!("AND f.id = ?{start}"), Some(SqlValue::Integer(*id)), None),
            Scope::Prefix(lo, hi) => (
                format!("AND f.path >= ?{start} AND f.path < ?{}", start + 1),
                Some(SqlValue::Text(lo.clone())),
                Some(SqlValue::Text(hi.clone())),
            ),
        }
    }
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Image, Kind::Video, Kind::Audio];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Video => "video",
            Kind::Audio => "audio",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    fn job_id(self) -> &'static str {
        match self {
            Kind::Image => "meta-image",
            Kind::Video => "meta-video",
            Kind::Audio => "meta-audio",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Kind::Image => "Photo metadata",
            Kind::Video => "Video metadata",
            Kind::Audio => "Audio metadata",
        }
    }
}

/// Common columns of `items`, in the order of [`Columns`].
const COLS: &[&str] = &[
    "taken_at",
    "make",
    "model",
    "lens",
    "width",
    "height",
    "lat",
    "lon",
    "iso",
    "exposure",
    "fnumber",
    "focal_mm",
    "title",
    "artist",
    "album",
    "album_artist",
    "track",
    "year",
    "genre",
    "duration_ms",
    "codec",
    "fps",
    "bitrate",
];

/// Columns the Moons do not get: the position is for the map, which asks
/// the Ring.
const NOT_SENT: &[&str] = &["lat", "lon"];

/// The file's indexed fields as one JSON object (no NULLs): its columns,
/// then the fields kept under their own names.
fn meta_json_sql() -> &'static str {
    static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SQL.get_or_init(|| {
        let pairs: Vec<String> = COLS
            .iter()
            .filter(|c| !NOT_SENT.contains(c))
            .map(|c| format!("'{c}', i.{c}"))
            .collect();
        format!(
            "SELECT json_patch(json_patch('{{}}', json_object({})),
                    COALESCE((SELECT json_group_object(f.name, f.value) FROM m.fields f
                              WHERE f.file_id = i.file_id), '{{}}'))
             FROM m.items i WHERE i.file_id = ?1",
            pairs.join(", ")
        )
    })
}

/// Writes what the Moons get of a file's metadata (`file_meta` in the
/// Ring's database); a change gives the file a new seq so they get it.
/// Returns whether it changed.
fn send_meta(c: &Connection, file_id: i64) -> Result<bool, DbError> {
    let new: Option<String> = c
        .query_row(meta_json_sql(), [file_id], |r| r.get(0))
        .optional()?
        .filter(|j: &String| j != "{}");
    let old: Option<String> = c
        .query_row(
            "SELECT fields FROM file_meta WHERE file_id = ?1",
            [file_id],
            |r| r.get(0),
        )
        .optional()?;
    if new == old {
        return Ok(false);
    }
    match &new {
        Some(j) => c.execute(
            "INSERT INTO file_meta (file_id, fields) VALUES (?1, ?2)
             ON CONFLICT (file_id) DO UPDATE SET fields = excluded.fields",
            params![file_id, j],
        )?,
        None => c.execute("DELETE FROM file_meta WHERE file_id = ?1", [file_id])?,
    };
    let seq = db::next_seq(c)?;
    c.execute(
        "UPDATE files SET seq = ?1 WHERE id = ?2 AND deleted = 0",
        params![seq, file_id],
    )?;
    Ok(true)
}

fn ddl() -> String {
    let cols: String = COLS
        .iter()
        .map(|c| {
            let ty = match *c {
                "width" | "height" | "iso" | "track" | "year" | "duration_ms" | "bitrate" => {
                    "INTEGER"
                }
                "lat" | "lon" | "fnumber" | "focal_mm" | "fps" => "REAL",
                _ => "TEXT",
            };
            format!(",\n  {c} {ty}")
        })
        .collect();
    format!(
        "CREATE TABLE m.items (
  file_id    INTEGER PRIMARY KEY,
  size       INTEGER NOT NULL,
  mtime_ns   INTEGER NOT NULL,
  -- pending | done | none (nothing to read) | waiting (for its schema) | error
  status     TEXT NOT NULL,
  schema_id  INTEGER,
  error      TEXT,
  updated_at INTEGER{cols}
);
CREATE INDEX m.items_status ON items(status);
CREATE INDEX m.items_schema ON items(schema_id);
CREATE INDEX m.items_taken ON items(taken_at) WHERE taken_at IS NOT NULL;
-- Fields kept under their own names (target 'extra').
CREATE TABLE m.fields (
  file_id INTEGER NOT NULL,
  name    TEXT NOT NULL,
  value   TEXT NOT NULL,
  PRIMARY KEY (file_id, name)
) WITHOUT ROWID;
CREATE INDEX m.fields_value ON fields(name, value);
CREATE TABLE m.kv (
  key   TEXT PRIMARY KEY,
  value INTEGER NOT NULL
);"
    )
}

/// Attaches `file` as `m`, making it (again) when it is new or of another
/// layout.
fn attach(c: &Connection, file: &Path) -> Result<(), DbError> {
    let name = file.to_string_lossy();
    c.execute("ATTACH DATABASE ?1 AS m", [name.as_ref()])?;
    let version: i64 = c.query_row("PRAGMA m.user_version", [], |r| r.get(0))?;
    if version == META_VERSION {
        return Ok(());
    }
    if version != 0 {
        info!(file = %file.display(), version, "metadata database of another layout; making it again");
        c.execute("DETACH DATABASE m", [])?;
        remove_db_files(file);
        c.execute("ATTACH DATABASE ?1 AS m", [name.as_ref()])?;
    }
    // Before the first table: lets deletes give space back to the disk.
    c.execute_batch("PRAGMA m.auto_vacuum = INCREMENTAL;")?;
    c.query_row("PRAGMA m.journal_mode = WAL", [], |_| Ok(()))?;
    c.execute_batch(&ddl())?;
    c.execute_batch(&format!("PRAGMA m.user_version = {META_VERSION};"))?;
    Ok(())
}

fn remove_db_files(file: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut p = file.as_os_str().to_owned();
        p.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(p));
    }
}

fn connect(ring_db: &Path, file: &Path) -> Result<Connection, DbError> {
    let c = Connection::open(ring_db)?;
    c.busy_timeout(Duration::from_secs(10))?;
    attach(&c, file)?;
    // Can be read again from the files: no need to wait for the disk.
    c.execute_batch("PRAGMA m.synchronous = NORMAL;")?;
    Ok(c)
}

fn now() -> i64 {
    crate::devices::now_secs()
}

// ---------------------------------------------------------------------------
// Schemas

struct Known {
    id: i64,
    kind: Kind,
    active: bool,
    sigs: Vec<BTreeSet<String>>,
    /// Field name → target.
    fields: HashMap<String, Option<String>>,
}

#[derive(Default)]
struct Cache {
    loaded: bool,
    list: Vec<Known>,
}

/// What a file's fields are.
struct Class {
    schema_id: i64,
    active: bool,
    /// Field name → target, for the fields to index.
    targets: HashMap<String, String>,
}

/// The schemas, cached; recognizing and adding them is serialized here.
pub struct Schemas {
    db: Db,
    cache: Mutex<Cache>,
}

impl Schemas {
    fn new(db: Db) -> Self {
        Self {
            db,
            cache: Mutex::new(Cache::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Forgets the cache (after a decision).
    pub fn invalidate(&self) {
        self.lock().loaded = false;
    }

    fn load(&self, cache: &mut Cache) -> Result<(), DbError> {
        if cache.loaded {
            return Ok(());
        }
        let c = self.db.lock();
        let mut list: Vec<Known> = c
            .prepare("SELECT id, kind, state FROM meta_schemas ORDER BY id")?
            .query_map([], |r| {
                Ok(Known {
                    id: r.get(0)?,
                    kind: Kind::parse(&r.get::<_, String>(1)?).unwrap_or(Kind::Image),
                    active: r.get::<_, String>(2)? == "active",
                    sigs: Vec::new(),
                    fields: HashMap::new(),
                })
            })?
            .collect::<Result<_, _>>()?;
        let by_id: HashMap<i64, usize> = list.iter().enumerate().map(|(i, k)| (k.id, i)).collect();
        for row in c
            .prepare("SELECT schema_id, sig FROM meta_schema_sigs")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        {
            let (id, sig) = row?;
            if let Some(&i) = by_id.get(&id) {
                list[i].sigs.push(schema::sig_parse(&sig));
            }
        }
        for row in c
            .prepare("SELECT schema_id, name, target FROM meta_schema_fields")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?
        {
            let (id, name, target) = row?;
            if let Some(&i) = by_id.get(&id) {
                list[i].fields.insert(name, target);
            }
        }
        cache.list = list;
        cache.loaded = true;
        Ok(())
    }

    /// Recognizes the schema of a file's fields, adding a new one (or new
    /// fields to a known one) as needed.
    ///
    /// `fields` make the schema (its signature); `more` (a picture's XMP)
    /// only join its fields, to be indexed like the others: optional ones
    /// would otherwise split one schema into many.
    fn classify(
        &self,
        kind: Kind,
        fields: &[(String, String)],
        more: &[(String, String)],
    ) -> Result<Class, DbError> {
        let sig = schema::signature(fields.iter().map(|(n, _)| n.as_str()));
        let mut cache = self.lock();
        self.load(&mut cache)?;
        // One exact set of names, or a set joined into a schema by hand.
        let found = cache
            .list
            .iter()
            .position(|k| k.kind == kind && k.sigs.contains(&sig));
        let idx = match found {
            Some(i) => i,
            None => {
                let id = self.create(kind, &sig, fields)?;
                cache.list.push(Known {
                    id,
                    kind,
                    active: false,
                    sigs: vec![sig],
                    fields: fields
                        .iter()
                        .map(|(n, _)| (n.clone(), schema::suggest(kind, n).map(str::to_owned)))
                        .collect(),
                });
                cache.list.len() - 1
            }
        };
        let known = &mut cache.list[idx];
        let new: Vec<&(String, String)> = fields
            .iter()
            .chain(more)
            .filter(|(n, _)| !known.fields.contains_key(n))
            .collect();
        if !new.is_empty() {
            // Before the decision a new field gets a suggestion like the
            // first ones; after it, nothing until the owner looks.
            let c = self.db.lock();
            let mut pos: i64 = c.query_row(
                "SELECT COALESCE(MAX(pos), 0) FROM meta_schema_fields WHERE schema_id = ?1",
                [known.id],
                |r| r.get(0),
            )?;
            for (name, value) in new {
                pos += 1;
                let target = (!known.active)
                    .then(|| schema::suggest(kind, name))
                    .flatten();
                c.execute(
                    "INSERT OR IGNORE INTO meta_schema_fields (schema_id, name, sample, target, decided, pos)
                     VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                    params![known.id, name, value, target, pos],
                )?;
                known.fields.insert(name.clone(), target.map(str::to_owned));
            }
        }
        Ok(Class {
            schema_id: known.id,
            active: known.active,
            targets: known
                .fields
                .iter()
                .filter_map(|(n, t)| Some((n.clone(), t.clone()?)))
                .collect(),
        })
    }

    fn create(
        &self,
        kind: Kind,
        sig: &BTreeSet<String>,
        fields: &[(String, String)],
    ) -> Result<i64, DbError> {
        let mut c = self.db.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO meta_schemas (kind, name, created_at) VALUES (?1, ?2, ?3)",
            params![kind.as_str(), auto_name(kind, fields), now()],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO meta_schema_sigs (schema_id, sig) VALUES (?1, ?2)",
            params![id, schema::sig_text(sig)],
        )?;
        for (pos, (name, value)) in fields.iter().enumerate() {
            tx.execute(
                "INSERT INTO meta_schema_fields (schema_id, name, sample, target, pos)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, name, value, schema::suggest(kind, name), pos as i64],
            )?;
        }
        tx.commit()?;
        info!(
            kind = kind.as_str(),
            id,
            fields = fields.len(),
            "new metadata schema"
        );
        Ok(id)
    }
}

/// A name to tell a schema by: the camera, else the program that wrote it.
fn auto_name(kind: Kind, fields: &[(String, String)]) -> Option<String> {
    let get = |names: &[&str]| {
        fields.iter().find_map(|(n, v)| {
            let bare = n.to_ascii_lowercase();
            names
                .contains(&bare.as_str())
                .then(|| v.trim_matches('"').trim().to_owned())
        })
    };
    let make = get(&[
        "make",
        "com.apple.quicktime.make",
        "com.android.manufacturer",
    ]);
    let model = get(&["model", "com.apple.quicktime.model", "com.android.model"]);
    let name = match (make, model) {
        (Some(a), Some(b)) if b.to_lowercase().starts_with(&a.to_lowercase()) => b,
        (Some(a), Some(b)) => format!("{a} {b}"),
        (None, Some(b)) => b,
        (Some(a), None) => a,
        (None, None) => match kind {
            Kind::Image => get(&["software"])?,
            Kind::Video | Kind::Audio => get(&["encoder", "encoded_by"])?,
        },
    };
    (!name.is_empty()).then_some(name)
}

// ---------------------------------------------------------------------------
// The job

#[derive(Default)]
struct Buf {
    queue: VecDeque<Item>,
    inflight: HashSet<i64>,
}

type FileLocation = (i64, f64, f64, Option<i64>);

/// Reads the metadata of one kind of file.
pub struct MetaJob {
    kind: Kind,
    root: PathBuf,
    ffprobe: PathBuf,
    thumbs: ThumbStore,
    db: Db,
    schemas: Arc<Schemas>,
    ring_db: PathBuf,
    file: PathBuf,
    conn: Mutex<Connection>,
    buf: Mutex<Buf>,
    counts: Mutex<Option<(Instant, Counts)>>,
}

/// The values one file gives to the common columns.
#[derive(Default)]
struct Columns(HashMap<&'static str, SqlValue>);

impl Columns {
    fn set(&mut self, col: &'static str, v: SqlValue) {
        self.0.entry(col).or_insert(v);
    }

    fn from(targets: &HashMap<String, String>, ex: &Extracted) -> (Self, Vec<(String, String)>) {
        let mut cols = Self::default();
        let mut extras = Vec::new();
        for (name, value) in ex.fields.iter().chain(&ex.xmp) {
            let Some(target) = targets.get(name) else {
                continue;
            };
            if target == EXTRA {
                extras.push((name.clone(), value.clone()));
                continue;
            }
            let Some(col) = COLS.iter().copied().find(|c| c == target) else {
                if target == "gps"
                    && let Some(Val::Gps(lat, lon)) = schema::convert("gps", value)
                {
                    cols.set("lat", SqlValue::Real(lat));
                    cols.set("lon", SqlValue::Real(lon));
                }
                continue;
            };
            match schema::convert(target, value) {
                Some(Val::Text(s)) => cols.set(col, SqlValue::Text(s)),
                Some(Val::Int(n)) => cols.set(col, SqlValue::Integer(n)),
                Some(Val::Real(f)) => cols.set(col, SqlValue::Real(f)),
                Some(Val::Gps(..)) | None => {}
            }
        }
        cols.props(&ex.props);
        (cols, extras)
    }

    fn props(&mut self, p: &Props) {
        let int = |v: Option<i64>| v.map(SqlValue::Integer);
        for (col, v) in [
            ("duration_ms", int(p.duration_ms)),
            ("width", int(p.width)),
            ("height", int(p.height)),
            ("bitrate", int(p.bitrate)),
            ("codec", p.codec.clone().map(SqlValue::Text)),
            ("fps", p.fps.map(SqlValue::Real)),
        ] {
            if let Some(v) = v {
                self.set(col, v);
            }
        }
    }
}

enum Outcome {
    /// Values for an active schema (or none at all).
    Values {
        status: &'static str,
        schema_id: Option<i64>,
        cols: Columns,
        extras: Vec<(String, String)>,
    },
}

impl MetaJob {
    #[allow(clippy::too_many_arguments)]
    fn open(
        kind: Kind,
        dir: &Path,
        ring_db: &Path,
        root: PathBuf,
        ffprobe: PathBuf,
        thumbs: ThumbStore,
        db: Db,
        schemas: Arc<Schemas>,
    ) -> Result<Self, DbError> {
        let file = dir.join(format!("{}.db", kind.as_str()));
        let conn = connect(ring_db, &file)?;
        if kind == Kind::Image {
            // Pictures read before their XMP joined schemas: once more.
            let done: Option<i64> = conn
                .query_row("SELECT value FROM m.kv WHERE key = 'xmp_fields'", [], |r| {
                    r.get(0)
                })
                .optional()?;
            if done.is_none() {
                conn.execute_batch(
                    "UPDATE m.items SET status = 'pending', error = NULL WHERE status != 'pending';
                     INSERT INTO m.kv (key, value) VALUES ('xmp_fields', 1);",
                )?;
            }
        }
        Ok(Self {
            kind,
            root,
            ffprobe,
            thumbs,
            db,
            schemas,
            ring_db: ring_db.to_owned(),
            file,
            conn: Mutex::new(conn),
            buf: Mutex::new(Buf::default()),
            counts: Mutex::new(None),
        })
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn forget_counts(&self) {
        *self.counts.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Follows the index one step: rows changed since the last look become
    /// pending items, rows deleted lose theirs. Returns rows looked at.
    fn feed(&self, c: &mut Connection) -> Result<usize, DbError> {
        let high: i64 = c
            .query_row("SELECT value FROM m.kv WHERE key = 'high_seq'", [], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or(0);
        let rows: Vec<(i64, i64, bool, Option<String>, i64, i64)> = c
            .prepare_cached(
                "SELECT id, seq, deleted, kind, size, mtime_ns FROM files
                 WHERE seq > ?1 ORDER BY seq LIMIT ?2",
            )?
            .query_map(params![high, FEED_BATCH], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let Some(last) = rows.last().map(|r| r.1) else {
            return Ok(0);
        };
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut removed = 0;
        for (id, _, deleted, kind, size, mtime_ns) in &rows {
            if *deleted || kind.as_deref() != Some(self.kind.as_str()) {
                removed += tx.execute("DELETE FROM m.items WHERE file_id = ?1", [id])?;
                tx.execute("DELETE FROM m.fields WHERE file_id = ?1", [id])?;
            } else {
                tx.execute(
                    "INSERT INTO m.items (file_id, size, mtime_ns, status) VALUES (?1, ?2, ?3, 'pending')
                     ON CONFLICT (file_id) DO UPDATE SET size = excluded.size,
                       mtime_ns = excluded.mtime_ns, status = 'pending', error = NULL
                     WHERE size != excluded.size OR mtime_ns != excluded.mtime_ns",
                    params![id, size, mtime_ns],
                )?;
            }
        }
        tx.execute(
            "INSERT INTO m.kv (key, value) VALUES ('high_seq', ?1)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [last],
        )?;
        tx.commit()?;
        if removed > 0 {
            self.give_back_space(c);
        }
        Ok(rows.len())
    }

    fn give_back_space(&self, c: &Connection) {
        let free: i64 = c
            .query_row("PRAGMA m.freelist_count", [], |r| r.get(0))
            .unwrap_or(0);
        if free >= VACUUM_FREE
            && let Err(e) = c.execute_batch("PRAGMA m.incremental_vacuum;")
        {
            warn!(error = %e, "cannot give back space of the metadata database");
        }
    }

    fn fill(&self, buf: &mut Buf) -> Result<(), DbError> {
        let mut c = self.conn();
        // A few steps at most, so the scheduler is not held up long.
        for _ in 0..4 {
            if self.feed(&mut c)? < FEED_BATCH as usize {
                break;
            }
        }
        let rows: Vec<(i64, String)> = c
            .prepare_cached(
                "SELECT i.file_id, f.path FROM m.items i JOIN files f ON f.id = i.file_id
                 WHERE i.status = 'pending' ORDER BY i.file_id LIMIT ?1",
            )?
            .query_map([TAKE_BATCH + buf.inflight.len() as i64], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        for (id, label) in rows {
            if !buf.inflight.contains(&id) {
                buf.queue.push_back(Item { id, label });
            }
        }
        Ok(())
    }

    /// Writes `file_meta` for every file read before it existed, a batch at
    /// a time, keeping how far it got in `m.kv`.
    fn send_all(&self) -> Result<(), DbError> {
        const KEY: &str = "file_meta_after";
        let mut sent = 0usize;
        loop {
            let mut c = self.conn();
            let after: Option<i64> = c
                .query_row("SELECT value FROM m.kv WHERE key = ?1", [KEY], |r| r.get(0))
                .optional()?;
            // -1: done.
            let Some(after) = after.or(Some(0)).filter(|a| *a >= 0) else {
                break;
            };
            let ids: Vec<i64> = c
                .prepare_cached(
                    "SELECT file_id FROM m.items WHERE file_id > ?1
                       AND status IN ('done', 'waiting', 'none') ORDER BY file_id LIMIT 500",
                )?
                .query_map([after], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for id in &ids {
                sent += usize::from(send_meta(&tx, *id)?);
            }
            tx.execute(
                "INSERT INTO m.kv (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![KEY, ids.last().copied().unwrap_or(-1)],
            )?;
            tx.commit()?;
            drop(c);
            if ids.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if sent > 0 {
            info!(
                kind = self.kind.as_str(),
                files = sent,
                "metadata sent to the Moons"
            );
        }
        Ok(())
    }

    fn set_status(&self, id: i64, status: &str, error: Option<&str>) -> Result<(), DbError> {
        self.conn().execute(
            "UPDATE m.items SET status = ?2, error = ?3, updated_at = ?4 WHERE file_id = ?1",
            params![id, status, error, now()],
        )?;
        Ok(())
    }

    fn read(&self, path: &Path) -> Result<Option<Extracted>, JobError> {
        let res = match self.kind {
            Kind::Image => extract::image(path),
            Kind::Video | Kind::Audio => extract::media(&self.ffprobe, path),
        };
        match res {
            Ok(ex) => Ok(Some(ex)),
            Err(ExtractError::Nothing) => Ok(None),
            Err(ExtractError::Broken(m)) => Err(JobError::Fail(m)),
            Err(ExtractError::Busy(m)) => Err(JobError::Retry(m)),
        }
    }

    fn process(&self, id: i64) -> Result<(), JobError> {
        let retry = |e: DbError| JobError::Retry(e.to_string());
        let (row, claimed, fs_path) = {
            let c = self.conn();
            let item: Option<(i64, i64, String)> = c
                .query_row(
                    "SELECT size, mtime_ns, status FROM m.items WHERE file_id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| retry(e.into()))?;
            let Some((size, mtime_ns, status)) = item else {
                return Ok(());
            };
            if status != "pending" {
                return Ok(());
            }
            let row = match store::file_by_id(&c, id).map_err(retry)? {
                Some(r) if !r.deleted => r,
                // The next step of following the index drops the item.
                _ => return Ok(()),
            };
            if row.size as i64 != size || row.mtime_ns != mtime_ns {
                // Changed since it was queued; following the index requeues it.
                return Ok(());
            }
            let Some(p) = crate::library::disk_path(&c, &self.root, &row).map_err(retry)? else {
                return Err(JobError::Fail("its library is gone".into()));
            };
            (row, (size, mtime_ns), p)
        };
        let before = match std::fs::symlink_metadata(&fs_path) {
            Ok(m) if m.is_file() => DiskStat::of(&m),
            Ok(_) => return Err(JobError::Fail("not a file".into())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(JobError::Fail("the file is gone".into()));
            }
            Err(e) => return Err(JobError::Retry(e.to_string())),
        };
        if before != row.stat() {
            return Err(JobError::Fail(
                "the file changed; it is read again once the Ring sees the change".into(),
            ));
        }
        let read = self.read(&fs_path)?;
        if self.kind == Kind::Image {
            let text = read
                .as_ref()
                .map(|ex| crate::notes::search_text(&ex.xmp))
                .unwrap_or_default();
            crate::notes::set_text(&self.conn(), id, text.as_deref()).map_err(retry)?;
        }
        let outcome = match read {
            None => Outcome::Values {
                status: "none",
                schema_id: None,
                cols: Columns::default(),
                extras: Vec::new(),
            },
            Some(ex) if ex.fields.is_empty() && ex.xmp.is_empty() => {
                let mut cols = Columns::default();
                cols.props(&ex.props);
                self.cover(&row, before, &ex.props, &fs_path);
                Outcome::Values {
                    status: "none",
                    schema_id: None,
                    cols,
                    extras: Vec::new(),
                }
            }
            Some(ex) => {
                self.cover(&row, before, &ex.props, &fs_path);
                let class = self
                    .schemas
                    .classify(self.kind, &ex.fields, &ex.xmp)
                    .map_err(retry)?;
                if class.active {
                    let (cols, extras) = Columns::from(&class.targets, &ex);
                    Outcome::Values {
                        status: "done",
                        schema_id: Some(class.schema_id),
                        cols,
                        extras,
                    }
                } else {
                    // Facts of the stream are known already; the fields wait.
                    let mut cols = Columns::default();
                    cols.props(&ex.props);
                    Outcome::Values {
                        status: "waiting",
                        schema_id: Some(class.schema_id),
                        cols,
                        extras: Vec::new(),
                    }
                }
            }
        };
        self.write(id, claimed, outcome).map_err(retry)
    }

    /// An audio file's cover becomes its thumbnail.
    fn cover(&self, row: &store::FileRow, stat: DiskStat, props: &Props, path: &Path) {
        if self.kind != Kind::Audio || !props.cover || row.thumb.is_some() {
            return;
        }
        if let Some(hash) = self.thumbs.cover(path)
            && let Err(e) = store::set_thumb(&self.db.lock(), row.id, stat, hash)
        {
            warn!(error = %e, "cannot store a cover thumbnail");
        }
    }

    fn write(&self, id: i64, claimed: (i64, i64), outcome: Outcome) -> Result<(), DbError> {
        let Outcome::Values {
            status,
            schema_id,
            cols,
            extras,
        } = outcome;
        let mut c = self.conn();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let sets: String = COLS.iter().map(|c| format!(", {c} = ?")).collect();
        let mut args: Vec<SqlValue> = vec![
            SqlValue::Text(status.to_owned()),
            schema_id.map_or(SqlValue::Null, SqlValue::Integer),
            SqlValue::Integer(now()),
        ];
        for col in COLS {
            args.push(cols.0.get(col).cloned().unwrap_or(SqlValue::Null));
        }
        args.extend([
            SqlValue::Integer(id),
            SqlValue::Integer(claimed.0),
            SqlValue::Integer(claimed.1),
        ]);
        let n = tx.execute(
            &format!(
                "UPDATE m.items SET status = ?, schema_id = ?, error = NULL, updated_at = ?{sets}
                 WHERE file_id = ? AND size = ? AND mtime_ns = ? AND status = 'pending'"
            ),
            rusqlite::params_from_iter(args),
        )?;
        tx.execute("DELETE FROM m.fields WHERE file_id = ?1", [id])?;
        if n > 0 {
            let mut ins = tx.prepare_cached(
                "INSERT OR REPLACE INTO m.fields (file_id, name, value) VALUES (?1, ?2, ?3)",
            )?;
            for (name, value) in &extras {
                ins.execute(params![id, name, value])?;
            }
            drop(ins);
            send_meta(&tx, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Items of a schema are read again (after a decision about it).
    fn requeue_schema(&self, schema_id: i64) -> Result<usize, DbError> {
        let n = self.conn().execute(
            "UPDATE m.items SET status = 'pending', error = NULL
             WHERE schema_id = ?1 AND status IN ('waiting', 'done', 'error')",
            [schema_id],
        )?;
        self.forget_counts();
        Ok(n)
    }

    fn move_schema(&self, from: i64, into: i64) -> Result<usize, DbError> {
        let n = self.conn().execute(
            "UPDATE m.items SET schema_id = ?2, status = 'pending', error = NULL
             WHERE schema_id = ?1",
            params![from, into],
        )?;
        self.forget_counts();
        Ok(n)
    }

    /// Files per schema: (all, waiting).
    fn per_schema(&self) -> Result<HashMap<i64, (u64, u64)>, DbError> {
        let c = self.conn();
        let mut stmt = c.prepare(
            "SELECT schema_id, count(*), sum(status = 'waiting') FROM m.items
             WHERE schema_id IS NOT NULL GROUP BY schema_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                (r.get::<_, i64>(1)? as u64, r.get::<_, i64>(2)? as u64),
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Live files with a capture date per day ("YYYY-MM-DD"), and how many
    /// have none. Files in the Trash or hidden are left out.
    fn calendar_in(&self, scope: &Scope) -> Result<(Vec<(String, u64)>, u64), DbError> {
        let c = self.conn();
        let (clause, p1, p2) = scope.sql();
        let mut stmt = c.prepare(&format!(
            "SELECT substr(i.taken_at, 1, 10) AS d, count(*) FROM m.items i
             JOIN files f ON f.id = i.file_id AND f.deleted = 0
             WHERE i.taken_at GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]*' AND {SHOWN} {clause}
             GROUP BY d ORDER BY d"
        ))?;
        let days = match (&p1, &p2) {
            (None, None) => stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64)))?
                .collect::<Result<Vec<_>, _>>()?,
            (Some(a), None) => stmt
                .query_map([a], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64)))?
                .collect::<Result<Vec<_>, _>>()?,
            (Some(a), Some(b)) => stmt
                .query_map(params![a, b], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
                })?
                .collect::<Result<Vec<_>, _>>()?,
            _ => unreachable!(),
        };
        let undated_sql = format!(
            "SELECT count(*) FROM m.items i JOIN files f ON f.id = i.file_id AND f.deleted = 0
             WHERE (i.taken_at IS NULL OR i.taken_at NOT GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]*')
               AND {SHOWN} {clause}"
        );
        let undated: i64 = match (&p1, &p2) {
            (None, None) => c.query_row(&undated_sql, [], |r| r.get(0))?,
            (Some(a), None) => c.query_row(&undated_sql, [a], |r| r.get(0))?,
            (Some(a), Some(b)) => c.query_row(&undated_sql, params![a, b], |r| r.get(0))?,
            _ => unreachable!(),
        };
        Ok((days, undated as u64))
    }

    /// Files taken on `day` ("YYYY-MM-DD"), in the order taken.
    fn taken_on_in(
        &self,
        day: &str,
        limit: i64,
        scope: &Scope,
    ) -> Result<Vec<(i64, String)>, DbError> {
        let c = self.conn();
        let (clause, p1, p2) = scope.sql_offset(3);
        let mut stmt = c.prepare(&format!(
            "SELECT i.file_id, i.taken_at FROM m.items i
             JOIN files f ON f.id = i.file_id AND f.deleted = 0
             WHERE i.taken_at >= ?1 AND i.taken_at < ?1 || '~' AND {SHOWN} {clause}
             ORDER BY i.taken_at, i.file_id LIMIT ?2"
        ))?;
        let rows = match (p1, p2) {
            (None, None) => stmt
                .query_map(params![day, limit], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?,
            (Some(a), None) => stmt
                .query_map(params![day, limit, a], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?,
            (Some(a), Some(b)) => stmt
                .query_map(params![day, limit, a, b], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?,
            _ => unreachable!(),
        };
        Ok(rows)
    }

    /// Live files with a location: (file id, lat, lon, when taken). The
    /// time is the capture time as written (local), counted as if UTC.
    fn points_in(&self, scope: &Scope) -> Result<Vec<FileLocation>, DbError> {
        let c = self.conn();
        let (clause, p1, p2) = scope.sql();
        let mut stmt = c.prepare(&format!(
            "SELECT i.file_id, i.lat, i.lon, CAST(strftime('%s', substr(i.taken_at, 1, 19)) AS INTEGER) FROM m.items i
             JOIN files f ON f.id = i.file_id AND f.deleted = 0
             WHERE i.lat IS NOT NULL AND i.lon IS NOT NULL
               AND NOT (i.lat = 0 AND i.lon = 0) AND {SHOWN} {clause}"
        ))?;
        let rows = match (p1, p2) {
            (None, None) => stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<Vec<_>, _>>()?,
            (Some(a), None) => stmt
                .query_map([a], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<Vec<_>, _>>()?,
            (Some(a), Some(b)) => stmt
                .query_map(params![a, b], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<Result<Vec<_>, _>>()?,
            _ => unreachable!(),
        };
        Ok(rows)
    }

    /// Up to `n` files of each schema (Ring file ids), to look at.
    fn samples(&self, n: i64) -> Result<HashMap<i64, Vec<i64>>, DbError> {
        let c = self.conn();
        let mut stmt = c.prepare(
            "SELECT schema_id, file_id FROM (
               SELECT schema_id, file_id,
                      row_number() OVER (PARTITION BY schema_id ORDER BY file_id DESC) AS rn
               FROM m.items WHERE schema_id IS NOT NULL)
             WHERE rn <= ?1 ORDER BY schema_id, file_id DESC",
        )?;
        let mut out: HashMap<i64, Vec<i64>> = HashMap::new();
        for row in stmt.query_map([n], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
            let (schema, file) = row?;
            out.entry(schema).or_default().push(file);
        }
        Ok(out)
    }

    /// Throws the database away and starts again.
    pub fn rebuild(&self) -> Result<(), DbError> {
        let mut buf = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = self.conn();
        c.execute("DETACH DATABASE m", [])?;
        remove_db_files(&self.file);
        *c = connect(&self.ring_db, &self.file)?;
        // Everything is read anew anyway (XMP included).
        c.execute("INSERT INTO m.kv (key, value) VALUES ('xmp_fields', 1)", [])?;
        buf.queue.clear();
        self.forget_counts();
        info!(kind = self.kind.as_str(), "metadata database made anew");
        Ok(())
    }

    fn values_of(&self, id: i64) -> Result<Option<FileValues>, DbError> {
        let c = self.conn();
        let cols: String = COLS.iter().map(|c| format!(", {c}")).collect();
        let row = c
            .query_row(
                &format!("SELECT status, schema_id, error{cols} FROM m.items WHERE file_id = ?1"),
                [id],
                |r| {
                    let mut values = Vec::new();
                    for (i, col) in COLS.iter().enumerate() {
                        let v: SqlValue = r.get(3 + i)?;
                        let text = match v {
                            SqlValue::Null => continue,
                            SqlValue::Integer(n) => n.to_string(),
                            SqlValue::Real(f) => format!("{f}"),
                            SqlValue::Text(s) => s,
                            SqlValue::Blob(_) => continue,
                        };
                        values.push(NamedValue {
                            name: (*col).to_owned(),
                            value: text,
                        });
                    }
                    Ok(FileValues {
                        status: r.get(0)?,
                        schema_id: r.get(1)?,
                        error: r.get(2)?,
                        values,
                        extras: Vec::new(),
                    })
                },
            )
            .optional()?;
        let Some(mut fv) = row else {
            return Ok(None);
        };
        fv.extras = c
            .prepare("SELECT name, value FROM m.fields WHERE file_id = ?1 ORDER BY name")?
            .query_map([id], |r| {
                Ok(NamedValue {
                    name: r.get(0)?,
                    value: r.get(1)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(Some(fv))
    }
}

impl Job for MetaJob {
    fn id(&self) -> &'static str {
        self.kind.job_id()
    }
    fn title(&self) -> &'static str {
        self.kind.title()
    }
    fn priority(&self) -> i32 {
        // Pictures are the most, audio the least likely to be looked for.
        match self.kind {
            Kind::Image => 50,
            Kind::Video => 40,
            Kind::Audio => 30,
        }
    }
    fn next(&self) -> Option<Item> {
        let mut buf = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        if buf.queue.is_empty()
            && let Err(e) = self.fill(&mut buf)
        {
            warn!(kind = self.kind.as_str(), error = %e, "cannot look for metadata work");
            return None;
        }
        while let Some(item) = buf.queue.pop_front() {
            if buf.inflight.insert(item.id) {
                return Some(item);
            }
        }
        None
    }
    fn run(&self, item: &Item) -> Result<(), JobError> {
        let res = self.process(item.id);
        self.forget_counts();
        res
    }
    fn failed(&self, item: &Item, message: &str) {
        if let Err(e) = self.set_status(item.id, "error", Some(message)) {
            warn!(error = %e, "cannot record a metadata error");
        }
    }
    fn release(&self, item: &Item) {
        self.buf
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .inflight
            .remove(&item.id);
    }
    fn counts(&self) -> Counts {
        let mut cached = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, c)) = &*cached
            && at.elapsed() < COUNTS_TTL
        {
            return c.clone();
        }
        let mut counts = Counts::default();
        let res: Result<(), rusqlite::Error> = (|| {
            let c = self.conn();
            // Files of an ignored schema wait too, but nobody is asked.
            let mut stmt = c.prepare_cached(
                "SELECT i.status, COALESCE(s.ignored, 0), count(*) FROM m.items i
                 LEFT JOIN meta_schemas s ON s.id = i.schema_id
                 GROUP BY 1, 2",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (status, ignored, n) = row?;
                let n = n as u64;
                match status.as_str() {
                    "pending" => counts.pending += n,
                    "waiting" if ignored => counts.ignored += n,
                    "waiting" => counts.waiting += n,
                    "error" => counts.errors += n,
                    _ => counts.done += n,
                }
            }
            Ok(())
        })();
        if let Err(e) = res {
            warn!(error = %e, "cannot count metadata items");
        }
        *cached = Some((Instant::now(), counts.clone()));
        counts
    }
    fn errors(&self, limit: usize) -> Vec<ErrorRow> {
        let c = self.conn();
        let res: Result<Vec<ErrorRow>, rusqlite::Error> = (|| {
            c.prepare(
                "SELECT f.path, i.error, COALESCE(i.updated_at, 0) FROM m.items i
                 JOIN files f ON f.id = i.file_id
                 WHERE i.status = 'error' ORDER BY i.updated_at DESC LIMIT ?1",
            )?
            .query_map([limit as i64], |r| {
                Ok(ErrorRow {
                    label: r.get(0)?,
                    message: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    at: r.get(2)?,
                })
            })?
            .collect()
        })();
        res.unwrap_or_else(|e| {
            warn!(error = %e, "cannot list metadata errors");
            Vec::new()
        })
    }
    fn retry_errors(&self) -> u64 {
        let n = self
            .conn()
            .execute(
                "UPDATE m.items SET status = 'pending', error = NULL WHERE status = 'error'",
                [],
            )
            .unwrap_or(0);
        self.forget_counts();
        n as u64
    }
}

// ---------------------------------------------------------------------------
// The service

/// All metadata jobs and the schemas they share.
#[derive(Clone)]
pub struct Meta {
    jobs: Vec<Arc<MetaJob>>,
    schemas: Arc<Schemas>,
    db: Db,
    scheduler: Arc<OnceLock<Jobs>>,
}

#[derive(Debug, Serialize)]
pub struct NamedValue {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Serialize)]
pub struct FileValues {
    pub status: String,
    pub schema_id: Option<i64>,
    pub error: Option<String>,
    /// Common fields (column name → value).
    pub values: Vec<NamedValue>,
    /// Fields kept under their own names.
    pub extras: Vec<NamedValue>,
}

/// `GET /files/{id}/meta`.
#[derive(Debug, Serialize)]
pub struct FileMeta {
    pub kind: Option<Kind>,
    pub indexed: Option<FileValues>,
    pub schema_name: Option<String>,
    /// Everything the file says, read now.
    pub all: Vec<NamedValue>,
    pub read_error: Option<String>,
    /// Set by metadata patches (`description`, `title`), kept next to the
    /// file, not in it.
    pub notes: Vec<NamedValue>,
    /// A picture's XMP properties (`prefix:Name`), read now.
    pub xmp: Vec<NamedValue>,
}

#[derive(Debug, Serialize)]
pub struct SchemaField {
    pub name: String,
    pub sample: Option<String>,
    pub target: Option<String>,
    pub decided: bool,
    pub suggested: Option<&'static str>,
}

/// A file not in the Trash and not hidden (`f` is its `files` row).
const SHOWN: &str = "NOT EXISTS (SELECT 1 FROM file_tags ft JOIN tags t ON t.id = ft.tag_id
     WHERE ft.file_id = f.id AND ft.via <> 'off'
       AND (t.kind = 'trash' OR t.id = (SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'hidden_tag')))";

/// One day of the calendar: files taken that day, by kind.
#[derive(Debug, Serialize, Default)]
pub struct Calendar {
    /// [day, photos, videos, audio], days in order.
    pub days: Vec<(String, u64, u64, u64)>,
    /// Files with no capture date, by kind: [photos, videos, audio].
    pub undated: [u64; 3],
}

/// Files with a location, as columns (one entry per file).
#[derive(Debug, Serialize, Default)]
pub struct Points {
    pub ids: Vec<i64>,
    pub lat: Vec<f64>,
    pub lon: Vec<f64>,
    /// 0 photo, 1 video, 2 audio.
    pub kind: Vec<u8>,
    /// When taken: seconds from 1970 of the local capture time read as UTC
    /// (so its date is the calendar's day); null when not known.
    pub t: Vec<Option<i64>>,
}

/// Files of a schema listed beside it.
const SAMPLES: i64 = 50;

#[derive(Debug, Serialize)]
pub struct SchemaView {
    pub id: i64,
    pub kind: Kind,
    pub name: Option<String>,
    pub description: Option<String>,
    /// A new schema set aside by the owner.
    pub ignored: bool,
    pub state: String,
    pub created_at: i64,
    pub decided_at: Option<i64>,
    pub files: u64,
    pub waiting: u64,
    /// Field sets recognized as this schema.
    pub sets: u64,
    /// The other schema of the kind most like this one, to offer joining.
    pub closest: Option<Closest>,
    pub fields: Vec<SchemaField>,
    /// Some of its files (Ring file ids), newest first.
    pub samples: Vec<i64>,
}

/// How much a schema is like another one: names in both sets / all names.
#[derive(Debug, Serialize)]
pub struct Closest {
    pub id: i64,
    pub name: Option<String>,
    pub active: bool,
    pub shared: u64,
    pub all: u64,
    /// `shared / all` is at least [`schema::VERY_LIKE`].
    pub very_like: bool,
}

#[derive(Debug, Serialize)]
pub struct Target {
    pub id: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct SchemaCount {
    pub all: u64,
    pub new: u64,
    pub new_fields: u64,
}

#[derive(Debug, Serialize)]
pub struct SchemasView {
    pub schemas: Vec<SchemaView>,
    pub targets: Vec<Target>,
}

#[derive(Debug, Deserialize)]
pub struct FieldChoice {
    pub name: String,
    pub target: Option<String>,
}

/// `PATCH /meta/schemas/{id}`: what the owner calls a schema; changes
/// nothing else (a new schema stays new).
#[derive(Debug, Deserialize)]
pub struct Label {
    pub name: Option<String>,
    pub description: Option<String>,
}

/// `PUT /meta/schemas/{id}`: the decision.
#[derive(Debug, Deserialize)]
pub struct Decision {
    pub name: Option<String>,
    pub fields: Vec<FieldChoice>,
}

#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    #[error("no such schema")]
    NoSchema,
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Db(#[from] DbError),
}

impl From<rusqlite::Error> for MetaError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.into())
    }
}

impl Meta {
    /// Opens (making as needed) `dir/<kind>.db` for every kind.
    pub fn open(
        dir: &Path,
        ring_db: &Path,
        root: PathBuf,
        ffmpeg: &Path,
        thumbs: ThumbStore,
        db: Db,
    ) -> Result<Self, DbError> {
        std::fs::create_dir_all(dir).map_err(|e| {
            DbError::Sqlite(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                Some(format!("cannot make {}: {e}", dir.display())),
            ))
        })?;
        let schemas = Arc::new(Schemas::new(db.clone()));
        let ffprobe = extract::ffprobe_for(ffmpeg);
        let jobs = Kind::ALL
            .into_iter()
            .map(|k| {
                MetaJob::open(
                    k,
                    dir,
                    ring_db,
                    root.clone(),
                    ffprobe.clone(),
                    thumbs.clone(),
                    db.clone(),
                    schemas.clone(),
                )
                .map(Arc::new)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            jobs,
            schemas,
            db,
            scheduler: Arc::new(OnceLock::new()),
        })
    }

    /// The jobs, to hand to the scheduler.
    pub fn jobs(&self) -> Vec<Arc<dyn Job>> {
        self.jobs
            .iter()
            .map(|j| j.clone() as Arc<dyn Job>)
            .collect()
    }

    pub fn attach(&self, jobs: &Jobs) {
        let _ = self.scheduler.set(jobs.clone());
        // Files read before the Moons got metadata: theirs is sent once.
        for job in &self.jobs {
            let job = job.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("bring-meta-send-{}", job.kind.as_str()))
                .spawn(move || {
                    // It goes on where it stopped: a busy database only delays it.
                    for wait in [5, 30, 120, 600] {
                        match job.send_all() {
                            Ok(()) => return,
                            Err(e) => {
                                warn!(kind = job.kind.as_str(), error = %e, "cannot send metadata to the Moons");
                                std::thread::sleep(Duration::from_secs(wait));
                            }
                        }
                    }
                });
            if let Err(e) = spawned {
                warn!(error = %e, "cannot start sending metadata");
            }
        }
    }

    fn wake(&self) {
        if let Some(j) = self.scheduler.get() {
            j.wake();
        }
    }

    fn job(&self, kind: Kind) -> &MetaJob {
        self.jobs
            .iter()
            .find(|j| j.kind == kind)
            .expect("a job per kind")
    }

    pub fn calendar(&self) -> Result<Calendar, DbError> {
        self.calendar_in(&Scope::All)
    }

    pub fn calendar_in(&self, scope: &Scope) -> Result<Calendar, DbError> {
        let mut by_day: std::collections::BTreeMap<String, [u64; 3]> = Default::default();
        let mut cal = Calendar::default();
        for j in &self.jobs {
            let k = kind_slot(j.kind);
            let (days, undated) = j.calendar_in(scope)?;
            for (d, n) in days {
                by_day.entry(d).or_default()[k] += n;
            }
            cal.undated[k] += undated;
        }
        cal.days = by_day
            .into_iter()
            .map(|(d, n)| (d, n[0], n[1], n[2]))
            .collect();
        Ok(cal)
    }

    /// Ring file ids taken on `day`, of `kind` (all kinds if None), in the
    /// order taken; `limit` of them, after skipping `offset`.
    pub fn taken_on(
        &self,
        day: &str,
        kind: Option<Kind>,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<i64>, DbError> {
        self.taken_on_in(day, kind, offset, limit, &Scope::All)
    }

    pub fn taken_on_in(
        &self,
        day: &str,
        kind: Option<Kind>,
        offset: i64,
        limit: i64,
        scope: &Scope,
    ) -> Result<Vec<i64>, DbError> {
        let (offset, limit) = (offset.max(0), limit.max(0));
        let mut all = Vec::new();
        for j in self
            .jobs
            .iter()
            .filter(|j| kind.is_none_or(|k| j.kind == k))
        {
            all.extend(j.taken_on_in(day, offset + limit, scope)?);
        }
        all.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        Ok(all
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .map(|(id, _)| id)
            .collect())
    }

    pub fn points(&self) -> Result<Points, DbError> {
        self.points_in(&Scope::All)
    }

    pub fn points_in(&self, scope: &Scope) -> Result<Points, DbError> {
        let mut p = Points::default();
        for j in &self.jobs {
            let k = kind_slot(j.kind) as u8;
            for (id, lat, lon, t) in j.points_in(scope)? {
                p.ids.push(id);
                // ~1 m is plenty on a map, and keeps the answer small.
                p.lat.push((lat * 1e5).round() / 1e5);
                p.lon.push((lon * 1e5).round() / 1e5);
                p.kind.push(k);
                p.t.push(t);
            }
        }
        Ok(p)
    }

    /// The job with this scheduler id (`meta-image`, …).
    pub fn job_by_id(&self, id: &str) -> Option<&MetaJob> {
        self.jobs
            .iter()
            .map(|j| &**j)
            .find(|j| j.kind.job_id() == id)
    }

    /// Schemas waiting for a decision.
    pub fn new_schemas(&self) -> Result<u64, DbError> {
        let n: i64 = self.db.lock().query_row(
            "SELECT count(*) FROM meta_schemas WHERE state = 'new' AND ignored = 0",
            [],
            |r| r.get(0),
        )?;
        Ok(n as u64)
    }

    /// Schemas of each kind: all, waiting for a decision (not ignored), and
    /// those decided whose newer fields the owner has not seen.
    pub fn schema_counts(&self) -> Result<HashMap<String, SchemaCount>, DbError> {
        let c = self.db.lock();
        let mut out: HashMap<String, SchemaCount> = HashMap::new();
        let mut st = c.prepare_cached(
            "SELECT s.kind, count(*),
               sum(s.state = 'new' AND s.ignored = 0),
               sum(s.state != 'new' AND EXISTS (SELECT 1 FROM meta_schema_fields f
                 WHERE f.schema_id = s.id AND f.decided = 0))
             FROM meta_schemas s GROUP BY s.kind",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (kind, all, fresh, fields) = row?;
            out.insert(
                kind,
                SchemaCount {
                    all: all as u64,
                    new: fresh as u64,
                    new_fields: fields as u64,
                },
            );
        }
        Ok(out)
    }

    /// The owner has seen the newer fields of a decided schema: they stop
    /// being new and stay off (no file is read again).
    pub fn seen(&self, id: i64) -> Result<usize, MetaError> {
        let c = self.db.lock();
        self.kind_of(&c, id)?;
        let n = c.execute(
            "UPDATE meta_schema_fields SET decided = 1 WHERE schema_id = ?1 AND decided = 0
               AND EXISTS (SELECT 1 FROM meta_schemas WHERE id = ?1 AND state != 'new')",
            [id],
        )?;
        Ok(n)
    }

    pub fn schemas(&self) -> Result<SchemasView, MetaError> {
        let mut counts: HashMap<i64, (u64, u64)> = HashMap::new();
        let mut samples: HashMap<i64, Vec<i64>> = HashMap::new();
        for j in &self.jobs {
            counts.extend(j.per_schema()?);
            samples.extend(j.samples(SAMPLES)?);
        }
        let c = self.db.lock();
        let mut fields: HashMap<i64, Vec<SchemaField>> = HashMap::new();
        let kinds: HashMap<i64, Kind> = c
            .prepare("SELECT id, kind FROM meta_schemas")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .filter_map(|r| r.ok().and_then(|(id, k)| Some((id, Kind::parse(&k)?))))
            .collect();
        for row in c
            .prepare(
                "SELECT schema_id, name, sample, target, decided FROM meta_schema_fields
                 ORDER BY schema_id, pos, name",
            )?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            })?
        {
            let (id, name, sample, target, decided) = row?;
            let kind = kinds.get(&id).copied().unwrap_or(Kind::Image);
            let suggested = schema::suggest(kind, &name);
            fields.entry(id).or_default().push(SchemaField {
                name,
                sample,
                target,
                decided,
                suggested,
            });
        }
        let mut sigs: HashMap<i64, Vec<BTreeSet<String>>> = HashMap::new();
        for row in c
            .prepare("SELECT schema_id, sig FROM meta_schema_sigs")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        {
            let (id, sig) = row?;
            sigs.entry(id).or_default().push(schema::sig_parse(&sig));
        }
        let rows = c
            .prepare(
                "SELECT id, kind, name, state, created_at, decided_at, description, ignored FROM meta_schemas
                 ORDER BY state = 'active', created_at DESC, id DESC",
            )?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, bool>(7)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let closest = |id: i64, kind: &str| -> Option<Closest> {
            let mine = sigs.get(&id)?;
            rows.iter()
                .filter(|o| o.0 != id && o.1 == kind)
                .filter_map(|o| {
                    let theirs = sigs.get(&o.0)?;
                    // The best pair of sets of the two schemas.
                    let (shared, all) = mine
                        .iter()
                        .flat_map(|a| {
                            theirs
                                .iter()
                                .map(move |b| (a.intersection(b).count(), a.union(b).count()))
                        })
                        .max_by(|x, y| (x.0 * y.1).cmp(&(y.0 * x.1)))?;
                    Some((o, shared as u64, all as u64))
                })
                .max_by(|x, y| {
                    (x.1 * y.2)
                        .cmp(&(y.1 * x.2))
                        .then(x.0.3.cmp(&y.0.3).reverse())
                })
                .filter(|(_, shared, _)| *shared > 0)
                .map(|(o, shared, all)| Closest {
                    id: o.0,
                    name: o.2.clone(),
                    active: o.3 == "active",
                    shared,
                    all,
                    very_like: shared as f64 >= schema::VERY_LIKE * all as f64,
                })
        };
        let schemas = rows
            .iter()
            .map(
                |(id, kind, name, state, created_at, decided_at, description, ignored)| {
                    let (id, name, state, created_at, decided_at) =
                        (*id, name.clone(), state.clone(), *created_at, *decided_at);
                    let (files, waiting) = counts.get(&id).copied().unwrap_or_default();
                    SchemaView {
                        id,
                        kind: Kind::parse(kind).unwrap_or(Kind::Image),
                        name,
                        description: description.clone(),
                        ignored: *ignored,
                        state,
                        created_at,
                        decided_at,
                        files,
                        waiting,
                        sets: sigs.get(&id).map_or(0, |s| s.len() as u64),
                        closest: closest(id, kind),
                        fields: fields.remove(&id).unwrap_or_default(),
                        samples: samples.remove(&id).unwrap_or_default(),
                    }
                },
            )
            .collect();
        Ok(SchemasView {
            schemas,
            targets: schema::TARGETS
                .iter()
                .map(|(id, label)| Target { id, label })
                .chain([Target {
                    id: EXTRA,
                    label: "As is",
                }])
                .collect(),
        })
    }

    fn kind_of(&self, c: &Connection, id: i64) -> Result<Kind, MetaError> {
        let kind: Option<String> = c
            .query_row("SELECT kind FROM meta_schemas WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        kind.and_then(|k| Kind::parse(&k))
            .ok_or(MetaError::NoSchema)
    }

    /// Takes the owner's decision: what each field fills (fields left out
    /// keep theirs); the schema's files are read again.
    pub fn decide(&self, id: i64, d: &Decision) -> Result<usize, MetaError> {
        for f in &d.fields {
            if let Some(t) = &f.target
                && !schema::is_target(t)
            {
                return Err(MetaError::Invalid(format!("unknown field {t:?}")));
            }
        }
        let kind = {
            let mut c = self.db.lock();
            let kind = self.kind_of(&c, id)?;
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for f in &d.fields {
                tx.execute(
                    "UPDATE meta_schema_fields SET target = ?3, decided = 1
                     WHERE schema_id = ?1 AND name = ?2",
                    params![id, f.name, f.target],
                )?;
            }
            // Deciding is seeing every field.
            tx.execute(
                "UPDATE meta_schema_fields SET decided = 1 WHERE schema_id = ?1",
                [id],
            )?;
            tx.execute(
                "UPDATE meta_schemas SET state = 'active', decided_at = ?2, ignored = 0,
                   name = COALESCE(?3, name) WHERE id = ?1",
                params![
                    id,
                    now(),
                    d.name.as_deref().map(str::trim).filter(|n| !n.is_empty())
                ],
            )?;
            tx.commit()?;
            kind
        };
        self.schemas.invalidate();
        let n = self.job(kind).requeue_schema(id)?;
        self.wake();
        info!(id, requeued = n, "metadata schema decided");
        Ok(n)
    }

    /// Sets new schemas aside (or brings them back); indexed ones are left
    /// as they are. Returns how many changed.
    pub fn ignore(&self, ids: &[i64], ignored: bool) -> Result<usize, MetaError> {
        let n = {
            let c = self.db.lock();
            let mut stmt =
                c.prepare("UPDATE meta_schemas SET ignored = ?2 WHERE id = ?1 AND state = 'new' AND ignored <> ?2")?;
            let mut n = 0;
            for id in ids {
                n += stmt.execute(params![id, ignored])?;
            }
            n
        };
        self.schemas.invalidate();
        for j in &self.jobs {
            j.forget_counts();
        }
        Ok(n)
    }

    /// Names and describes a schema; empty text clears it.
    pub fn label(&self, id: i64, l: &Label) -> Result<(), MetaError> {
        let clean = |s: &Option<String>| {
            s.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let n = self.db.lock().execute(
            "UPDATE meta_schemas SET name = ?2, description = ?3 WHERE id = ?1",
            params![id, clean(&l.name), clean(&l.description)],
        )?;
        if n == 0 {
            return Err(MetaError::NoSchema);
        }
        self.schemas.invalidate();
        Ok(())
    }

    /// Makes `from` part of `into` (the same camera seen with other fields):
    /// its field sets and fields go over, its files are read again.
    pub fn merge(&self, from: i64, into: i64) -> Result<usize, MetaError> {
        if from == into {
            return Err(MetaError::Invalid("a schema cannot join itself".into()));
        }
        let kind = {
            let mut c = self.db.lock();
            let (a, b) = (self.kind_of(&c, from)?, self.kind_of(&c, into)?);
            if a != b {
                return Err(MetaError::Invalid("schemas of different kinds".into()));
            }
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute(
                "INSERT OR IGNORE INTO meta_schema_sigs (schema_id, sig)
                 SELECT ?2, sig FROM meta_schema_sigs WHERE schema_id = ?1",
                params![from, into],
            )?;
            // Fields `into` has not seen come over undecided.
            tx.execute(
                "INSERT OR IGNORE INTO meta_schema_fields (schema_id, name, sample, target, decided, pos)
                 SELECT ?2, f.name, f.sample,
                        CASE WHEN (SELECT state FROM meta_schemas WHERE id = ?2) = 'active'
                             THEN NULL ELSE f.target END,
                        0, f.pos + 10000
                 FROM meta_schema_fields f WHERE f.schema_id = ?1",
                params![from, into],
            )?;
            tx.execute("DELETE FROM meta_schemas WHERE id = ?1", [from])?;
            tx.commit()?;
            a
        };
        self.schemas.invalidate();
        let n = self.job(kind).move_schema(from, into)?;
        self.wake();
        info!(from, into, requeued = n, "metadata schemas merged");
        Ok(n)
    }

    /// Forgets a schema; its files are read again and make it anew.
    pub fn forget(&self, id: i64) -> Result<usize, MetaError> {
        let kind = {
            let c = self.db.lock();
            let kind = self.kind_of(&c, id)?;
            c.execute("DELETE FROM meta_schemas WHERE id = ?1", [id])?;
            kind
        };
        self.schemas.invalidate();
        let n = self.job(kind).requeue_schema(id)?;
        self.wake();
        Ok(n)
    }

    /// Throws away and remakes the database of a job.
    pub fn rebuild(&self, job_id: &str) -> Result<bool, DbError> {
        let Some(job) = self.job_by_id(job_id) else {
            return Ok(false);
        };
        job.rebuild()?;
        self.wake();
        Ok(true)
    }

    /// What is indexed of a file, and all it says (read now; blocking).
    pub fn file(&self, root: &Path, file_id: i64) -> Result<Option<FileMeta>, MetaError> {
        let (row, path) = {
            let c = self.db.lock();
            let Some(row) = store::file_by_id(&c, file_id)? else {
                return Ok(None);
            };
            if row.deleted {
                return Ok(None);
            }
            let path = crate::library::disk_path(&c, root, &row)?;
            (row, path)
        };
        let notes: Vec<NamedValue> = crate::notes::of_file(&self.db.lock(), file_id)?
            .into_iter()
            .map(|(name, value)| NamedValue { name, value })
            .collect();
        let kind: Option<Kind> = {
            let c = self.db.lock();
            c.query_row("SELECT kind FROM files WHERE id = ?1", [row.id], |r| {
                r.get::<_, Option<String>>(0)
            })?
            .and_then(|k| Kind::parse(&k))
        };
        let Some(kind) = kind else {
            return Ok(Some(FileMeta {
                kind: None,
                indexed: None,
                schema_name: None,
                all: Vec::new(),
                read_error: None,
                notes,
                xmp: Vec::new(),
            }));
        };
        let job = self.job(kind);
        let indexed = job.values_of(file_id)?;
        let schema_name = match indexed.as_ref().and_then(|v| v.schema_id) {
            Some(id) => self
                .db
                .lock()
                .query_row("SELECT name FROM meta_schemas WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()?
                .flatten(),
            None => None,
        };
        let mut xmp = Vec::new();
        let (all, read_error) = match path {
            None => (Vec::new(), Some("its library is gone".to_owned())),
            Some(p) => match job.read(&p) {
                Ok(Some(ex)) => {
                    xmp = ex
                        .xmp
                        .into_iter()
                        .map(|(name, value)| NamedValue { name, value })
                        .collect();
                    let mut all: Vec<NamedValue> = ex
                        .fields
                        .into_iter()
                        .map(|(name, value)| NamedValue { name, value })
                        .collect();
                    let p = ex.props;
                    for (name, v) in [
                        ("duration_ms", p.duration_ms.map(|v| v.to_string())),
                        ("width", p.width.map(|v| v.to_string())),
                        ("height", p.height.map(|v| v.to_string())),
                        ("codec", p.codec),
                        ("fps", p.fps.map(|v| v.to_string())),
                        ("bitrate", p.bitrate.map(|v| v.to_string())),
                    ] {
                        if let Some(value) = v {
                            all.push(NamedValue {
                                name: format!("({name})"),
                                value,
                            });
                        }
                    }
                    (all, None)
                }
                Ok(None) => (Vec::new(), None),
                Err(e) => (Vec::new(), Some(e.to_string())),
            },
        };
        Ok(Some(FileMeta {
            kind: Some(kind),
            indexed,
            schema_name,
            all,
            read_error,
            notes,
            xmp,
        }))
    }
}

#[cfg(test)]
mod tests;
