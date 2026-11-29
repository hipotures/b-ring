//! Embeds the web UI (`web/`) into the binary, so `bring-moon` is one file.
//!
//! Generates `$OUT_DIR/assets.rs`: `ASSETS: &[(path, bytes)]`, paths relative
//! to `web/` with `/` separators.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Served file types; everything else under `web/` (licenses, docs) is not.
const SERVED: &[&str] = &["html", "css", "js", "woff2", "svg", "png", "ico"];
/// Shipped by The Mechanics' installer but not used by this app.
const SKIPPED: &[&str] = &["vendor/the-mechanics/the-mechanics.daisyui.css"];

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.expect("dir entry").path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn main() {
    let root =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir")).join("web");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    walk(&root, &mut files);
    let mut code = String::from("pub static ASSETS: &[(&str, &[u8])] = &[\n");
    for f in files {
        println!("cargo:rerun-if-changed={}", f.display());
        let rel = f
            .strip_prefix(&root)
            .expect("under web/")
            .to_str()
            .expect("UTF-8 asset path")
            .replace('\\', "/");
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or_default();
        if !SERVED.contains(&ext) || SKIPPED.contains(&rel.as_str()) {
            continue;
        }
        writeln!(
            code,
            "    ({rel:?}, include_bytes!({:?})),",
            f.display().to_string()
        )
        .expect("write to String");
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("out dir")).join("assets.rs");
    std::fs::write(out, code).expect("write assets.rs");
}
