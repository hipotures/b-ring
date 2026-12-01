//! Tags on the Ring: given by hand, by tagged folders and rules, and by a
//! file's source.
//!
//! The automatic ones (folder, rule, source) follow every write of a file by
//! the triggers of `ring/0006_tags.sql`. This module makes the changes that
//! touch many files at once (a rule added, a batch by hand, an undo) and
//! gives every file it changed a new seq, so the Moons fetch it again with
//! its tags.

use bring_core::api::{
    FileTag, TAG_FILES_MAX, TAG_KIND_HIDDEN, TagChangeResponse, TagInfo, TagMatch, TagRuleInfo,
    TagVia, clean_tag,
};
use bring_core::db::DbError;
use rusqlite::{Connection, OptionalExtension, params};

/// A request that cannot be carried out as asked.
#[derive(Debug, thiserror::Error)]
pub enum TagError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    NotFound(String),
    #[error(transparent)]
    Db(#[from] DbError),
}

impl From<rusqlite::Error> for TagError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.into())
    }
}

const KINDS: &[&str] = &["image", "video", "audio", "document", "archive", "other"];

fn now() -> i64 {
    crate::devices::now_secs()
}

fn valid_tag(name: &str) -> Result<String, TagError> {
    clean_tag(name).ok_or_else(|| TagError::Invalid(format!("not a usable tag name: {name:?}")))
}

/// The tag's id, made if it does not exist yet.
fn ensure_tag(conn: &Connection, name: &str) -> Result<i64, TagError> {
    conn.execute(
        "INSERT OR IGNORE INTO tags (name, created_at) VALUES (?1, ?2)",
        params![name, now()],
    )?;
    Ok(conn.query_row("SELECT id FROM tags WHERE name = ?1", [name], |r| r.get(0))?)
}

/// A tag people give files (not the Trash).
/// The id of the Hidden tag (a common tag marked in `meta`, see ring/0009_hidden.sql).
const HIDDEN_ID: &str = "(SELECT value FROM meta WHERE key = 'hidden_tag')";

fn is_common(conn: &Connection, tag_id: i64) -> Result<bool, TagError> {
    Ok(conn.query_row(
        &format!("SELECT kind = 'common' AND id IS NOT {HIDDEN_ID} FROM tags WHERE id = ?1"),
        [tag_id],
        |r| r.get(0),
    )?)
}

fn tag_id(conn: &Connection, name: &str) -> Result<Option<i64>, TagError> {
    Ok(conn
        .query_row("SELECT id FROM tags WHERE name = ?1", [name], |r| r.get(0))
        .optional()?)
}

/// Files whose tags changed in this transaction collect in `temp.touched`;
/// [`bump_touched`] gives each a new seq.
fn begin_touched(conn: &Connection) -> Result<(), TagError> {
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS touched (id INTEGER PRIMARY KEY);
         DELETE FROM temp.touched;",
    )?;
    Ok(())
}

/// New seqs (above all handed out so far) for the files in `temp.touched`;
/// returns how many there were.
fn bump_touched(conn: &Connection) -> Result<u64, TagError> {
    let n: i64 = conn.query_row("SELECT count(*) FROM temp.touched", [], |r| r.get(0))?;
    if n > 0 {
        conn.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS touched_rank (id INTEGER PRIMARY KEY, r INTEGER NOT NULL);
             DELETE FROM temp.touched_rank;
             INSERT INTO temp.touched_rank SELECT id, row_number() OVER (ORDER BY id) FROM temp.touched;
             UPDATE files SET seq = (SELECT value FROM meta WHERE key = 'next_seq')
                 + (SELECT r FROM temp.touched_rank t WHERE t.id = files.id) - 1
               WHERE id IN (SELECT id FROM temp.touched);",
        )?;
        conn.execute(
            "UPDATE meta SET value = value + ?1 WHERE key = 'next_seq'",
            [n],
        )?;
        conn.execute_batch("DELETE FROM temp.touched; DELETE FROM temp.touched_rank;")?;
    }
    Ok(n.max(0) as u64)
}

/// The SQL condition for files `f` matching rule `r` (columns of
/// `tag_rules`), the same as the triggers'.
const RULE_MATCH: &str = "f.deleted = 0
  AND (CASE WHEN r.deep = 1
            THEN r.dir = '' OR (f.path >= r.dir || '/' AND f.path < r.dir || '0')
            ELSE f.dir = CASE WHEN r.dir = '' THEN '' ELSE r.dir || '/' END END)
  AND (r.kind IS NULL OR f.kind = r.kind)
  AND (r.ext IS NULL OR f.ext = r.ext)
  AND (r.name IS NULL OR instr(lower(f.name), lower(r.name)) > 0)";

/// Every tag with live files, and every tag a rule gives, with its count.
pub fn list(conn: &Connection) -> Result<Vec<TagInfo>, TagError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT t.name,
                (SELECT count(*) FROM file_tags ft JOIN files f ON f.id = ft.file_id
                 WHERE ft.tag_id = t.id AND ft.via <> 'off' AND f.deleted = 0) AS n
         FROM tags t
         WHERE t.kind = 'common' AND t.id IS NOT {HIDDEN_ID}
           AND (n > 0 OR EXISTS (SELECT 1 FROM tag_rules r WHERE r.tag_id = t.id))
         ORDER BY t.name COLLATE NOCASE"
    ))?;
    let rows = stmt.query_map([], |r| {
        Ok(TagInfo {
            name: r.get(0)?,
            files: r.get::<_, i64>(1)?.max(0) as u64,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Tagged folders and rules.
pub fn rules(conn: &Connection) -> Result<Vec<TagRuleInfo>, TagError> {
    // Each rule counts its own files: two tagged folders with one tag do not add up.
    let mut stmt = conn.prepare(&format!(
        "SELECT r.id, t.name, r.via, r.dir, r.deep, r.kind, r.ext, r.name, r.created_at,
                (SELECT count(*) FROM file_tags ft JOIN files f ON f.id = ft.file_id
                 WHERE ft.tag_id = r.tag_id AND ft.via = r.via AND {RULE_MATCH})
         FROM tag_rules r JOIN tags t ON t.id = r.tag_id
         ORDER BY t.name COLLATE NOCASE, r.dir, r.id"
    ))?;
    let rows = stmt.query_map([], |r| {
        let via: String = r.get(2)?;
        Ok(TagRuleInfo {
            id: r.get(0)?,
            tag: r.get(1)?,
            via: TagVia::parse(&via).unwrap_or(TagVia::Rule),
            matches: TagMatch {
                dir: r.get(3)?,
                deep: r.get(4)?,
                kind: r.get(5)?,
                ext: r.get(6)?,
                name: r.get(7)?,
            },
            created_at: r.get(8)?,
            files: r.get::<_, i64>(9)?.max(0) as u64,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Tags of one file, as sent in the index (`off` left out).
pub fn of_file(conn: &Connection, file_id: i64) -> Result<Vec<FileTag>, DbError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT t.name, ft.via, t.color,
                CASE WHEN t.id IS {HIDDEN_ID} THEN '{TAG_KIND_HIDDEN}' ELSE t.kind END
         FROM file_tags ft JOIN tags t ON t.id = ft.tag_id
         WHERE ft.file_id = ?1 AND ft.via <> 'off' ORDER BY t.name COLLATE NOCASE"
    ))?;
    let rows = stmt.query_map([file_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (name, via, color, kind) = row?;
        if let Some(via) = TagVia::parse(&via) {
            out.push(FileTag {
                name,
                via,
                color: u8::try_from(color).ok(),
                kind: (kind != "common").then_some(kind),
            });
        }
    }
    Ok(out)
}

fn clean_match(m: &TagMatch, folder: bool) -> Result<TagMatch, TagError> {
    let dir = m.dir.trim_matches('/').to_owned();
    if dir.split('/').any(|s| s == "." || s == "..") || dir.contains("//") {
        return Err(TagError::Invalid(format!("not a Ring folder: {:?}", m.dir)));
    }
    if folder {
        if dir.is_empty() {
            return Err(TagError::Invalid("tag a folder, not the whole Ring".into()));
        }
        return Ok(TagMatch {
            dir,
            deep: true,
            ..TagMatch::default()
        });
    }
    let kind = m.kind.as_deref().map(str::trim).filter(|k| !k.is_empty());
    if let Some(k) = kind
        && !KINDS.contains(&k)
    {
        return Err(TagError::Invalid(format!("unknown type {k:?}")));
    }
    let ext = m
        .ext
        .as_deref()
        .map(|e| e.trim().trim_start_matches('.').to_lowercase());
    let name = m.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
    if dir.is_empty() && kind.is_none() && ext.is_none() && name.is_none() {
        return Err(TagError::Invalid(
            "a rule for every file of the Ring: say what it matches".into(),
        ));
    }
    Ok(TagMatch {
        dir,
        deep: m.deep,
        kind: kind.map(str::to_owned),
        ext,
        name: name.map(str::to_owned),
    })
}

/// Tags a folder (`folder`) or adds a rule; the files that match now get
/// the tag at once.
pub fn add_rule(
    conn: &mut Connection,
    tag: &str,
    folder: bool,
    m: &TagMatch,
) -> Result<TagChangeResponse, TagError> {
    let tag = valid_tag(tag)?;
    let m = clean_match(m, folder)?;
    let via = if folder { "folder" } else { "rule" };
    let tx = conn.transaction()?;
    let tag_id = ensure_tag(&tx, &tag)?;
    // The Trash and Hidden go on whole folders (all in them, also what comes later), never by rule.
    if !is_common(&tx, tag_id)? && !folder {
        return Err(TagError::Invalid(format!("{tag:?} is not given by rules")));
    }
    let same: Option<i64> = tx
        .query_row(
            "SELECT id FROM tag_rules WHERE tag_id = ?1 AND via = ?2 AND dir = ?3 AND deep = ?4
               AND kind IS ?5 AND ext IS ?6 AND name IS ?7",
            params![tag_id, via, m.dir, m.deep, m.kind, m.ext, m.name],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = same {
        return Ok(TagChangeResponse {
            changed: 0,
            batch: None,
            rule: Some(id),
        });
    }
    tx.execute(
        "INSERT INTO tag_rules (tag_id, via, dir, deep, kind, ext, name, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![tag_id, via, m.dir, m.deep, m.kind, m.ext, m.name, now()],
    )?;
    let rule = tx.last_insert_rowid();
    begin_touched(&tx)?;
    // A rule's tag over one a folder gives is no change: the folder's stays.
    tx.execute(
        &format!(
            "INSERT INTO temp.touched (id)
             SELECT f.id FROM files f, tag_rules r
             WHERE r.id = ?1 AND {RULE_MATCH}
               AND NOT EXISTS (SELECT 1 FROM file_tags ft WHERE ft.file_id = f.id AND ft.tag_id = r.tag_id)"
        ),
        [rule],
    )?;
    tx.execute(
        "INSERT INTO file_tags (file_id, tag_id, via) SELECT id, ?1, ?2 FROM temp.touched",
        params![tag_id, via],
    )?;
    let changed = bump_touched(&tx)?;
    tx.commit()?;
    Ok(TagChangeResponse {
        changed,
        batch: None,
        rule: Some(rule),
    })
}

/// Removes a tagged folder or a rule; its files lose the tag unless another
/// folder or rule still gives it (or it was given by hand).
pub fn delete_rule(conn: &mut Connection, id: i64) -> Result<TagChangeResponse, TagError> {
    let tx = conn.transaction()?;
    let Some(tag_id): Option<i64> = tx
        .query_row("SELECT tag_id FROM tag_rules WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()?
    else {
        return Err(TagError::NotFound(format!("no rule {id}")));
    };
    begin_touched(&tx)?;
    tx.execute(
        &format!(
            "INSERT INTO temp.touched (id)
             SELECT f.id FROM files f JOIN file_tags ft ON ft.file_id = f.id AND ft.tag_id = ?2,
                  tag_rules r
             WHERE r.id = ?1 AND ft.via IN ('folder', 'rule') AND {RULE_MATCH}"
        ),
        params![id, tag_id],
    )?;
    tx.execute("DELETE FROM tag_rules WHERE id = ?1", [id])?;
    tx.execute(
        "DELETE FROM file_tags WHERE tag_id = ?1 AND via IN ('folder', 'rule')
           AND file_id IN (SELECT id FROM temp.touched)",
        [tag_id],
    )?;
    // What the other rules of the tag still give (folders first).
    tx.execute(
        &format!(
            "INSERT OR IGNORE INTO file_tags (file_id, tag_id, via)
             SELECT f.id, r.tag_id, r.via FROM temp.touched t JOIN files f ON f.id = t.id, tag_rules r
             WHERE r.tag_id = ?1 AND {RULE_MATCH}
             ORDER BY r.via = 'folder' DESC"
        ),
        [tag_id],
    )?;
    let changed = bump_touched(&tx)?;
    tx.commit()?;
    Ok(TagChangeResponse {
        changed,
        batch: None,
        rule: None,
    })
}

/// Gives `tag` to the files (or takes it off), as one batch that
/// [`undo`] can take back. Unknown and deleted files are skipped.
pub fn apply(
    conn: &mut Connection,
    tag: &str,
    add: bool,
    file_ids: &[i64],
) -> Result<TagChangeResponse, TagError> {
    let tag = valid_tag(tag)?;
    if file_ids.len() > TAG_FILES_MAX {
        return Err(TagError::Invalid(format!(
            "at most {TAG_FILES_MAX} files at once"
        )));
    }
    let tx = conn.transaction()?;
    let tag_id = if add {
        ensure_tag(&tx, &tag)?
    } else {
        match tag_id(&tx, &tag)? {
            Some(id) => id,
            None => {
                return Ok(TagChangeResponse {
                    changed: 0,
                    batch: None,
                    rule: None,
                });
            }
        }
    };
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS asked (id INTEGER PRIMARY KEY);
         DELETE FROM temp.asked;",
    )?;
    {
        let mut ins = tx.prepare("INSERT OR IGNORE INTO temp.asked (id) VALUES (?1)")?;
        for id in file_ids {
            ins.execute([id])?;
        }
    }
    tx.execute(
        "INSERT INTO tag_batches (tag_id, added, at) VALUES (?1, ?2, ?3)",
        params![tag_id, add, now()],
    )?;
    let batch = tx.last_insert_rowid();
    // The files this changes, and what they had before.
    let wanted = if add {
        "ft.via IS NOT 'user'"
    } else {
        "ft.via IS NOT NULL AND ft.via <> 'off'"
    };
    tx.execute(
        &format!(
            "INSERT INTO tag_batch_files (batch_id, file_id, prev_via)
             SELECT ?1, f.id, ft.via FROM temp.asked a JOIN files f ON f.id = a.id AND f.deleted = 0
               LEFT JOIN file_tags ft ON ft.file_id = f.id AND ft.tag_id = ?2
             WHERE {wanted}"
        ),
        params![batch, tag_id],
    )?;
    tx.execute(
        "INSERT INTO file_tags (file_id, tag_id, via)
         SELECT file_id, ?2, ?3 FROM tag_batch_files WHERE batch_id = ?1
         ON CONFLICT (file_id, tag_id) DO UPDATE SET via = excluded.via",
        params![batch, tag_id, if add { "user" } else { "off" }],
    )?;
    begin_touched(&tx)?;
    tx.execute(
        "INSERT INTO temp.touched (id) SELECT file_id FROM tag_batch_files WHERE batch_id = ?1",
        [batch],
    )?;
    let changed = bump_touched(&tx)?;
    let batch = if changed == 0 {
        tx.execute("DELETE FROM tag_batches WHERE id = ?1", [batch])?;
        None
    } else {
        Some(batch)
    };
    tx.execute("DELETE FROM temp.asked", [])?;
    tx.commit()?;
    Ok(TagChangeResponse {
        changed,
        batch,
        rule: None,
    })
}

/// Takes a batch back: each of its files gets the tag state it had before.
pub fn undo(conn: &mut Connection, batch: i64) -> Result<TagChangeResponse, TagError> {
    let tx = conn.transaction()?;
    let Some((tag_id, undone)): Option<(i64, Option<i64>)> = tx
        .query_row(
            "SELECT tag_id, undone_at FROM tag_batches WHERE id = ?1",
            [batch],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    else {
        return Err(TagError::NotFound(format!("no change {batch}")));
    };
    if undone.is_some() {
        return Ok(TagChangeResponse {
            changed: 0,
            batch: Some(batch),
            rule: None,
        });
    }
    tx.execute(
        "DELETE FROM file_tags WHERE tag_id = ?2 AND file_id IN
           (SELECT file_id FROM tag_batch_files WHERE batch_id = ?1 AND prev_via IS NULL)",
        params![batch, tag_id],
    )?;
    tx.execute(
        "INSERT INTO file_tags (file_id, tag_id, via)
         SELECT b.file_id, ?2, b.prev_via FROM tag_batch_files b JOIN files f ON f.id = b.file_id
         WHERE b.batch_id = ?1 AND b.prev_via IS NOT NULL AND f.deleted = 0
         ON CONFLICT (file_id, tag_id) DO UPDATE SET via = excluded.via",
        params![batch, tag_id],
    )?;
    begin_touched(&tx)?;
    tx.execute(
        "INSERT INTO temp.touched (id)
         SELECT b.file_id FROM tag_batch_files b JOIN files f ON f.id = b.file_id
         WHERE b.batch_id = ?1 AND f.deleted = 0",
        [batch],
    )?;
    let changed = bump_touched(&tx)?;
    tx.execute(
        "UPDATE tag_batches SET undone_at = ?2 WHERE id = ?1",
        params![batch, now()],
    )?;
    tx.commit()?;
    Ok(TagChangeResponse {
        changed,
        batch: Some(batch),
        rule: None,
    })
}

/// Deletes a tag: off every file, with its folders and rules.
pub fn delete_tag(conn: &mut Connection, tag: &str) -> Result<TagChangeResponse, TagError> {
    let tx = conn.transaction()?;
    let Some(tag_id) = tag_id(&tx, tag.trim())? else {
        return Err(TagError::NotFound(format!("no tag {tag:?}")));
    };
    if !is_common(&tx, tag_id)? {
        return Err(TagError::Invalid(format!("{tag:?} cannot be deleted")));
    }
    begin_touched(&tx)?;
    tx.execute(
        "INSERT INTO temp.touched (id)
         SELECT ft.file_id FROM file_tags ft JOIN files f ON f.id = ft.file_id
         WHERE ft.tag_id = ?1 AND ft.via <> 'off' AND f.deleted = 0",
        [tag_id],
    )?;
    tx.execute("DELETE FROM tags WHERE id = ?1", [tag_id])?;
    let changed = bump_touched(&tx)?;
    tx.commit()?;
    Ok(TagChangeResponse {
        changed,
        batch: None,
        rule: None,
    })
}

#[cfg(test)]
mod tests;
