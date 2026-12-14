//! Embeds the public share web UI (`web/`) and shared vendored assets
//! (`../bring-moon/web/vendor/{the-mechanics,leaflet,supercluster}`) into the
//! `bring-share` binary so it stays a single self-contained executable.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const SERVED: &[&str] = &["html", "css", "js", "woff2", "svg", "png", "ico"];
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

fn emit_dir(code: &mut String, root: &Path, prefix: &str) {
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    walk(root, &mut files);
    for f in files {
        println!("cargo:rerun-if-changed={}", f.display());
        let rel = f
            .strip_prefix(root)
            .expect("under root")
            .to_str()
            .expect("UTF-8 asset path")
            .replace('\\', "/");
        let full_rel = if prefix.is_empty() {
            rel
        } else {
            format!("{prefix}/{rel}")
        };
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or_default();
        if !SERVED.contains(&ext) || SKIPPED.contains(&full_rel.as_str()) {
            continue;
        }
        writeln!(
            code,
            "    ({full_rel:?}, include_bytes!({:?})),",
            f.display().to_string()
        )
        .expect("write to String");
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let web_root = manifest.join("web");
    let vendor_root = manifest.join("../bring-moon/web/vendor");

    let mut code = String::from("pub static ASSETS: &[(&str, &[u8])] = &[\n");
    emit_dir(&mut code, &web_root, "");
    for pkg in ["the-mechanics", "leaflet", "supercluster", "openseadragon"] {
        emit_dir(&mut code, &vendor_root.join(pkg), &format!("vendor/{pkg}"));
    }
    code.push_str("];\n");

    let out = PathBuf::from(std::env::var("OUT_DIR").expect("out dir")).join("assets.rs");
    std::fs::write(out, code).expect("write assets.rs");
}
