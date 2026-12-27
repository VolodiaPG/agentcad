//! Paths with `pathlib`'s meaning, and atomic writes.
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub fn text(path: &Path) -> String { path.to_string_lossy().to_string() }

pub fn cwd() -> PathBuf { std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")) }

/// `Path(p).resolve()`: absolute, with every link followed, also one whose target is missing. Names keep the case
/// that they were written in.
pub fn resolve(path: &Path) -> PathBuf {
    let whole = if path.is_absolute() { path.to_path_buf() } else { cwd().join(path) };
    let mut parts: Vec<String> = text(&whole).split('/').rev().map(|s| s.to_string()).collect();
    let mut done = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = parts.pop() {
        if part.is_empty() || part.as_str() == "." { continue; }
        if part.as_str() == ".." { done = match done.parent() { Some(p) => p.to_path_buf(), None => PathBuf::from("/") }; continue; }
        let next = done.join(&part);
        match std::fs::read_link(&next) {
            Ok(target) if links < 40 => {
                links += 1;
                let target = text(&target);
                if target.starts_with('/') { done = PathBuf::from("/"); }
                for piece in target.split('/').rev() { parts.push(piece.to_string()); }
            }
            _ => done = next,
        }
    }
    done
}

/// `path.relative_to(root).as_posix()`, or None if it lies elsewhere.
pub fn relative_to(path: &Path, root: &Path) -> Option<String> {
    let (p, r) = (text(path), text(root));
    if p == r { return Some(".".to_string()); }
    let prefix = if r.ends_with('/') { r } else { format!("{}/", r) };
    p.strip_prefix(prefix.as_str()).map(|s| s.to_string())
}

pub fn is_relative_to(path: &Path, root: &Path) -> bool { relative_to(path, root).is_some() }

/// `os.path.relpath(path, start)` for two resolved paths.
pub fn relpath(path: &Path, start: &Path) -> String {
    let (p, s) = (text(path), text(start));
    let a: Vec<&str> = p.split('/').filter(|x| !x.is_empty()).collect();
    let b: Vec<&str> = s.split('/').filter(|x| !x.is_empty()).collect();
    let mut same = 0;
    while same < a.len() && same < b.len() && a[same] == b[same] { same += 1; }
    let mut out: Vec<&str> = Vec::new();
    for _ in same..b.len() { out.push(".."); }
    for part in &a[same..] { out.push(part); }
    if out.is_empty() { ".".to_string() } else { out.join("/") }
}

/// Writes beside the target, syncs, then renames over it, so a reader sees the old file or the new one.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let name = format!(".{}.{}.tmp", path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), std::process::id());
    let temporary = path.with_file_name(name);
    let result = write_synced(&temporary, data).and_then(|_| std::fs::rename(&temporary, path));
    if result.is_err() { let _ = std::fs::remove_file(&temporary); }
    result
}

fn write_synced(path: &Path, data: &[u8]) -> std::io::Result<()> {
    // Private, as the temporary files are that Python renames into place.
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    file.write_all(data)?;
    file.sync_all()
}
