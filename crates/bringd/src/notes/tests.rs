use super::*;
use crate::store::{self, DiskStat};
use bring_core::RelPath;
use bring_core::db::Role;

fn conn() -> Connection {
    let c = db::open_in_memory(Role::Ring).unwrap();
    for (id, slug) in [(1, "s23u"), (2, "s20fe")] {
        c.execute(
            "INSERT INTO devices (id, device_uuid, name, slug, token_hash, created_at)
             VALUES (?1, randomblob(16), ?2, ?2, randomblob(32), 0)",
            params![id, slug],
        )
        .unwrap();
    }
    c
}

fn add(c: &Connection, path: &str, origin: Option<i64>) -> i64 {
    let p = RelPath::new(path).unwrap();
    store::upsert_scanned(
        c,
        &p,
        DiskStat {
            size: 1,
            mtime_ns: 1,
        },
    )
    .unwrap();
    let id = store::file_by_path(c, &p).unwrap().unwrap().id;
    c.execute(
        "UPDATE files SET origin_device_id = ?1 WHERE id = ?2",
        params![origin, id],
    )
    .unwrap();
    id
}

fn f(name: &str, value: Option<&str>) -> PatchField {
    PatchField {
        name: name.into(),
        value: value.map(Into::into),
    }
}

fn seq(c: &Connection, id: i64) -> i64 {
    store::file_by_id(c, id).unwrap().unwrap().seq
}

#[test]
fn sets_replaces_and_clears_notes_and_tags_subjects() {
    let mut c = conn();
    let id = add(&c, "s23u/DCIM/Screenshots/a.jpg", Some(1));
    let before = seq(&c, id);
    let r = apply(
        &mut c,
        id,
        Some(1),
        Some("subdicta"),
        &[
            f("description", Some(" opis ")),
            f("subject", Some("morze")),
        ],
    )
    .unwrap();
    assert_eq!((r.applied, r.tagged), (1, 1));
    assert!(seq(&c, id) > before, "a patched file gets a new seq");
    assert_eq!(
        of_file(&c, id).unwrap(),
        vec![("description".into(), "opis".into())]
    );
    assert!(
        crate::tags::of_file(&c, id)
            .unwrap()
            .iter()
            .any(|t| t.name == "morze")
    );

    apply(
        &mut c,
        id,
        Some(1),
        None,
        &[f("description", Some("nowy")), f("title", Some("T"))],
    )
    .unwrap();
    assert_eq!(
        of_file(&c, id).unwrap(),
        vec![
            ("description".into(), "nowy".into()),
            ("title".into(), "T".into())
        ]
    );
    apply(&mut c, id, Some(1), None, &[f("description", None)]).unwrap();
    assert_eq!(of_file(&c, id).unwrap(), vec![("title".into(), "T".into())]);

    // The index carries them.
    let (entries, _) = store::index_since(&c, 0, 100, 1).unwrap();
    let e = entries.iter().find(|e| e.id == id).unwrap();
    assert_eq!(
        (e.description.as_deref(), e.title.as_deref()),
        (None, Some("T"))
    );

    let n: i64 = c
        .query_row(
            "SELECT count(*) FROM meta_patches WHERE outcome = 'applied'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 3);
}

#[test]
fn refuses_other_devices_missing_files_and_bad_fields() {
    let mut c = conn();
    let id = add(&c, "s23u/a.jpg", Some(1));
    assert!(matches!(
        apply(&mut c, id, Some(2), None, &[f("description", Some("x"))]),
        Err(NoteError::NotYours)
    ));
    assert!(matches!(
        apply(&mut c, 999, Some(1), None, &[f("description", Some("x"))]),
        Err(NoteError::NotFound)
    ));
    assert!(matches!(
        apply(&mut c, id, Some(1), None, &[f("make", Some("x"))]),
        Err(NoteError::Invalid(_))
    ));
    assert!(of_file(&c, id).unwrap().is_empty());
    let n: i64 = c
        .query_row(
            "SELECT count(*) FROM meta_patches WHERE outcome <> 'applied'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 3, "turned-down patches are recorded too");
}

#[test]
fn sweep_applies_patch_files_already_on_the_ring() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let c = conn();
    std::fs::create_dir_all(root.join("s23u/Shots")).unwrap();
    let target = add(&c, "s23u/Shots/a.jpg", Some(1));
    let xmp = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:bring=\"{}\" bring:mode=\"patch\" bring:target=\"a.jpg\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">opis</rdf:li></rdf:Alt></dc:description>\
</rdf:Description></rdf:RDF></x:xmpmeta>",
        patch::BRING_NS
    );
    std::fs::write(root.join("s23u/Shots/a.jpg.xmp"), &xmp).unwrap();
    let pid = add(&c, "s23u/Shots/a.jpg.xmp", Some(1));
    // A darktable sidecar stays.
    std::fs::write(
        root.join("s23u/Shots/b.jpg.xmp"),
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>",
    )
    .unwrap();
    let other = add(&c, "s23u/Shots/b.jpg.xmp", Some(1));
    let db = Db::from_conn(c);

    assert_eq!(sweep(root, &db), 1);
    let c = db.lock();
    assert_eq!(
        of_file(&c, target).unwrap(),
        vec![("description".into(), "opis".into())]
    );
    assert!(!root.join("s23u/Shots/a.jpg.xmp").exists());
    assert!(store::file_by_id(&c, pid).unwrap().unwrap().deleted);
    assert!(root.join("s23u/Shots/b.jpg.xmp").exists());
    assert!(!store::file_by_id(&c, other).unwrap().unwrap().deleted);
}
