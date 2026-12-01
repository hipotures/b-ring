//! Tags for the page: the engine's tag calls on one Ring.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use bring_uniffi::{FileSort, TagChange, TagRule};
use serde::{Deserialize, Serialize};

use super::files::{Filter, pairs};
use super::{ApiResult, Web, blocking};

#[derive(Serialize)]
pub(super) struct ChangeDto {
    changed: u64,
    batch: Option<i64>,
    rule: Option<i64>,
    not_on_ring: u64,
}

impl From<TagChange> for ChangeDto {
    fn from(c: TagChange) -> Self {
        Self {
            changed: c.changed,
            batch: c.batch,
            rule: c.rule,
            not_on_ring: c.not_on_ring,
        }
    }
}

#[derive(Serialize)]
pub(super) struct RuleDto {
    id: i64,
    tag: String,
    folder: bool,
    dir: String,
    deep: bool,
    kind: Option<String>,
    ext: Option<String>,
    name: Option<String>,
    files: u64,
}

impl From<TagRule> for RuleDto {
    fn from(r: TagRule) -> Self {
        Self {
            id: r.id,
            tag: r.tag,
            folder: r.folder,
            dir: r.dir,
            deep: r.deep,
            kind: r.kind,
            ext: r.ext,
            name: r.name,
            files: r.files,
        }
    }
}

/// Every tag of the Ring: `[tag, count]`, by name.
pub(super) async fn list(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
) -> ApiResult<Vec<(String, u64)>> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        Ok(Json(pairs(app.moon.tags_for(r.ring_id)?)))
    })
    .await
}

/// Tagged folders and rules.
pub(super) async fn rules(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
) -> ApiResult<Vec<RuleDto>> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        Ok(Json(
            app.moon
                .tag_rules_for(r.ring_id)?
                .into_iter()
                .map(RuleDto::from)
                .collect(),
        ))
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct FilesReq {
    ids: Vec<i64>,
    tag: String,
    add: bool,
    /// `ids` are Ring file ids (from the Ring's metadata), not list entries.
    #[serde(default)]
    ring_ids: bool,
}

/// A tag on (or off) some files.
pub(super) async fn files(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
    Json(req): Json<FilesReq>,
) -> ApiResult<ChangeDto> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        let change = if req.ring_ids {
            app.moon
                .tag_ring_files_for(r.ring_id, req.ids, req.tag, req.add)?
        } else {
            app.moon
                .tag_entries_for(r.ring_id, req.ids, req.tag, req.add)?
        };
        Ok(Json(change.into()))
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct FoundReq {
    #[serde(flatten)]
    filter: Filter,
    tag: String,
    #[serde(default = "yes")]
    add: bool,
    /// Also every file that matches later: a rule on the Ring.
    #[serde(default)]
    rule: bool,
}

fn yes() -> bool {
    true
}

/// A tag on (or off) every file the filter finds, or a rule from it.
pub(super) async fn found(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
    Json(req): Json<FoundReq>,
) -> ApiResult<ChangeDto> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        let (mut q, _) = req.filter.query(FileSort::Newest, 0, 0)?;
        q.deep = true;
        let change = if req.rule {
            app.moon.tag_rule_for(r.ring_id, q, req.tag)?
        } else {
            app.moon.tag_found_for(r.ring_id, q, req.tag, req.add)?
        };
        Ok(Json(change.into()))
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct FolderReq {
    dir: String,
    tag: String,
}

/// Tag a folder: its files and those below it, now and later.
pub(super) async fn folder(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
    Json(req): Json<FolderReq>,
) -> ApiResult<ChangeDto> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        Ok(Json(
            app.moon.tag_folder_for(r.ring_id, req.dir, req.tag)?.into(),
        ))
    })
    .await
}

pub(super) async fn delete_rule(
    State(web): State<Arc<Web>>,
    Path((ring, id)): Path<(String, i64)>,
) -> ApiResult<ChangeDto> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        Ok(Json(app.moon.delete_tag_rule_for(r.ring_id, id)?.into()))
    })
    .await
}

/// The folders in the Ring's Trash, whole.
pub(super) async fn trashed_folders(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
) -> ApiResult<Vec<RuleDto>> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        Ok(Json(
            app.moon
                .trashed_folders_for(r.ring_id)?
                .into_iter()
                .map(RuleDto::from)
                .collect(),
        ))
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct UndoReq {
    batch: i64,
}

pub(super) async fn undo(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
    Json(req): Json<UndoReq>,
) -> ApiResult<ChangeDto> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        Ok(Json(app.moon.undo_tags_for(r.ring_id, req.batch)?.into()))
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct DeleteReq {
    tag: String,
}

/// A tag off every file, with its folders and rules.
pub(super) async fn delete(
    State(web): State<Arc<Web>>,
    Path(ring): Path<String>,
    Json(req): Json<DeleteReq>,
) -> ApiResult<ChangeDto> {
    let app = web.app.clone();
    blocking(move || {
        let r = app.pick_ring(Some(&ring))?;
        Ok(Json(app.moon.delete_tag_for(r.ring_id, req.tag)?.into()))
    })
    .await
}
