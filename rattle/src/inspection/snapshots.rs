//! inspection_snapshots.py: bounded storage for complete inspection responses.
use crate::util::{self, LOCK_WAIT_MS};
use crate::{limits, Failure};
use base::json::{self, Json};
use base::paths;
use project::Layout;
use std::path::{Path, PathBuf};

const UNAVAILABLE: &str = "response_snapshot_unavailable";
const EXPIRED: &str = "response_snapshot_expired";
const LIMIT: &str = "response_snapshot_resource_limit";

fn unavailable(message: String) -> Failure { Failure::of("SnapshotUnavailable", message, UNAVAILABLE) }
fn over(message: String) -> Failure { Failure::of("SnapshotResourceLimit", message, LIMIT) }

fn is_id(text: &str) -> bool { text.strip_prefix("delivery_").map(|h| util::is_hex(h, 64)).unwrap_or(false) }

struct Entry { created: f64, name: String, path: PathBuf, size: i64, expires: f64 }

pub struct SnapshotStore { directory: PathBuf, max_age: i64, max_bytes: i64 }

fn utc(value: f64) -> Result<String, Failure> {
    util::utc(value).ok_or_else(|| unavailable("Snapshot max_age_seconds produces an unsupported expiry timestamp.".to_string()))
}

fn modified(path: &Path) -> Result<(f64, i64), Failure> {
    let meta = std::fs::metadata(path).map_err(|e| util::io(e, path))?;
    let time = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as f64 / 1e9).unwrap_or(0.0);
    Ok((time, meta.len() as i64))
}

impl SnapshotStore {
    pub fn new(layout: &Layout) -> Result<SnapshotStore, Failure> {
        let directory = layout.artifact_path(".agentcad/inspection_delivery")?;
        let (max_age, max_bytes) = limits::retention(&layout.project_root, "snapshots", 30 * 24 * 60 * 60, 64 * 1024 * 1024).map_err(unavailable)?;
        Ok(SnapshotStore { directory, max_age, max_bytes })
    }

    fn transaction(&self) -> Result<base::host::Lock, Failure> {
        util::mkdirs(&self.directory)?;
        let lock = self.directory.join("retention.lock");
        if util::is_link(&lock) { return Err(unavailable("Snapshot retention lock must not be a symlink.".to_string())); }
        let held = util::locked(&lock, LOCK_WAIT_MS)?.ok_or_else(|| over("Snapshot storage is busy; retry this read or delivery.".to_string()))?;
        for name in util::names(&self.directory) {
            let left = name.strip_prefix(".delivery_").and_then(|r| r.strip_suffix(".tmp")).and_then(|r| r.split_once(".json."))
                .map(|(id, token)| util::is_hex(id, 64) && !token.is_empty() && !token.contains('.')).unwrap_or(false);
            if left { let path = self.directory.join(&name); std::fs::remove_file(&path).map_err(|e| util::io(e, &path))?; }
        }
        Ok(held)
    }

    fn timing(&self, body: &Json, modified: f64) -> Result<(f64, f64), Failure> {
        let bad = || unavailable("Invalid snapshot retention evidence.".to_string());
        if !body.is_obj() { return Err(bad()); }
        let none = json::obj(vec![]);
        let timing = body.get("snapshot_retention").unwrap_or(&none);
        if !timing.is_obj() { return Err(bad()); }
        let number = |v: &Json| match v { Json::Int(_) | Json::Float(_) => v.num().filter(|n| n.is_finite()), _ => None };
        let created = match timing.get("created_at") { Some(v) => number(v).ok_or_else(bad)?, None => modified };
        if !created.is_finite() { return Err(bad()); }
        let expires = match timing.get("expires_at") { Some(v) => number(v).ok_or_else(bad)?, None => created + self.max_age as f64 };
        if !expires.is_finite() || expires < created { return Err(bad()); }
        Ok((created, expires.min(created + self.max_age as f64)))
    }

    fn entries(&self) -> Result<Vec<Entry>, Failure> {
        let mut out = Vec::new();
        for name in util::names(&self.directory) {
            if !name.strip_suffix(".json").map(is_id).unwrap_or(false) { continue; }
            let path = self.directory.join(&name);
            if util::is_link(&path) || !path.is_file() { return Err(unavailable(format!("Snapshot must be a regular file: {}", paths::text(&path)))); }
            let (time, size) = modified(&path)?;
            let body = if size <= self.max_bytes { std::fs::read_to_string(&path).ok().and_then(|t| json::parse(&t).ok()) } else { Some(json::obj(vec![])) };
            let (created, expires) = match body.map(|b| self.timing(&b, time)) { Some(Ok(t)) => t, _ => (time, time + self.max_age as f64) };
            out.push(Entry { created, name, path, size, expires });
        }
        out.sort_by(|a, b| a.created.partial_cmp(&b.created).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.name.cmp(&b.name)));
        Ok(out)
    }

    fn prune(&self, entries: Vec<Entry>, now: f64, reserve: i64, keep: Option<&Path>) -> Result<(), Failure> {
        let kept = |e: &Entry| keep == Some(e.path.as_path());
        let remove = |e: &Entry| std::fs::remove_file(&e.path).map_err(|why| util::io(why, &e.path));
        let mut remaining = Vec::new();
        for entry in entries {
            if entry.expires <= now && !kept(&entry) { remove(&entry)?; } else { remaining.push(entry); }
        }
        let mut size: i64 = remaining.iter().map(|e| e.size).sum::<i64>() + reserve;
        if reserve > self.max_bytes || remaining.iter().filter(|e| kept(e)).map(|e| e.size).sum::<i64>() + reserve > self.max_bytes {
            return Err(over(format!("Snapshot exceeds the {}-byte response snapshot quota. Increase inspection.snapshots.max_bytes.", self.max_bytes)));
        }
        for entry in &remaining {
            if size <= self.max_bytes { break; }
            if !kept(entry) { remove(entry)?; size -= entry.size; }
        }
        Ok(())
    }

    /// (body, reference, expiry)
    fn load(&self, path: &Path) -> Result<(Json, Json, f64), Failure> {
        let missing = || unavailable("Response snapshot is missing or evicted. Request a fresh report for new evidence; the historical response cannot be regenerated.".to_string());
        if util::is_link(path) { return Err(unavailable("Snapshot must not be a symlink.".to_string())); }
        if !path.exists() { return Err(missing()); }
        let (_, size) = modified(path)?;
        if size > self.max_bytes {
            return Err(over(format!("Snapshot exceeds the {}-byte response snapshot quota. Increase inspection.snapshots.max_bytes before reading.", self.max_bytes)));
        }
        let raw = std::fs::read(path).map_err(|e| util::io(e, path))?;
        let damaged = || unavailable("Response snapshot integrity check failed.".to_string());
        let mut body = std::str::from_utf8(&raw).ok().and_then(|t| json::parse(t).ok()).ok_or_else(damaged)?;
        if !body.is_obj() { return Err(damaged()); }
        let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let id = body.remove("id");
        if id.and_then(|i| i.str().map(|s| s.to_string())) != Some(stem.clone()) || format!("delivery_{}", geom_manifest::digest(&body)) != stem
            || body.get("schema_version").and_then(|v| v.num()) != Some(1.0) { return Err(damaged()); }
        let (_, expires) = self.timing(&body, modified(path)?.0)?;
        let retention = json::obj(vec![("scope", "response_snapshot".into()), ("state", "retained".into()), ("expires_at", utc(expires)?.into()),
            ("may_evict_earlier", true.into()), ("max_age_seconds", self.max_age.into()), ("max_bytes", self.max_bytes.into())]);
        let reference = json::obj(vec![("id", stem.into()), ("path", paths::text(path).into()), ("sha256", geom_base::sha256(&raw).into()), ("retention", retention)]);
        Ok((body, reference, expires))
    }

    pub fn publish(&self, mut body: Json) -> Result<Json, Failure> {
        let now = util::now();
        utc(now + self.max_age as f64)?;
        body.set("snapshot_retention", json::obj(vec![("created_at", now.into()), ("expires_at", (now + self.max_age as f64).into())]));
        let id = format!("delivery_{}", geom_manifest::digest(&body));
        let path = self.directory.join(format!("{}.json", id));
        let mut document = json::obj(vec![("id", id.into())]);
        document.update(body);
        let size = util::json_size(&document);
        if size > self.max_bytes {
            return Err(over(format!("Snapshot needs {} bytes, above the {}-byte response snapshot quota. Increase inspection.snapshots.max_bytes.", size, self.max_bytes)));
        }
        let _held = self.transaction()?;
        let there = path.exists();
        self.prune(self.entries()?, now, if there { 0 } else { size }, if there { Some(path.as_path()) } else { None })?;
        if !path.exists() { util::write_json(&path, &document)?; }
        Ok(self.load(&path)?.1)
    }

    pub fn read(&self, id: &str) -> Result<(Json, Json), Failure> {
        if !is_id(id) { return Err(unavailable("Use the delivery snapshot ID returned by import or inspection.".to_string())); }
        let path = self.directory.join(format!("{}.json", id));
        let _held = self.transaction()?;
        let (body, reference, expires) = self.load(&path)?;
        let now = util::now();
        if expires <= now {
            std::fs::remove_file(&path).map_err(|e| util::io(e, &path))?;
            return Err(Failure::of("SnapshotExpired", "Response snapshot expired. Request a fresh report for new evidence; the historical response cannot be regenerated.".to_string(), EXPIRED));
        }
        self.prune(self.entries()?, now, 0, Some(path.as_path()))?;
        Ok((body, reference))
    }
}
