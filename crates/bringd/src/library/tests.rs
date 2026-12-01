use super::*;
use bring_core::db::Role;
use std::fs;

/// The library's folder: `<home>/photos`.
struct LibDir(tempfile::TempDir, PathBuf);

impl LibDir {
    fn path(&self) -> &Path {
        &self.1
    }
    fn home(&self) -> &Path {
        self.0.path()
    }
}

struct T {
    db: Db,
    ring: tempfile::TempDir,
    lib: LibDir,
    /// What the scans handed to the hasher.
    handed: std::sync::Mutex<Vec<String>>,
    thumbs: Option<ThumbStore>,
}

fn setup() -> T {
    T {
        db: Db::from_conn(db::open_in_memory(Role::Ring).unwrap()),
        ring: tempfile::tempdir().unwrap(),
        lib: {
            let home = tempfile::tempdir().unwrap();
            let dir = home.path().join("photos");
            fs::create_dir(&dir).unwrap();
            LibDir(home, dir)
        },
        handed: Default::default(),
        thumbs: None,
    }
}

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

impl T {
    /// Attaches the library into the folder of "desk" (this computer).
    fn add(&self) -> LibraryInfo {
        if devices::find(&self.db.lock(), "desk").unwrap().is_none() {
            self.device("desk");
        }
        self.attach(Some("Photos"), self.lib.path()).unwrap()
    }

    fn attach(&self, name: Option<&str>, root: &Path) -> Result<LibraryInfo, LibraryErr> {
        add(
            &self.db.lock(),
            name,
            root.to_str().unwrap(),
            self.ring.path(),
            &Place {
                to: None,
                host: Some("Desk"),
                home: Some(self.lib.home()),
            },
        )
    }

    /// Runs every queued job to the end, like the thread does.
    fn run(&self) {
        loop {
            let job = next_job(&self.db.lock()).unwrap();
            match job {
                Some(Job::Scan(l)) => {
                    let send = |p: RelPath| self.handed.lock().unwrap().push(p.as_str().to_owned());
                    scan(
                        &self.db,
                        &l,
                        &Handoff {
                            send: &send,
                            thumbs: None,
                        },
                        None,
                    )
                    .unwrap();
                }
                Some(Job::Drop(id)) => drop_rows(&self.db, id, self.thumbs.as_ref(), None).unwrap(),
                None => return,
            }
        }
    }

    /// Like `run`, but in the shortest slices: every file ends one.
    fn run_sliced(&self) -> usize {
        let mut slices = 0;
        loop {
            let job = next_job(&self.db.lock()).unwrap();
            slices += 1;
            match job {
                Some(Job::Scan(l)) => {
                    let send = |p: RelPath| self.handed.lock().unwrap().push(p.as_str().to_owned());
                    let hand = Handoff {
                        send: &send,
                        thumbs: None,
                    };
                    scan(&self.db, &l, &hand, Some(Instant::now())).unwrap();
                }
                Some(Job::Drop(id)) => drop_rows(&self.db, id, None, Some(Instant::now())).unwrap(),
                None => return slices,
            }
            assert!(slices < 1000, "slices do not get anywhere");
        }
    }

    fn info(&self) -> LibraryInfo {
        list(&self.db.lock()).unwrap().remove(0)
    }

    /// Live paths of the library, in order.
    fn live(&self) -> Vec<String> {
        self.db
            .lock()
            .prepare(
                "SELECT path FROM files WHERE library_id IS NOT NULL AND deleted = 0 ORDER BY path",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn seq_of(&self, path: &str) -> i64 {
        self.db
            .lock()
            .query_row("SELECT seq FROM files WHERE path = ?1", [path], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn device(&self, name: &str) -> i64 {
        let mut uuid = [0u8; 16];
        uuid[..name.len().min(16)].copy_from_slice(&name.as_bytes()[..name.len().min(16)]);
        devices::register(&self.db.lock(), uuid, name, 1)
            .unwrap()
            .0
            .id
    }
}

#[test]
fn scan_indexes_in_place_and_finishes() {
    let t = setup();
    write(t.lib.path(), "2020/a.jpg", "aa");
    write(t.lib.path(), "2020/sub/b.jpg", "bbb");
    write(t.lib.path(), "2020-x/c.mp4", "c");
    write(t.lib.path(), "top.txt", "t");
    let i = t.add();
    assert_eq!((i.name.as_str(), i.state.as_str()), ("photos", "scanning"));
    assert_eq!(i.ring_path, "desk/photos");
    t.run();
    assert_eq!(
        t.live(),
        [
            "desk/photos/2020-x/c.mp4",
            "desk/photos/2020/a.jpg",
            "desk/photos/2020/sub/b.jpg",
            "desk/photos/top.txt",
        ]
    );
    let i = t.info();
    assert_eq!(i.state, "done");
    assert_eq!((i.files, i.bytes, i.added, i.dirs), (4, 7, 4, 3));
    assert!(i.scan_finished_at.is_some());
    // No hashing, no "added" time, and the mime from the name.
    let (hash, added, mime): (Option<String>, i64, String) =
        t.db.lock()
            .query_row(
                "SELECT blake3, added_at, mime FROM files WHERE path = 'desk/photos/2020/a.jpg'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
    assert_eq!((hash, added, mime.as_str()), (None, 0, "image/jpeg"));
    // The library's folder is where its files are read from.
    let row = store::file_by_id(&t.db.lock(), 1).unwrap().unwrap();
    let disk = disk_path(&t.db.lock(), t.ring.path(), &row)
        .unwrap()
        .unwrap();
    assert!(disk.starts_with(t.lib.path().canonicalize().unwrap()));
    assert!(disk.is_file());
}

#[test]
fn rescan_adds_changes_and_tombstones() {
    let t = setup();
    write(t.lib.path(), "a.jpg", "a");
    write(t.lib.path(), "d/b.jpg", "b");
    write(t.lib.path(), "d/c.jpg", "c");
    t.add();
    t.run();
    let seq_a = t.seq_of("desk/photos/a.jpg");
    fs::remove_file(t.lib.path().join("d/b.jpg")).unwrap();
    write(t.lib.path(), "d/c.jpg", "changed");
    write(t.lib.path(), "e.jpg", "e");
    rescan(&t.db.lock(), "photos").unwrap();
    t.run();
    assert_eq!(
        t.live(),
        [
            "desk/photos/a.jpg",
            "desk/photos/d/c.jpg",
            "desk/photos/e.jpg"
        ]
    );
    let i = t.info();
    assert_eq!((i.added, i.changed, i.removed, i.files), (1, 1, 1, 3));
    // Unchanged rows keep their seq: the Moons fetch nothing for them.
    assert_eq!(t.seq_of("desk/photos/a.jpg"), seq_a);
    // A file that comes back is live again.
    write(t.lib.path(), "d/b.jpg", "b");
    rescan(&t.db.lock(), "photos").unwrap();
    t.run();
    assert_eq!(t.live().len(), 4);
    assert_eq!(t.info().added, 1);
}

#[test]
fn a_stopped_scan_goes_on_from_its_cursor() {
    let t = setup();
    for n in 0..30 {
        write(t.lib.path(), &format!("d{}/f{n:02}.jpg", n % 3), "x");
    }
    t.add();
    // As if the daemon stopped after d0/: rows and counters up to there
    // are saved, the cursor points at its last file.
    let lib = match next_job(&t.db.lock()).unwrap() {
        Some(Job::Scan(l)) => l,
        _ => panic!(),
    };
    {
        let send = |_: RelPath| {};
        let hand = Handoff {
            send: &send,
            thumbs: None,
        };
        let mut s = Scan {
            db: &t.db,
            hand: &hand,
            to_hand: Vec::new(),
            lib: &lib,
            prefix: lib.prefix.clone(),
            end: "desk/photos0".into(),
            resume: None,
            rows: VecDeque::new(),
            rows_after: lib.prefix.clone(),
            rows_done: false,
            ops: Vec::new(),
            delta: Delta::default(),
            seen: 0,
            last_rel: None,
            last_flush: Instant::now(),
            stale: false,
            until: None,
            yielded: false,
            looked: 0,
        };
        s.delta.dirs += 1;
        s.walk_dir(&lib.root.join("d0"), "d0").unwrap();
        s.flush().unwrap();
    }
    let i = t.info();
    assert_eq!((i.files, i.state.as_str()), (10, "scanning"));
    let cursor: String =
        t.db.lock()
            .query_row("SELECT scan_cursor FROM libraries", [], |r| r.get(0))
            .unwrap();
    assert_eq!(cursor, "d0/f27.jpg");
    let first = t.seq_of("desk/photos/d0/f00.jpg");
    t.run();
    let i = t.info();
    assert_eq!(
        (i.files, i.added, i.removed, i.state.as_str()),
        (30, 30, 0, "done")
    );
    assert_eq!(t.live().len(), 30);
    // d0 was not walked again.
    assert_eq!(t.seq_of("desk/photos/d0/f00.jpg"), first);
}

#[test]
fn an_empty_or_missing_folder_does_not_wipe_the_library() {
    let t = setup();
    write(t.lib.path(), "a.jpg", "a");
    t.add();
    t.run();
    fs::remove_file(t.lib.path().join("a.jpg")).unwrap();
    rescan(&t.db.lock(), "photos").unwrap();
    t.run();
    let i = t.info();
    assert_eq!(i.state, "failed");
    assert!(
        i.last_error.unwrap().contains("not mounted"),
        "{:?}",
        t.info()
    );
    assert_eq!(t.live().len(), 1);
}

#[cfg(unix)]
#[test]
fn an_unreadable_folder_is_an_error_not_a_deletion() {
    use std::os::unix::fs::PermissionsExt;
    let t = setup();
    write(t.lib.path(), "ok/a.jpg", "a");
    write(t.lib.path(), "locked/b.jpg", "b");
    t.add();
    t.run();
    let locked = t.lib.path().join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&locked).is_ok() {
        // Running as root: permissions do not stop it.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    rescan(&t.db.lock(), "photos").unwrap();
    t.run();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(t.live().len(), 2);
    let i = t.info();
    assert_eq!((i.state.as_str(), i.errors, i.removed), ("done", 1, 0));
    let errs = errors(&t.db.lock(), "photos").unwrap();
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].path, "locked");
}

#[test]
fn every_device_gets_the_files_inside_the_computers_folder() {
    let t = setup();
    let phone = t.device("phone");
    write(t.lib.path(), "a.jpg", "a");
    let i = t.add();
    assert_eq!(i.ring_path, "desk/photos");
    t.run();
    let c = t.db.lock();
    let got: Vec<String> = store::index_since(&c, 0, 100, phone)
        .unwrap()
        .0
        .into_iter()
        .map(|e| e.path.to_string())
        .collect();
    assert_eq!(got, ["desk/photos/a.jpg"]);
    let folder: String = c
        .query_row(
            "SELECT folder FROM files WHERE path = 'desk/photos/a.jpg'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(folder, "desk");
    // The Ring folder's scanner leaves it alone, though desk/ is on its disk.
    fs::create_dir_all(t.ring.path().join("desk")).unwrap();
    drop(c);
    crate::scanner::reconcile(t.ring.path(), &t.db, Some(&RelPath::new("desk").unwrap())).unwrap();
    crate::scanner::reconcile(t.ring.path(), &t.db, None).unwrap();
    assert_eq!(t.live(), ["desk/photos/a.jpg"]);
    // Nobody uploads into it, and the device is not renamed under it.
    let c = t.db.lock();
    assert_eq!(
        mounted_at(&c, "desk/photos/b.jpg").unwrap().as_deref(),
        Some("photos")
    );
    assert_eq!(
        mounted_at(&c, "desk/photos").unwrap().as_deref(),
        Some("photos")
    );
    assert_eq!(mounted_at(&c, "desk/photos2/b.jpg").unwrap(), None);
    assert_eq!(on_device(&c, "desk").unwrap().as_deref(), Some("photos"));
    assert_eq!(on_device(&c, "phone").unwrap(), None);
}

#[test]
fn attaching_where_a_moon_uploads_from_or_to_is_refused() {
    let t = setup();
    let desk = t.device("desk");
    let lib = t.lib.path().to_str().unwrap().to_owned();
    let folder = |local: &str, ring: &str| DeviceFolder {
        local_dir: local.into(),
        ring_folder: ring.into(),
    };
    for (local, ring) in [
        // The same folder, one inside it, one around it.
        (lib.clone(), "desk/up".to_owned()),
        (format!("{lib}/2020"), "desk/up".to_owned()),
        (
            t.lib.home().to_str().unwrap().to_owned(),
            "desk/up".to_owned(),
        ),
        // Its files would land where the library goes, or around it.
        ("/elsewhere".to_owned(), "desk/photos".to_owned()),
        ("/elsewhere".to_owned(), "desk".to_owned()),
        ("/elsewhere".to_owned(), "desk/photos/sub".to_owned()),
    ] {
        set_device_folders(&mut t.db.lock(), desk, &[folder(&local, &ring)]).unwrap();
        let e = t.attach(None, t.lib.path()).unwrap_err().to_string();
        assert!(e.contains("overlaps"), "{local} -> {ring}: {e}");
    }
    // Next to it is fine.
    set_device_folders(
        &mut t.db.lock(),
        desk,
        &[folder(&format!("{lib}-2"), "desk/photos-2")],
    )
    .unwrap();
    assert_eq!(
        t.attach(None, t.lib.path()).unwrap().ring_path,
        "desk/photos"
    );
}

#[test]
fn attaching_over_the_rings_own_files_is_refused() {
    let t = setup();
    t.device("desk");
    // On the Ring's disk.
    fs::create_dir_all(t.ring.path().join("desk/photos")).unwrap();
    assert!(
        t.attach(None, t.lib.path())
            .unwrap_err()
            .to_string()
            .contains("exists")
    );
    fs::remove_dir(t.ring.path().join("desk/photos")).unwrap();
    // In the index.
    let c = t.db.lock();
    let seq = db::next_seq(&c).unwrap();
    c.execute(
        "INSERT INTO files (path, folder, size, mtime_ns, seq) VALUES ('desk/photos/x.jpg', 'desk', 1, 1, ?1)",
        [seq],
    )
    .unwrap();
    drop(c);
    assert!(
        t.attach(None, t.lib.path())
            .unwrap_err()
            .to_string()
            .contains("has files")
    );
    // Without a device named like this computer, it asks where.
    let c = t.db.lock();
    let e = add(
        &c,
        None,
        t.lib.path().to_str().unwrap(),
        t.ring.path(),
        &Place {
            to: None,
            host: Some("other"),
            home: None,
        },
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("--to"), "{e}");
    // Outside home: by the folder's name, into the chosen device's folder.
    c.execute("DELETE FROM files", []).unwrap();
    let i = add(
        &c,
        None,
        t.lib.path().to_str().unwrap(),
        t.ring.path(),
        &Place {
            to: Some("desk"),
            host: None,
            home: Some(Path::new("/nonexistent")),
        },
    )
    .unwrap();
    assert_eq!(i.ring_path, "desk/photos");
}

#[test]
fn remove_tombstones_and_names_are_checked() {
    let t = setup();
    write(t.lib.path(), "a.jpg", "a");
    t.add();
    t.run();
    let c = t.db.lock();
    // Same name, overlapping folders, the Ring folder, a relative path.
    let lib = t.lib.path().to_str().unwrap();
    let p = |to| Place {
        to,
        host: Some("desk"),
        home: None,
    };
    assert!(add(&c, Some("photos"), "/", t.ring.path(), &p(None)).is_err());
    assert!(add(&c, Some("other"), lib, t.ring.path(), &p(None)).is_err());
    assert!(
        add(
            &c,
            Some("x"),
            t.ring.path().to_str().unwrap(),
            t.ring.path(),
            &p(None)
        )
        .is_err()
    );
    assert!(add(&c, Some("x"), "rel/dir", t.ring.path(), &p(None)).is_err());
    assert!(add(&c, Some("x"), "/tmp", t.ring.path(), &p(Some("nobody"))).is_err());
    remove(&c, "photos").unwrap();
    // Not attached again until it is cleared.
    assert!(add(&c, Some("photos"), lib, t.ring.path(), &p(None)).is_err());
    drop(c);
    t.run();
    assert!(t.live().is_empty());
    assert!(list(&t.db.lock()).unwrap().is_empty());
    // The folder itself is untouched.
    assert!(t.lib.path().join("a.jpg").is_file());
    // Attached again: the rows come back.
    t.add();
    t.run();
    assert_eq!(t.live(), ["desk/photos/a.jpg"]);
}

#[test]
fn detach_clears_rows_previews_thumbnails_and_the_library() {
    let mut t = setup();
    let store_dir = tempfile::tempdir().unwrap();
    let store = ThumbStore::new(store_dir.path().join("thumbs"), "ffmpeg".into()).unwrap();
    t.thumbs = Some(store.clone());
    write(t.lib.path(), "a.jpg", "a");
    write(t.lib.path(), "b.jpg", "b");
    write(t.ring.path(), "x.jpg", "x");
    t.device("phone");
    t.add();
    t.run();
    let c = t.db.lock();
    // a.jpg has its own thumbnail, b.jpg shares one with a Ring file.
    let own = [1u8; 32];
    let shared = [2u8; 32];
    c.execute(
        "UPDATE files SET thumb_blake3 = ?1 WHERE path = 'desk/photos/a.jpg'",
        [&own[..]],
    )
    .unwrap();
    c.execute(
        "UPDATE files SET thumb_blake3 = ?1 WHERE path = 'desk/photos/b.jpg'",
        [&shared[..]],
    )
    .unwrap();
    let seq = db::next_seq(&c).unwrap();
    c.execute(
        "INSERT INTO files (path, folder, size, mtime_ns, thumb_blake3, seq) VALUES ('phone/x.jpg', 'phone', 1, 1, ?1, ?2)",
        params![&shared[..], seq],
    )
    .unwrap();
    let rows: Vec<(i64, u64, i64)> = c
        .prepare("SELECT id, size, mtime_ns FROM files WHERE library_id IS NOT NULL")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let previews: Vec<PathBuf> = rows
        .iter()
        .map(|&(id, size, mtime_ns)| {
            let p = store_dir.path().join("previews").join(format!(
                "{}.jpg",
                thumbs::preview_key(id, &DiskStat { size, mtime_ns })
            ));
            fs::write(&p, "p").unwrap();
            p
        })
        .collect();
    for h in [own, shared] {
        fs::write(store.path_of(&bring_core::Blake3Hash(h)), "t").unwrap();
    }
    let before = db::next_seq(&c).unwrap();
    remove(&c, "photos").unwrap();
    drop(c);
    t.run();
    let c = t.db.lock();
    // Tombstones (newer than before, so devices drop the files), tied to no
    // library; the library, its device list and errors are gone.
    let (n, tied, newer): (i64, i64, i64) = c
        .query_row(
            "SELECT COUNT(*), COUNT(library_id), SUM(seq > ?1) FROM files WHERE path LIKE 'desk/photos/%' AND deleted = 1",
            [before],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((n, tied, newer), (2, 0, 2));
    for table in ["libraries", "library_devices", "library_errors"] {
        let n: i64 = c
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    // Previews gone; the own thumbnail gone, the shared one kept.
    assert!(previews.iter().all(|p| !p.exists()));
    assert!(!store.path_of(&bring_core::Blake3Hash(own)).exists());
    assert!(store.path_of(&bring_core::Blake3Hash(shared)).exists());
    // The folder is untouched.
    assert!(t.lib.path().join("a.jpg").is_file() && t.lib.path().join("b.jpg").is_file());
}

#[test]
fn scan_hands_files_to_the_hasher_until_they_are_done() {
    let t = setup();
    write(t.lib.path(), "a.jpg", "a");
    write(t.lib.path(), "b.jpg", "b");
    write(t.lib.path(), "notes.txt", "n");
    t.add();
    t.run();
    let taken = |t: &T| std::mem::take(&mut *t.handed.lock().unwrap());
    // Everything new goes to the hasher (hash; thumbnail and preview where
    // the type has them), once its row is in the index.
    assert_eq!(
        taken(&t),
        [
            "desk/photos/a.jpg",
            "desk/photos/b.jpg",
            "desk/photos/notes.txt"
        ]
    );
    // The hasher did a.jpg and notes.txt; b.jpg is still missing its thumbnail.
    let c = t.db.lock();
    c.execute("UPDATE files SET blake3 = x'0101010101010101010101010101010101010101010101010101010101010101', thumb_blake3 = x'0101010101010101010101010101010101010101010101010101010101010101' WHERE path = 'desk/photos/a.jpg'", []).unwrap();
    c.execute("UPDATE files SET blake3 = x'0202020202020202020202020202020202020202020202020202020202020202' WHERE path IN ('desk/photos/b.jpg', 'desk/photos/notes.txt')", []).unwrap();
    drop(c);
    rescan(&t.db.lock(), "photos").unwrap();
    t.run();
    assert_eq!(taken(&t), ["desk/photos/b.jpg"], "only what is unfinished");
    // A changed file goes again.
    std::thread::sleep(Duration::from_millis(20));
    write(t.lib.path(), "a.jpg", "changed");
    rescan(&t.db.lock(), "photos").unwrap();
    t.run();
    assert_eq!(taken(&t), ["desk/photos/a.jpg", "desk/photos/b.jpg"]);
}

#[test]
fn a_scan_in_slices_ends_like_one_in_one_go() {
    let t = setup();
    for n in 0..30 {
        write(t.lib.path(), &format!("d{}/e/f{n:02}.jpg", n % 3), "x");
    }
    t.add();
    assert!(t.run_sliced() > 30);
    let i = t.info();
    assert_eq!(
        (i.files, i.added, i.dirs, i.state.as_str()),
        (30, 30, 6, "done")
    );
    assert_eq!(t.live().len(), 30);

    fs::remove_file(t.lib.path().join("d1/e/f04.jpg")).unwrap();
    write(t.lib.path(), "d2/new.jpg", "y");
    rescan(&t.db.lock(), "photos").unwrap();
    t.run_sliced();
    let i = t.info();
    assert_eq!(
        (i.files, i.added, i.removed, i.dirs, i.state.as_str()),
        (30, 1, 1, 6, "done")
    );
    assert_eq!(t.live().len(), 30);
}

#[test]
fn the_job_scans_in_the_scheduler_and_stops_when_paused() {
    use crate::jobs::{JobSettingsUpdate, SettingsUpdate};
    let t = setup();
    for n in 0..20 {
        write(t.lib.path(), &format!("d{}/f{n:02}.jpg", n % 2), "x");
    }
    let store_dir = tempfile::tempdir().unwrap();
    let thumbs = ThumbStore::new(store_dir.path().join("thumbs"), "ffmpeg".into()).unwrap();
    let hashq = crate::hasher::new(t.ring.path().to_owned(), t.db.clone(), thumbs.clone());
    let libs = Libraries::new(t.db.clone(), hashq.clone(), thumbs);
    let jobs = Jobs::new(t.db.clone(), vec![libs.job(), hashq.job()]);
    hashq.attach(&jobs);
    libs.attach(&jobs);
    let pause = |p: bool| {
        jobs.update(&SettingsUpdate {
            slots: None,
            jobs: [(
                "library".to_owned(),
                JobSettingsUpdate {
                    workers: None,
                    paused: Some(p),
                },
            )]
            .into(),
        })
    };
    pause(true);
    jobs.start();
    t.add();
    libs.wake();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(t.info().state, "scanning");
    let v = pause(false);
    assert_eq!(v.jobs[0].id, "library");
    assert_eq!(v.jobs[0].counts.pending, 1);
    let deadline = Instant::now() + Duration::from_secs(10);
    while t.info().state != "done" {
        assert!(Instant::now() < deadline, "the scan did not end");
        std::thread::sleep(Duration::from_millis(20));
    }
    let v = jobs.view();
    let lib = &v.jobs[0];
    assert_eq!((lib.counts.done, lib.counts.pending), (20, 0));
    assert_eq!(lib.per_minute, 20);
    jobs.stop();
}
