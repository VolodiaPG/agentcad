//! geometry_search_store.py: immutable candidate manifests with age and byte bounded retention.
use base::json::{self, Json};
use base::paths;
use inspection::util::{self, LOCK_WAIT_MS};
use inspection::{limits, Failure};
use project::Layout;
use std::path::{Path, PathBuf};

const UNAVAILABLE: &str = "search_snapshot_unavailable";

pub fn unavailable(message: String) -> Failure { Failure::of("SearchUnavailable", message, UNAVAILABLE) }
fn over(message: String) -> Failure { Failure::of("SearchResourceLimit", message, "search_resource_limit") }

fn is_id(text: &str) -> bool { text.strip_prefix("search_").map(|h| util::is_hex(h, 64)).unwrap_or(false) }

struct Entry { created: f64, name: String, path: PathBuf, size: i64, expires: f64 }

pub struct SearchStore { project_root: String, build_root: PathBuf, directory: PathBuf, max_age: i64, max_bytes: i64 }

/// A read of one snapshot: its data, the reference that pages show and its bytes. `query` is set for an expired one.
pub struct Loaded { pub data: Json, pub reference: Json, pub raw: Vec<u8> }

pub struct Refused { pub failure: Failure, pub query: Option<Json> }
impl From<Failure> for Refused { fn from(failure: Failure) -> Refused { Refused { failure, query: None } } }

fn utc(value: f64) -> Result<String, Failure> {
    util::utc(value).ok_or_else(|| Failure::of("SnapshotUnavailable", "Snapshot max_age_seconds produces an unsupported expiry timestamp.".to_string(), "response_snapshot_unavailable"))
}

fn modified(path: &Path) -> Result<(f64, i64), Failure> {
    let meta = std::fs::metadata(path).map_err(|e| util::io(e, path))?;
    let time = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as f64 / 1e9).unwrap_or(0.0);
    Ok((time, meta.len() as i64))
}

impl SearchStore {
    pub fn new(layout: &Layout) -> Result<SearchStore, Failure> {
        let directory = layout.artifact_path(".agentcad/geometry_search")?;
        let config = layout.project_root.join("agentcad.toml");
        let wrap = |why: String| unavailable(why);
        let (max_age, max_bytes) = limits::retention(&layout.project_root, "search", 30 * 24 * 60 * 60, 64 * 1024 * 1024).map_err(wrap)?;
        if utc(util::now() + max_age as f64).is_err() {
            return Err(unavailable(format!("Invalid [inspection.search] in {}: Snapshot max_age_seconds produces an unsupported expiry timestamp.", paths::text(&config))));
        }
        Ok(SearchStore { project_root: paths::text(&layout.project_root), build_root: layout.build_root.clone(), directory, max_age, max_bytes })
    }

    fn transaction(&self) -> Result<base::host::Lock, Failure> {
        // `resolve_project` checks the build root; the cache's own folders are checked here.
        let lexical = self.build_root.join(".agentcad/geometry_search");
        if util::is_link(&lexical) || util::is_link(&self.build_root.join(".agentcad")) { return Err(unavailable("Search storage cannot follow symlinks.".to_string())); }
        util::mkdirs(&self.directory)?;
        let lock = self.directory.join("retention.lock");
        if util::is_link(&lock) { return Err(unavailable("Search retention lock cannot be a symlink.".to_string())); }
        let held = util::locked(&lock, LOCK_WAIT_MS)?.ok_or_else(|| over("Search storage is busy; retry this call.".to_string()))?;
        for name in util::names(&self.directory) {
            if name.starts_with(".search_") && name.contains(".json.") && name.ends_with(".tmp") {
                let path = self.directory.join(&name);
                if util::is_link(&path) { return Err(unavailable("Search storage cannot follow symlinks.".to_string())); }
                std::fs::remove_file(&path).map_err(|e| util::io(e, &path))?;
            }
        }
        Ok(held)
    }

    /// (created, expires)
    fn timing(&self, data: &Json) -> Result<(f64, f64), Failure> {
        let number = |key: &str| match data.get(key) { Some(v @ (Json::Int(_) | Json::Float(_))) => v.num().filter(|n| n.is_finite()), _ => None };
        match (number("created_at"), number("expires_at")) {
            (Some(created), Some(expires)) if expires >= created => Ok((created, expires.min(created + self.max_age as f64))),
            _ => Err(unavailable("Invalid search retention evidence.".to_string())),
        }
    }

    fn entries(&self) -> Result<Vec<Entry>, Failure> {
        let mut out = Vec::new();
        for name in util::names(&self.directory) {
            if !name.strip_suffix(".json").map(is_id).unwrap_or(false) { continue; }
            let path = self.directory.join(&name);
            if util::is_link(&path) || !path.is_file() { return Err(unavailable("Search snapshots must be regular files.".to_string())); }
            let (time, size) = modified(&path)?;
            let data = if size <= self.max_bytes { std::fs::read_to_string(&path).ok().and_then(|t| json::parse(&t).ok()) } else { None };
            let (created, expires) = match data.map(|d| self.timing(&d)) { Some(Ok(t)) => t, _ => (time, time + self.max_age as f64) };
            out.push(Entry { created, name, path, size, expires });
        }
        out.sort_by(|a, b| a.created.partial_cmp(&b.created).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.name.cmp(&b.name)));
        Ok(out)
    }

    fn prune(&self, reserve: i64, keep: Option<&Path>) -> Result<(), Failure> {
        let kept = |e: &Entry| keep == Some(e.path.as_path());
        let remove = |e: &Entry| std::fs::remove_file(&e.path).map_err(|why| util::io(why, &e.path));
        let now = util::now();
        let mut remaining = Vec::new();
        for entry in self.entries()? {
            if entry.expires <= now && !kept(&entry) { remove(&entry)?; } else { remaining.push(entry); }
        }
        let mut size: i64 = remaining.iter().map(|e| e.size).sum::<i64>() + reserve;
        if reserve + remaining.iter().filter(|e| kept(e)).map(|e| e.size).sum::<i64>() > self.max_bytes {
            return Err(over("Search snapshot exceeds inspection.search.max_bytes; increase it before retrying.".to_string()));
        }
        for entry in &remaining {
            if size <= self.max_bytes { break; }
            if !kept(entry) { remove(entry)?; size -= entry.size; }
        }
        Ok(())
    }

    fn load(&self, id: &str) -> Result<Loaded, Refused> {
        if !is_id(id) { return Err(unavailable("Use the search_snapshot ID returned by an exact query.".to_string()).into()); }
        let path = self.directory.join(format!("{}.json", id));
        if util::is_link(&path) { return Err(unavailable("Search snapshots cannot be symlinks.".to_string()).into()); }
        if !path.exists() { return Err(unavailable("Search snapshot is missing or evicted; rerun the original query for new evidence.".to_string()).into()); }
        if modified(&path)?.1 > self.max_bytes { return Err(over("Search snapshot exceeds inspection.search.max_bytes; increase it before reading.".to_string()).into()); }
        let raw = std::fs::read(&path).map_err(|e| util::io(e, &path))?;
        let damaged = |why: String| Refused::from(unavailable(format!("Search snapshot integrity check failed: {}", why)));
        let content = std::str::from_utf8(&raw).map_err(|e| damaged(e.to_string()))?;
        let mut data = json::parse(content).map_err(damaged)?;
        let checksum = data.remove("id").ok_or_else(|| damaged("'id'".to_string()))?;
        if checksum.str() != Some(id) || format!("search_{}", geom_manifest::digest(&data)) != id || data.get("schema_version").and_then(|v| v.num()) != Some(1.0)
            || data.get("project_root").and_then(|v| v.str()) != Some(self.project_root.as_str())
            || data.get("build_root").and_then(|v| v.str()) != Some(paths::text(&self.build_root).as_str()) {
            return Err(damaged("identity or project binding mismatch".to_string()));
        }
        let (_, expires) = self.timing(&data).map_err(|e| damaged(e.message))?;
        if expires <= util::now() {
            std::fs::remove_file(&path).map_err(|e| util::io(e, &path))?;
            return Err(Refused { failure: Failure::of("SearchExpired",
                "Search snapshot expired; rerun the original query for new evidence. Old pages cannot be regenerated.".to_string(), "search_snapshot_expired"),
                query: data.get("query").cloned() });
        }
        let reference = json::obj(vec![("id", id.into()), ("sha256", geom_base::sha256(&raw).into()),
            ("retention", json::obj(vec![("state", "retained".into()), ("expires_at", utc(expires)?.into()), ("may_evict_earlier", true.into()),
                ("max_bytes", self.max_bytes.into()), ("max_age_seconds", self.max_age.into())]))]);
        Ok(Loaded { data, reference, raw })
    }

    pub fn publish(&self, body: Json) -> Result<Loaded, Refused> {
        let now = util::now();
        let mut data = body;
        data.set("schema_version", Json::Int(1));
        data.set("project_root", self.project_root.as_str().into());
        data.set("build_root", paths::text(&self.build_root).into());
        data.set("created_at", now.into());
        data.set("expires_at", (now + self.max_age as f64).into());
        let id = format!("search_{}", geom_manifest::digest(&data));
        let mut document = json::obj(vec![("id", id.as_str().into())]);
        document.update(data);
        let size = util::json_size(&document);
        if size > self.max_bytes {
            return Err(over(format!("Search manifest needs {} bytes; increase inspection.search.max_bytes (currently {}).", size, self.max_bytes)).into());
        }
        let _held = self.transaction()?;
        let path = self.directory.join(format!("{}.json", id));
        let there = path.exists();
        self.prune(if there { 0 } else { size }, if there { Some(path.as_path()) } else { None })?;
        if !path.exists() { util::write_json(&path, &document)?; }
        self.load(&id)
    }

    pub fn read(&self, id: &str) -> Result<Loaded, Refused> {
        let _held = self.transaction()?;
        let loaded = self.load(id)?;
        self.prune(0, Some(self.directory.join(format!("{}.json", id)).as_path()))?;
        Ok(loaded)
    }
}
