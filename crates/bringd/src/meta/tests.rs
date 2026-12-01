//! Metadata jobs on generated files: pictures with Exif written here,
//! audio and video made with ffmpeg (skipped when it is missing).

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;

use bring_core::RelPath;
use exif::experimental::Writer;
use exif::{Field, In, Rational, Tag, Value};

use super::*;
use crate::store::{self, DiskStat};

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    data: PathBuf,
    db: Db,
    meta: Meta,
}

fn has_ffmpeg() -> bool {
    Command::new("ffprobe").arg("-version").output().is_ok()
        && Command::new("ffmpeg").arg("-version").output().is_ok()
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ring");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let db = Db::open(&data.join("ring.db")).unwrap();
    let thumbs = ThumbStore::new(data.join("thumbs"), "ffmpeg".into()).unwrap();
    let meta = Meta::open(
        &data.join("meta"),
        &data.join("ring.db"),
        root.clone(),
        Path::new("ffmpeg"),
        thumbs,
        db.clone(),
    )
    .unwrap();
    Env {
        _tmp: tmp,
        root,
        data,
        db,
        meta,
    }
}

impl Env {
    /// Writes a file into the Ring folder and indexes it; returns its id.
    fn put(&self, rel: &str, bytes: &[u8]) -> i64 {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        self.index(rel)
    }

    fn index(&self, rel: &str) -> i64 {
        let stat = DiskStat::of(&std::fs::symlink_metadata(self.root.join(rel)).unwrap());
        let rp = RelPath::new(rel).unwrap();
        let c = self.db.lock();
        store::upsert_scanned(&c, &rp, stat).unwrap();
        store::file_by_path(&c, &rp).unwrap().unwrap().id
    }

    /// Runs every metadata job until none has work.
    fn drain(&self) {
        loop {
            let mut any = false;
            for job in &self.meta.jobs {
                while let Some(item) = job.next() {
                    any = true;
                    if let Err(e) = job.run(&item) {
                        job.failed(&item, &e.to_string());
                    }
                    job.release(&item);
                }
            }
            if !any {
                return;
            }
        }
    }

    fn status(&self, kind: Kind, id: i64) -> Option<String> {
        self.meta
            .job(kind)
            .conn()
            .query_row("SELECT status FROM m.items WHERE file_id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()
            .unwrap()
    }

    fn values(&self, kind: Kind, id: i64) -> HashMap<String, String> {
        let v = self.meta.job(kind).values_of(id).unwrap().unwrap();
        v.values
            .into_iter()
            .chain(v.extras)
            .map(|n| (n.name, n.value))
            .collect()
    }

    fn schema(&self, id: i64) -> SchemaView {
        self.meta
            .schemas()
            .unwrap()
            .schemas
            .into_iter()
            .find(|s| s.id == id)
            .unwrap()
    }

    fn schema_of(&self, kind: Kind, id: i64) -> i64 {
        self.meta
            .job(kind)
            .values_of(id)
            .unwrap()
            .unwrap()
            .schema_id
            .unwrap()
    }

    /// Accepts a schema with its suggestions, plus `extra` fields as is.
    fn accept(&self, id: i64, extra: &[&str]) -> usize {
        let s = self.schema(id);
        let fields = s
            .fields
            .iter()
            .map(|f| FieldChoice {
                name: f.name.clone(),
                target: if extra.contains(&f.name.as_str()) {
                    Some(EXTRA.into())
                } else {
                    f.target.clone()
                },
            })
            .collect();
        self.meta
            .decide(id, &Decision { name: None, fields })
            .unwrap()
    }
}

fn ascii(tag: Tag, s: &str) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![s.as_bytes().to_vec()]),
    }
}

fn short(tag: Tag, n: u16) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Short(vec![n]),
    }
}

fn rational(tag: Tag, v: &[(u32, u32)]) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Rational(
            v.iter()
                .map(|&(num, denom)| Rational { num, denom })
                .collect(),
        ),
    }
}

/// A small JPEG carrying `fields` as Exif.
fn jpeg(fields: &[Field]) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(16, 12, image::Rgb([200, 100, 50]));
    let mut plain = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut plain), image::ImageFormat::Jpeg)
        .unwrap();
    if fields.is_empty() {
        return plain;
    }
    let mut w = Writer::new();
    for f in fields {
        w.push_field(f);
    }
    let mut tiff = Cursor::new(Vec::new());
    w.write(&mut tiff, true).unwrap();
    let tiff = tiff.into_inner();
    let mut out = plain[..2].to_vec();
    out.extend([0xFF, 0xE1]);
    out.extend(((tiff.len() + 8) as u16).to_be_bytes());
    out.extend(b"Exif\0\0");
    out.extend(&tiff);
    out.extend(&plain[2..]);
    out
}

/// Fields a camera of `make`/`model` writes; `more` adds its own.
fn camera(make: &str, model: &str, when: &str, more: &[Field]) -> Vec<Field> {
    let mut f = vec![
        ascii(Tag::Make, make),
        ascii(Tag::Model, model),
        ascii(Tag::DateTimeOriginal, when),
        ascii(Tag::DateTime, when),
        short(Tag::Orientation, 1),
        rational(Tag::XResolution, &[(72, 1)]),
        rational(Tag::YResolution, &[(72, 1)]),
        short(Tag::ResolutionUnit, 2),
        rational(Tag::ExposureTime, &[(1, 125)]),
        rational(Tag::FNumber, &[(28, 10)]),
        short(Tag::PhotographicSensitivity, 200),
        rational(Tag::FocalLength, &[(54, 10)]),
    ];
    f.extend(more.iter().cloned());
    f
}

fn gps(lat: (u32, u32, u32), north: bool, lon: (u32, u32, u32), east: bool) -> Vec<Field> {
    vec![
        Field {
            tag: Tag::GPSLatitudeRef,
            ifd_num: In::PRIMARY,
            value: Value::Ascii(vec![if north { b"N".to_vec() } else { b"S".to_vec() }]),
        },
        rational(Tag::GPSLatitude, &[(lat.0, 1), (lat.1, 1), (lat.2, 1)]),
        Field {
            tag: Tag::GPSLongitudeRef,
            ifd_num: In::PRIMARY,
            value: Value::Ascii(vec![if east { b"E".to_vec() } else { b"W".to_vec() }]),
        },
        rational(Tag::GPSLongitude, &[(lon.0, 1), (lon.1, 1), (lon.2, 1)]),
    ]
}

#[test]
fn a_new_camera_waits_for_a_decision_then_is_indexed() {
    let e = env();
    let mut fields = camera("Panasonic", "DC-GH7", "2025:06:01 10:20:30", &[]);
    fields.extend(gps((52, 13, 47), true, (21, 0, 42), true));
    let a = e.put("DCIM/a.jpg", &jpeg(&fields));
    e.drain();
    assert_eq!(e.status(Kind::Image, a).as_deref(), Some("waiting"));
    let sid = e.schema_of(Kind::Image, a);
    let s = e.schema(sid);
    assert_eq!(s.state, "new");
    assert_eq!(s.name.as_deref(), Some("Panasonic DC-GH7"));
    assert_eq!((s.files, s.waiting), (1, 1));
    let target = |n: &str| {
        s.fields
            .iter()
            .find(|f| f.name == n)
            .unwrap()
            .target
            .clone()
    };
    assert_eq!(target("DateTimeOriginal").as_deref(), Some("taken_at"));
    assert_eq!(target("Model").as_deref(), Some("model"));
    assert_eq!(target(extract::GPS_FIELD).as_deref(), Some("gps"));
    assert_eq!(target("XResolution"), None);
    assert_eq!(e.meta.new_schemas().unwrap(), 1);

    // Accepted with Orientation kept as is.
    assert_eq!(e.accept(sid, &["Orientation"]), 1);
    e.drain();
    assert_eq!(e.status(Kind::Image, a).as_deref(), Some("done"));
    let v = e.values(Kind::Image, a);
    assert_eq!(v["taken_at"], "2025-06-01 10:20:30");
    assert_eq!(v["make"], "Panasonic");
    assert_eq!(v["model"], "DC-GH7");
    assert_eq!(v["iso"], "200");
    assert_eq!(v["fnumber"], "2.8");
    assert_eq!(v["focal_mm"], "5.4");
    assert_eq!(v["exposure"], "1/125 s");
    assert!(
        (v["lat"].parse::<f64>().unwrap() - 52.229722).abs() < 1e-4,
        "{v:?}"
    );
    assert!((v["lon"].parse::<f64>().unwrap() - 21.011667).abs() < 1e-4);
    assert_eq!(v["Orientation"], "row 0 at top and column 0 at left");
    assert_eq!(e.meta.new_schemas().unwrap(), 0);
}

#[test]
fn the_same_camera_matches_another_one_makes_a_new_schema() {
    let e = env();
    let a = e.put(
        "a.jpg",
        &jpeg(&camera("Sony", "ILCE-7M4", "2024:01:02 03:04:05", &[])),
    );
    e.drain();
    let sid = e.schema_of(Kind::Image, a);
    e.accept(sid, &[]);
    e.drain();

    // The same camera with the flash on: one more field, so a new schema,
    // shown as very like the first. Joined, its file is indexed with the
    // first's choices; the new field waits undecided.
    let flash = short(Tag::Flash, 1);
    let b = e.put(
        "b.jpg",
        &jpeg(&camera("Sony", "ILCE-7M4", "2024:01:02 03:04:06", &[flash])),
    );
    // With a position: more fields, another new schema.
    let c = e.put(
        "c.jpg",
        &jpeg(
            &[
                camera("Sony", "ILCE-7M4", "2024:01:02 03:04:07", &[]),
                gps((1, 2, 3), false, (4, 5, 6), false),
            ]
            .concat(),
        ),
    );
    e.drain();
    assert_eq!(e.status(Kind::Image, b).as_deref(), Some("waiting"));
    let (sb, sc) = (e.schema_of(Kind::Image, b), e.schema_of(Kind::Image, c));
    assert!(sb != sid && sc != sid && sb != sc);
    let close = e.schema(sb).closest.unwrap();
    assert_eq!((close.id, close.active, close.very_like), (sid, true, true));
    assert_eq!(close.all, close.shared + 1);
    assert_eq!(e.schema(sc).closest.unwrap().id, sid);
    assert_eq!(e.meta.new_schemas().unwrap(), 2);
    assert_eq!(e.meta.merge(sb, sid).unwrap(), 1);
    assert_eq!(e.meta.merge(sc, sid).unwrap(), 1);
    e.drain();
    assert_eq!(e.status(Kind::Image, b).as_deref(), Some("done"));
    assert_eq!(e.schema_of(Kind::Image, b), sid);
    assert_eq!(e.schema_of(Kind::Image, c), sid);
    // The position came in as a new field: not indexed until it is chosen.
    assert!(!e.values(Kind::Image, c).contains_key("lat"));
    let s = e.schema(sid);
    let fl = s.fields.iter().find(|f| f.name == "Flash").unwrap();
    assert!(!fl.decided && fl.target.is_none());
    let pos = s
        .fields
        .iter()
        .find(|f| f.name == extract::GPS_FIELD)
        .unwrap();
    assert_eq!(
        (pos.decided, pos.target.as_deref(), pos.suggested),
        (false, None, Some("gps"))
    );
    let choices = s
        .fields
        .iter()
        .map(|f| FieldChoice {
            name: f.name.clone(),
            target: if f.name == extract::GPS_FIELD {
                Some("gps".into())
            } else {
                f.target.clone()
            },
        })
        .collect();
    assert_eq!(
        e.meta
            .decide(
                sid,
                &Decision {
                    name: None,
                    fields: choices
                }
            )
            .unwrap(),
        3
    );
    e.drain();
    let v = e.values(Kind::Image, c);
    assert!(v["lat"].starts_with("-1.03"), "{v:?}");
    let s = e.schema(sid);
    assert_eq!(s.sets, 3);
    // The next picture with the flash on is this schema at once.
    let b2 = e.put(
        "b2.jpg",
        &jpeg(&camera(
            "Sony",
            "ILCE-7M4",
            "2024:01:02 03:04:09",
            &[short(Tag::Flash, 0)],
        )),
    );
    e.drain();
    assert_eq!(e.status(Kind::Image, b2).as_deref(), Some("done"));

    // A phone with many fields of its own.
    let phone: Vec<Field> = vec![
        ascii(Tag::Make, "samsung"),
        ascii(Tag::Model, "SM-S918B"),
        ascii(Tag::DateTimeOriginal, "2025:11:30 22:00:00"),
        ascii(Tag::Software, "S918BXXU"),
        short(Tag::WhiteBalance, 0),
        short(Tag::MeteringMode, 2),
        short(Tag::ExposureProgram, 2),
        short(Tag::SceneCaptureType, 0),
        short(Tag::ColorSpace, 1),
        rational(Tag::DigitalZoomRatio, &[(1, 1)]),
        rational(Tag::MaxApertureValue, &[(153, 100)]),
        short(Tag::ExposureMode, 0),
        ascii(Tag::ImageUniqueID, "X1"),
    ];
    let d = e.put("d.jpg", &jpeg(&phone));
    e.drain();
    let sid2 = e.schema_of(Kind::Image, d);
    assert_ne!(sid2, sid);
    assert!(!e.schema(sid2).closest.unwrap().very_like);
    assert_eq!(e.status(Kind::Image, d).as_deref(), Some("waiting"));
    assert_eq!(e.schema(sid2).name.as_deref(), Some("samsung SM-S918B"));

    // Merged into the first: its file is indexed with the first's choices.
    assert_eq!(e.meta.merge(sid2, sid).unwrap(), 1);
    e.drain();
    assert_eq!(e.schema_of(Kind::Image, d), sid);
    assert_eq!(e.status(Kind::Image, d).as_deref(), Some("done"));
    assert_eq!(e.values(Kind::Image, d)["model"], "SM-S918B");
    assert_eq!(e.schema(sid).sets, 4);
    // A picture like the phone's now matches the merged schema at once.
    let e2 = e.put("e.jpg", &jpeg(&phone));
    e.drain();
    assert_eq!(e.status(Kind::Image, e2).as_deref(), Some("done"));

    // A field added later: the schema's files are read again.
    let mut s = e.schema(sid);
    s.fields
        .iter_mut()
        .find(|f| f.name == "Flash")
        .unwrap()
        .target = Some(EXTRA.into());
    let n = e
        .meta
        .decide(
            sid,
            &Decision {
                name: Some("Sony A7 IV".into()),
                fields: s
                    .fields
                    .iter()
                    .map(|f| FieldChoice {
                        name: f.name.clone(),
                        target: f.target.clone(),
                    })
                    .collect(),
            },
        )
        .unwrap();
    assert_eq!(n, 6);
    e.drain();
    assert!(e.values(Kind::Image, b)["Flash"].starts_with("fired"));
    assert_eq!(e.schema(sid).name.as_deref(), Some("Sony A7 IV"));
}

#[test]
fn damaged_and_bare_files_are_recorded_and_left_behind() {
    let e = env();
    // Exif header with nonsense after it.
    // Exif cut short: an IFD of 5 entries and nothing after it.
    let mut broken = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x12];
    broken.extend(b"Exif\0\0MM\0*\0\0\0\x08\x00\x05");
    let bad = e.put("bad.jpg", &broken);
    // A PNG without Exif; a "jpeg" that is text.
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::new(4, 4))
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let bare = e.put("bare.png", &png);
    let text = e.put("text.jpg", b"not a picture at all");
    let good = e.put(
        "good.jpg",
        &jpeg(&camera("Canon", "EOS R6", "2023:03:03 03:03:03", &[])),
    );
    e.drain();
    let st = |id| e.status(Kind::Image, id).unwrap();
    assert_eq!(st(bad), "error", "{:?}", e.meta.job(Kind::Image).errors(10));
    assert_eq!(st(bare), "none");
    assert_eq!(st(text), "none");
    assert_eq!(st(good), "waiting");
    let job = e.meta.job(Kind::Image);
    let errs = job.errors(10);
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].label, "bad.jpg");
    assert!(!errs[0].message.is_empty());
    let c = job.counts();
    assert_eq!((c.errors, c.waiting, c.done, c.pending), (1, 1, 2, 0));

    // Fixed on disk: the changed row makes it pending again.
    e.put(
        "bad.jpg",
        &jpeg(&camera("Canon", "EOS R6", "2023:03:03 03:03:04", &[])),
    );
    e.drain();
    assert_eq!(st(bad), "waiting");
    // Retrying errors puts them back.
    e.meta
        .job(Kind::Image)
        .set_status(text, "error", Some("x"))
        .unwrap();
    assert_eq!(e.meta.job(Kind::Image).retry_errors(), 1);
    e.drain();
    assert_eq!(st(text), "none");
}

#[test]
fn deleted_files_lose_their_metadata_and_rebuild_starts_over() {
    let e = env();
    let a = e.put(
        "a.jpg",
        &jpeg(&camera("Nikon", "Z 8", "2022:02:02 02:02:02", &[])),
    );
    let b = e.put(
        "b.jpg",
        &jpeg(&camera("Nikon", "Z 8", "2022:02:02 02:02:03", &[])),
    );
    e.drain();
    let sid = e.schema_of(Kind::Image, a);
    e.accept(sid, &[]);
    e.drain();
    store::tombstone(&e.db.lock(), &RelPath::new("a.jpg").unwrap()).unwrap();
    e.drain();
    assert_eq!(e.status(Kind::Image, a), None);
    assert_eq!(e.status(Kind::Image, b).as_deref(), Some("done"));

    assert!(e.meta.rebuild("meta-image").unwrap());
    assert_eq!(e.status(Kind::Image, b), None);
    e.drain();
    // The decision survives: indexed again at once.
    assert_eq!(e.status(Kind::Image, b).as_deref(), Some("done"));
    assert!(e.data.join("meta/image.db").exists());
    assert!(!e.meta.rebuild("hash").unwrap());

    // Forgetting the schema: its files make a new one.
    e.meta.forget(sid).unwrap();
    e.drain();
    assert_eq!(e.status(Kind::Image, b).as_deref(), Some("waiting"));
    assert_ne!(e.schema_of(Kind::Image, b), sid, "ids are not reused");
}

#[test]
fn a_file_shows_what_is_indexed_and_all_it_says() {
    let e = env();
    let a = e.put(
        "a.jpg",
        &jpeg(&camera("Fujifilm", "X-T5", "2021:01:01 01:01:01", &[])),
    );
    e.drain();
    let fm = e.meta.file(&e.root, a).unwrap().unwrap();
    assert_eq!(fm.kind, Some(Kind::Image));
    assert_eq!(fm.indexed.as_ref().unwrap().status, "waiting");
    assert_eq!(fm.schema_name.as_deref(), Some("Fujifilm X-T5"));
    assert!(
        fm.all
            .iter()
            .any(|n| n.name == "Model" && n.value == "X-T5"),
        "{:?}",
        fm.all
    );
    let txt = e.put("notes.txt", b"hello");
    let fm = e.meta.file(&e.root, txt).unwrap().unwrap();
    assert_eq!(fm.kind, None);
    assert!(e.meta.file(&e.root, 9999).unwrap().is_none());
}

#[test]
fn raw_files_with_their_own_magic_are_read() {
    // A TIFF with Exif, given RW2's magic.
    let mut w = Writer::new();
    let f = camera("Panasonic", "DC-GH7", "2025:01:01 00:00:00", &[]);
    for x in &f {
        w.push_field(x);
    }
    let mut tiff = Cursor::new(Vec::new());
    w.write(&mut tiff, true).unwrap();
    let mut raw = tiff.into_inner();
    raw[2] = 0x55;
    raw[3] = 0;
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("P100.RW2");
    std::fs::write(&p, &raw).unwrap();
    let ex = extract::image(&p).unwrap();
    assert!(
        ex.fields
            .iter()
            .any(|(n, v)| n == "Model" && v.contains("DC-GH7")),
        "{:?}",
        ex.fields
    );
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn audio_tags_and_cover_video_tags_and_facts() {
    if !has_ffmpeg() {
        eprintln!("ffmpeg missing; skipped");
        return;
    }
    let e = env();
    let dir = e.root.join("Music");
    std::fs::create_dir_all(&dir).unwrap();
    let cover = e.data.join("cover.jpg");
    std::fs::write(&cover, jpeg(&[])).unwrap();
    let song = dir.join("song.mp3");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=2",
        "-i",
        cover.to_str().unwrap(),
        "-map",
        "0:a",
        "-map",
        "1:v",
        "-c:v",
        "copy",
        "-id3v2_version",
        "3",
        "-metadata:s:v",
        "title=Album cover",
        "-metadata:s:v",
        "comment=Cover (front)",
        "-metadata",
        "title=Test Song",
        "-metadata",
        "artist=The Testers",
        "-metadata",
        "album=Generated",
        "-metadata",
        "track=3/12",
        "-metadata",
        "date=2004",
        "-metadata",
        "genre=Noise",
        song.to_str().unwrap(),
    ]);
    let plain = dir.join("plain.mp3");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=220:duration=1",
        "-metadata",
        "title=Plain",
        "-metadata",
        "artist=The Testers",
        "-metadata",
        "album=Generated",
        "-metadata",
        "track=4",
        "-metadata",
        "date=2004",
        "-metadata",
        "genre=Noise",
        plain.to_str().unwrap(),
    ]);
    let clip = e.root.join("clip.mp4");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=160x120:rate=25:duration=1",
        "-c:v",
        "mpeg4",
        "-movflags",
        "use_metadata_tags",
        "-metadata",
        "creation_time=2020-02-02T10:11:12.000000Z",
        "-metadata",
        "location=+52.2297+021.0122/",
        "-metadata",
        "recompressed_by=hipo-tools 3",
        clip.to_str().unwrap(),
    ]);
    std::fs::write(dir.join("broken.mp3"), b"ID3\x03\0\0\0\0\0\x0aNOTREALLY").unwrap();
    let song_id = e.index("Music/song.mp3");
    let plain_id = e.index("Music/plain.mp3");
    let broken_id = e.index("Music/broken.mp3");
    let clip_id = e.index("clip.mp4");
    e.drain();

    // The cover became the thumbnail right away.
    let row = store::file_by_id(&e.db.lock(), song_id).unwrap().unwrap();
    assert!(row.thumb.is_some());
    let row = store::file_by_id(&e.db.lock(), plain_id).unwrap().unwrap();
    assert!(row.thumb.is_none());
    assert_eq!(e.status(Kind::Audio, broken_id).as_deref(), Some("error"));

    // Both songs (one has no cover tags) are one schema.
    let sid = e.schema_of(Kind::Audio, song_id);
    assert_eq!(e.schema_of(Kind::Audio, plain_id), sid);
    // Duration is known before the decision.
    let d: i64 = e.values(Kind::Audio, song_id)["duration_ms"]
        .parse()
        .unwrap();
    assert!((1900..2200).contains(&d), "{d}");
    e.accept(sid, &[]);
    let vid = e.schema_of(Kind::Video, clip_id);
    let vs = e.schema(vid);
    assert!(
        vs.fields.iter().any(|f| f.name == "recompressed_by"),
        "{:?}",
        vs.fields.iter().map(|f| &f.name).collect::<Vec<_>>()
    );
    e.accept(vid, &["recompressed_by"]);
    e.drain();

    let v = e.values(Kind::Audio, song_id);
    assert_eq!(v["title"], "Test Song");
    assert_eq!(v["artist"], "The Testers");
    assert_eq!(v["track"], "3");
    assert_eq!(v["year"], "2004");
    assert_eq!(v["codec"], "mp3");
    let v = e.values(Kind::Video, clip_id);
    assert_eq!(v["taken_at"], "2020-02-02 10:11:12");
    assert_eq!(v["width"], "160");
    assert_eq!(v["fps"], "25");
    assert_eq!(v["recompressed_by"], "hipo-tools 3");
    assert!(v["lat"].starts_with("52.22"), "{v:?}");
}

#[test]
fn webp_with_exif_prefix_in_its_chunk_is_read() {
    let mut w = Writer::new();
    let f = camera("Google", "Pixel 8", "2025:01:01 00:00:00", &[]);
    for x in &f {
        w.push_field(x);
    }
    let mut tiff = Cursor::new(Vec::new());
    w.write(&mut tiff, true).unwrap();
    let mut chunk = b"Exif\0\0".to_vec();
    chunk.extend(tiff.into_inner());
    let mut body = b"WEBP".to_vec();
    body.extend(b"EXIF");
    body.extend((chunk.len() as u32).to_le_bytes());
    body.extend(&chunk);
    if chunk.len() % 2 == 1 {
        body.push(0);
    }
    let mut webp = b"RIFF".to_vec();
    webp.extend((body.len() as u32).to_le_bytes());
    webp.extend(body);
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("image-6-1.webp");
    std::fs::write(&p, &webp).unwrap();
    let ex = extract::image(&p).unwrap();
    assert!(
        ex.fields
            .iter()
            .any(|(n, v)| n == "Model" && v.contains("Pixel 8")),
        "{:?}",
        ex.fields
    );
}

#[test]
fn typescript_named_like_a_video_has_nothing_to_read() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("prompts.ts");
    std::fs::write(&p, "export const prompts = [\"a\", \"b\"];\n").unwrap();
    // No ffprobe is run: the missing binary would be an error.
    let r = extract::media(Path::new("/nonexistent/ffprobe"), &p);
    assert!(matches!(r, Err(extract::ExtractError::Nothing)), "{r:?}");
}

#[test]
fn an_ignored_schema_is_not_asked_about_and_comes_back() {
    let e = env();
    e.put(
        "DCIM/a.jpg",
        &jpeg(&camera("Sony", "A7", "2025:01:01 00:00:00", &[])),
    );
    e.drain();
    assert_eq!(e.meta.new_schemas().unwrap(), 1);
    let sid = e.meta.schemas().unwrap().schemas[0].id;
    let job = e.meta.job(Kind::Image);
    assert_eq!((job.counts().waiting, job.counts().ignored), (1, 0));
    assert_eq!(e.meta.ignore(&[sid], true).unwrap(), 1);
    assert_eq!(e.meta.new_schemas().unwrap(), 0);
    // Its files are not counted as waiting for a decision any more.
    assert_eq!((job.counts().waiting, job.counts().ignored), (0, 1));
    assert!(e.meta.schemas().unwrap().schemas[0].ignored);
    assert_eq!(e.meta.ignore(&[sid], false).unwrap(), 1);
    assert_eq!(e.meta.new_schemas().unwrap(), 1);
}

#[test]
fn calendar_day_and_points_count_live_shown_files() {
    let e = env();
    let mut fields = camera("Panasonic", "DC-GH7", "2025:06:01 10:20:30", &[]);
    fields.extend(gps((52, 13, 47), true, (21, 0, 42), true));
    let a = e.put("DCIM/a.jpg", &jpeg(&fields));
    let mut later = camera("Panasonic", "DC-GH7", "2025:06:01 18:00:00", &[]);
    later.extend(gps((50, 3, 41), true, (19, 56, 18), true));
    let b = e.put("DCIM/b.jpg", &jpeg(&later));
    let mut other = camera("Panasonic", "DC-GH7", "2025:06:02 08:00:00", &[]);
    other.extend(gps((54, 21, 8), true, (18, 38, 47), true));
    let trashed = e.put("DCIM/c.jpg", &jpeg(&other));
    e.drain();
    e.accept(e.schema_of(Kind::Image, a), &[]);
    e.drain();
    {
        let c = e.db.lock();
        c.execute(
            "INSERT INTO file_tags (file_id, tag_id, via) SELECT ?1, id, 'user' FROM tags WHERE kind = 'trash'",
            [trashed],
        )
        .unwrap();
    }
    let cal = e.meta.calendar().unwrap();
    assert_eq!(cal.days, vec![("2025-06-01".to_owned(), 2, 0, 0)]);
    assert_eq!(
        e.meta.taken_on("2025-06-01", None, 0, 10).unwrap(),
        vec![a, b]
    );
    assert_eq!(e.meta.taken_on("2025-06-01", None, 1, 10).unwrap(), vec![b]);
    assert_eq!(e.meta.taken_on("2025-06-01", None, 0, 1).unwrap(), vec![a]);
    assert_eq!(
        e.meta
            .taken_on("2025-06-01", Some(Kind::Video), 0, 10)
            .unwrap(),
        Vec::<i64>::new()
    );
    let p = e.meta.points().unwrap();
    let mut ids = p.ids.clone();
    ids.sort();
    assert_eq!(ids, vec![a, b]);
    let i = p.ids.iter().position(|&x| x == a).unwrap();
    assert!(
        (p.lat[i] - 52.22972).abs() < 1e-4 && (p.lon[i] - 21.01167).abs() < 1e-4,
        "{p:?}"
    );
    // 2025-06-01 10:20:30 as written, counted as UTC.
    assert_eq!(p.t[i], Some(1_748_773_230));
}

#[test]
fn indexed_fields_go_to_the_moons_with_a_new_seq() {
    let e = env();
    let a = e.put(
        "DCIM/a.jpg",
        &jpeg(&camera("Panasonic", "DC-GH7", "2025:06:01 10:20:30", &[])),
    );
    let sent = |id: i64| -> Option<serde_json::Value> {
        let (entries, _) = crate::store::index_since(&e.db.lock(), 0, 1000, 0).unwrap();
        entries
            .into_iter()
            .find(|x| x.id == id)
            .and_then(|x| x.meta)
            .map(serde_json::Value::Object)
    };
    let seq = |id: i64| -> i64 {
        e.db.lock()
            .query_row("SELECT seq FROM files WHERE id = ?1", [id], |r| r.get(0))
            .unwrap()
    };
    e.drain();
    // Waiting for its schema: nothing picked yet, and a picture has no
    // stream facts.
    assert_eq!(sent(a), None);
    let sid = e.schema_of(Kind::Image, a);
    let before = seq(a);
    e.accept(sid, &["Orientation"]);
    e.drain();
    let m = sent(a).unwrap();
    assert_eq!(m["make"], "Panasonic");
    assert_eq!(m["model"], "DC-GH7");
    assert_eq!(m["iso"], 200);
    assert_eq!(m["fnumber"], 2.8);
    assert_eq!(m["taken_at"], "2025-06-01 10:20:30");
    assert_eq!(m["Orientation"], "row 0 at top and column 0 at left");
    assert!(m.get("lat").is_none());
    assert!(seq(a) > before);

    // Read again with the same values: no new seq.
    let now = seq(a);
    e.meta.job(Kind::Image).requeue_schema(sid).unwrap();
    e.drain();
    assert_eq!(seq(a), now);

    // Sent once for files read before: the fill puts it back, then is done.
    e.db.lock().execute("DELETE FROM file_meta", []).unwrap();
    e.meta.job(Kind::Image).send_all().unwrap();
    assert_eq!(sent(a).unwrap()["make"], "Panasonic");
    e.db.lock().execute("DELETE FROM file_meta", []).unwrap();
    e.meta.job(Kind::Image).send_all().unwrap();
    assert_eq!(sent(a), None);
}
