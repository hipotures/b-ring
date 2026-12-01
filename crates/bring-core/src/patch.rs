//! Metadata patches (`<target>.xmp` next to a file): an XMP packet marked
//! `bring:mode="patch"` that sets metadata fields of its target, a file of
//! the same name (minus `.xmp`) in the same folder. Another app (Subdicta)
//! writes one; the Moon sends its fields to the Ring once the target is
//! there and then deletes it. The target's bytes are never changed: the
//! Ring keeps the fields next to the file (`file_notes`), so hashes stay.
//!
//! Any other `.xmp` (a darktable or digiKam sidecar) is an ordinary file.
//!
//! The parser below reads the small subset of XML that XMP packets use
//! (elements, attributes, text, entities, CDATA); namespaces are matched by
//! their URI, not by prefix.

use serde::{Deserialize, Serialize};

/// The namespace that marks a patch.
pub const BRING_NS: &str = "https://github.com/hipotures/b-ring/ns/patch/1.0/";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// A patch file larger than this is not read as one.
pub const MAX_PATCH_BYTES: u64 = 64 * 1024;
/// Longest value of `description` / `title`, in characters.
pub const MAX_VALUE_CHARS: usize = 4000;
/// At most this many `subject` keywords, each at most `MAX_SUBJECT_CHARS`.
pub const MAX_SUBJECTS: usize = 50;
pub const MAX_SUBJECT_CHARS: usize = 100;

/// Fields a patch may set. `description` and `title` are kept with the file
/// (no value: taken off); each `subject` keyword becomes a tag.
pub const FIELDS: &[&str] = &["description", "title", "subject"];

/// One field of a patch, as sent to the Ring (`POST /files/{id}/meta-patch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchField {
    /// One of [`FIELDS`]. `subject` comes once per keyword.
    pub name: String,
    /// `None` (or empty) takes the field off.
    #[serde(default)]
    pub value: Option<String>,
}

/// A parsed patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaPatch {
    /// The target's file name (same folder).
    pub target: String,
    /// `bring:createdBy`, e.g. `io.github.hipotures.subdicta`.
    pub producer: Option<String>,
    pub fields: Vec<PatchField>,
    /// Properties the patch has that B-Ring does not take (left alone).
    pub ignored: Vec<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PatchError {
    #[error("larger than {MAX_PATCH_BYTES} bytes")]
    TooLarge,
    #[error("not UTF-8")]
    NotUtf8,
    #[error("malformed XML: {0}")]
    Malformed(&'static str),
    #[error("no bring:target")]
    NoTarget,
    #[error("bring:target is not a plain file name")]
    BadTarget,
    #[error("{0}")]
    Invalid(String),
}

/// Quick check on the first bytes of a `.xmp` file: could it be a patch?
/// (A real check is [`parse`].)
pub fn sniff(head: &[u8]) -> bool {
    head.windows(BRING_NS.len())
        .any(|w| w == BRING_NS.as_bytes())
}

/// True if `file_name` names a possible patch file.
pub fn is_patch_name(file_name: &str) -> bool {
    file_name.len() > 4 && file_name[file_name.len() - 4..].eq_ignore_ascii_case(".xmp")
}

/// A target name: a plain file name, no folders, no control characters.
pub fn valid_target(t: &str) -> bool {
    !t.is_empty()
        && t != "."
        && t != ".."
        && !t.contains(['/', '\\'])
        && !t.chars().any(char::is_control)
}

impl MetaPatch {
    /// The patch must be called exactly `<target>.xmp`.
    pub fn matches_file_name(&self, file_name: &str) -> bool {
        file_name.strip_suffix(".xmp") == Some(self.target.as_str())
    }
}

/// Checks fields before they are sent or stored.
pub fn validate(fields: &[PatchField]) -> Result<(), PatchError> {
    let mut subjects = 0;
    for f in fields {
        let v = f.value.as_deref().unwrap_or("");
        match f.name.as_str() {
            "description" | "title" => {
                if v.chars().count() > MAX_VALUE_CHARS {
                    return Err(PatchError::Invalid(format!(
                        "{} longer than {MAX_VALUE_CHARS} characters",
                        f.name
                    )));
                }
                if v.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
                    return Err(PatchError::Invalid(format!(
                        "{} has control characters",
                        f.name
                    )));
                }
            }
            "subject" => {
                subjects += 1;
                if subjects > MAX_SUBJECTS {
                    return Err(PatchError::Invalid(format!(
                        "more than {MAX_SUBJECTS} subjects"
                    )));
                }
                if v.chars().count() > MAX_SUBJECT_CHARS || v.chars().any(char::is_control) {
                    return Err(PatchError::Invalid(format!("subject {v:?} is not a tag")));
                }
            }
            other => {
                return Err(PatchError::Invalid(format!(
                    "field {other:?} cannot be patched"
                )));
            }
        }
    }
    Ok(())
}

/// Reads a patch. `Ok(None)`: an ordinary XMP file (not a B-Ring patch).
pub fn parse(bytes: &[u8]) -> Result<Option<MetaPatch>, PatchError> {
    if bytes.len() as u64 > MAX_PATCH_BYTES {
        return Err(PatchError::TooLarge);
    }
    if !sniff(bytes) {
        return Ok(None);
    }
    let s = std::str::from_utf8(bytes).map_err(|_| PatchError::NotUtf8)?;
    let evs = events(s)?;

    // Prefixes bound to each namespace (anywhere in the packet).
    let mut bring = Vec::new();
    let mut dc = Vec::new();
    let mut rdf = Vec::new();
    for e in &evs {
        if let Ev::Start { attrs, .. } = e {
            for (k, v) in attrs {
                if let Some(p) = k.strip_prefix("xmlns:") {
                    match v.as_str() {
                        BRING_NS => bring.push(p),
                        DC_NS => dc.push(p),
                        RDF_NS => rdf.push(p),
                        _ => {}
                    }
                }
            }
        }
    }
    let is = |name: &str, ns: &[&str], local: &str| {
        name.split_once(':')
            .is_some_and(|(p, l)| l == local && ns.contains(&p))
    };

    let mut mode = None;
    let mut target = None;
    let mut producer = None;
    let mut fields = Vec::new();
    let mut ignored = Vec::new();
    // Element names from the root down; a property is a child of rdf:Description.
    let mut stack: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < evs.len() {
        match &evs[i] {
            Ev::Start { name, attrs, empty } => {
                let in_desc = stack.last().is_some_and(|p| is(p, &rdf, "Description"));
                if is(name, &rdf, "Description") {
                    for (k, v) in attrs {
                        if k.starts_with("xmlns:") || k == "xmlns" || is(k, &rdf, "about") {
                            continue;
                        }
                        if is(k, &bring, "mode") {
                            mode = Some(v.clone());
                        } else if is(k, &bring, "target") {
                            target = Some(v.clone());
                        } else if is(k, &bring, "createdBy") {
                            producer = Some(v.clone());
                        } else if is(k, &dc, "description") || is(k, &dc, "title") {
                            let local = k.split_once(':').map_or(k.as_str(), |x| x.1);
                            fields.push(field(local, Some(v.clone())));
                        } else if !k.starts_with("bring") {
                            ignored.push(k.clone());
                        }
                    }
                } else if in_desc {
                    // A property: read it whole.
                    let (end, items, text) = property(&evs, i, &rdf)?;
                    if is(name, &bring, "mode") {
                        mode = Some(text);
                    } else if is(name, &bring, "target") {
                        target = Some(text);
                    } else if is(name, &bring, "createdBy") {
                        producer = Some(text);
                    } else if is(name, &dc, "description") || is(name, &dc, "title") {
                        let local = name.split_once(':').map_or(*name, |x| x.1);
                        // A language alternative: x-default, else the first.
                        let v = items
                            .iter()
                            .find(|(lang, _)| lang.as_deref() == Some("x-default"))
                            .or(items.first())
                            .map(|(_, v)| v.clone())
                            .unwrap_or(text);
                        fields.push(field(local, Some(v)));
                    } else if is(name, &dc, "subject") {
                        for (_, v) in items {
                            if !v.trim().is_empty() {
                                fields.push(field("subject", Some(v)));
                            }
                        }
                    } else if !name
                        .split_once(':')
                        .is_some_and(|(p, _)| bring.contains(&p))
                    {
                        ignored.push((*name).to_owned());
                    }
                    i = end + 1;
                    continue;
                }
                if !empty {
                    stack.push(*name);
                }
            }
            Ev::End { .. } => {
                stack.pop();
            }
            Ev::Text(_) => {}
        }
        i += 1;
    }
    if mode.as_deref().map(str::trim) != Some("patch") {
        return Ok(None);
    }
    let target = target
        .map(|t| t.trim().to_owned())
        .ok_or(PatchError::NoTarget)?;
    if !valid_target(&target) {
        return Err(PatchError::BadTarget);
    }
    // The same field twice: the last one counts (subjects add up).
    let mut out: Vec<PatchField> = Vec::new();
    for f in fields {
        if f.name != "subject" {
            out.retain(|o| o.name != f.name);
        }
        out.push(f);
    }
    validate(&out)?;
    Ok(Some(MetaPatch {
        target,
        producer: producer
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty()),
        fields: out,
        ignored,
    }))
}

/// Every property of an XMP packet (as in a picture), in its order: the
/// name as the packet writes it (`prefix:Name`), a language alternative's
/// `x-default` (else its first) item, a list's items joined with `, `.
/// Namespace declarations and `rdf:about` are left out; a malformed packet
/// gives nothing.
pub fn xmp_properties(packet: &str) -> Vec<(String, String)> {
    let Ok(evs) = events(packet) else {
        return Vec::new();
    };
    let mut rdf = Vec::new();
    for e in &evs {
        if let Ev::Start { attrs, .. } = e {
            for (k, v) in attrs {
                if let Some(p) = k.strip_prefix("xmlns:")
                    && v == RDF_NS
                {
                    rdf.push(p);
                }
            }
        }
    }
    let is_desc = |n: &str| {
        n.split_once(':')
            .is_some_and(|(p, l)| l == "Description" && rdf.contains(&p))
    };
    let skip = |k: &str| {
        k == "xmlns"
            || k.starts_with("xmlns:")
            || k.starts_with("xml:")
            || k.split_once(':').is_some_and(|(p, _)| rdf.contains(&p))
    };
    let mut out: Vec<(String, String)> = Vec::new();
    let mut put = |name: &str, v: String| {
        let v = v.trim().to_owned();
        if !v.is_empty() && !out.iter().any(|(n, _)| n == name) {
            out.push((name.to_owned(), v));
        }
    };
    let mut stack: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < evs.len() {
        match &evs[i] {
            Ev::Start { name, attrs, empty } => {
                if is_desc(name) {
                    for (k, v) in attrs {
                        if !skip(k) {
                            put(k, v.clone());
                        }
                    }
                } else if stack.last().is_some_and(|p| is_desc(p)) {
                    let Ok((end, items, text)) = property(&evs, i, &rdf) else {
                        return out;
                    };
                    let alt = items.iter().any(|(lang, _)| lang.is_some());
                    let v = if alt {
                        items
                            .iter()
                            .find(|(lang, _)| lang.as_deref() == Some("x-default"))
                            .or(items.first())
                            .map(|(_, v)| v.clone())
                            .unwrap_or_default()
                    } else if !items.is_empty() {
                        items
                            .iter()
                            .map(|(_, v)| v.trim())
                            .filter(|v| !v.is_empty())
                            .collect::<Vec<_>>()
                            .join(", ")
                    } else {
                        text
                    };
                    put(name, v);
                    i = end + 1;
                    continue;
                }
                if !empty {
                    stack.push(*name);
                }
            }
            Ev::End { .. } => {
                stack.pop();
            }
            Ev::Text(_) => {}
        }
        i += 1;
    }
    out
}

fn field(name: &str, value: Option<String>) -> PatchField {
    let value = value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    PatchField {
        name: name.to_owned(),
        value,
    }
}

/// A property read whole: the index of its end, its `rdf:li` items (with
/// `xml:lang`) and its own direct text.
type Property = (usize, Vec<(Option<String>, String)>, String);

/// Reads the property starting at `evs[start]`: returns the index of its
/// end, its `rdf:li` items (with `xml:lang`) and its own direct text.
fn property(evs: &[Ev<'_>], start: usize, rdf: &[&str]) -> Result<Property, PatchError> {
    let Ev::Start { empty, .. } = &evs[start] else {
        unreachable!()
    };
    if *empty {
        return Ok((start, Vec::new(), String::new()));
    }
    let is_li = |n: &str| {
        n.split_once(':')
            .is_some_and(|(p, l)| l == "li" && rdf.contains(&p))
    };
    let mut depth = 0usize;
    let mut items = Vec::new();
    let mut text = String::new();
    let mut li: Option<(Option<String>, String)> = None;
    let mut j = start + 1;
    while j < evs.len() {
        match &evs[j] {
            Ev::Start { name, attrs, empty } => {
                if is_li(name) {
                    let lang = attrs
                        .iter()
                        .find(|(k, _)| k == "xml:lang")
                        .map(|(_, v)| v.clone());
                    if *empty {
                        items.push((lang, String::new()));
                    } else {
                        li = Some((lang, String::new()));
                    }
                }
                if !empty {
                    depth += 1;
                }
            }
            Ev::End { name } => {
                if depth == 0 {
                    return Ok((j, items, text.trim().to_owned()));
                }
                depth -= 1;
                if is_li(name)
                    && let Some(done) = li.take()
                {
                    items.push(done);
                }
            }
            Ev::Text(t) => match &mut li {
                Some((_, v)) => v.push_str(t),
                None if depth == 0 => text.push_str(t),
                None => {}
            },
        }
        j += 1;
    }
    Err(PatchError::Malformed("unclosed property"))
}

#[derive(Debug)]
enum Ev<'a> {
    Start {
        name: &'a str,
        attrs: Vec<(String, String)>,
        empty: bool,
    },
    End {
        #[allow(dead_code)]
        name: &'a str,
    },
    Text(String),
}

/// XML into start / end / text events; checks that tags nest.
fn events(s: &str) -> Result<Vec<Ev<'_>>, PatchError> {
    let mut out = Vec::new();
    let mut open: Vec<&str> = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            push_text(&mut out, rest)?;
            break;
        };
        if lt > 0 {
            push_text(&mut out, &rest[..lt])?;
        }
        rest = &rest[lt..];
        if let Some(r) = rest.strip_prefix("<?") {
            rest = &r[r.find("?>").ok_or(PatchError::Malformed("unclosed <?"))? + 2..];
        } else if let Some(r) = rest.strip_prefix("<!--") {
            rest = &r[r
                .find("-->")
                .ok_or(PatchError::Malformed("unclosed comment"))?
                + 3..];
        } else if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let end = r
                .find("]]>")
                .ok_or(PatchError::Malformed("unclosed CDATA"))?;
            out.push(Ev::Text(r[..end].to_owned()));
            rest = &r[end + 3..];
        } else if let Some(r) = rest.strip_prefix("<!") {
            rest = &r[r.find('>').ok_or(PatchError::Malformed("unclosed <!"))? + 1..];
        } else if let Some(r) = rest.strip_prefix("</") {
            let end = r
                .find('>')
                .ok_or(PatchError::Malformed("unclosed end tag"))?;
            let name = r[..end].trim();
            if open.pop() != Some(name) {
                return Err(PatchError::Malformed("tags do not nest"));
            }
            out.push(Ev::End { name });
            rest = &r[end + 1..];
        } else {
            let r = &rest[1..];
            let end = tag_end(r).ok_or(PatchError::Malformed("unclosed tag"))?;
            let mut body = &r[..end];
            let empty = body.ends_with('/');
            if empty {
                body = &body[..body.len() - 1];
            }
            let name_end = body.find(|c: char| c.is_whitespace()).unwrap_or(body.len());
            let name = &body[..name_end];
            if name.is_empty() {
                return Err(PatchError::Malformed("empty tag name"));
            }
            let attrs = attributes(&body[name_end..])?;
            if !empty {
                open.push(name);
            }
            out.push(Ev::Start { name, attrs, empty });
            rest = &r[end + 1..];
        }
    }
    if !open.is_empty() {
        return Err(PatchError::Malformed("unclosed element"));
    }
    Ok(out)
}

/// Index of the `>` ending a tag, skipping quoted attribute values.
fn tag_end(r: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in r.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

fn attributes(mut s: &str) -> Result<Vec<(String, String)>, PatchError> {
    let mut out = Vec::new();
    loop {
        s = s.trim_start();
        if s.is_empty() {
            return Ok(out);
        }
        let eq = s
            .find('=')
            .ok_or(PatchError::Malformed("attribute without value"))?;
        let name = s[..eq].trim().to_owned();
        let after = s[eq + 1..].trim_start();
        let q = after
            .chars()
            .next()
            .ok_or(PatchError::Malformed("attribute without value"))?;
        if q != '"' && q != '\'' {
            return Err(PatchError::Malformed("unquoted attribute"));
        }
        let close = after[1..]
            .find(q)
            .ok_or(PatchError::Malformed("unclosed attribute"))?;
        out.push((name, unescape(&after[1..1 + close])?));
        s = &after[close + 2..];
    }
}

fn push_text(out: &mut Vec<Ev<'_>>, t: &str) -> Result<(), PatchError> {
    out.push(Ev::Text(unescape(t)?));
    Ok(())
}

fn unescape(s: &str) -> Result<String, PatchError> {
    if !s.contains('&') {
        return Ok(s.to_owned());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let r = &rest[amp + 1..];
        let semi = r.find(';').ok_or(PatchError::Malformed("bad entity"))?;
        let ent = &r[..semi];
        let c = match ent {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let n = if let Some(h) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                    u32::from_str_radix(h, 16).ok()
                } else if let Some(d) = ent.strip_prefix('#') {
                    d.parse().ok()
                } else {
                    None
                };
                n.and_then(char::from_u32)
                    .ok_or(PatchError::Malformed("bad entity"))?
            }
        };
        out.push(c);
        rest = &r[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Subdicta writes (`subdicta-core::patch::new_patch`).
    fn subdicta(target: &str, text: &str) -> String {
        format!(
            "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
 <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
  <rdf:Description rdf:about=\"\" xmlns:bring=\"{BRING_NS}\" bring:mode=\"patch\" \
bring:target=\"{target}\" bring:createdBy=\"io.github.hipotures.subdicta\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n\
   <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">{text}</rdf:li></rdf:Alt></dc:description>\n\
  </rdf:Description>\n\
 </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>"
        )
    }

    #[test]
    fn reads_a_subdicta_patch() {
        let p = parse(subdicta("Screenshot_1.jpg", "Zrzut &amp; opis &lt;ważny&gt;").as_bytes())
            .unwrap()
            .unwrap();
        assert_eq!(p.target, "Screenshot_1.jpg");
        assert_eq!(p.producer.as_deref(), Some("io.github.hipotures.subdicta"));
        assert_eq!(
            p.fields,
            vec![PatchField {
                name: "description".into(),
                value: Some("Zrzut & opis <ważny>".into())
            }]
        );
        assert!(p.matches_file_name("Screenshot_1.jpg.xmp"));
        assert!(!p.matches_file_name("Other.jpg.xmp"));
    }

    #[test]
    fn other_xmp_is_not_a_patch() {
        let darktable = "<?xpacket begin=\"\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"3\"/></rdf:RDF></x:xmpmeta>";
        assert_eq!(parse(darktable.as_bytes()), Ok(None));
        // The namespace, but not in patch mode.
        let s = subdicta("a.jpg", "x").replace("bring:mode=\"patch\"", "bring:mode=\"other\"");
        assert_eq!(parse(s.as_bytes()), Ok(None));
    }

    #[test]
    fn element_form_other_prefixes_title_subject_and_clearing() {
        let s = format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><r:RDF xmlns:r=\"{RDF_NS}\">\
<r:Description r:about=\"\" xmlns:b=\"{BRING_NS}\" xmlns:d=\"{DC_NS}\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\">\
<b:mode>patch</b:mode><b:target>v.mp4</b:target>\
<d:title><r:Alt><r:li xml:lang=\"pl\">Tytuł</r:li><r:li xml:lang=\"x-default\">Title</r:li></r:Alt></d:title>\
<d:subject><r:Bag><r:li>morze</r:li><r:li> </r:li><r:li>lato</r:li></r:Bag></d:subject>\
<d:description/><xmp:Rating>5</xmp:Rating>\
</r:Description></r:RDF></x:xmpmeta>"
        );
        let p = parse(s.as_bytes()).unwrap().unwrap();
        assert_eq!(p.target, "v.mp4");
        assert_eq!(p.producer, None);
        let f = |n: &str, v: Option<&str>| PatchField {
            name: n.into(),
            value: v.map(Into::into),
        };
        assert_eq!(
            p.fields,
            vec![
                f("title", Some("Title")),
                f("subject", Some("morze")),
                f("subject", Some("lato")),
                f("description", None),
            ]
        );
        assert_eq!(p.ignored, vec!["xmp:Rating".to_owned()]);
    }

    #[test]
    fn rejects_bad_targets_and_limits() {
        for t in ["../a.jpg", "dir/a.jpg", "", ".."] {
            let r = parse(subdicta(t, "x").as_bytes());
            assert!(
                matches!(r, Err(PatchError::BadTarget | PatchError::NoTarget)),
                "{t}: {r:?}"
            );
        }
        let long = "a".repeat(MAX_VALUE_CHARS + 1);
        assert!(matches!(
            parse(subdicta("a.jpg", &long).as_bytes()),
            Err(PatchError::Invalid(_))
        ));
        let mut big = subdicta("a.jpg", "x").into_bytes();
        big.resize(MAX_PATCH_BYTES as usize + 1, b' ');
        assert_eq!(parse(&big), Err(PatchError::TooLarge));
        assert!(matches!(
            parse(subdicta("a.jpg", "x").replace("</rdf:Alt>", "").as_bytes()),
            Err(PatchError::Malformed(_))
        ));
        assert!(
            validate(&[PatchField {
                name: "make".into(),
                value: None
            }])
            .is_err()
        );
    }

    #[test]
    fn reads_every_property_of_a_picture_packet() {
        let x = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:subdicta="https://github.com/hipotures/subdicta/ns/1.0/"
  xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmp:CreatorTool="Subdicta 0.1">
 <subdicta:Dictation>Kupić bilet &amp; wrócić</subdicta:Dictation>
 <subdicta:OcrText>linia 1
linia 2</subdicta:OcrText>
 <dc:title><rdf:Alt><rdf:li xml:lang="pl">T pl</rdf:li><rdf:li xml:lang="x-default">T</rdf:li></rdf:Alt></dc:title>
 <dc:subject><rdf:Bag><rdf:li>a</rdf:li><rdf:li>b</rdf:li></rdf:Bag></dc:subject>
</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;
        let p = xmp_properties(x);
        let get = |n: &str| p.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
        assert_eq!(get("xmp:CreatorTool"), Some("Subdicta 0.1"));
        assert_eq!(get("subdicta:Dictation"), Some("Kupić bilet & wrócić"));
        assert_eq!(get("subdicta:OcrText"), Some("linia 1\nlinia 2"));
        assert_eq!(get("dc:title"), Some("T"));
        assert_eq!(get("dc:subject"), Some("a, b"));
        assert!(get("rdf:about").is_none() && !p.iter().any(|(k, _)| k.starts_with("xmlns")));
        assert!(xmp_properties("<broken").is_empty());
    }

    #[test]
    fn names() {
        assert!(is_patch_name("a.jpg.xmp"));
        assert!(is_patch_name("a.jpg.XMP"));
        assert!(!is_patch_name(".xmp"));
        assert!(!is_patch_name("a.jpg"));
    }
}
