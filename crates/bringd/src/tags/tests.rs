use super::*;
use crate::store::{self, DiskStat};
use bring_core::RelPath;
use bring_core::db::{self, Role};

const S: DiskStat = DiskStat {
    size: 1,
    mtime_ns: 1,
};

fn conn() -> Connection {
    db::open_in_memory(Role::Ring).unwrap()
}

fn add(c: &Connection, path: &str) -> i64 {
    store::upsert_scanned(c, &RelPath::new(path).unwrap(), S).unwrap();
    store::file_by_path(c, &RelPath::new(path).unwrap())
        .unwrap()
        .unwrap()
        .id
}

fn tags(c: &Connection, id: i64) -> Vec<(String, TagVia)> {
    of_file(c, id)
        .unwrap()
        .into_iter()
        .map(|t| (t.name, t.via))
        .collect()
}

fn seq(c: &Connection, id: i64) -> i64 {
    store::file_by_id(c, id).unwrap().unwrap().seq
}

fn t(name: &str, via: TagVia) -> (String, TagVia) {
    (name.to_owned(), via)
}

#[test]
fn clean_names() {
    assert_eq!(clean_tag(" people / Anna ").as_deref(), Some("people/Anna"));
    assert_eq!(clean_tag("a//b"), None);
    assert_eq!(clean_tag("/a"), None);
    assert_eq!(clean_tag("  "), None);
    assert_eq!(clean_tag("a\nb"), None);
}

#[test]
fn source_gives_a_tag_and_follows_changes() {
    let mut c = conn();
    let a = add(&c, "DCIM/a.jpg");
    let b = add(&c, "DCIM/b.jpg");
    let d = add(&c, "DCIM/d.jpg");
    c.execute(
        "UPDATE files SET source = 'com.whatsapp' WHERE id = ?1",
        [a],
    )
    .unwrap();
    c.execute(
        "UPDATE files SET source = 'https://www.i.redd.it/x.jpg' WHERE id = ?1",
        [b],
    )
    .unwrap();
    c.execute(
        "UPDATE files SET source = 'https://example.org/p?q' WHERE id = ?1",
        [d],
    )
    .unwrap();
    assert_eq!(tags(&c, a), [t("source/WhatsApp", TagVia::Source)]);
    assert_eq!(tags(&c, b), [t("source/Reddit", TagVia::Source)]);
    assert_eq!(tags(&c, d), [t("source/example.org", TagVia::Source)]);
    // Taken off by hand: a later write of the file does not give it back.
    apply(&mut c, "source/WhatsApp", false, &[a]).unwrap();
    c.execute("UPDATE files SET mime = mime WHERE id = ?1", [a])
        .unwrap();
    assert!(tags(&c, a).is_empty());
    // Deleted: no tags.
    store::tombstone(&c, &RelPath::new("DCIM/b.jpg").unwrap()).unwrap();
    assert!(tags(&c, b).is_empty());
}

#[test]
fn folder_tags_reach_files_now_and_later() {
    let mut c = conn();
    let a = add(&c, "Trips/2026/a.jpg");
    let b = add(&c, "Trips/2026/deep/b.jpg");
    let x = add(&c, "Trips2/x.jpg");
    let before = seq(&c, a);
    let r = add_rule(
        &mut c,
        "holidays",
        true,
        &TagMatch {
            dir: "Trips/2026/".into(),
            ..TagMatch::default()
        },
    )
    .unwrap();
    assert_eq!(r.changed, 2);
    assert!(seq(&c, a) > before, "the Moons must fetch it again");
    assert_eq!(tags(&c, a), [t("holidays", TagVia::Folder)]);
    assert_eq!(tags(&c, b), [t("holidays", TagVia::Folder)]);
    assert!(tags(&c, x).is_empty());
    // A file added later gets it too.
    let n = add(&c, "Trips/2026/new.jpg");
    assert_eq!(tags(&c, n), [t("holidays", TagVia::Folder)]);
    // Taken off one file by hand: stays off.
    apply(&mut c, "holidays", false, &[b]).unwrap();
    assert!(tags(&c, b).is_empty());
    // Given by hand as well: stays when the folder rule goes.
    apply(&mut c, "holidays", true, &[a]).unwrap();
    let gone = delete_rule(&mut c, r.rule.unwrap()).unwrap();
    assert_eq!(gone.changed, 1, "only the new file loses it");
    assert_eq!(tags(&c, a), [t("holidays", TagVia::User)]);
    assert!(tags(&c, n).is_empty());
    let list = list(&c).unwrap();
    assert_eq!(
        list,
        [TagInfo {
            name: "holidays".into(),
            files: 1
        }]
    );
}

#[test]
fn rules_match_like_the_search() {
    let mut c = conn();
    let a = add(&c, "Shots/Screenshot_1.png");
    let b = add(&c, "Shots/sub/screenshot_2.PNG");
    let v = add(&c, "Shots/screenshot.mp4");
    let r = add_rule(
        &mut c,
        "screens",
        false,
        &TagMatch {
            dir: "Shots".into(),
            deep: false,
            kind: Some("image".into()),
            name: Some("SCREENSHOT".into()),
            ..TagMatch::default()
        },
    )
    .unwrap();
    assert_eq!(r.changed, 1);
    assert_eq!(tags(&c, a), [t("screens", TagVia::Rule)]);
    assert!(tags(&c, b).is_empty(), "not in subfolders");
    assert!(tags(&c, v).is_empty(), "not a picture");
    assert!(add_rule(&mut c, "all", false, &TagMatch::default()).is_err());
    assert_eq!(rules(&c).unwrap()[0].files, 1);
}

#[test]
fn batches_undo_to_what_was_before() {
    let mut c = conn();
    let a = add(&c, "a.jpg");
    let b = add(&c, "b.jpg");
    let d = add(&c, "d.jpg");
    apply(&mut c, "cat", true, &[a]).unwrap();
    let r = apply(&mut c, "cat", true, &[a, b, 999]).unwrap();
    assert_eq!(r.changed, 1, "a had it already, 999 does not exist");
    let off = apply(&mut c, "cat", false, &[a, b, d]).unwrap();
    assert_eq!(off.changed, 2);
    assert!(tags(&c, a).is_empty() && tags(&c, b).is_empty());
    undo(&mut c, off.batch.unwrap()).unwrap();
    assert_eq!(tags(&c, a), [t("cat", TagVia::User)]);
    assert_eq!(tags(&c, b), [t("cat", TagVia::User)]);
    undo(&mut c, r.batch.unwrap()).unwrap();
    assert!(tags(&c, b).is_empty());
    assert_eq!(tags(&c, a), [t("cat", TagVia::User)]);
    assert_eq!(undo(&mut c, r.batch.unwrap()).unwrap().changed, 0);
    assert!(apply(&mut c, "dog", false, &[a]).unwrap().batch.is_none());
}

#[test]
fn index_carries_tags_and_deleting_a_tag_resends() {
    let mut c = conn();
    let a = add(&c, "a.jpg");
    apply(&mut c, "people/Anna", true, &[a]).unwrap();
    apply(&mut c, "beach", true, &[a]).unwrap();
    let (rows, _) = store::index_since(&c, 0, 100, 0).unwrap();
    assert_eq!(
        rows[0]
            .tags
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>(),
        ["beach", "people/Anna"]
    );
    let s = seq(&c, a);
    assert_eq!(delete_tag(&mut c, "BEACH").unwrap().changed, 1);
    assert!(seq(&c, a) > s);
    assert_eq!(tags(&c, a), [t("people/Anna", TagVia::User)]);
    assert!(delete_tag(&mut c, "beach").is_err());
}

#[test]
fn migration_gives_existing_files_source_tags() {
    let mut c = rusqlite::Connection::open_in_memory().unwrap();
    // Everything up to (not including) the tags migration.
    let latest = db::latest_version(Role::Ring);
    c.pragma_update(None, "user_version", 0u32).unwrap();
    for sql in [
        include_str!("../../../bring-core/src/db/ring/0001_init.sql"),
        include_str!("../../../bring-core/src/db/ring/0002_source.sql"),
        include_str!("../../../bring-core/src/db/ring/0003_added.sql"),
        include_str!("../../../bring-core/src/db/ring/0004_libraries.sql"),
        include_str!("../../../bring-core/src/db/ring/0005_library_mounts.sql"),
    ] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 5u32).unwrap();
    c.execute_batch(
        "INSERT INTO files (path, folder, size, mtime_ns, seq, source) VALUES
           ('a.jpg', '', 1, 1, 1, 'com.android.systemui'),
           ('b.jpg', '', 1, 1, 2, NULL);
         UPDATE meta SET value = 3 WHERE key = 'next_seq';",
    )
    .unwrap();
    db::migrate(&mut c, Role::Ring).unwrap();
    assert!(latest >= 10);
    assert_eq!(tags(&c, 1), [t("source/Screenshot", TagVia::Source)]);
    assert!(seq(&c, 1) >= 3, "re-sent above every old seq");
    assert_eq!(seq(&c, 2), 2);
    let next: i64 = c
        .query_row("SELECT value FROM meta WHERE key = 'next_seq'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(next > seq(&c, 1));
}

#[test]
fn new_tags_take_the_least_used_color() {
    let c = conn();
    let color = |name: &str| -> i64 {
        c.query_row("SELECT color FROM tags WHERE name = ?1", [name], |r| {
            r.get(0)
        })
        .unwrap()
    };
    for i in 0..9 {
        c.execute(
            "INSERT INTO tags (name, created_at) VALUES (?1, 0)",
            [format!("t{i}")],
        )
        .unwrap();
    }
    let first: std::collections::BTreeSet<i64> = (0..8).map(|i| color(&format!("t{i}"))).collect();
    assert_eq!(first.len(), 8, "the first eight tags all differ");
    let freed = color("t3");
    c.execute("DELETE FROM tags WHERE name = 't3'", []).unwrap();
    c.execute("INSERT INTO tags (name, created_at) VALUES ('new', 0)", [])
        .unwrap();
    assert_eq!(color("new"), freed, "the color no tag has now");
}

#[test]
fn trash_is_a_tag_kept_out_of_lists() {
    let mut c = conn();
    let a = add(&c, "DCIM/a.jpg");
    let r = apply(&mut c, bring_core::api::TRASH_TAG, true, &[a]).unwrap();
    assert_eq!(r.changed, 1);
    let ft = of_file(&c, a).unwrap();
    assert_eq!(ft.len(), 1);
    assert_eq!(ft[0].kind.as_deref(), Some(bring_core::api::TAG_KIND_TRASH));
    let (idx, _) = store::index_since(&c, 0, 10, 0).unwrap();
    assert_eq!(idx[0].tags[0].kind.as_deref(), Some("trash"));
    assert!(
        list(&c).unwrap().is_empty(),
        "the Trash is not a tag to pick"
    );
    let by_rule = TagMatch {
        dir: "DCIM".into(),
        ..TagMatch::default()
    };
    assert!(
        add_rule(&mut c, "trash", false, &by_rule).is_err(),
        "no Trash by rule"
    );
    assert!(delete_tag(&mut c, "Trash").is_err());
    // Restore is the same change undone, or the tag taken off.
    undo(&mut c, r.batch.unwrap()).unwrap();
    assert!(of_file(&c, a).unwrap().is_empty());
    apply(&mut c, "holidays", true, &[a]).unwrap();
    assert_eq!(of_file(&c, a).unwrap()[0].kind, None);
}

#[test]
fn hidden_is_sent_as_hidden_and_listed_nowhere() {
    let mut c = conn();
    let a = add(&c, "Private/a.jpg");
    let b = add(&c, "Other/b.jpg");
    let hidden = |c: &Connection, id| {
        of_file(c, id)
            .unwrap()
            .into_iter()
            .map(|t| (t.name, t.kind))
            .collect::<Vec<_>>()
    };
    apply(&mut c, "hidden", true, &[b]).unwrap();
    assert_eq!(
        hidden(&c, b),
        [("Hidden".to_string(), Some("hidden".to_string()))]
    );
    let (idx, _) = store::index_since(&c, 0, 100, 0).unwrap();
    let sent = idx.iter().find(|e| e.id == b).unwrap();
    assert_eq!(
        sent.tags
            .iter()
            .map(|t| t.kind.as_deref())
            .collect::<Vec<_>>(),
        [Some("hidden")]
    );
    // A whole folder, also what comes in later; never by rule.
    add_rule(
        &mut c,
        "Hidden",
        true,
        &TagMatch {
            dir: "Private".into(),
            ..TagMatch::default()
        },
    )
    .unwrap();
    let n = add(&c, "Private/new.jpg");
    for id in [a, n] {
        assert_eq!(
            hidden(&c, id),
            [("Hidden".to_string(), Some("hidden".to_string()))]
        );
    }
    assert!(
        add_rule(
            &mut c,
            "Hidden",
            false,
            &TagMatch {
                ext: Some("jpg".into()),
                ..TagMatch::default()
            }
        )
        .is_err()
    );
    assert!(list(&c).unwrap().is_empty(), "not a tag to pick");
    assert!(delete_tag(&mut c, "Hidden").is_err());
    // Shown again: off by hand.
    apply(&mut c, "Hidden", false, &[b]).unwrap();
    assert!(hidden(&c, b).is_empty());
}

#[test]
fn a_folder_goes_to_the_trash_whole() {
    let mut c = conn();
    let a = add(&c, "Old/a.jpg");
    let b = add(&c, "Old/deep/b.jpg");
    let x = add(&c, "Other/x.jpg");
    let trash = t(bring_core::api::TRASH_TAG, TagVia::Folder);
    let r = add_rule(
        &mut c,
        bring_core::api::TRASH_TAG,
        true,
        &TagMatch {
            dir: "Old".into(),
            ..TagMatch::default()
        },
    )
    .unwrap();
    assert_eq!(r.changed, 2);
    assert_eq!(tags(&c, a).as_slice(), std::slice::from_ref(&trash));
    assert_eq!(
        of_file(&c, b).unwrap()[0].kind.as_deref(),
        Some(bring_core::api::TAG_KIND_TRASH)
    );
    assert!(tags(&c, x).is_empty());
    // What comes into it later is in the Trash too.
    let n = add(&c, "Old/new.jpg");
    assert_eq!(tags(&c, n), [trash]);
    assert!(list(&c).unwrap().is_empty(), "still not a tag to pick");
    // Two folders in the Trash: each counts its own files.
    let o = add_rule(
        &mut c,
        bring_core::api::TRASH_TAG,
        true,
        &TagMatch {
            dir: "Other".into(),
            ..TagMatch::default()
        },
    )
    .unwrap();
    let counts: Vec<(String, u64)> = rules(&c)
        .unwrap()
        .into_iter()
        .map(|r| (r.matches.dir, r.files))
        .collect();
    assert_eq!(counts, [("Old".to_string(), 3), ("Other".to_string(), 1)]);
    delete_rule(&mut c, o.rule.unwrap()).unwrap();
    // Restoring the folder brings all of it back.
    delete_rule(&mut c, r.rule.unwrap()).unwrap();
    for id in [a, b, n] {
        assert!(tags(&c, id).is_empty());
    }
}

#[test]
fn settings_default_on_and_switch() {
    let c = conn();
    let s = store::settings(&c).unwrap();
    assert!(s.show_tags && s.show_trash);
    let s = store::set_settings(
        &c,
        &bring_core::api::RingSettingsUpdate {
            show_tags: Some(false),
            show_trash: None,
        },
    )
    .unwrap();
    assert!(!s.show_tags && s.show_trash);
}

#[test]
fn migration_makes_an_old_trash_tag_the_trash() {
    let mut c = rusqlite::Connection::open_in_memory().unwrap();
    c.pragma_update(None, "user_version", 0u32).unwrap();
    for sql in [
        include_str!("../../../bring-core/src/db/ring/0001_init.sql"),
        include_str!("../../../bring-core/src/db/ring/0002_source.sql"),
        include_str!("../../../bring-core/src/db/ring/0003_added.sql"),
        include_str!("../../../bring-core/src/db/ring/0004_libraries.sql"),
        include_str!("../../../bring-core/src/db/ring/0005_library_mounts.sql"),
        include_str!("../../../bring-core/src/db/ring/0006_tags.sql"),
        include_str!("../../../bring-core/src/db/ring/0007_tag_colors.sql"),
    ] {
        c.execute_batch(sql).unwrap();
    }
    c.pragma_update(None, "user_version", 7u32).unwrap();
    // A device of a Ring without the Trash gave a file the tag "trash".
    c.execute_batch(
        "INSERT INTO files (path, folder, size, mtime_ns, seq) VALUES ('a.jpg', '', 1, 1, 1);
         INSERT INTO tags (name, created_at) VALUES ('trash', 1);
         INSERT INTO file_tags (file_id, tag_id, via) VALUES (1, 1, 'user');
         UPDATE meta SET value = 2 WHERE key = 'next_seq';",
    )
    .unwrap();
    db::migrate(&mut c, Role::Ring).unwrap();
    let (n, name, kind): (i64, String, String) = c
        .query_row(
            "SELECT count(*), max(name), max(kind) FROM tags WHERE kind = 'trash'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((n, name.as_str(), kind.as_str()), (1, "Trash", "trash"));
    assert_eq!(of_file(&c, 1).unwrap()[0].kind.as_deref(), Some("trash"));
    assert!(seq(&c, 1) >= 2, "re-sent to the Moons");
}
