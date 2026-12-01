//! Technical details of a picture, video or audio file, from `ffprobe`.
//!
//! The local copy is probed directly; a file only on the Ring is probed
//! through this daemon's own content URL, so ffprobe reads just the byte
//! ranges it needs (headers, the MP4 index) and not the whole file.
//! Without ffprobe the endpoint says so and the UI shows the basics only.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Serialize;
use serde_json::Value;

use super::files::{Source, resolve};
use super::{ApiError, ApiResult, Web};

const TIMEOUT: Duration = Duration::from_secs(20);
/// What ffprobe gets of a JPEG: everything it reports (size, codec, pixel
/// format) is in the segments before the image data. Given the whole file
/// it would read all of it (50 MB for a camera photo) for the same answer.
const JPEG_HEAD: u64 = 512 * 1024;

#[derive(Debug, Serialize, PartialEq)]
pub(super) struct Row {
    label: String,
    value: String,
}

#[derive(Debug, Serialize, PartialEq)]
pub(super) struct Section {
    title: &'static str,
    rows: Vec<Row>,
}

#[derive(Serialize)]
pub(super) struct MediaDto {
    /// False when ffprobe is not installed; `sections` is then empty.
    available: bool,
    sections: Vec<Section>,
}

pub(super) async fn media(
    State(web): State<Arc<Web>>,
    Path((ring, id)): Path<(String, i64)>,
) -> ApiResult<MediaDto> {
    let Some(ffprobe) = find_ffprobe() else {
        return Ok(Json(MediaDto {
            available: false,
            sections: Vec::new(),
        }));
    };
    let (entry, source) = resolve(&web, ring.clone(), id).await?;
    let index_src = source.clone();
    let head = if entry.mime.as_deref() == Some("image/jpeg") {
        let src = source.clone();
        let moon = web.app.moon.clone();
        let len = JPEG_HEAD.min(entry.size);
        tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
            match src {
                Source::Local(p) => {
                    use std::io::Read;
                    let mut b = Vec::new();
                    std::fs::File::open(p)
                        .ok()?
                        .take(len)
                        .read_to_end(&mut b)
                        .ok()?;
                    Some(b)
                }
                Source::Ring { ring_id, file_id } => {
                    moon.read_range_for(ring_id, file_id, 0, len).ok()
                }
            }
        })
        .await
        .ok()
        .flatten()
    } else {
        None
    };
    let mut cmd = tokio::process::Command::new(ffprobe);
    cmd.args([
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ]);
    match source {
        _ if head.is_some() => {
            cmd.args(["-i", "pipe:0"]);
        }
        Source::Local(p) => {
            cmd.arg("-i").arg(p);
        }
        Source::Ring { .. } => {
            cmd.args([
                "-headers",
                &format!("Authorization: Bearer {}\r\n", web.token),
                "-i",
                &format!(
                    "http://{}/api/rings/{ring}/files/{id}/content",
                    web.hosts[0]
                ),
            ]);
        }
    }
    cmd.stdin(if head.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    })
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);
    let run = async {
        let mut child = cmd.spawn()?;
        if let (Some(bytes), Some(mut stdin)) = (head, child.stdin.take()) {
            use tokio::io::AsyncWriteExt;
            // ffprobe may stop reading early; that is fine.
            let _ = stdin.write_all(&bytes).await;
        }
        child.wait_with_output().await
    };
    let out = tokio::time::timeout(TIMEOUT, run)
        .await
        .map_err(|_| ApiError(StatusCode::GATEWAY_TIMEOUT, "ffprobe took too long".into()))?
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("ffprobe: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        // "http://127.0.0.1:…/content: Invalid data…" → "Invalid data…"
        let err = err.lines().last().unwrap_or_default().trim();
        let err = err.rsplit_once(": ").map_or(err, |(_, e)| e);
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("Not a picture, video or audio file ({err})."),
        ));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("ffprobe output: {e}"),
        )
    })?;
    let mut sections = summarize(&v);
    let mp4 = v
        .pointer("/format/format_name")
        .and_then(Value::as_str)
        .is_some_and(|f| f.contains("mp4") || f.contains("mov"));
    if mp4 {
        let moon = web.app.moon.clone();
        let size = entry.size;
        let read = move |off: u64, len: u64| -> Option<Vec<u8>> {
            match &index_src {
                Source::Local(p) => {
                    use std::io::{Read, Seek};
                    let mut f = std::fs::File::open(p).ok()?;
                    f.seek(std::io::SeekFrom::Start(off)).ok()?;
                    let mut b = vec![0; len as usize];
                    let n = f.read(&mut b).ok()?;
                    b.truncate(n);
                    Some(b)
                }
                Source::Ring { ring_id, file_id } => moon
                    .read_range_for(ring_id.clone(), *file_id, off, len)
                    .ok(),
            }
        };
        let at = tokio::task::spawn_blocking(move || moov_position(size, read))
            .await
            .ok()
            .flatten();
        if let (Some(at), Some(file)) = (at, sections.iter_mut().find(|s| s.title == "File")) {
            file.rows.push(Row {
                label: "MP4 index".into(),
                value: match at {
                    Moov::Start => "at the start (fast start)".into(),
                    Moov::End => "at the end (player reads the end first)".into(),
                },
            });
        }
    }
    Ok(Json(MediaDto {
        available: true,
        sections,
    }))
}

#[derive(Debug, PartialEq)]
enum Moov {
    Start,
    End,
}

/// Walks the top-level MP4 boxes (16-byte headers only) until `moov` or
/// `mdat` comes first.
fn moov_position(size: u64, read: impl Fn(u64, u64) -> Option<Vec<u8>>) -> Option<Moov> {
    let mut off = 0u64;
    for _ in 0..32 {
        if off + 8 > size {
            return None;
        }
        let h = read(off, 16)?;
        if h.len() < 8 {
            return None;
        }
        let mut len = u64::from(u32::from_be_bytes(h[0..4].try_into().ok()?));
        match &h[4..8] {
            b"moov" => return Some(Moov::Start),
            b"mdat" => return Some(Moov::End),
            _ => {}
        }
        if len == 1 {
            len = u64::from_be_bytes(h.get(8..16)?.try_into().ok()?);
        } else if len == 0 {
            return None;
        }
        if len < 8 {
            return None;
        }
        off = off.checked_add(len)?;
    }
    None
}

/// `ffprobe` on PATH, or where Homebrew puts it (a LaunchAgent's PATH is
/// only /usr/bin:/bin:/usr/sbin:/sbin).
fn find_ffprobe() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from))
        .map(|d| d.join("ffprobe"))
        .find(|p| p.is_file())
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|x| !x.is_empty() && *x != "unknown" && *x != "N/A")
}

fn n(v: &Value, k: &str) -> Option<f64> {
    match v.get(k)? {
        Value::Number(x) => x.as_f64(),
        Value::String(x) => x.parse().ok(),
        _ => None,
    }
}

fn tag<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let tags = v.get("tags")?.as_object()?;
    keys.iter().find_map(|k| {
        tags.iter()
            .find(|(t, _)| t.eq_ignore_ascii_case(k))
            .and_then(|(_, x)| x.as_str())
            .filter(|x| !x.trim().is_empty())
    })
}

fn rate(r: &str) -> Option<f64> {
    let (a, b) = r.split_once('/')?;
    let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
    (a > 0.0 && b > 0.0).then(|| a / b)
}

fn bitrate(bps: f64) -> String {
    if bps >= 1e6 {
        format!("{:.1} Mb/s", bps / 1e6)
    } else {
        format!("{:.0} kb/s", bps / 1e3)
    }
}

fn duration(secs: f64) -> String {
    let t = secs.round() as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    let hms = if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    };
    format!("{hms} ({secs:.2} s)")
}

fn row(rows: &mut Vec<Row>, label: &str, value: Option<String>) {
    if let Some(value) = value {
        rows.push(Row {
            label: label.into(),
            value,
        });
    }
}

/// "HEVC (H.265) · Main 10 · hvc1"
fn codec(st: &Value) -> Option<String> {
    let name = s(st, "codec_long_name").or_else(|| s(st, "codec_name"))?;
    let mut parts = vec![name.to_owned()];
    let seen = |parts: &[String], x: &str| {
        parts
            .iter()
            .any(|p| p.to_lowercase().contains(&x.to_lowercase()))
    };
    if let Some(p) = s(st, "profile").filter(|p| !seen(&parts, p)) {
        parts.push(p.to_owned());
    }
    if let Some(tag) = s(st, "codec_tag_string").filter(|t| !t.starts_with('[') && !seen(&parts, t))
    {
        parts.push(tag.to_owned());
    }
    Some(parts.join(" · "))
}

fn rotation(st: &Value) -> Option<f64> {
    let side = st.get("side_data_list")?.as_array()?;
    side.iter().find_map(|d| n(d, "rotation"))
}

/// The handful of facts people look up; everything is plain text.
fn summarize(v: &Value) -> Vec<Section> {
    let mut out = Vec::new();
    let streams = v
        .get("streams")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let fmt = v.get("format").cloned().unwrap_or(Value::Null);
    let still = s(&fmt, "format_name").is_some_and(|f| {
        f.contains("_pipe") || f == "image2" || f.contains("webp") || f.contains("heif")
    }) && n(&fmt, "duration").is_none_or(|d| d < 0.1);

    for st in &streams {
        let kind = s(st, "codec_type");
        // Cover art in audio files and thumbnails in videos are "video" streams.
        let attached = st
            .get("disposition")
            .and_then(|d| n(d, "attached_pic"))
            .is_some_and(|x| x > 0.0);
        let mut rows = Vec::new();
        match kind {
            Some("video") if !attached => {
                row(&mut rows, "Codec", codec(st));
                let (w, h) = (n(st, "width"), n(st, "height"));
                row(
                    &mut rows,
                    "Resolution",
                    w.zip(h).map(|(w, h)| format!("{w}×{h}")),
                );
                if !still {
                    let fps = s(st, "avg_frame_rate")
                        .and_then(rate)
                        .or_else(|| s(st, "r_frame_rate").and_then(rate));
                    row(
                        &mut rows,
                        "Frame rate",
                        fps.map(|f| format!("{} fps", trim(f))),
                    );
                    row(&mut rows, "Bit rate", n(st, "bit_rate").map(bitrate));
                }
                let depth = s(st, "bits_per_raw_sample")
                    .and_then(|b| b.parse::<u32>().ok())
                    .or_else(|| {
                        s(st, "pix_fmt").and_then(|p| {
                            ["16", "12", "10"]
                                .into_iter()
                                .find(|d| p.contains(&format!("p{d}")))
                                .and_then(|d| d.parse().ok())
                        })
                    });
                row(
                    &mut rows,
                    "Pixels",
                    s(st, "pix_fmt").map(|p| match depth {
                        Some(d) => format!("{p} · {d}-bit"),
                        None => p.to_owned(),
                    }),
                );
                let hdr = match s(st, "color_transfer") {
                    Some("smpte2084") => Some("HDR10 (PQ)"),
                    Some("arib-std-b67") => Some("HLG"),
                    _ => None,
                };
                let color = [s(st, "color_primaries"), s(st, "color_transfer")]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                row(
                    &mut rows,
                    "Color",
                    (!color.is_empty()).then(|| {
                        let c = color.join(" · ");
                        hdr.map_or(c.clone(), |h| format!("{h} · {c}"))
                    }),
                );
                row(
                    &mut rows,
                    "Rotation",
                    rotation(st)
                        .filter(|r| *r != 0.0)
                        .map(|r| format!("{}°", trim(r))),
                );
                out.push(Section {
                    title: if still { "Image" } else { "Video" },
                    rows,
                });
            }
            Some("audio") => {
                row(&mut rows, "Codec", codec(st));
                let hz = n(st, "sample_rate").map(|r| format!("{} kHz", trim(r / 1000.0)));
                let ch = s(st, "channel_layout")
                    .map(str::to_owned)
                    .or_else(|| n(st, "channels").map(|c| format!("{c} ch")));
                row(
                    &mut rows,
                    "Sound",
                    match (hz, ch) {
                        (Some(a), Some(b)) => Some(format!("{a} · {b}")),
                        (a, b) => a.or(b),
                    },
                );
                row(&mut rows, "Bit rate", n(st, "bit_rate").map(bitrate));
                row(
                    &mut rows,
                    "Language",
                    tag(st, &["language"])
                        .filter(|l| *l != "und")
                        .map(str::to_owned),
                );
                out.push(Section {
                    title: "Audio",
                    rows,
                });
            }
            _ => {}
        }
    }

    let mut rows = Vec::new();
    row(
        &mut rows,
        "Container",
        // A still picture has no container ("image2 sequence", "piped jpeg
        // sequence" only say how ffprobe read it).
        s(&fmt, "format_long_name")
            .or_else(|| s(&fmt, "format_name"))
            .filter(|_| {
                !s(&fmt, "format_name").is_some_and(|f| f.ends_with("_pipe") || f == "image2")
            })
            .map(|f| match tag(&fmt, &["major_brand"]) {
                Some(b) => format!("{f} · {}", b.trim()),
                None => f.to_owned(),
            }),
    );
    if !still {
        row(&mut rows, "Duration", n(&fmt, "duration").map(duration));
        row(
            &mut rows,
            "Total bit rate",
            n(&fmt, "bit_rate").map(bitrate),
        );
    }
    row(
        &mut rows,
        "Recorded",
        tag(
            &fmt,
            &["com.apple.quicktime.creationdate", "creation_time", "date"],
        )
        .map(str::to_owned),
    );
    let make = tag(
        &fmt,
        &[
            "com.apple.quicktime.make",
            "com.android.manufacturer",
            "make",
        ],
    );
    let model = tag(
        &fmt,
        &["com.apple.quicktime.model", "com.android.model", "model"],
    );
    row(
        &mut rows,
        "Device",
        match (make, model) {
            (Some(a), Some(b)) if b.starts_with(a) => Some(b.to_owned()),
            (Some(a), Some(b)) => Some(format!("{a} {b}")),
            (a, b) => a.or(b).map(str::to_owned),
        },
    );
    row(
        &mut rows,
        "Software",
        tag(
            &fmt,
            &[
                "com.apple.quicktime.software",
                "com.android.version",
                "encoder",
            ],
        )
        .map(str::to_owned),
    );
    row(
        &mut rows,
        "Location",
        tag(&fmt, &["com.apple.quicktime.location.ISO6709", "location"]).map(str::to_owned),
    );
    for (label, keys) in [
        ("Title", &["title"][..]),
        ("Artist", &["artist", "album_artist"][..]),
        ("Album", &["album"][..]),
    ] {
        row(&mut rows, label, tag(&fmt, keys).map(str::to_owned));
    }
    if !rows.is_empty() {
        out.push(Section {
            title: "File",
            rows,
        });
    }
    out
}

/// 29.97, 30, 44.1: no trailing zeros.
fn trim(x: f64) -> String {
    let s = format!("{x:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(secs: &'a [Section], title: &str, label: &str) -> Option<&'a str> {
        secs.iter()
            .find(|s| s.title == title)?
            .rows
            .iter()
            .find(|r| r.label == label)
            .map(|r| r.value.as_str())
    }

    #[test]
    fn finds_moov_before_or_after_mdat() {
        let boxed = |name: &[u8], len: u32| {
            let mut b = len.to_be_bytes().to_vec();
            b.extend_from_slice(name);
            b.resize(len as usize, 0);
            b
        };
        let file = |order: &[(&[u8], u32)]| {
            order
                .iter()
                .flat_map(|(n, l)| boxed(n, *l))
                .collect::<Vec<u8>>()
        };
        let at = |f: Vec<u8>| {
            moov_position(f.len() as u64, |o, l| {
                Some(f[o as usize..(o + l).min(f.len() as u64) as usize].to_vec())
            })
        };
        assert_eq!(
            at(file(&[(b"ftyp", 24), (b"moov", 100), (b"mdat", 500)])),
            Some(Moov::Start)
        );
        assert_eq!(
            at(file(&[
                (b"ftyp", 24),
                (b"free", 8),
                (b"mdat", 500),
                (b"moov", 100)
            ])),
            Some(Moov::End)
        );
        assert_eq!(at(b"not an mp4 at all".to_vec()), None);
    }

    #[test]
    fn phone_video() {
        let v: Value = serde_json::from_str(
            r#"{"streams":[
              {"codec_type":"video","codec_name":"hevc","codec_long_name":"H.265 / HEVC (High Efficiency Video Coding)",
               "profile":"Main 10","codec_tag_string":"hvc1","width":3840,"height":2160,"pix_fmt":"yuv420p10le",
               "color_primaries":"bt2020","color_transfer":"arib-std-b67","color_range":"tv",
               "avg_frame_rate":"30000/1001","bit_rate":"42000000",
               "side_data_list":[{"side_data_type":"Display Matrix","rotation":-90}]},
              {"codec_type":"audio","codec_long_name":"AAC (Advanced Audio Coding)","profile":"LC","codec_tag_string":"mp4a",
               "sample_rate":"48000","channel_layout":"stereo","bit_rate":"256000","tags":{"language":"eng"}},
              {"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}}],
             "format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","format_long_name":"QuickTime / MOV",
               "duration":"75.5","bit_rate":"42300000",
               "tags":{"creation_time":"2026-11-20T10:00:00.000000Z","com.android.manufacturer":"Google","com.android.model":"Pixel 7"}}}"#,
        )
        .unwrap();
        let s = summarize(&v);
        assert_eq!(
            get(&s, "Video", "Codec"),
            Some("H.265 / HEVC (High Efficiency Video Coding) · Main 10 · hvc1")
        );
        assert_eq!(get(&s, "Video", "Resolution"), Some("3840×2160"));
        assert_eq!(get(&s, "Video", "Frame rate"), Some("29.97 fps"));
        assert_eq!(get(&s, "Video", "Bit rate"), Some("42.0 Mb/s"));
        assert_eq!(get(&s, "Video", "Pixels"), Some("yuv420p10le · 10-bit"));
        assert_eq!(
            get(&s, "Video", "Color"),
            Some("HLG · bt2020 · arib-std-b67")
        );
        assert_eq!(get(&s, "Video", "Rotation"), Some("-90°"));
        assert_eq!(get(&s, "Audio", "Sound"), Some("48 kHz · stereo"));
        assert_eq!(get(&s, "Audio", "Language"), Some("eng"));
        assert_eq!(get(&s, "File", "Duration"), Some("1:16 (75.50 s)"));
        assert_eq!(get(&s, "File", "Device"), Some("Google Pixel 7"));
        // The cover/thumbnail stream is not a second video.
        assert_eq!(s.iter().filter(|x| x.title == "Video").count(), 1);
    }

    #[test]
    fn still_image_has_no_duration() {
        let v: Value = serde_json::from_str(
            r#"{"streams":[{"codec_type":"video","codec_long_name":"MJPEG (Motion JPEG)","profile":"Baseline",
               "width":4000,"height":3000,"pix_fmt":"yuvj420p","avg_frame_rate":"0/0","duration":"0.04"}],
             "format":{"format_name":"jpeg_pipe","format_long_name":"piped jpeg sequence","duration":"0.04"}}"#,
        )
        .unwrap();
        let s = summarize(&v);
        assert_eq!(get(&s, "Image", "Resolution"), Some("4000×3000"));
        assert_eq!(get(&s, "Image", "Frame rate"), None);
        assert_eq!(get(&s, "File", "Duration"), None);
    }
}
