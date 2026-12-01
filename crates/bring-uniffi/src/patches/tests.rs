use std::path::Path;

use bring_core::db::{Role, open_in_memory};
use rusqlite::params;

use super::*;
use crate::store::WatchedFolder;
use crate::sync::scan_with_patches;

fn db() -> Connection {
    let c = open_in_memory(Role::Moon).unwrap();
    c.execute(
        "INSERT INTO rings (id, ring_id, name, lan_url, tls_cert_sha256, device_uuid, device_slug)
         VALUES (1, x'0102030405060708090a0b0c0d0e0f10', 'Primary', 'https://10.0.0.1:7443',
                 zeroblob(32), x'11111111111111111111111111111111', 'phone')",
        [],
    )
    .unwrap();
    c
}

fn folder(dir: &Path) -> WatchedFolder {
    WatchedFolder {
        id: 1,
        ring_id: "0102030405060708090a0b0c0d0e0f10".into(),
        local_dir: dir.to_str().unwrap().into(),
        ring_folder: "s23u/Shots".into(),
        enabled: true,
    }
}

fn patch_xml(target: &str) -> String {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:bring=\"{}\" bring:mode=\"patch\" bring:target=\"{target}\" \
bring:createdBy=\"io.github.hipotures.subdicta\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">opis</rdf:li></rdf:Alt></dc:description>\
</rdf:Description></rdf:RDF></x:xmpmeta>",
        patch::BRING_NS
    )
}

fn entry_paths(c: &Connection) -> Vec<String> {
    let mut st = c
        .prepare("SELECT ring_path FROM entries ORDER BY ring_path")
        .unwrap();
    st.query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn scan_keeps_patches_out_of_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    fs::write(d.join("a.jpg"), b"jpeg").unwrap();
    fs::write(d.join("a.jpg.xmp"), patch_xml("a.jpg")).unwrap();
    // A darktable sidecar is an ordinary file.
    fs::write(
        d.join("b.jpg.xmp"),
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>",
    )
    .unwrap();
    // The bring namespace, but named for another file: broken, left alone.
    fs::write(d.join("c.jpg.xmp"), patch_xml("a.jpg")).unwrap();
    let mut c = db();
    // A Moon before patches uploaded the patch as a file.
    c.execute(
        "INSERT INTO entries (ring_id, ring_path, local_path, remote_file_id, size, mtime_ns, state)
         VALUES (1, 's23u/Shots/a.jpg.xmp', ?1, 9, 1, 1, 'synced')",
        [d.join("a.jpg.xmp").to_str().unwrap()],
    )
    .unwrap();

    let (report, found) = scan_with_patches(&mut c, 1, &[folder(d)]).unwrap();
    assert_eq!(report.new_files, 2);
    assert_eq!(
        entry_paths(&c),
        vec!["s23u/Shots/a.jpg", "s23u/Shots/b.jpg.xmp"]
    );
    assert_eq!(found.broken, 1);
    assert_eq!(found.found.len(), 1);
    let p = &found.found[0];
    assert_eq!(p.target_ring_path, "s23u/Shots/a.jpg");
    assert_eq!(p.target_local, d.join("a.jpg").to_str().unwrap());
    assert_eq!(p.patch.fields[0].value.as_deref(), Some("opis"));

    // Waits while the target is not on the Ring yet...
    assert!(matches!(next(&c, 1, p).unwrap(), Next::Wait));
    // ...is sent once it is (also after offload: no local file).
    c.execute(
        "UPDATE entries SET state = 'remote-only', local_path = NULL, remote_file_id = 42
         WHERE ring_path = 's23u/Shots/a.jpg'",
        [],
    )
    .unwrap();
    assert!(matches!(next(&c, 1, p).unwrap(), Next::Send(42)));
    // A target the Ring dropped (held here, never uploaded again) is an orphan.
    c.execute(
        "UPDATE entries SET state = 'local-only', suppressed = 1, remote_file_id = NULL,
           local_path = ?1 WHERE ring_path = 's23u/Shots/a.jpg'",
        params![p.target_local],
    )
    .unwrap();
    assert!(matches!(next(&c, 1, p).unwrap(), Next::Orphan));
}

#[test]
fn a_patch_whose_target_is_gone_is_an_orphan_and_unchanged_ones_go() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    fs::write(d.join("gone.jpg.xmp"), patch_xml("gone.jpg")).unwrap();
    let mut c = db();
    let (_, found) = scan_with_patches(&mut c, 1, &[folder(d)]).unwrap();
    let p = &found.found[0];
    assert!(matches!(next(&c, 1, p).unwrap(), Next::Orphan));
    // Touched since the scan: kept for the next round.
    let mut changed = p.clone();
    changed.stat.size += 1;
    assert!(!remove_if_unchanged(&changed));
    assert!(remove_if_unchanged(p));
    assert!(!d.join("gone.jpg.xmp").exists());
}
