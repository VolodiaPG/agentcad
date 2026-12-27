//! Version reservation, atomic JSON writes and recovery discovery (versioning.py, manifest.py, recovery.py),
//! with the same lock files and file modes as Python, plus the error type of the history crates.
use base::host::Lock;
use base::json::{self, Json};
use base::paths;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

unsafe extern "C" {
    fn CC_SHA256(data: *const u8, size: u32, digest: *mut u8) -> *mut u8;
}

/// SHA-256 from the system library. The history commands hash every retained record several times, and
/// `base::sha256` takes most of their time in a build without optimization.
pub fn sha256_hex(data: &[u8]) -> String {
    if data.len() > u32::MAX as usize { return base::sha256::hex(data); }
    let mut digest = vec![0u8; 32];
    unsafe { CC_SHA256(data.as_ptr(), data.len() as u32, digest.as_mut_ptr()) };
    hex(&digest)
}

/// Which Python exception this stands for. `Store` is `ChangeStoreError`, itself a `ValueError`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind { Value, Type, Store, Os, Key, Project, Conflict, Unported }

#[derive(Debug, Clone)]
pub struct Error { pub kind: Kind, pub message: String, pub reason: String, pub suggestion: String, pub data: Option<Json> }

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    fn of(kind: Kind, message: String) -> Error { Error { kind, message, reason: String::new(), suggestion: String::new(), data: None } }
    pub fn value(message: &str) -> Error { Error::of(Kind::Value, message.to_string()) }
    /// Python's TypeError, for a value that no message describes.
    pub fn wrong_type() -> Error { Error::of(Kind::Type, "a value has the wrong type".to_string()) }
    pub fn store(message: &str) -> Error { Error::of(Kind::Store, message.to_string()) }
    pub fn key(name: &str) -> Error { Error::of(Kind::Key, format!("'{}'", name)) }
    pub fn unported(what: &str) -> Error { Error::of(Kind::Unported, what.to_string()) }
    pub fn project(reason: &str, message: &str, suggestion: &str) -> Error {
        let mut error = Error::of(Kind::Project, message.to_string());
        error.reason = reason.to_string();
        error.suggestion = suggestion.to_string();
        error
    }
    pub fn conflict(number: i64, registered: &str) -> Error {
        let mut error = Error::of(Kind::Conflict, format!("Version {} is already registered at {}; no history was changed.", number, registered));
        error.data = Some(registered.into());
        error
    }
    /// Python's `str(OSError)`.
    pub fn os(error: std::io::Error, path: &Path) -> Error {
        let shown = error.to_string();
        let text = match error.raw_os_error() {
            Some(code) => {
                let what = match shown.find(" (os error ") { Some(at) => shown[..at].to_string(), None => shown.clone() };
                format!("[Errno {}] {}: {}", code, what, quoted(&paths::text(path)))
            }
            None => shown.clone(),
        };
        Error::of(Kind::Os, text)
    }
    /// Whether Python's `except (OSError, ValueError, TypeError, KeyError)` catches it.
    pub fn caught(&self) -> bool { matches!(self.kind, Kind::Value | Kind::Type | Kind::Store | Kind::Os | Kind::Key) }
}

impl From<project::Fault> for Error {
    fn from(f: project::Fault) -> Error { Error::project(&f.reason, &f.message, &f.suggestion) }
}

/// `repr` of a string.
pub fn quoted(text: &str) -> String {
    let mark = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(mark);
    for c in text.chars() {
        if c == mark || c == '\\' { out.push('\\'); out.push(c); }
        else if c == '\n' { out.push_str("\\n"); }
        else if c == '\r' { out.push_str("\\r"); }
        else if c == '\t' { out.push_str("\\t"); }
        else if (c as u32) < 32 || c as u32 == 127 { out.push_str(&format!("\\x{:02x}", c as u32)); }
        else { out.push(c); }
    }
    out.push(mark);
    out
}

/// `str(value)` for a JSON value.
pub fn py_str(value: &Json) -> String {
    match value { Json::Str(s) => s.clone(), other => py_repr(other) }
}

pub fn py_repr(value: &Json) -> String {
    match value {
        Json::Null => "None".to_string(),
        Json::Bool(true) => "True".to_string(),
        Json::Bool(false) => "False".to_string(),
        Json::Int(v) => v.to_string(),
        Json::Float(v) => if v.is_nan() { "nan".to_string() } else if v.is_infinite() { if *v > 0.0 { "inf".to_string() } else { "-inf".to_string() } } else { base::pyfmt::float_repr(*v) },
        Json::Str(s) => quoted(s),
        Json::Arr(items) => {
            let parts: Vec<String> = items.iter().map(|v| py_repr(v)).collect();
            format!("[{}]", parts.join(", "))
        }
        Json::Obj(items) => {
            let parts: Vec<String> = items.iter().map(|(k, v)| format!("{}: {}", quoted(k), py_repr(v))).collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// `value["name"]`.
pub fn need<'a>(value: &'a Json, name: &str) -> Result<&'a Json> {
    if !value.is_obj() { return Err(Error::value("record must be an object")); }
    value.get(name).ok_or_else(|| Error::key(name))
}

pub fn need_str(value: &Json, name: &str) -> Result<String> {
    need(value, name)?.str().map(|s| s.to_string()).ok_or_else(|| Error::value(&format!("{} must be a string", name)))
}

pub fn read_text(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|e| Error::os(e, path))
}

pub fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| Error::os(e, path))
}

/// `json.loads(path.read_text())`.
pub fn read_json(path: &Path) -> Result<Json> {
    json::parse(&read_text(path)?).map_err(|e| Error::value(&e))
}

pub fn random_bytes(count: usize) -> Result<Vec<u8>> {
    let source = Path::new("/dev/urandom");
    let mut file = std::fs::File::open(source).map_err(|e| Error::os(e, source))?;
    let mut bytes = vec![0u8; count];
    file.read_exact(&mut bytes).map_err(|e| Error::os(e, source))?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for b in bytes { out.push_str(&format!("{:02x}", *b)); }
    out
}

/// `uuid.uuid4().hex`.
pub fn uuid4_hex() -> Result<String> {
    let mut bytes = random_bytes(16)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(hex(&bytes))
}

/// `secrets.token_hex(count)`.
pub fn token_hex(count: usize) -> Result<String> { Ok(hex(&random_bytes(count)?)) }

pub fn make_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent).map_err(|e| Error::os(e, parent))?; }
    Ok(())
}

/// A synced file of mode 0600 beside `path`, as `tempfile.mkstemp` makes it.
pub fn temporary(path: &Path, data: &[u8], suffix: &str) -> Result<PathBuf> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let beside = path.with_file_name(format!(".{}.{}{}", name, token_hex(4)?, suffix));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&beside).map_err(|e| Error::os(e, &beside))?;
    let written = std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o600))
        .and_then(|_| file.write_all(data)).and_then(|_| file.sync_all());
    if let Err(e) = written {
        let _ = std::fs::remove_file(&beside);
        return Err(Error::os(e, &beside));
    }
    Ok(beside)
}

/// The bytes of a JSON record on disk.
pub fn json_bytes(payload: &Json) -> Vec<u8> { format!("{}\n", payload.dumps_indent(2)).into_bytes() }

pub fn atomic_write_json(path: &Path, payload: &Json) -> Result<()> {
    make_parent(path)?;
    let temp = temporary(path, &json_bytes(payload), ".tmp")?;
    std::fs::rename(&temp, path).map_err(|e| { let _ = std::fs::remove_file(&temp); Error::os(e, path) })
}

/// Publishes a complete file unless one is there already. False means that it is.
pub fn publish_new(path: &Path, data: &[u8]) -> Result<bool> {
    make_parent(path)?;
    let temp = temporary(path, data, ".tmp")?;
    let linked = std::fs::hard_link(&temp, path);
    let _ = std::fs::remove_file(&temp);
    match linked {
        Ok(()) => Ok(true),
        Err(e) => if e.kind() == std::io::ErrorKind::AlreadyExists { Ok(false) } else { Err(Error::os(e, path)) },
    }
}

/// Python's `path.open("a+b")` followed by `flock`. None after `timeout_ms` without the lock.
pub fn file_lock(path: &Path, timeout_ms: i64, step_ms: u64) -> Result<Option<Lock>> {
    // Creating the file here gives it Python's mode, which `Lock` would not.
    let _ = std::fs::OpenOptions::new().append(true).create(true).open(path).map_err(|e| Error::os(e, path))?;
    let deadline = base::clock::now_ns() + timeout_ms * 1_000_000;
    loop {
        match Lock::acquire(path, false) {
            Ok(lock) => return Ok(Some(lock)),
            // EWOULDBLOCK is 35 on macOS.
            Err(code) => if code != 35 {
                return Err(Error::os(std::io::Error::from_raw_os_error(code), path));
            },
        }
        if base::clock::now_ns() >= deadline { return Ok(None); }
        std::thread::sleep(std::time::Duration::from_millis(step_ms));
    }
}

const LOCK_TIMEOUT_MS: i64 = 10_000;
const STALE_LOCK_S: u64 = 120;

fn timed_out(path: &Path) -> Error {
    Error::of(Kind::Os, format!("Timed out waiting for version lock at {}", paths::text(path)))
}

/// `_version_lock`: the OS lock, then the directory that older CLIs take.
pub struct VersionLock { directory: PathBuf, marker: PathBuf, _file: Lock }

impl Drop for VersionLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.marker);
        let _ = std::fs::remove_dir(&self.directory);
    }
}

pub fn version_lock(project_dir: &Path) -> Result<VersionLock> {
    let state = project_dir.join(".agentcad");
    std::fs::create_dir_all(&state).map_err(|e| Error::os(e, &state))?;
    let directory = state.join("version.lock");
    let marker = directory.join("os-owned");
    let path = state.join("version-write.lock");
    let file = file_lock(&path, LOCK_TIMEOUT_MS, 10)?.ok_or_else(|| timed_out(&path))?;
    if marker.is_file() {
        std::fs::remove_file(&marker).map_err(|e| Error::os(e, &marker))?;
        std::fs::remove_dir(&directory).map_err(|e| Error::os(e, &directory))?;
    }
    let deadline = base::clock::now_ns() + LOCK_TIMEOUT_MS * 1_000_000;
    loop {
        match std::fs::create_dir(&directory) {
            Ok(()) => break,
            Err(e) => if e.kind() != std::io::ErrorKind::AlreadyExists { return Err(Error::os(e, &directory)); },
        }
        let stale = std::fs::metadata(&directory).and_then(|m| m.modified()).ok()
            .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
            .map(|age| age.as_secs() > STALE_LOCK_S).unwrap_or(false);
        if stale && std::fs::remove_dir(&directory).is_ok() { continue; }
        if base::clock::now_ns() >= deadline { return Err(timed_out(&directory)); }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let lock = VersionLock { directory, marker, _file: file };
    std::fs::write(&lock.marker, format!("{}", std::process::id())).map_err(|e| Error::os(e, &lock.marker))?;
    Ok(lock)
}

#[derive(Debug, Clone)]
pub struct Reservation { pub number: i64, pub label: String, pub dir_name: String, pub path: PathBuf }

pub fn validate_version_label(label: &str) -> Result<()> {
    if label.chars().any(|c| c == '/' || c == '\\' || c == '\0') {
        return Err(Error::project("invalid_version_label", "Version labels cannot contain path separators.",
            "Use --label for a simple name (for example --label first) and --build-dir for the destination. Read outputs.step for the generated STEP path."));
    }
    Ok(())
}

/// The names in a folder, with their paths.
pub fn entries(folder: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(|e| Error::os(e, folder))? {
        let entry = entry.map_err(|e| Error::os(e, folder))?;
        out.push((entry.file_name().to_string_lossy().to_string(), entry.path()));
    }
    Ok(out)
}

/// `parse_version_dir_name`: the number and inferred label.
pub fn parse_version_dir_name(name: &str) -> Option<(i64, String)> {
    let number = versions::number(name.as_bytes())? as i64;
    if number < 1 { return None; }
    let label = match name.split_once('_') {
        Some((_, label)) => { if label.is_empty() || label.contains('\n') { return None; } label.to_string() }
        None => name.to_string(),
    };
    Some((number, label))
}

fn integer(value: Option<&Json>) -> Option<i64> {
    match value { Some(Json::Int(v)) => Some(*v), Some(Json::Bool(b)) => Some(if *b { 1 } else { 0 }), _ => None }
}

/// `_reserve_version_unlocked`: the caller holds the version lock.
pub fn reserve_unlocked(project_dir: &Path, manifest: &Json, label: &str, suffix: &str) -> Result<Reservation> {
    validate_version_label(label)?;
    // Versions in the manifest, and folders that aren't in it, as after a failed run. `versions` proves that the new
    // number is in neither, and that its folder will show it.
    let recorded: Vec<u64> = manifest.get("versions").map(|v| v.items().iter()
        .filter_map(|entry| integer(entry.get("version")).and_then(|n| u64::try_from(n).ok())).collect()).unwrap_or_default();
    let names: Vec<String> = entries(project_dir)?.into_iter().filter(|(_, path)| path.is_dir()).map(|(name, _)| name).collect();
    let folders: Vec<&[u8]> = names.iter().map(|name| name.as_bytes()).collect();
    let number = versions::next(&folders, &recorded).ok_or_else(|| Error::value("No version number is left."))?;
    let dir_name = String::from_utf8(versions::folder(number, label.as_bytes(), suffix.as_bytes())).map_err(|_| Error::value("The label isn't text."))?;
    let path = project_dir.join(&dir_name);
    std::fs::create_dir(&path).map_err(|e| Error::os(e, &path))?;
    Ok(Reservation { number: number as i64, label: label.to_string(), dir_name, path })
}

/// `reserve_version`: claims a new number and an empty directory.
pub fn reserve_version(project_dir: &Path, label: &str, suffix: &str) -> Result<Reservation> {
    validate_version_label(label)?;
    let _lock = version_lock(project_dir)?;
    let manifest = read_json(&project_dir.join("agentcad.json"))?;
    reserve_unlocked(project_dir, &manifest, label, suffix)
}

fn entry_path(entry: &Json) -> String {
    entry.get("path").map(|p| py_str(p)).unwrap_or_default().trim_end_matches('/').to_string()
}

/// `_merge_version_entry`: the caller holds the version lock.
pub fn merge_version_entry(manifest: &mut Json, reservation: &Reservation, entry: &Json, advance_current: bool) -> Result<()> {
    let current: Vec<Json> = manifest.get("versions").map(|v| v.items().to_vec()).unwrap_or_default();
    for old in &current {
        if integer(old.get("version")) == Some(reservation.number) && entry_path(old) != reservation.dir_name {
            return Err(Error::conflict(reservation.number, &old.get("path").map(|p| py_str(p)).unwrap_or_default()));
        }
    }
    let mut versions: Vec<Json> = current.into_iter().filter(|e| integer(e.get("version")) != Some(reservation.number)).collect();
    versions.push(entry.clone());
    versions.sort_by_key(|e| integer(e.get("version")).unwrap_or(0));
    manifest.set("versions", Json::Arr(versions));
    if advance_current { manifest.set("current", reservation.label.as_str().into()); }
    Ok(())
}

/// Python truthiness of `path` keys, without the trailing slash.
fn normalized(value: &str) -> &str { value.trim_end_matches('/') }

fn status_is_success(record: Option<&Json>) -> bool {
    match record.and_then(|r| r.get("status")) { Some(s) => s.str() == Some("success"), None => true }
}

/// `find_recovery_candidates`: read-only.
pub fn recovery_candidates(project_dir: &Path, manifest: &Json) -> Result<Vec<Json>> {
    let versions: Vec<Json> = manifest.get("versions").map(|v| v.items().to_vec()).unwrap_or_default();
    let mut found: Vec<(i64, String, String, PathBuf)> = Vec::new();
    for (name, path) in entries(project_dir)? {
        let link = std::fs::symlink_metadata(&path).map(|m| m.file_type().is_symlink()).unwrap_or(false);
        if !path.is_dir() || link { continue; }
        if let Some((number, label)) = parse_version_dir_name(&name) { found.push((number, name, label, path)); }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let numbers: Vec<i64> = found.iter().map(|f| f.0).collect();
    let mut candidates = Vec::new();
    for (number, name, inferred, child) in found {
        let entry = versions.iter().rev().find(|e| e.get("path").map(|p| p.truthy()).unwrap_or(false) && entry_path(e) == name);
        let meta_path = child.join("meta.json");
        let mut metadata = None;
        let mut corrupt = false;
        if meta_path.exists() {
            match read_json(&meta_path) {
                Ok(v) => if v.is_obj() { metadata = Some(v); } else { corrupt = true; },
                Err(_) => corrupt = true,
            }
        }
        let has_step = child.join("output.step").is_file();
        let mut issues: Vec<&str> = Vec::new();
        if entry.is_none() { issues.push("missing_manifest_entry"); }
        if corrupt { issues.push("corrupt_metadata"); }
        else if metadata.is_none() { issues.push("missing_metadata"); }
        let expects = entry.is_none() || metadata.is_none() || status_is_success(entry) || status_is_success(metadata.as_ref());
        if expects && !has_step { issues.push("missing_core_step"); }
        let conflict = versions.iter().any(|item| integer(item.get("version")) == Some(number)
            && normalized(&item.get("path").map(|p| py_str(p)).unwrap_or_default()) != name.as_str());
        if conflict { issues.push("version_number_conflict"); }
        let duplicate = numbers.iter().filter(|n| **n == number).count() > 1;
        if duplicate { issues.push("duplicate_version_number"); }
        let manifest_mismatch = entry.map(|e| integer(e.get("version")) != Some(number)).unwrap_or(false);
        if manifest_mismatch { issues.push("manifest_version_mismatch"); }
        let meta_mismatch = metadata.as_ref().and_then(|m| m.get("version")).map(|v| integer(Some(v)) != Some(number)).unwrap_or(false);
        if meta_mismatch { issues.push("metadata_version_mismatch"); }
        if issues.is_empty() { continue; }
        let filled = |r: Option<&Json>| r.and_then(|r| r.get("label")).filter(|l| l.truthy()).cloned();
        let label = filled(entry).or_else(|| filled(metadata.as_ref())).unwrap_or_else(|| inferred.as_str().into());
        let recoverable = has_step && !corrupt && !conflict && !duplicate && !manifest_mismatch && !meta_mismatch
            && status_is_success(entry) && status_is_success(metadata.as_ref());
        let mut candidate = json::obj(vec![
            ("version", number.into()), ("label", label), ("path", format!("{}/", name).into()),
            ("step", if has_step { format!("{}/output.step", name).into() } else { Json::Null }),
            ("issues", json::arr(issues)), ("recoverable", recoverable.into()),
        ]);
        if recoverable { candidate.set("recovery_command", format!("agentcad recover {}", name).into()); }
        candidates.push(candidate);
    }
    Ok(candidates)
}

pub fn recovery_summary(project_dir: &Path, manifest: &Json) -> Result<Json> {
    let candidates = recovery_candidates(project_dir, manifest)?;
    let recoverable = candidates.iter().filter(|c| c.get("recoverable").and_then(|r| r.bool()) == Some(true)).count();
    Ok(json::obj(vec![
        ("status", (if candidates.is_empty() { "clean" } else { "needed" }).into()),
        ("candidate_count", candidates.len().into()), ("recoverable_count", recoverable.into()), ("candidates", Json::Arr(candidates)),
    ]))
}
