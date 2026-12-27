//! file_detect.py: what a file is, by extension and first bytes, before the kernel sees it.
use base::json::{self, Json};
use std::io::Read;
use std::path::Path;

/// The format an extension stands for, such as `.stp` for `step`.
pub fn format_of_extension(ext: &str) -> Option<&'static str> {
    Some(match ext {
        ".step" | ".stp" => "step", ".brep" => "brep", ".stl" => "stl", ".iges" | ".igs" => "iges", ".3mf" => "3mf",
        ".obj" => "obj", ".dxf" => "dxf", ".svg" => "svg", ".glb" => "glb", ".gltf" => "gltf", ".ply" => "ply",
        _ => return None,
    })
}
/// `is_recognized_cad_extension`.
pub fn is_recognized_cad_extension(path: &str) -> bool { format_of_extension(&crate::suffix(path).to_lowercase()).is_some() }

fn category(format: &str) -> &'static str {
    match format { "step" | "brep" => "tier0_brep", "stl" => "tier1_mesh", "glb" | "gltf" | "ply" => "display_format", _ => "tier2_recognized" }
}

fn found(kind: &str, format: Option<&str>, ext: &str, size: u64) -> Json {
    json::obj(vec![("category", kind.into()), ("format", format.into()), ("extension", ext.into()), ("size_bytes", Json::Int(size as i64))])
}

/// `detect_file_type`: a classification with `category`, `format`, `extension` and `size_bytes`. It never fails.
pub fn detect(path: &str) -> Json {
    let shown = crate::posix(path);
    let p = Path::new(&shown);
    let ext = crate::suffix(path).to_lowercase();
    let with = |mut report: Json, key: &str, value: &str| { report.set(key, value.into()); report };
    if !p.exists() {
        if std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false) { return with(found("not_a_file", None, &ext, 0), "reason", "broken_symlink"); }
        return found("missing", None, &ext, 0);
    }
    if p.is_dir() { return with(found("not_a_file", None, "", 0), "reason", "directory"); }
    let size = match std::fs::metadata(p) { Ok(m) => m.len(), Err(e) => return with(found("not_a_file", None, &ext, 0), "reason", &os_error(&e, &shown)) };
    if size == 0 { return found("empty", format_of_extension(&ext), &ext, 0); }
    let mut head = Vec::new();
    if let Err(e) = std::fs::File::open(p).and_then(|f| f.take(512).read_to_end(&mut head)) {
        return with(found("not_a_file", None, &ext, size), "reason", &os_error(&e, &shown));
    }
    let magic = detect_magic(&head);
    let expected = match format_of_extension(&ext) { Some(f) => f, None => return found("unknown_format", magic, &ext, size) };
    if let Some(actual) = magic {
        if actual != expected && !(expected == "3mf" && actual == "zip") { return with(found("malformed", magic, &ext, size), "expected_format", expected); }
    }
    found(category(expected), Some(expected), &ext, size)
}

/// `str(OSError)`.
fn os_error(e: &std::io::Error, path: &str) -> String {
    let code = e.raw_os_error().unwrap_or(0);
    let text = e.to_string();
    let why = text.split(" (os error").next().unwrap_or("").to_string();
    format!("[Errno {}] {}: {}", code, why, geom_base::py_repr(&Json::from(path)))
}

fn detect_magic(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"ISO-10303-21") { return Some("step"); }
    if head.starts_with(b"DBRep_DrawableShape") { return Some("brep"); }
    if head.starts_with(b"glTF") { return Some("glb"); }
    if head.starts_with(b"PK\x03\x04") { return Some("zip"); }
    if head.starts_with(b"ply\n") || head.starts_with(b"ply\r\n") || head.starts_with(b"ply ") { return Some("ply"); }
    let text = String::from_utf8_lossy(head).trim_start().to_lowercase();
    if text.starts_with("<!doctype html") || text.starts_with("<html") { return Some("html"); }
    if text.starts_with("<?xml") || text.starts_with("<svg") { return Some("svg"); }
    if text.starts_with("solid ") { return Some("stl"); }
    None
}
