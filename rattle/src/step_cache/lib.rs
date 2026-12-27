//! Loads a STEP file from its cached shape, which takes a few milliseconds instead of up to a second.
//!
//! The cache is `~/.cache/agentcad/step`. A file's name is the SHA-256 of the STEP file's bytes, so a changed STEP file
//! never finds an old shape, and all projects share the cache. native/kernel/step_cache.cpp has the format, and keeps
//! only shapes that load exactly as the STEP file does. Any failure here only means that the STEP file is read.
use base::json;
use base::{paths, sha256};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FILES: usize = 4096;

fn folder() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    if home.is_empty() { return None; }
    Some(Path::new(&home).join(".cache/agentcad/step"))
}

/// The shape in the STEP file. `read` reads the file itself, when the cache doesn't have it.
pub fn load(step: &Path, read: impl FnOnce() -> Result<i64, String>) -> Result<i64, String> {
    let (folder, key) = match (folder(), sha256::file(step)) { (Some(f), Ok(k)) => (f, k), _ => return read() };
    let kept = folder.join(&key);
    if kept.exists() {
        let found = kernel::call("step_cache_read", &json::obj(vec![("path", paths::text(&kept).into())]));
        if let Some(shape) = found.ok().and_then(|a| a.get("shape").and_then(|s| s.int())) { return Ok(shape); }
    }
    let shape = read()?;
    // Another program may have written the STEP file since it was hashed.
    if sha256::file(step).ok().as_deref() == Some(key.as_str()) { keep(shape, &folder, &key); }
    Ok(shape)
}

fn keep(shape: i64, folder: &Path, key: &str) {
    // Private, since it holds the parts of every project.
    let parent = match folder.parent() { Some(p) => p, None => return };
    if std::fs::create_dir_all(parent).is_err() { return; }
    let _ = std::fs::DirBuilder::new().mode(0o700).create(folder);
    let temporary = folder.join(format!("{}.{}", key, std::process::id()));
    let answer = kernel::call("step_cache_write", &json::obj(vec![("shape", shape.into()), ("path", paths::text(&temporary).into())]));
    let written = answer.ok().and_then(|a| a.get("written").and_then(|w| w.bool())) == Some(true);
    if !written || std::fs::rename(&temporary, folder.join(key)).is_err() { let _ = std::fs::remove_file(&temporary); }
    // Listing the folder can cost more than the rest, so one new file in sixteen pays for it.
    if key.starts_with('0') { trim(folder); }
}

/// Removes the oldest files until the rest is within the limits.
fn trim(folder: &Path) {
    let entries = match std::fs::read_dir(folder) { Ok(e) => e, Err(_) => return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries {
        let entry = match entry { Ok(e) => e, Err(_) => continue };
        if let Ok(about) = entry.metadata() { if let Ok(changed) = about.modified() { files.push((changed, about.len(), entry.path())); } }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    let mut bytes = 0u64;
    for (i, (_, size, path)) in files.iter().enumerate() {
        bytes += *size;
        if i >= MAX_FILES || bytes > MAX_BYTES { let _ = std::fs::remove_file(path); }
    }
}
