//! inspection_cache.py: retention of analysis, catalogues and image pairs, for one project.
use crate::util::{self, LOCK_WAIT_MS};
use crate::{limits, Failure};
use base::host::Lock;
use base::json::{self, Json};
use base::paths;
use project::Layout;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const MAX_INDEX_BYTES: i64 = 4 * 1024 * 1024;

pub fn unavailable(message: String) -> Failure { Failure::of("CacheUnavailable", message, "inspection_cache_unavailable") }
pub fn over(message: String) -> Failure { Failure::of("CacheResourceLimit", message, "inspection_cache_resource_limit") }

/// `_IMAGE`: `{target}_{mode}_{16 hex}`.
pub fn is_image_stem(stem: &str) -> bool {
    let (head, hex) = match stem.rsplit_once('_') { Some(p) => p, None => return false };
    if !util::is_hex(hex, 16) { return false; }
    let (target, mode) = match head.rsplit_once('_') { Some(p) => p, None => return false };
    if mode != "overall" && mode != "highlighted" && mode != "isolated" { return false; }
    if target == "overall" { return true; }
    let (kind, rest) = match target.split_once("_v") { Some(p) => p, None => return false };
    let whole = |s: &str| !s.is_empty() && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit());
    ["part", "occurrence", "solid", "face", "edge", "feature"].iter().any(|k| *k == kind)
        && rest.split_once('_').map(|(a, b)| whole(a) && whole(b)).unwrap_or(false)
}

/// `_GROUP`: a file of the cache.
pub fn is_group(name: &str) -> bool {
    let (stem, suffix) = match name.rsplit_once('.') { Some(p) => p, None => return false };
    if suffix != "json" && suffix != "png" { return false; }
    if ["report_", "bundle_"].iter().any(|p| stem.strip_prefix(p).map(|h| util::is_hex(h, 16)).unwrap_or(false)) { return true; }
    is_image_stem(stem)
}

fn is_result(name: &str) -> bool { name.strip_prefix("result_").and_then(|r| r.strip_suffix(".json")).map(|h| util::is_hex(h, 16)).unwrap_or(false) }

#[derive(Clone)]
struct Group { paths: Vec<String>, created: Json, expires: f64, expires_json: Json, pinned: bool, released: Option<f64> }

impl Group {
    fn to_json(&self) -> Json {
        let mut out = json::obj(vec![("paths", json::arr(self.paths.clone())), ("created_at", self.created.clone()),
            ("expires_at", self.expires_json.clone()), ("pinned", self.pinned.into())]);
        if let Some(r) = self.released { out.set("released_at", r.into()); }
        out
    }
    fn read(value: &Json) -> Option<Group> {
        Some(Group {
            paths: value.get("paths")?.items().iter().map(|p| p.str().map(|s| s.to_string())).collect::<Option<Vec<String>>>()?,
            created: value.get("created_at")?.clone(), expires: value.get("expires_at")?.num()?, expires_json: value.get("expires_at")?.clone(),
            pinned: value.get("pinned")?.bool()?, released: value.get("released_at").and_then(|r| r.num()),
        })
    }
    fn created_at(&self) -> f64 { self.created.num().unwrap_or(0.0) }
    fn expire_at(&mut self, value: f64) { self.expires = value; self.expires_json = value.into(); }
}

fn group_key(paths: &[String]) -> String { geom_manifest::digest(&json::arr(paths.to_vec())) }

/// The cache of one project while its locks are held. An unmanaged one only coordinates the files beside an input.
pub struct Lease {
    project_root: PathBuf,
    build_root: PathBuf,
    /// `<output root>/inspection`
    root: Option<String>,
    pub managed: bool,
    max_age: i64,
    max_bytes: i64,
    directory: PathBuf,
    used: HashSet<String>,
    pins: HashSet<String>,
    job_bytes: i64,
    roots: Vec<String>,
    groups: Vec<(String, Group)>,
    sizes: HashMap<String, i64>,
    mtimes: HashMap<String, f64>,
    ready: bool,
    locks: Vec<Lock>,
}

impl Drop for Lease {
    fn drop(&mut self) { if self.ready && self.managed { let _ = self.save(); } }
}

fn modified(path: &Path) -> Result<(f64, i64), Failure> {
    let meta = std::fs::metadata(path).map_err(|e| util::io(e, path))?;
    let time = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as f64 / 1e9).unwrap_or(0.0);
    Ok((time, meta.len() as i64))
}

fn utc(value: f64) -> Result<String, Failure> {
    util::utc(value).ok_or_else(|| unavailable("inspection.cache.max_age_seconds produces an unsupported expiry.".to_string()))
}

/// The checked state of a job folder, or the reason it can't be trusted. None means that it has no state yet.
fn job_state(directory: &Path) -> Result<Option<Json>, String> {
    let path = directory.join("state.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(geom_manifest::os_text(&e, &paths::text(&path))),
    };
    let mut state = json::parse(&text)?;
    let checksum = state.remove("checksum").ok_or_else(|| "'checksum'".to_string())?;
    let name = directory.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if checksum.str() != Some(geom_manifest::digest(&state).as_str()) || state.get("job_id").and_then(|j| j.str()) != Some(name.as_str()) {
        return Err("job state identity or checksum mismatch".to_string());
    }
    Ok(Some(state))
}

fn artifacts(state: &Json) -> Vec<String> {
    let mut out = Vec::new();
    for (_, stage) in state.get("stages").map(|s| s.entries()).unwrap_or(&[]) {
        for artifact in geom_base::list(stage, "artifacts") {
            if let Some(path) = artifact.get("path").and_then(|p| p.str()) { out.push(path.to_string()); }
        }
    }
    if let Some(path) = state.get("result").filter(|r| r.truthy()).and_then(|r| r.get("path")).and_then(|p| p.str()) { out.push(path.to_string()); }
    out
}

fn job_folders(root: &Path) -> Vec<PathBuf> {
    let jobs = root.join("jobs");
    util::names(&jobs).into_iter().filter(|n| n.starts_with("inspection_")).map(|n| jobs.join(n)).collect()
}

impl Lease {
    /// `cache_lease(output_root, protect=...)`.
    pub fn open(layout: &Layout, output_root: Option<&str>, protect: &[String]) -> Result<Lease, Failure> {
        let root = output_root.map(|r| util::join(&util::resolve(r), "inspection"));
        let managed = root.as_ref().map(|r| paths::is_relative_to(Path::new(r), &layout.build_root)).unwrap_or(true);
        let (max_age, max_bytes) = limits::retention(&layout.project_root, "cache", 30 * 24 * 60 * 60, 512 * 1024 * 1024).map_err(unavailable)?;
        utc(util::now() + max_age as f64)?;
        let directory = layout.artifact_path(".agentcad/inspection_cache")?;
        let mut lease = Lease {
            project_root: layout.project_root.clone(), build_root: layout.build_root.clone(), root, managed, max_age, max_bytes, directory,
            used: HashSet::new(), pins: HashSet::new(), job_bytes: 0, roots: Vec::new(), groups: Vec::new(),
            sizes: HashMap::new(), mtimes: HashMap::new(), ready: false, locks: Vec::new(),
        };
        if !lease.managed {
            let root = PathBuf::from(lease.root.clone().unwrap_or_default());
            util::mkdirs(&root)?;
            let access = root.join("access.lock");
            if util::is_link(&access) { return Err(unavailable("Inspection cache access lock must not be a symlink.".to_string())); }
            let held = util::locked(&access, LOCK_WAIT_MS)?.ok_or_else(|| over("Source-side inspection cache is busy; retry or use --build-dir.".to_string()))?;
            lease.locks.push(held);
            return Ok(lease);
        }
        util::mkdirs(&lease.directory)?;
        let lock = lease.directory.join("retention.lock");
        let index = lease.directory.join("index.json");
        if util::is_link(&lock) || util::is_link(&index) { return Err(unavailable("Inspection retention records must not be symlinks.".to_string())); }
        let held = util::locked(&lock, LOCK_WAIT_MS)?.ok_or_else(|| over("Inspection cache is busy; retry the same inspection request.".to_string()))?;
        lease.locks.push(held);
        for name in util::names(&lease.directory) {
            if name.starts_with(".index.json.") && name.ends_with(".tmp") {
                let path = lease.directory.join(&name);
                if path.is_file() || util::is_link(&path) { std::fs::remove_file(&path).map_err(|e| util::io(e, &path))?; }
            }
        }
        lease.read_index()?;
        lease.collect_roots()?;
        for root in lease.roots.clone() {
            let folder = lease.path(&root)?;
            util::mkdirs(&folder)?;
            let access = folder.join("access.lock");
            if util::is_link(&access) { return Err(unavailable("Inspection cache access lock must not be a symlink.".to_string())); }
            let held = util::locked(&access, LOCK_WAIT_MS)?.ok_or_else(|| over("Inspection cache is busy; retry the same request.".to_string()))?;
            lease.locks.push(held);
        }
        lease.discover()?;
        lease.use_paths(protect)?;
        lease.enforce(0)?;
        lease.ready = true;
        Ok(lease)
    }

    fn path(&self, value: &str) -> Result<PathBuf, Failure> {
        let resolved = paths::resolve(&self.build_root.join(value));
        if !paths::is_relative_to(&resolved, &self.build_root) {
            return Err(Failure::of("ProjectError", format!("Artifact path escapes build directory: {}", value), "artifact_path_escape"));
        }
        let mut item = self.build_root.join(value);
        while item != self.build_root {
            if util::is_link(&item) { return Err(unavailable(format!("Inspection cache must not follow symlinks: {}", paths::text(&item)))); }
            if !item.pop() { break; }
        }
        Ok(resolved)
    }

    fn relative(&self, path: &str) -> Result<String, Failure> {
        let resolved = paths::resolve(Path::new(path));
        let value = paths::relative_to(&resolved, &self.build_root).ok_or_else(|| Failure::new("ValueError",
            format!("'{}' is not in the subpath of '{}'", paths::text(&resolved), paths::text(&self.build_root))))?;
        if self.path(&value)? != resolved { return Err(unavailable("Inspection cache path changed.".to_string())); }
        Ok(value)
    }

    fn read_index(&mut self) -> Result<(), Failure> {
        let index = self.directory.join("index.json");
        if !index.exists() { return Ok(()); }
        let fail = |why: String| unavailable(format!("Inspection cache index unavailable; restore {}: {}", paths::text(&index), why));
        let text = std::fs::read_to_string(&index).map_err(|e| fail(e.to_string()))?;
        let mut value = json::parse(&text).map_err(fail)?;
        let checksum = value.remove("checksum").ok_or_else(|| fail("'checksum'".to_string()))?;
        let mismatch = || fail("identity or checksum mismatch".to_string());
        if checksum.str() != Some(geom_manifest::digest(&value).as_str()) || value.get("schema_version").and_then(|v| v.num()) != Some(1.0)
            || value.get("project_root").and_then(|v| v.str()) != Some(paths::text(&self.project_root).as_str())
            || value.get("build_root").and_then(|v| v.str()) != Some(paths::text(&self.build_root).as_str()) { return Err(mismatch()); }
        self.roots = match value.get("roots") { Some(Json::Arr(r)) => r.iter().map(|v| v.str().unwrap_or("").to_string()).collect(), _ => return Err(mismatch()) };
        let groups = match value.get("groups") { Some(g) if g.is_obj() => g, _ => return Err(mismatch()) };
        for (key, entry) in groups.entries() { self.groups.push((key.clone(), Group::read(entry).ok_or_else(mismatch)?)); }
        Ok(())
    }

    fn state(&self) -> Json {
        json::obj(vec![("schema_version", Json::Int(1)), ("project_root", paths::text(&self.project_root).into()),
            ("build_root", paths::text(&self.build_root).into()), ("roots", json::arr(self.roots.clone())),
            ("groups", Json::Obj(self.groups.iter().map(|(k, g)| (k.clone(), g.to_json())).collect()))])
    }

    fn save(&self) -> Result<(), Failure> {
        let mut document = self.state();
        let checksum = geom_manifest::digest(&document);
        document.set("checksum", checksum.into());
        if util::json_size(&document) > MAX_INDEX_BYTES { return Err(over("Inspection cache index exceeds its 4 MiB metadata allowance.".to_string())); }
        util::write_json(&self.directory.join("index.json"), &document)
    }

    fn collect_roots(&mut self) -> Result<(), Failure> {
        let mut roots: BTreeSet<String> = self.roots.iter().cloned().collect();
        if let Some(root) = &self.root { roots.insert(self.relative(root)?); }
        let build = paths::text(&self.build_root);
        let mut candidates = vec![util::join(&build, "inspection")];
        for name in util::names(&self.build_root) {
            if name.starts_with('v') && name.contains('_') { candidates.push(util::join(&build, &format!("{}/inspection", name))); }
        }
        for name in util::names(&self.build_root.join("derived/inspect")) {
            candidates.push(util::join(&build, &format!("derived/inspect/{}/inspection", name)));
        }
        for candidate in candidates {
            if Path::new(&candidate).is_dir() { roots.insert(self.relative(&candidate)?); }
        }
        self.roots = roots.into_iter().collect();
        Ok(())
    }

    fn previous(&self, key: &str) -> Option<&Group> { self.groups.iter().find(|g| g.0.as_str() == key).map(|g| &g.1) }

    fn discover(&mut self) -> Result<(), Failure> {
        self.sizes.clear();
        self.mtimes.clear();
        let known: HashMap<String, usize> = self.groups.iter().enumerate().map(|(i, g)| (g.0.clone(), i)).collect();
        let mut groups: Vec<(String, Group)> = Vec::new();
        let mut added: HashSet<String> = HashSet::new();
        let max_age = self.max_age as f64;
        for root in self.roots.clone() {
            let directory = self.path(&root)?;
            let mut leftovers = Vec::new();
            for name in util::names(&directory) {
                if name.starts_with(".render-") {
                    let path = directory.join(&name);
                    if util::is_link(&path) { std::fs::remove_file(&path).map_err(|e| util::io(e, &path))?; }
                    else if path.is_dir() { std::fs::remove_dir_all(&path).map_err(|e| util::io(e, &path))?; }
                } else if name.starts_with('.') && name.ends_with(".tmp") {
                    leftovers.push(directory.join(&name));
                }
            }
            for folder in job_folders(&directory) {
                for name in util::names(&folder) {
                    if name.starts_with(".result_") && name.ends_with(".tmp") && name.contains(".json.") { leftovers.push(folder.join(&name)); }
                }
            }
            for path in leftovers {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                // name[1:].rsplit(".", 2)[0]
                let body = &name[1..];
                let original = body.rsplit_once('.').and_then(|(head, _)| head.rsplit_once('.')).map(|p| p.0).unwrap_or(body);
                if is_group(original) || is_result(original) { std::fs::remove_file(&path).map_err(|e| util::io(e, &path))?; }
            }
            let mut files: Vec<(String, Vec<String>)> = Vec::new();
            if directory.is_dir() {
                let canonical = paths::relative_to(&directory, &self.build_root).unwrap_or_default();
                for name in util::names(&directory) {
                    if !is_group(&name) { continue; }
                    let path = directory.join(&name);
                    let meta = std::fs::symlink_metadata(&path).map_err(|e| util::io(e, &path))?;
                    if meta.file_type().is_symlink() || !meta.is_file() {
                        return Err(unavailable(format!("Inspection cache artifact must be a regular file: {}", paths::text(&path))));
                    }
                    let value = format!("{}/{}", canonical, name);
                    let (time, size) = modified(&path)?;
                    self.sizes.insert(value.clone(), size);
                    self.mtimes.insert(value.clone(), time);
                    let stem = name.rsplit_once('.').map(|p| p.0).unwrap_or(&name).to_string();
                    match files.iter_mut().find(|f| f.0 == stem) { Some(f) => f.1.push(value), None => files.push((stem, vec![value])) }
                }
            }
            for (stem, mut members) in files {
                members.sort();
                let mut key = group_key(&members);
                if is_image_stem(&stem) {
                    let head = members[0].rsplit_once('.').map(|p| p.0).unwrap_or(&members[0]).to_string();
                    members = vec![format!("{}.json", head), format!("{}.png", head)];
                    key = group_key(&members);
                }
                let group = match known.get(&key) {
                    Some(at) => {
                        let previous = self.groups[*at].1.clone();
                        if previous.paths != members { return Err(unavailable("Inspection cache group identity changed.".to_string())); }
                        previous
                    }
                    None => {
                        let created = members.iter().filter_map(|p| self.mtimes.get(p)).fold(f64::INFINITY, |a, b| a.min(*b));
                        Group { paths: members, created: created.into(), expires: created + max_age, expires_json: (created + max_age).into(), pinned: false, released: None }
                    }
                };
                if added.insert(key.clone()) { groups.push((key, group)); }
            }
            for folder in job_folders(&directory) {
                for name in util::names(&folder) {
                    if !is_result(&name) { continue; }
                    let path = folder.join(&name);
                    let value = self.relative(&paths::text(&path))?;
                    let (time, size) = modified(&path)?;
                    self.sizes.insert(value.clone(), size);
                    self.mtimes.insert(value.clone(), time);
                    let members = vec![value];
                    let key = group_key(&members);
                    let group = self.previous(&key).cloned().unwrap_or_else(|| Group { paths: members, created: time.into(),
                        expires: time + max_age, expires_json: (time + max_age).into(), pinned: false, released: None });
                    if added.insert(key.clone()) { groups.push((key, group)); }
                }
            }
        }
        self.groups = groups;
        Ok(())
    }

    fn protection(&mut self) -> Result<(), Failure> {
        self.pins.clear();
        self.job_bytes = 0;
        let mut completed: HashMap<String, f64> = HashMap::new();
        let mut releasing: HashMap<String, String> = HashMap::new();
        for (_, entry) in &self.groups {
            if !entry.pinned { continue; }
            for p in &entry.paths { releasing.insert(paths::text(&self.path(p)?), p.clone()); }
        }
        let count = |folder: &Path, skip_results: bool| -> i64 {
            util::names(folder).iter().filter(|n| n.ends_with(".json") && !n.starts_with('.') && !(skip_results && n.starts_with("result_")))
                .filter_map(|n| std::fs::metadata(folder.join(n)).ok()).filter(|m| m.is_file()).map(|m| m.len() as i64).sum()
        };
        for root in self.roots.clone() {
            for directory in job_folders(&self.path(&root)?) {
                if util::is_link(&directory) { return Err(unavailable("Inspection job directory must not be a symlink.".to_string())); }
                let at = paths::text(&directory);
                let fail = |why: String| unavailable(format!("Cannot establish protected inspection checkpoints at {}: {}", at, why));
                let state = match job_state(&directory).map_err(fail)? {
                    Some(s) => s,
                    None => { self.job_bytes += count(&directory, false); continue; }
                };
                if state.get("status").and_then(|s| s.str()) == Some("complete") {
                    let finished = match state.get("completed_at").and_then(|c| c.num()) { Some(v) => v, None => modified(&directory.join("state.json"))?.0 };
                    for path in artifacts(&state) {
                        if let Some(value) = releasing.get(&util::absolute(&path)) {
                            let at = completed.entry(value.clone()).or_insert(finished);
                            if finished > *at { *at = finished; }
                        }
                    }
                    continue;
                }
                for path in artifacts(&state) { let value = self.relative(&path)?; self.pins.insert(value); }
                self.job_bytes += count(&directory, true);
            }
        }
        for (_, entry) in self.groups.iter_mut() {
            let pinned = entry.paths.iter().any(|p| self.pins.contains(p));
            if entry.pinned && !pinned {
                let released = entry.paths.iter().filter_map(|p| completed.get(p)).fold(None, |a: Option<f64>, b| Some(a.map(|a| a.max(*b)).unwrap_or(*b)))
                    .unwrap_or_else(|| entry.created.num().unwrap_or(0.0));
                entry.released = Some(released);
                entry.expire_at(released + self.max_age as f64);
            }
            entry.pinned = pinned;
        }
        Ok(())
    }

    fn expiry(&self, entry: &Group) -> f64 { entry.expires.min(entry.released.unwrap_or_else(|| entry.created_at()) + self.max_age as f64) }
    fn bytes(&self, entry: &Group) -> i64 { entry.paths.iter().map(|p| self.sizes.get(p).copied().unwrap_or(0)).sum() }
    fn in_use(&self, entry: &Group) -> bool { entry.paths.iter().any(|p| self.used.contains(p)) }

    pub fn enforce(&mut self, reserve: i64) -> Result<(), Failure> {
        self.protection()?;
        let protected = self.job_bytes + reserve + self.groups.iter().filter(|g| g.1.pinned || self.in_use(&g.1)).map(|g| self.bytes(&g.1)).sum::<i64>();
        let needs = |bytes: i64, limit: i64| over(format!("Inspection cache needs {} bytes with protected work, above inspection.cache.max_bytes={}. Increase the quota and resume the same inspection job; no geometry was discarded.", bytes, limit));
        if protected > self.max_bytes {
            self.save()?;
            return Err(needs(protected, self.max_bytes));
        }
        let now = util::now();
        let expired: Vec<String> = self.groups.iter().filter(|g| !g.1.pinned && !self.in_use(&g.1) && self.expiry(&g.1) <= now).map(|g| g.0.clone()).collect();
        for key in expired { self.evict(&key)?; }
        let mut size = self.groups.iter().map(|g| self.bytes(&g.1)).sum::<i64>() + self.job_bytes + reserve;
        let mut order: Vec<(f64, String)> = self.groups.iter().map(|g| (g.1.created_at(), g.0.clone())).collect();
        order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.1.cmp(&b.1)));
        for (_, key) in order {
            if size <= self.max_bytes { break; }
            let entry = match self.previous(&key) { Some(g) => g.clone(), None => continue };
            if entry.pinned || self.in_use(&entry) { continue; }
            size -= self.bytes(&entry);
            self.evict(&key)?;
        }
        self.save()?;
        if size > self.max_bytes { return Err(needs(size, self.max_bytes)); }
        Ok(())
    }

    fn evict(&mut self, key: &str) -> Result<(), Failure> {
        let at = match self.groups.iter().position(|g| g.0.as_str() == key) { Some(i) => i, None => return Ok(()) };
        for value in self.groups[at].1.paths.clone() {
            let path = self.path(&value)?;
            if let Err(e) = std::fs::remove_file(&path) {
                if e.kind() != std::io::ErrorKind::NotFound { return Err(util::io(e, &path)); }
            }
            self.sizes.remove(&value);
        }
        self.groups.remove(at);
        Ok(())
    }

    /// `use`
    pub fn use_paths(&mut self, list: &[String]) -> Result<(), Failure> {
        if !self.managed { return Ok(()); }
        for p in list { let value = self.relative(p)?; self.used.insert(value); }
        Ok(())
    }

    /// A caller that doesn't own the cache must still respect the owner's checkpoints.
    fn check_source_publication(&self, list: &[&str]) -> Result<(), Failure> {
        let wanted: HashSet<String> = list.iter().map(|p| util::absolute(p)).collect();
        let root = PathBuf::from(self.root.clone().unwrap_or_default());
        for directory in job_folders(&root) {
            let at = paths::text(&directory);
            let fail = |why: String| unavailable(format!("Cannot establish source-side checkpoint protection at {}; use --build-dir for a separate cache: {}", at, why));
            if util::is_link(&directory) || util::is_link(&directory.join("state.json")) { return Err(fail("job state must not be a symlink".to_string())); }
            let state = match job_state(&directory).map_err(fail)? { Some(s) => s, None => continue };
            if state.get("status").and_then(|s| s.str()) == Some("complete") { continue; }
            if artifacts(&state).iter().any(|p| wanted.contains(&util::absolute(p))) {
                return Err(unavailable("Protected inspection checkpoint belongs to another project; restore its original bytes there or use --build-dir for a separate cache.".to_string()));
            }
        }
        Ok(())
    }

    fn corrupt() -> Failure { unavailable("Protected inspection checkpoint is missing or corrupt; restore its original bytes before resuming.".to_string()) }

    pub fn publish_json(&mut self, path: &str, body: &Json) -> Result<(), Failure> {
        self.use_paths(&[path.to_string()])?;
        let encoded = versioning::json_bytes(body);
        if Path::new(path).is_file() && std::fs::read(path).map(|d| d == encoded).unwrap_or(false) { return Ok(()); }
        if !self.managed {
            self.check_source_publication(&[path])?;
            return util::write_json(Path::new(path), body);
        }
        self.protection()?;
        if self.pins.contains(&self.relative(path)?) { return Err(Lease::corrupt()); }
        self.enforce(encoded.len() as i64)?;
        util::write_json(Path::new(path), body)?;
        let value = self.relative(path)?;
        self.sizes.insert(value, encoded.len() as i64);
        self.register(&[path])?;
        self.save()
    }

    pub fn publish_image(&mut self, temporary: &str, png: &str, metadata: &str, body: &Json) -> Result<(), Failure> {
        let io = |e: std::io::Error| util::io(e, Path::new(temporary));
        let encoded = versioning::json_bytes(body);
        if !self.managed {
            self.check_source_publication(&[png, metadata])?;
        } else {
            self.use_paths(&[png.to_string(), metadata.to_string()])?;
            self.protection()?;
            let fresh = std::fs::read(temporary).map_err(io)?;
            for (path, data) in [(png, &fresh), (metadata, &encoded)] {
                if self.pins.contains(&self.relative(path)?) && !std::fs::read(path).map(|d| d == *data).unwrap_or(false) { return Err(Lease::corrupt()); }
            }
            self.enforce(fresh.len() as i64 + encoded.len() as i64)?;
        }
        std::fs::rename(temporary, png).map_err(io)?;
        util::write_json(Path::new(metadata), body)?;
        if self.managed {
            let size = modified(Path::new(png))?.1;
            let value = self.relative(png)?;
            self.sizes.insert(value, size);
            let value = self.relative(metadata)?;
            self.sizes.insert(value, encoded.len() as i64);
            self.register(&[png, metadata])?;
            self.save()?;
        }
        Ok(())
    }

    fn register(&mut self, list: &[&str]) -> Result<(), Failure> {
        let mut values = Vec::new();
        for p in list { values.push(self.relative(p)?); }
        values.sort();
        let key = group_key(&values);
        if self.previous(&key).is_none() {
            let created = util::now();
            let expires = util::now() + self.max_age as f64;
            self.groups.push((key, Group { paths: values, created: created.into(), expires, expires_json: expires.into(), pinned: false, released: None }));
        }
        Ok(())
    }

    pub fn reference(&mut self) -> Result<Json, Failure> {
        if !self.managed {
            return Ok(json::obj(vec![("state", "unmanaged".into()), ("reason", "external_standalone_cache".into()),
                ("suggestion", "Use --build-dir to contain this input's derived artifacts in a managed build root.".into())]));
        }
        self.protection()?;
        let deadlines: Vec<f64> = self.groups.iter().filter(|g| self.in_use(&g.1) && !g.1.pinned).map(|g| self.expiry(&g.1)).collect();
        self.save()?;
        let soonest = deadlines.iter().fold(f64::INFINITY, |a, b| a.min(*b));
        let expires: Json = if deadlines.is_empty() { Json::Null } else { utc(soonest)?.into() };
        let protected = self.job_bytes + self.groups.iter().filter(|g| g.1.pinned).map(|g| self.bytes(&g.1)).sum::<i64>();
        Ok(json::obj(vec![("scope", "inspection_cache".into()), ("state", if deadlines.is_empty() { "protected" } else { "retained" }.into()),
            ("expires_at", expires), ("may_evict_earlier", (!deadlines.is_empty()).into()), ("max_age_seconds", self.max_age.into()),
            ("max_bytes", self.max_bytes.into()), ("protected_bytes", protected.into())]))
    }

    /// `validate`. `expires_at` is the declared deadline, if the caller has one.
    pub fn validate(&mut self, list: &[String], expires_at: Option<&str>) -> Result<(), Failure> {
        let expired = || unavailable("Inspection artifacts expired; request a fresh report or image for new evidence.".to_string());
        if let Some(deadline) = expires_at.filter(|d| !d.is_empty()) {
            let (at, _) = util::from_iso(deadline).ok_or_else(|| Failure::new("ValueError", format!("Invalid isoformat string: {}", geom_base::py_repr(&Json::from(deadline)))))?;
            if at <= util::now() { return Err(expired()); }
        }
        for path in list {
            if !Path::new(path).is_file() { return Err(unavailable("Inspection artifact is missing or evicted; request a fresh report or image.".to_string())); }
        }
        if self.managed {
            let mut wanted = HashSet::new();
            for p in list { wanted.insert(self.relative(p)?); }
            let now = util::now();
            if self.groups.iter().any(|g| g.1.paths.iter().any(|p| wanted.contains(p)) && !g.1.pinned && self.expiry(&g.1) <= now) { return Err(expired()); }
        }
        self.use_paths(list)
    }
}
