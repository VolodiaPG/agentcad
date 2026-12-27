//! image_delivery.py: saved PNG bytes to a workspace that the client names. No geometry work.
use crate::cache::Lease;
use crate::util;
use crate::Failure;
use base::json::{self, Json};
use std::path::Path;

const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

fn refused(reason: &str, message: String) -> Failure { Failure::of("ImageDeliveryError", message, reason) }

/// The bytes and resolved name of a saved PNG, read under its cache.
fn saved_png(file: &str) -> Result<(String, Vec<u8>), Failure> {
    let path = util::absolute(file);
    if geom_step::suffix(&path).to_lowercase() != ".png" { return Err(refused("invalid_image", "Delivery accepts saved PNG files only.".to_string())); }
    let unavailable = |e: Failure| if e.kind == "ImageDeliveryError" { e } else { refused("image_unavailable", e.message) };
    // The Inspect cache's lifetime holds, and protects the read from eviction.
    let folder = util::parent(&path);
    let mut lease = None;
    if geom_step::name(&folder) == "inspection" {
        let root = util::parent(&folder);
        let layout = project::layout::resolve(None, Some(Path::new(&root))).map_err(|f| refused("image_unavailable", f.message))?;
        lease = Some(Lease::open(&layout, Some(&root), &[path.clone()]).map_err(unavailable)?);
    }
    if let Some(cache) = lease.as_mut() { cache.validate(&[path.clone()], None).map_err(unavailable)?; }
    if util::is_link(Path::new(&path)) { return Err(refused("invalid_image", "Image delivery cannot read a symlink.".to_string())); }
    let io = |e: std::io::Error| refused("image_unavailable", geom_manifest::os_text(&e, &path));
    let stamp = || std::fs::metadata(&path).map(|m| (m.is_file(), m.len(), m.modified().ok()));
    let before = stamp().map_err(io)?;
    if !before.0 || before.1 < 8 || before.1 > MAX_IMAGE_BYTES { return Err(refused("invalid_image", "Use a regular, nonempty PNG of at most 128 MiB.".to_string())); }
    let data = std::fs::read(&path).map_err(io)?;
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") { return Err(refused("invalid_image", "Saved file is not a PNG image.".to_string())); }
    if stamp().map_err(io)? != before { return Err(refused("image_changed", "Source image changed during delivery; request a fresh reference.".to_string())); }
    Ok((path, data))
}

fn reference(path: String, data: &[u8]) -> Json {
    json::obj(vec![("source_path", path.into()), ("sha256", geom_base::sha256(data).into()), ("mime_type", "image/png".into()), ("total_bytes", data.len().into())])
}

/// `image_reference`
pub fn image_reference(file: &str) -> Result<Json, Failure> { saved_png(file).map(|(path, data)| reference(path, &data)) }

/// `read_saved_png`
pub fn read_saved_png(file: &str, sha256: &str, max_bytes: u64) -> Result<Vec<u8>, Failure> {
    let (_, data) = saved_png(file)?;
    if data.len() as u64 > max_bytes { return Err(refused("image_too_large", "Saved PNG exceeds the viewer limit.".to_string())); }
    if geom_base::sha256(&data) != sha256 { return Err(refused("image_hash_mismatch", "Saved PNG changed before display preparation; no replacement image was used.".to_string())); }
    Ok(data)
}

/// `validate_delivery_dir`
pub fn validate_delivery_dir(delivery_dir: &str) -> Result<String, Failure> {
    if !delivery_dir.starts_with('/') { return Err(refused("invalid_delivery_dir", "delivery_dir must be the current client-supplied absolute workspace directory.".to_string())); }
    if !Path::new(delivery_dir).is_dir() {
        return Err(refused("delivery_dir_unavailable", "The delivery directory does not exist on this server filesystem. Supply an existing shared workspace directory.".to_string()));
    }
    Ok(geom_step::posix(delivery_dir))
}

/// `deliver_png`: copies the pinned bytes, without ever overwriting.
pub fn deliver_png(file: &str, sha256: &str, delivery_dir: &str) -> Result<Json, Failure> {
    if !util::is_hex(sha256, 64) { return Err(refused("invalid_image_hash", "sha256 must be the saved image's 64-character SHA-256.".to_string())); }
    let directory = validate_delivery_dir(delivery_dir)?;
    let target = util::join(&directory, &format!("agentcad-{}.png", sha256));
    let (path, data) = saved_png(file)?;
    if geom_base::sha256(&data) != sha256 {
        return Err(refused("image_hash_mismatch", "Source image hash changed; no replacement bytes were delivered. Use the original saved image and hash.".to_string()));
    }
    let fresh = versioning::publish_new(Path::new(&target), &data).map_err(|e| refused("delivery_write_failed", format!("Cannot publish the PNG in the supplied workspace: {}", e.message)))?;
    let mut status = "copied";
    if !fresh {
        let existing = image_reference(&target).map_err(|_| refused("delivery_conflict", "The existing destination is not the expected regular PNG; it was left unchanged.".to_string()))?;
        if existing.get("sha256").and_then(|s| s.str()) != Some(sha256) { return Err(refused("delivery_conflict", "The existing destination has different bytes; it was left unchanged.".to_string())); }
        status = "reused";
    }
    let mut out = reference(path, &data);
    out.set("delivered_path", target.into());
    out.set("status", status.into());
    Ok(out)
}
