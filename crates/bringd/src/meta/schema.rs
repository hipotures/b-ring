//! Schemas: recognizing a file's field set, suggesting what to index, and
//! turning a field's value into a common field's value.

use std::collections::BTreeSet;

use super::Kind;
use super::extract::GPS_FIELD;

/// How alike two field sets must be (shared names / all names) to be the
/// same schema. Pictures of one camera differ by a few fields (flash,
/// scene, HDR), another camera by many.
pub const SAME_SCHEMA: f64 = 0.85;

/// The value of a field kept under its own name.
pub const EXTRA: &str = "extra";

/// Common fields a schema's fields can fill: id and what people read.
pub const TARGETS: &[(&str, &str)] = &[
    ("taken_at", "Taken"),
    ("make", "Make"),
    ("model", "Model"),
    ("lens", "Lens"),
    ("width", "Width"),
    ("height", "Height"),
    ("gps", "Location"),
    ("iso", "ISO"),
    ("exposure", "Exposure"),
    ("fnumber", "F-number"),
    ("focal_mm", "Focal length"),
    ("title", "Title"),
    ("artist", "Artist"),
    ("album", "Album"),
    ("album_artist", "Album artist"),
    ("track", "Track"),
    ("year", "Year"),
    ("genre", "Genre"),
];

pub fn is_target(t: &str) -> bool {
    t == EXTRA || TARGETS.iter().any(|(id, _)| *id == t)
}

/// Whether a field name takes part in recognizing a schema. Fields that
/// come and go within one camera's files (GPS) stay out.
pub fn in_signature(kind: Kind, name: &str) -> bool {
    match kind {
        Kind::Image => !name.starts_with("GPS"),
        // Phones add a location only when they have a fix.
        Kind::Video | Kind::Audio => {
            let n = name.rsplit(':').next().unwrap_or(name).to_ascii_lowercase();
            !(n == "location" || n.contains("iso6709") || n == "location-eng")
        }
    }
}

/// The names that recognize a schema.
pub fn signature<'a>(kind: Kind, names: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    names
        .into_iter()
        .filter(|n| in_signature(kind, n))
        .map(str::to_owned)
        .collect()
}

pub fn sig_text(sig: &BTreeSet<String>) -> String {
    sig.iter().map(String::as_str).collect::<Vec<_>>().join("\n")
}

pub fn sig_parse(text: &str) -> BTreeSet<String> {
    text.split('\n').filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

/// Shared names / all names.
pub fn similarity(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let all = a.union(b).count();
    if all == 0 {
        return 1.0;
    }
    a.intersection(b).count() as f64 / all as f64
}

/// What a field is most likely, to tick it in advance; the owner decides.
pub fn suggest(kind: Kind, name: &str) -> Option<&'static str> {
    let bare = name.rsplit(':').next().unwrap_or(name);
    let lower = bare.to_ascii_lowercase();
    let stream = name.contains(':');
    Some(match kind {
        Kind::Image => match bare {
            "DateTimeOriginal" => "taken_at",
            "Make" => "make",
            "Model" => "model",
            "LensModel" => "lens",
            "PixelXDimension" => "width",
            "PixelYDimension" => "height",
            GPS_FIELD => "gps",
            "PhotographicSensitivity" => "iso",
            "ExposureTime" => "exposure",
            "FNumber" => "fnumber",
            "FocalLength" => "focal_mm",
            _ => return None,
        },
        Kind::Video | Kind::Audio => match lower.as_str() {
            "creation_time" if !stream => "taken_at",
            "com.apple.quicktime.creationdate" => "taken_at",
            "location" | "com.apple.quicktime.location.iso6709" if !stream => "gps",
            "make" | "com.apple.quicktime.make" | "com.android.manufacturer" => "make",
            "model" | "com.apple.quicktime.model" | "com.android.model" => "model",
            "title" if !stream => "title",
            "artist" if !stream => "artist",
            "album" if !stream => "album",
            "album_artist" if !stream => "album_artist",
            "track" if !stream => "track",
            "date" if !stream && kind == Kind::Audio => "year",
            "genre" if !stream => "genre",
            _ => return None,
        },
    })
}

/// A value for one common column.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Text(String),
    Int(i64),
    Real(f64),
    /// lat, lon
    Gps(f64, f64),
}

fn lead_int(s: &str) -> Option<i64> {
    let s = s.trim();
    let end = s
        .char_indices()
        .find(|(i, c)| !(c.is_ascii_digit() || (*i == 0 && *c == '-')))
        .map_or(s.len(), |(i, _)| i);
    s[..end].parse().ok()
}

fn first_float(s: &str) -> Option<f64> {
    let start = s.find(|c: char| c.is_ascii_digit())?;
    let rest = &s[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// "2023:05:01 12:34:56", "2023-05-01T12:34:56.000000Z", "2023-05-01 12:34"
/// → "2023-05-01 12:34:56" (as written: local time for Exif, UTC for most
/// videos).
fn datetime(s: &str) -> Option<String> {
    let b: Vec<char> = s.trim().chars().collect();
    if b.len() < 10 {
        return None;
    }
    let digits = |r: std::ops::Range<usize>| -> Option<String> {
        let part: String = b.get(r)?.iter().collect();
        part.chars().all(|c| c.is_ascii_digit()).then_some(part)
    };
    let (y, mo, d) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    if y == "0000" || mo == "00" || d == "00" {
        return None;
    }
    let (h, mi, sec) = if b.len() >= 16 {
        (
            digits(11..13)?,
            digits(14..16)?,
            digits(17..19).unwrap_or_else(|| "00".into()),
        )
    } else {
        ("00".into(), "00".into(), "00".into())
    };
    Some(format!("{y}-{mo}-{d} {h}:{mi}:{sec}"))
}

/// "lat,lon" or ISO 6709 ("+52.2297+021.0122+100.0/").
fn position(s: &str) -> Option<(f64, f64)> {
    let s = s.trim().trim_end_matches('/');
    let (lat, lon) = if let Some((a, b)) = s.split_once(',') {
        (a.trim().parse().ok()?, b.trim().split(',').next()?.trim().parse().ok()?)
    } else {
        // Signs start each number.
        let starts: Vec<usize> = s
            .char_indices()
            .filter(|(_, c)| *c == '+' || *c == '-')
            .map(|(i, _)| i)
            .collect();
        if starts.len() < 2 || starts[0] != 0 {
            return None;
        }
        let end = starts.get(2).copied().unwrap_or(s.len());
        (s[..starts[1]].parse().ok()?, s[starts[1]..end].parse().ok()?)
    };
    let ok = (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon);
    ok.then_some((lat, lon))
}

/// The value a field gives to a common field, or `None` when it does not
/// read as one.
pub fn convert(target: &str, raw: &str) -> Option<Val> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    match target {
        "taken_at" => datetime(raw).map(Val::Text),
        "width" | "height" | "iso" | "track" => lead_int(raw).filter(|n| *n > 0).map(Val::Int),
        "year" => lead_int(raw.get(..4).unwrap_or(raw))
            .filter(|y| (1000..=9999).contains(y))
            .map(Val::Int),
        "fnumber" | "focal_mm" => first_float(raw).filter(|v| *v > 0.0).map(Val::Real),
        "gps" => position(raw).map(|(a, b)| Val::Gps(a, b)),
        _ => Some(Val::Text(raw.trim_matches('"').to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_as_common_fields() {
        assert_eq!(
            convert("taken_at", "2023:05:01 12:34:56"),
            Some(Val::Text("2023-05-01 12:34:56".into()))
        );
        assert_eq!(
            convert("taken_at", "2023-05-01T12:34:56.000000Z"),
            Some(Val::Text("2023-05-01 12:34:56".into()))
        );
        assert_eq!(convert("taken_at", "0000:00:00 00:00:00"), None);
        assert_eq!(convert("taken_at", "garbage"), None);
        assert_eq!(convert("width", "4000 pixels"), Some(Val::Int(4000)));
        assert_eq!(convert("track", "3/12"), Some(Val::Int(3)));
        assert_eq!(convert("year", "2004-05-01"), Some(Val::Int(2004)));
        assert_eq!(convert("year", "abcd"), None);
        assert_eq!(convert("fnumber", "f/2.8"), Some(Val::Real(2.8)));
        assert_eq!(convert("focal_mm", "5.4 mm"), Some(Val::Real(5.4)));
        assert_eq!(
            convert("gps", "+52.2297+021.0122/"),
            Some(Val::Gps(52.2297, 21.0122))
        );
        assert_eq!(
            convert("gps", "-33.8568+151.2153+012.000/"),
            Some(Val::Gps(-33.8568, 151.2153))
        );
        assert_eq!(convert("gps", "52.1,21.2"), Some(Val::Gps(52.1, 21.2)));
        assert_eq!(convert("gps", "nowhere"), None);
        assert_eq!(convert("model", " \"GH7\" "), Some(Val::Text("GH7".into())));
    }

    #[test]
    fn signatures_leave_out_what_comes_and_goes() {
        let s = signature(Kind::Image, ["Make", "GPSLatitude", GPS_FIELD, "Model"]);
        assert_eq!(sig_text(&s), "Make\nModel");
        assert_eq!(sig_parse(&sig_text(&s)), s);
        let v = signature(Kind::Video, ["location", "video:handler_name", "major_brand"]);
        assert_eq!(sig_text(&v), "major_brand\nvideo:handler_name");
        let a: BTreeSet<String> = ["a", "b", "c", "d"].map(String::from).into();
        let b: BTreeSet<String> = ["a", "b", "c", "e"].map(String::from).into();
        assert!((similarity(&a, &b) - 0.6).abs() < 1e-9);
    }
}
