//! Reading metadata out of files: Exif of pictures (with `kamadak-exif`)
//! and the XMP packet inside them, tags and stream facts of videos and
//! audio (with `ffprobe`).
//!
//! The result is a flat list of named fields as the file carries them, plus
//! a few technical facts (`Props`) every video or audio file has.

use std::io::{BufReader, Read, Seek};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use exif::{In, Tag, Value};

/// Longest value kept for one field.
const MAX_VALUE: usize = 400;
/// Longest XMP packet read out of a picture.
const MAX_XMP: u64 = 1 << 20;
/// XMP fields kept longer than `MAX_VALUE`: the note dictated to a
/// screenshot whole (within reason), the text read off its screen cut.
const LONG_XMP: &[(&str, usize)] = &[("Dictation", 20_000), ("OcrText", 4000)];
/// Upper bound for one ffprobe run.
const FFPROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// Name of the made-up field that holds a picture's position.
pub const GPS_FIELD: &str = "GPSPosition";

/// Facts of a video or audio stream (not part of any schema).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Props {
    pub duration_ms: Option<i64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub codec: Option<String>,
    pub fps: Option<f64>,
    pub bitrate: Option<i64>,
    /// An audio file carries a picture (a cover).
    pub cover: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Extracted {
    /// Field name → value, in the order of the file; names are unique.
    pub fields: Vec<(String, String)>,
    pub props: Props,
    /// A picture's XMP properties (`prefix:Name` → value). Shown and
    /// searched, never part of a schema: optional fields would split one.
    pub xmp: Vec<(String, String)>,
}

#[derive(Debug)]
pub enum ExtractError {
    /// The file carries no metadata of this kind.
    Nothing,
    /// Damaged or not what its name says.
    Broken(String),
    /// Worth another try (busy disk, missing tool, timeout).
    Busy(String),
}

fn clip(s: String) -> String {
    clip_to(s, MAX_VALUE)
}

fn clip_to(mut s: String, max: usize) -> String {
    let s2 = s.trim();
    if s2.len() != s.len() {
        s = s2.to_owned();
    }
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push('…');
    }
    s
}

fn push(fields: &mut Vec<(String, String)>, name: String, value: String) {
    let value = clip(value);
    if value.is_empty() || fields.iter().any(|(n, _)| *n == name) {
        return;
    }
    fields.push((name, value));
}

fn io_err(e: std::io::Error) -> ExtractError {
    match e.kind() {
        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::InvalidData => {
            ExtractError::Broken(e.to_string())
        }
        _ => ExtractError::Busy(e.to_string()),
    }
}

/// Exif fields of a picture (JPEG, HEIC/AVIF, PNG, WebP, TIFF and the raw
/// formats built on TIFF, Panasonic RW2 and Olympus ORF included).
pub fn image(path: &Path) -> Result<Extracted, ExtractError> {
    let mut file = std::fs::File::open(path).map_err(io_err)?;
    let mut magic = [0u8; 4];
    let n = file.read(&mut magic).map_err(io_err)?;
    file.rewind().map_err(io_err)?;
    let mut reader = exif::Reader::new();
    reader.continue_on_error(true);
    // RW2 ("IIU\0") and ORF ("IIRO", "IIRS", "MMOR") are TIFF with their
    // own magic; with TIFF's magic the Exif reader takes them.
    let tiff_like = match &magic[..n] {
        [b'I', b'I', 0x55, 0] | b"IIRO" | b"IIRS" => Some(*b"II*\0"),
        b"MMOR" => Some(*b"MM\0*"),
        _ => None,
    };
    let res = match tiff_like {
        Some(m) => {
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).map_err(io_err)?;
            buf[..4].copy_from_slice(&m);
            reader.read_raw(buf)
        }
        None => reader.read_from_container(&mut BufReader::new(file)),
    };
    // Some programs write WebP's EXIF chunk with JPEG's "Exif\0\0" in front;
    // the reader wants the TIFF data right away.
    let res = match res {
        Err(e)
            if &magic[..n] == b"RIFF"
                && !matches!(e, exif::Error::NotFound(_) | exif::Error::Io(_)) =>
        {
            match webp_exif(path).map_err(io_err)? {
                Some(tiff) => reader.read_raw(tiff),
                None => Err(e),
            }
        }
        r => r,
    };
    let exif = match res {
        Ok(e) => e,
        Err(exif::Error::PartialResult(p)) => {
            let (exif, errors) = p.into_inner();
            // Damaged, but what could be read is kept; nothing read is a
            // damaged file.
            if exif.fields().all(|f| f.ifd_num != In::PRIMARY) {
                let first = errors
                    .first()
                    .map_or_else(|| "damaged Exif".to_owned(), ToString::to_string);
                return Err(ExtractError::Broken(first));
            }
            exif
        }
        Err(exif::Error::NotFound(_)) => return xmp_only(path),
        Err(exif::Error::InvalidFormat("Unknown image format")) => {
            return xmp_only(path);
        }
        Err(exif::Error::Io(e)) => return Err(io_err(e)),
        Err(e) => return Err(ExtractError::Broken(e.to_string())),
    };
    let mut fields = Vec::new();
    for f in exif.fields() {
        if f.ifd_num != In::PRIMARY || f.tag == Tag::MakerNote {
            continue;
        }
        // Binary blobs say nothing to a person.
        if let Value::Undefined(b, _) = &f.value
            && b.len() > 64
        {
            continue;
        }
        // Text as it is: the display form puts it in quotes.
        let value = match &f.value {
            Value::Ascii(parts) => parts
                .iter()
                .map(|p| String::from_utf8_lossy(p).trim_end_matches('\0').to_owned())
                .filter(|p| !p.trim().is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            _ => f.display_value().with_unit(&exif).to_string(),
        };
        push(&mut fields, f.tag.to_string(), value);
    }
    if let Some(pos) = gps(&exif) {
        push(&mut fields, GPS_FIELD.into(), pos);
    }
    let xmp = xmp(path);
    if fields.is_empty() && xmp.is_empty() {
        return Err(ExtractError::Nothing);
    }
    Ok(Extracted {
        fields,
        props: Props::default(),
        xmp,
    })
}

/// A picture without Exif: its XMP, if it has any.
fn xmp_only(path: &Path) -> Result<Extracted, ExtractError> {
    let xmp = xmp(path);
    if xmp.is_empty() {
        return Err(ExtractError::Nothing);
    }
    Ok(Extracted {
        xmp,
        ..Extracted::default()
    })
}

/// The XMP properties of a picture (none when it has no packet or the
/// packet cannot be read).
pub fn xmp(path: &Path) -> Vec<(String, String)> {
    let Ok(Some(packet)) = std::fs::File::open(path).and_then(|mut f| xmp_packet(&mut f)) else {
        return Vec::new();
    };
    bring_core::patch::xmp_properties(&packet)
        .into_iter()
        .map(|(name, value)| {
            let local = name.rsplit(':').next().unwrap_or(&name);
            let max = LONG_XMP
                .iter()
                .find(|(n, _)| *n == local)
                .map_or(MAX_VALUE, |(_, m)| *m);
            (name, clip_to(value, max))
        })
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

/// The XMP packet of a JPEG (APP1), PNG (`iTXt` "XML:com.adobe.xmp",
/// uncompressed) or WebP (`XMP ` chunk).
fn xmp_packet<R: Read + Seek>(f: &mut R) -> std::io::Result<Option<String>> {
    const JPEG_XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
    let mut head = [0u8; 12];
    let n = f.read(&mut head)?;
    let head = &head[..n];
    let take = |f: &mut R, len: u64| -> std::io::Result<Option<Vec<u8>>> {
        if len > MAX_XMP {
            return Ok(None);
        }
        let mut buf = vec![0u8; len as usize];
        f.read_exact(&mut buf)?;
        Ok(Some(buf))
    };
    let text = |b: &[u8]| {
        Some(
            String::from_utf8_lossy(b)
                .trim_start_matches('\u{feff}')
                .to_owned(),
        )
    };
    if head.starts_with(&[0xFF, 0xD8]) {
        f.seek(std::io::SeekFrom::Start(2))?;
        loop {
            let mut m = [0u8; 4];
            if f.read_exact(&mut m).is_err() || m[0] != 0xFF {
                return Ok(None);
            }
            // Start of scan or end: no more segments.
            if m[1] == 0xDA || m[1] == 0xD9 {
                return Ok(None);
            }
            let len = u16::from_be_bytes([m[2], m[3]]).saturating_sub(2) as u64;
            if m[1] == 0xE1 && len > JPEG_XMP.len() as u64 {
                let Some(body) = take(f, len)? else {
                    return Ok(None);
                };
                if let Some(x) = body.strip_prefix(JPEG_XMP) {
                    return Ok(text(x));
                }
            } else {
                f.seek(std::io::SeekFrom::Current(len as i64))?;
            }
        }
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        f.seek(std::io::SeekFrom::Start(8))?;
        loop {
            let mut h = [0u8; 8];
            if f.read_exact(&mut h).is_err() {
                return Ok(None);
            }
            let len = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
            match &h[4..] {
                b"IEND" => return Ok(None),
                b"iTXt" => {
                    let Some(body) = take(f, len)? else {
                        return Ok(None);
                    };
                    f.seek(std::io::SeekFrom::Current(4))?;
                    // keyword \0 compressed method language \0 translated \0 text
                    let Some(rest) = body.strip_prefix(b"XML:com.adobe.xmp\0") else {
                        continue;
                    };
                    if rest.first() != Some(&0) {
                        continue;
                    }
                    let mut parts = rest.get(2..).unwrap_or_default().splitn(3, |b| *b == 0);
                    let (_, _, t) = (parts.next(), parts.next(), parts.next());
                    if let Some(t) = t {
                        return Ok(text(t));
                    }
                }
                _ => {
                    f.seek(std::io::SeekFrom::Current(len as i64 + 4))?;
                }
            }
        }
    }
    if head.len() == 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        loop {
            let mut h = [0u8; 8];
            if f.read_exact(&mut h).is_err() {
                return Ok(None);
            }
            let len = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as u64;
            if &h[..4] == b"XMP " {
                let Some(body) = take(f, len)? else {
                    return Ok(None);
                };
                return Ok(text(&body));
            }
            f.seek(std::io::SeekFrom::Current((len + (len & 1)) as i64))?;
        }
    }
    Ok(None)
}

/// `lat,lon` in degrees from the GPS fields.
/// The TIFF data of a WebP file's EXIF chunk, without a "Exif\0\0" before it.
fn webp_exif(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let data = std::fs::read(path)?;
    Ok(webp_exif_of(&data))
}

fn webp_exif_of(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return None;
    }
    let mut at = 12;
    while at + 8 <= data.len() {
        let size = u32::from_le_bytes(data[at + 4..at + 8].try_into().ok()?) as usize;
        let body = data.get(at + 8..at + 8 + size)?;
        if &data[at..at + 4] == b"EXIF" {
            return Some(body.strip_prefix(b"Exif\0\0").unwrap_or(body).to_vec());
        }
        at += 8 + size + (size & 1);
    }
    None
}

fn gps(exif: &exif::Exif) -> Option<String> {
    let deg = |tag: Tag, ref_tag: Tag, neg: &[u8]| -> Option<f64> {
        let f = exif.get_field(tag, In::PRIMARY)?;
        let Value::Rational(v) = &f.value else {
            return None;
        };
        let d = v.first()?.to_f64()
            + v.get(1).map_or(0.0, |m| m.to_f64() / 60.0)
            + v.get(2).map_or(0.0, |s| s.to_f64() / 3600.0);
        let sign = match exif.get_field(ref_tag, In::PRIMARY).map(|r| &r.value) {
            Some(Value::Ascii(a))
                if a.first()
                    .and_then(|s| s.first())
                    .is_some_and(|c| neg.contains(c)) =>
            {
                -1.0
            }
            _ => 1.0,
        };
        d.is_finite().then_some(d * sign)
    };
    let lat = deg(Tag::GPSLatitude, Tag::GPSLatitudeRef, b"Ss")?;
    let lon = deg(Tag::GPSLongitude, Tag::GPSLongitudeRef, b"Ww")?;
    if !(-90.0..=90.0).contains(&lat)
        || !(-180.0..=180.0).contains(&lon)
        || (lat == 0.0 && lon == 0.0)
    {
        return None;
    }
    Some(format!("{lat:.6},{lon:.6}"))
}

/// A `.ts`/`.mts`/`.m2ts` file without MPEG-TS sync bytes: TypeScript or
/// another text, named like a video.
fn not_a_transport_stream(file: &Path) -> std::io::Result<bool> {
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    // TS packets are 188 bytes; M2TS ones have a 4-byte time code in front.
    let (first, packet) = match ext.as_deref() {
        Some("ts") => (0, 188),
        Some("mts" | "m2ts") => (4, 192),
        _ => return Ok(false),
    };
    let mut head = vec![0u8; first + packet + 1];
    let mut f = std::fs::File::open(file)?;
    let n = f.read(&mut head)?;
    let sync = |at: usize| at >= n || head[at] == 0x47;
    Ok(n <= first || !(sync(first) && sync(first + packet)))
}

/// The ffprobe next to `ffmpeg` (or on the PATH).
pub fn ffprobe_for(ffmpeg: &Path) -> std::path::PathBuf {
    match ffmpeg.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join("ffprobe"),
        _ => "ffprobe".into(),
    }
}

fn run_ffprobe(ffprobe: &Path, file: &Path) -> Result<serde_json::Value, ExtractError> {
    let mut child = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-i",
        ])
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| ExtractError::Busy(format!("cannot run {}: {e}", ffprobe.display())))?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let out = std::thread::spawn(move || {
        let mut buf = Vec::new();
        stdout.read_to_end(&mut buf).map(|_| buf)
    });
    let err = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stderr.read_to_string(&mut buf);
        buf
    });
    let deadline = Instant::now() + FFPROBE_TIMEOUT;
    let status = loop {
        if let Some(s) = child
            .try_wait()
            .map_err(|e| ExtractError::Busy(e.to_string()))?
        {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ExtractError::Busy("ffprobe timed out".into()));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let out = out
        .join()
        .map_err(|_| ExtractError::Busy("reader panicked".into()))?
        .map_err(|e| ExtractError::Busy(e.to_string()))?;
    let err = err.join().unwrap_or_default();
    if !status.success() {
        let line = err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("ffprobe failed");
        return Err(ExtractError::Broken(clip(line.to_owned())));
    }
    serde_json::from_slice(&out).map_err(|e| ExtractError::Broken(format!("ffprobe output: {e}")))
}

fn num<T: std::str::FromStr>(v: &serde_json::Value) -> Option<T> {
    match v {
        serde_json::Value::String(s) => s.parse().ok(),
        serde_json::Value::Number(n) => n.to_string().parse().ok(),
        _ => None,
    }
}

fn ratio(v: &serde_json::Value) -> Option<f64> {
    let s = v.as_str()?;
    let (a, b) = s.split_once('/')?;
    let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
    (b > 0.0 && a > 0.0).then(|| (a / b * 1000.0).round() / 1000.0)
}

fn tags_into(fields: &mut Vec<(String, String)>, tags: &serde_json::Value, prefix: &str) {
    let Some(map) = tags.as_object() else {
        return;
    };
    for (k, v) in map {
        let value = match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        push(fields, format!("{prefix}{k}"), value);
    }
}

/// Tags and stream facts of a video or audio file. Tags of the file come
/// under their own names; tags of its first video or audio stream as
/// `video:<name>`, `audio:<name>`.
pub fn media(ffprobe: &Path, file: &Path) -> Result<Extracted, ExtractError> {
    if not_a_transport_stream(file).map_err(io_err)? {
        return Err(ExtractError::Nothing);
    }
    let json = run_ffprobe(ffprobe, file)?;
    let format = &json["format"];
    let streams = json["streams"].as_array().cloned().unwrap_or_default();
    if streams.is_empty() {
        return Err(ExtractError::Broken("no audio or video in the file".into()));
    }
    let mut fields = Vec::new();
    tags_into(&mut fields, &format["tags"], "");
    let attached = |s: &serde_json::Value| s["disposition"]["attached_pic"].as_i64() == Some(1);
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && !attached(s));
    let audio = streams.iter().find(|s| s["codec_type"] == "audio");
    if let Some(v) = video {
        tags_into(&mut fields, &v["tags"], "video:");
    }
    if let Some(a) = audio {
        tags_into(&mut fields, &a["tags"], "audio:");
    }
    let mut props = Props {
        duration_ms: num::<f64>(&format["duration"]).map(|d| (d * 1000.0).round() as i64),
        bitrate: num(&format["bit_rate"]),
        cover: video.is_none() && streams.iter().any(attached),
        ..Props::default()
    };
    if let Some(v) = video {
        let (mut w, mut h) = (v["width"].as_i64(), v["height"].as_i64());
        let rotation = v["side_data_list"]
            .as_array()
            .and_then(|l| l.iter().find_map(|d| d["rotation"].as_f64()))
            .or_else(|| num(&v["tags"]["rotate"]));
        if rotation.is_some_and(|r| (r.abs() as i64) % 180 == 90) {
            std::mem::swap(&mut w, &mut h);
        }
        props.width = w;
        props.height = h;
        props.codec = v["codec_name"].as_str().map(str::to_owned);
        props.fps = ratio(&v["avg_frame_rate"]).or_else(|| ratio(&v["r_frame_rate"]));
    } else if let Some(a) = audio {
        props.codec = a["codec_name"].as_str().map(str::to_owned);
    }
    Ok(Extracted {
        fields,
        props,
        xmp: Vec::new(),
    })
}

#[cfg(test)]
mod xmp_tests {
    use super::*;
    use std::io::Cursor;

    const PACKET: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:subdicta="https://github.com/hipotures/subdicta/ns/1.0/"><subdicta:Dictation>notatka</subdicta:Dictation></rdf:Description></rdf:RDF></x:xmpmeta>"#;

    fn packet_of(bytes: Vec<u8>) -> Option<String> {
        xmp_packet(&mut Cursor::new(bytes)).unwrap()
    }

    #[test]
    fn finds_the_packet_in_jpeg_png_and_webp() {
        // JPEG: an Exif APP1 first, then the XMP APP1.
        let mut jpeg = vec![0xFF, 0xD8];
        let exif = b"Exif\0\0xxxx";
        jpeg.extend([0xFF, 0xE1]);
        jpeg.extend(((exif.len() + 2) as u16).to_be_bytes());
        jpeg.extend(exif);
        let body = [
            b"http://ns.adobe.com/xap/1.0/\0".as_slice(),
            PACKET.as_bytes(),
        ]
        .concat();
        jpeg.extend([0xFF, 0xE1]);
        jpeg.extend(((body.len() + 2) as u16).to_be_bytes());
        jpeg.extend(&body);
        jpeg.extend([0xFF, 0xDA, 0, 2, 0xFF, 0xD9]);
        assert_eq!(packet_of(jpeg).as_deref(), Some(PACKET));

        // PNG: IHDR, the iTXt, IEND (CRCs are not checked).
        let chunk = |kind: &[u8], data: &[u8]| {
            let mut c = (data.len() as u32).to_be_bytes().to_vec();
            c.extend(kind);
            c.extend(data);
            c.extend([0; 4]);
            c
        };
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(chunk(b"IHDR", &[0; 13]));
        let itxt = [b"XML:com.adobe.xmp\0\0\0\0\0".as_slice(), PACKET.as_bytes()].concat();
        png.extend(chunk(b"iTXt", &itxt));
        png.extend(chunk(b"IEND", &[]));
        assert_eq!(packet_of(png).as_deref(), Some(PACKET));

        // WebP: VP8X, an odd-sized chunk (padded), the XMP chunk at the end.
        let riff = |kind: &[u8], data: &[u8]| {
            let mut c = kind.to_vec();
            c.extend((data.len() as u32).to_le_bytes());
            c.extend(data);
            if data.len() % 2 == 1 {
                c.push(0);
            }
            c
        };
        let mut chunks = riff(b"VP8X", &[0; 10]);
        chunks.extend(riff(b"VP8L", &[1, 2, 3]));
        chunks.extend(riff(b"XMP ", PACKET.as_bytes()));
        let mut webp = b"RIFF".to_vec();
        webp.extend(((chunks.len() + 4) as u32).to_le_bytes());
        webp.extend(b"WEBP");
        webp.extend(chunks);
        assert_eq!(packet_of(webp).as_deref(), Some(PACKET));

        assert_eq!(packet_of(b"GIF89a....".to_vec()), None);
    }

    #[test]
    fn long_notes_are_kept_and_searched() {
        let props = bring_core::patch::xmp_properties(PACKET);
        assert_eq!(
            crate::notes::search_text(&props).as_deref(),
            Some("notatka")
        );
        let long = "a".repeat(5000);
        assert_eq!(clip_to(long.clone(), 20_000).len(), 5000);
        assert!(clip_to(long, 4000).len() <= 4000 + '…'.len_utf8());
    }
}
