//! Previews a JPEG already carries, so a thumbnail does not need the whole
//! photo decoded.
//!
//! Cameras and phones store smaller copies next to the photo: the EXIF
//! thumbnail (IFD1, usually 160×120) and, in the MPF block (CIPA DC-007),
//! a "large thumbnail" (Sony: 1616×1080 in a 60 MP, 50 MB file). Decoding a
//! 0.5 MB preview read from the end of the file instead of 60 MP is tens of
//! times faster and reads a hundredth of the bytes.
//!
//! Only the start of the file (the APP segments) and the chosen preview are
//! read. A preview is used only when it is big enough for a thumbnail and has
//! the photo's proportions: an editor that did not update it, or a camera
//! that letterboxes 16:9 into a 4:3 thumbnail, falls back to decoding.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use image::codecs::jpeg::JpegDecoder;
use image::{DynamicImage, ImageDecoder};

/// How much of the file start is searched for APP segments. EXIF is at most
/// 64 KiB; MPF follows it.
const HEAD: usize = 256 * 1024;
/// Previews bigger than this are not worth it (decode the photo instead).
const MAX_PREVIEW: u32 = 8 * 1024 * 1024;
/// Allowed difference between the preview's and the photo's aspect ratios.
const ASPECT_SLACK: f64 = 0.02;

/// What the head of a JPEG says about it.
#[derive(Debug, Default, PartialEq)]
struct Head {
    /// The photo's own size, from its SOF segment.
    size: Option<(u32, u32)>,
    /// EXIF orientation (1 when absent).
    orientation: u16,
    /// Embedded JPEG previews: (absolute offset, length).
    previews: Vec<(u64, u32)>,
}

/// The largest embedded preview of a JPEG, for showing it on a screen: its
/// bytes, and the photo's size and orientation.
#[derive(Debug)]
pub struct Largest {
    pub bytes: Vec<u8>,
    pub size: (u32, u32),
    pub photo: (u32, u32),
    pub orientation: u16,
}

/// The largest embedded preview with the photo's proportions (up to thin
/// bars) whose longest side is at least `min_side`.
pub fn largest(file: &Path, min_side: u32) -> Option<Largest> {
    let mut f = File::open(file).ok()?;
    let mut head = Vec::with_capacity(HEAD);
    (&mut f).take(HEAD as u64).read_to_end(&mut head).ok()?;
    let info = parse_head(&head)?;
    let photo = info.size?;
    let mut best: Option<Largest> = None;
    for &(off, len) in &info.previews {
        if len > MAX_PREVIEW {
            continue;
        }
        let Ok(bytes) = read_at(&mut f, off, len) else {
            continue;
        };
        let Ok(dec) = JpegDecoder::new(io::Cursor::new(&bytes)) else {
            continue;
        };
        let size = dec.dimensions();
        if size.0.max(size.1) < min_side || !same_aspect(size, photo) {
            continue;
        }
        let px = |s: (u32, u32)| u64::from(s.0) * u64::from(s.1);
        if best.as_ref().is_none_or(|b| px(size) > px(b.size)) {
            best = Some(Largest {
                bytes,
                size,
                photo,
                orientation: info.orientation,
            });
        }
    }
    best
}

/// The part of a `size` preview that shows a `photo`-shaped picture: the
/// preview less the bars a camera adds when the proportions differ a little
/// (Sony: 1616×1080 for a 3:2 photo has a 1–2 px bar). `None` when it is
/// all picture.
pub fn picture_area((w, h): (u32, u32), (pw, ph): (u32, u32)) -> Option<(u32, u32, u32, u32)> {
    let (w64, h64, pw64, ph64) = (u64::from(w), u64::from(h), u64::from(pw), u64::from(ph));
    if w64 * ph64 > h64 * pw64 {
        // Wider than the photo: bars left and right.
        let cw = ((h64 * pw64 + ph64 / 2) / ph64) as u32;
        (cw < w).then(|| ((w - cw) / 2, 0, cw, h))
    } else {
        let ch = ((w64 * ph64 + pw64 / 2) / pw64) as u32;
        (ch < h).then(|| (0, (h - ch) / 2, w, ch))
    }
}

/// The smallest embedded preview whose longest side is at least `min_side`,
/// decoded, without bars and turned upright; `None` when there is none that
/// fits.
pub fn embedded(file: &Path, min_side: u32) -> Option<DynamicImage> {
    let mut f = File::open(file).ok()?;
    let mut head = Vec::with_capacity(HEAD);
    (&mut f).take(HEAD as u64).read_to_end(&mut head).ok()?;
    let info = parse_head(&head)?;
    let (pw, ph) = info.size?;
    let mut candidates = Vec::new();
    for &(off, len) in &info.previews {
        if len > MAX_PREVIEW {
            continue;
        }
        let Ok(bytes) = read_at(&mut f, off, len) else {
            continue;
        };
        let Ok(dec) = JpegDecoder::new(io::Cursor::new(&bytes)) else {
            continue;
        };
        let (w, h) = dec.dimensions();
        if w.max(h) < min_side || !same_aspect((w, h), (pw, ph)) {
            continue;
        }
        candidates.push((u64::from(w) * u64::from(h), bytes));
    }
    candidates.sort_by_key(|(px, _)| *px);
    let (_, bytes) = candidates.into_iter().next()?;
    let mut img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok()?;
    if let Some((x, y, w, h)) = picture_area((img.width(), img.height()), (pw, ph)) {
        img = img.crop_imm(x, y, w, h);
    }
    if let Some(o) = image::metadata::Orientation::from_exif(info.orientation as u8) {
        img.apply_orientation(o);
    }
    Some(img)
}

fn read_at(f: &mut File, off: u64, len: u32) -> io::Result<Vec<u8>> {
    f.seek(SeekFrom::Start(off))?;
    let mut buf = vec![0; len as usize];
    f.read_exact(&mut buf)?;
    if buf.len() < 2 || buf[..2] != [0xFF, 0xD8] {
        return Err(io::Error::other("not a JPEG"));
    }
    Ok(buf)
}

fn same_aspect((w, h): (u32, u32), (pw, ph): (u32, u32)) -> bool {
    if w == 0 || h == 0 || pw == 0 || ph == 0 {
        return false;
    }
    let a = f64::from(w) / f64::from(h);
    let b = f64::from(pw) / f64::from(ph);
    (a / b - 1.0).abs() <= ASPECT_SLACK
}

/// Walks the segments before the image data.
fn parse_head(b: &[u8]) -> Option<Head> {
    if b.len() < 4 || b[..2] != [0xFF, 0xD8] {
        return None;
    }
    let mut head = Head {
        orientation: 1,
        ..Head::default()
    };
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return Some(head); // lost sync: keep what was found
        }
        let marker = b[i + 1];
        if marker == 0xFF {
            i += 1; // fill byte
            continue;
        }
        if marker == 0xDA || marker == 0xD9 {
            break; // image data starts
        }
        let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
        if len < 2 {
            break;
        }
        let start = i + 4;
        let end = (i + 2 + len).min(b.len());
        let seg = &b[start..end];
        match marker {
            // SOF0..SOF15 except DHT (C4), JPG (C8), DAC (CC).
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                if seg.len() >= 5 {
                    let h = u32::from(u16::from_be_bytes([seg[1], seg[2]]));
                    let w = u32::from(u16::from_be_bytes([seg[3], seg[4]]));
                    head.size.get_or_insert((w, h));
                }
            }
            0xE1 if seg.starts_with(b"Exif\0\0") => {
                exif(&seg[6..], (start + 6) as u64, &mut head);
            }
            0xE2 if seg.starts_with(b"MPF\0") => {
                mpf(&seg[4..], (start + 4) as u64, &mut head);
            }
            _ => {}
        }
        i += 2 + len;
    }
    Some(head)
}

/// One IFD entry: tag, type, count, and where its value (or the offset of
/// it) sits.
type Entry = (u16, u16, u32, usize);

/// A TIFF block (EXIF or MPF): byte order plus bounds-checked reads.
struct Tiff<'a> {
    b: &'a [u8],
    le: bool,
}

impl<'a> Tiff<'a> {
    fn new(b: &'a [u8]) -> Option<Self> {
        let le = match b.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        Some(Self { b, le })
    }
    fn u16(&self, at: usize) -> Option<u16> {
        let s: [u8; 2] = self.b.get(at..at + 2)?.try_into().ok()?;
        Some(if self.le {
            u16::from_le_bytes(s)
        } else {
            u16::from_be_bytes(s)
        })
    }
    fn u32(&self, at: usize) -> Option<u32> {
        let s: [u8; 4] = self.b.get(at..at + 4)?.try_into().ok()?;
        Some(if self.le {
            u32::from_le_bytes(s)
        } else {
            u32::from_be_bytes(s)
        })
    }
    /// Entries of the IFD at `at`: (tag, type, count, value-or-offset
    /// position), and the offset of the next IFD.
    fn ifd(&self, at: usize) -> Option<(Vec<Entry>, u32)> {
        let n = usize::from(self.u16(at)?);
        let mut out = Vec::with_capacity(n);
        for k in 0..n {
            let e = at + 2 + k * 12;
            out.push((self.u16(e)?, self.u16(e + 2)?, self.u32(e + 4)?, e + 8));
        }
        let next = self.u32(at + 2 + n * 12).unwrap_or(0);
        Some((out, next))
    }
    /// A SHORT or LONG value stored in an entry.
    fn value(&self, typ: u16, pos: usize) -> Option<u32> {
        match typ {
            3 => self.u16(pos).map(u32::from),
            4 => self.u32(pos),
            _ => None,
        }
    }
}

/// Orientation (IFD0) and the EXIF thumbnail (IFD1). `base` is where the
/// TIFF header sits in the file; IFD1 offsets count from there.
fn exif(b: &[u8], base: u64, head: &mut Head) -> Option<()> {
    let t = Tiff::new(b)?;
    let (ifd0, next) = t.ifd(t.u32(4)? as usize)?;
    for &(tag, typ, _, pos) in &ifd0 {
        if tag == 0x0112 {
            head.orientation = t.value(typ, pos)? as u16;
        }
    }
    if next == 0 {
        return Some(());
    }
    let (ifd1, _) = t.ifd(next as usize)?;
    let (mut off, mut len) = (None, None);
    for &(tag, typ, _, pos) in &ifd1 {
        match tag {
            0x0201 => off = t.value(typ, pos),
            0x0202 => len = t.value(typ, pos),
            _ => {}
        }
    }
    if let (Some(off), Some(len)) = (off, len)
        && len > 0
    {
        head.previews.push((base + u64::from(off), len));
    }
    Some(())
}

/// Images listed in the MP Index IFD other than the photo itself. Their
/// offsets count from the MPF TIFF header at `base`.
fn mpf(b: &[u8], base: u64, head: &mut Head) -> Option<()> {
    let t = Tiff::new(b)?;
    let (ifd, _) = t.ifd(t.u32(4)? as usize)?;
    let &(_, _, count, pos) = ifd.iter().find(|e| e.0 == 0xB002)?;
    let at = t.u32(pos)? as usize;
    for k in 0..(count as usize / 16) {
        let e = at + k * 16;
        let (len, off) = (t.u32(e + 4)?, t.u32(e + 8)?);
        // Offset 0 is the photo itself.
        if off != 0 && len > 0 {
            head.previews.push((base + u64::from(off), len));
        }
    }
    Some(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::{ImageEncoder, Rgb, RgbImage};

    pub(crate) fn jpeg(w: u32, h: u32, shade: u8) -> Vec<u8> {
        let img = RgbImage::from_fn(w, h, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, shade]));
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80)
            .write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        out
    }

    fn ifd_entry(out: &mut Vec<u8>, tag: u16, typ: u16, count: u32, value: u32) {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&typ.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        if typ == 3 {
            out.extend_from_slice(&(value as u16).to_le_bytes());
            out.extend_from_slice(&[0, 0]);
        } else {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }

    fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
        let mut s = vec![0xFF, marker];
        s.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        s.extend_from_slice(body);
        s
    }

    /// A photo the way a camera writes it: EXIF with orientation and a
    /// thumbnail inside, MPF pointing at a preview appended after the photo.
    pub(crate) fn camera_file(
        photo: &[u8],
        thumb: &[u8],
        preview: &[u8],
        orientation: u16,
    ) -> Vec<u8> {
        // EXIF: IFD0 at 8 (1 entry), IFD1 right after (2 entries), thumb after.
        let ifd0_at = 8u32;
        let ifd1_at = ifd0_at + 2 + 12 + 4;
        let thumb_at = ifd1_at + 2 + 2 * 12 + 4;
        let mut tiff = b"II*\0".to_vec();
        tiff.extend_from_slice(&ifd0_at.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        ifd_entry(&mut tiff, 0x0112, 3, 1, u32::from(orientation));
        tiff.extend_from_slice(&ifd1_at.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        ifd_entry(&mut tiff, 0x0201, 4, 1, thumb_at);
        ifd_entry(&mut tiff, 0x0202, 4, 1, thumb.len() as u32);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(thumb);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let app1 = segment(0xE1, &app1);

        // MPF: one IFD with the MP Entry tag; two 16-byte entries.
        let mut mp = b"II*\0".to_vec();
        mp.extend_from_slice(&8u32.to_le_bytes());
        mp.extend_from_slice(&1u16.to_le_bytes());
        let entries_at = 8 + 2 + 12 + 4;
        ifd_entry(&mut mp, 0xB002, 7, 32, entries_at);
        mp.extend_from_slice(&0u32.to_le_bytes());
        let app2_len = 2 + 4 + mp.len() + 32;
        // The photo body (without its SOI) follows APP1 + APP2.
        let mpf_tiff_abs = 2 + app1.len() + 4 + 4;
        let preview_abs = 2 + app1.len() + 2 + app2_len + (photo.len() - 2);
        let mut ent = Vec::new();
        ent.extend_from_slice(&0x2003_0000u32.to_le_bytes());
        ent.extend_from_slice(&(photo.len() as u32).to_le_bytes());
        ent.extend_from_slice(&0u32.to_le_bytes());
        ent.extend_from_slice(&[0; 4]);
        ent.extend_from_slice(&0x0001_0001u32.to_le_bytes());
        ent.extend_from_slice(&(preview.len() as u32).to_le_bytes());
        ent.extend_from_slice(&((preview_abs - mpf_tiff_abs) as u32).to_le_bytes());
        ent.extend_from_slice(&[0; 4]);
        mp.extend_from_slice(&ent);
        let mut app2 = b"MPF\0".to_vec();
        app2.extend_from_slice(&mp);
        let app2 = segment(0xE2, &app2);

        let mut f = vec![0xFF, 0xD8];
        f.extend_from_slice(&app1);
        f.extend_from_slice(&app2);
        f.extend_from_slice(&photo[2..]);
        assert_eq!(f.len(), preview_abs);
        f.extend_from_slice(preview);
        f
    }

    #[test]
    fn picks_the_large_preview_and_turns_it_upright() {
        let d = tempfile::tempdir().unwrap();
        let photo = jpeg(1500, 1000, 10);
        let thumb = jpeg(160, 107, 20);
        let preview = jpeg(750, 500, 200);
        let p = d.path().join("cam.jpg");
        std::fs::write(&p, camera_file(&photo, &thumb, &preview, 6)).unwrap();

        // The photo still decodes as itself.
        let full = image::open(&p).unwrap();
        assert_eq!((full.width(), full.height()), (1500, 1000));

        let head = parse_head(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(head.size, Some((1500, 1000)));
        assert_eq!(head.orientation, 6);
        assert_eq!(head.previews.len(), 2);

        // 160 px is too small for 320: the 750×500 preview, rotated 90°.
        let img = embedded(&p, 320).unwrap();
        assert_eq!((img.width(), img.height()), (500, 750));
        assert!(
            img.to_rgb8().get_pixel(250, 375)[2] > 150,
            "the preview, not the photo"
        );
        // A small enough tile can use the EXIF thumbnail.
        let small = embedded(&p, 100).unwrap();
        assert_eq!((small.width(), small.height()), (107, 160));
    }

    #[test]
    fn a_preview_with_other_proportions_is_not_used() {
        let d = tempfile::tempdir().unwrap();
        let photo = jpeg(1600, 900, 10); // 16:9
        let thumb = jpeg(160, 120, 20); // letterboxed 4:3
        let preview = jpeg(640, 480, 200); // stale after a crop
        let p = d.path().join("crop.jpg");
        std::fs::write(&p, camera_file(&photo, &thumb, &preview, 1)).unwrap();
        assert!(embedded(&p, 100).is_none());
    }

    #[test]
    fn thin_bars_are_cut_off() {
        // Sony: a 3:2 photo, a 1616×1080 preview (1077 rows of picture).
        assert_eq!(
            picture_area((1616, 1080), (9504, 6336)),
            Some((0, 1, 1616, 1077))
        );
        assert_eq!(picture_area((1620, 1080), (9504, 6336)), None);
        assert_eq!(
            picture_area((1080, 1616), (6336, 9504)),
            Some((1, 0, 1077, 1616))
        );
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sony.jpg");
        std::fs::write(
            &p,
            camera_file(
                &jpeg(1500, 1000, 10),
                &jpeg(160, 107, 20),
                &jpeg(748, 500, 200),
                1,
            ),
        )
        .unwrap();
        let img = embedded(&p, 320).unwrap();
        assert_eq!((img.width(), img.height()), (748, 499));
        let l = largest(&p, 320).unwrap();
        assert_eq!((l.size, l.photo), ((748, 500), (1500, 1000)));
    }

    #[test]
    fn plain_and_broken_files_have_no_preview() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("plain.jpg");
        std::fs::write(&p, jpeg(800, 600, 1)).unwrap();
        assert!(embedded(&p, 320).is_none());
        std::fs::write(&p, b"\xFF\xD8\xFF\xE1\x00").unwrap();
        assert!(embedded(&p, 320).is_none());
        std::fs::write(&p, b"not a jpeg").unwrap();
        assert!(embedded(&p, 320).is_none());
    }
}

/// `BRING_PREVIEW_FILE=photo.jpg cargo test -p bringd --release --lib preview::bench -- --ignored --nocapture`
#[cfg(test)]
mod bench {
    #[test]
    #[ignore = "manual: times a real photo"]
    fn bench() {
        let p = std::path::PathBuf::from(std::env::var("BRING_PREVIEW_FILE").unwrap());
        let head = super::parse_head(&std::fs::read(&p).unwrap()).unwrap();
        println!("{head:?}");
        let t = std::time::Instant::now();
        let full = image::open(&p).unwrap().thumbnail(320, 320);
        println!(
            "full decode: {:?} -> {}x{}",
            t.elapsed(),
            full.width(),
            full.height()
        );
        let t = std::time::Instant::now();
        match super::embedded(&p, crate::thumbs::THUMB_MAX) {
            Some(i) => {
                let i = i.thumbnail(320, 320);
                println!(
                    "preview:     {:?} -> {}x{}",
                    t.elapsed(),
                    i.width(),
                    i.height()
                );
            }
            None => println!("preview:     none fits ({:?})", t.elapsed()),
        }
    }
}
