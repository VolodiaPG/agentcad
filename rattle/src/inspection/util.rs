//! What the retention stores share.
use base::json::Json;
use base::paths;
use std::path::{Path, PathBuf};
use crate::Failure;

pub fn now() -> f64 { base::clock::now_ns() as f64 / 1e9 }

/// `datetime.fromtimestamp(value, timezone.utc).isoformat()` with "Z". None outside the years of `datetime`.
pub fn utc(value: f64) -> Option<String> {
    if !(value >= -62135596800.0 && value < 253402300800.0) { return None; }
    let whole = value.floor();
    let micros = geom_base::round_even((value - whole) * 1e6) as i64;
    let total = whole as i64 * 1_000_000 + micros;
    if total.abs() < 9_000_000_000_000_000 {
        let text = base::clock::iso(total * 1000);
        return Some(format!("{}Z", text.strip_suffix("+00:00").unwrap_or(&text)));
    }
    // Beyond what nanoseconds hold, only the date matters, and it repeats every 400 years.
    let cycle = 146097 * 86400;
    let cycles = whole as i64 / cycle;
    let text = base::clock::iso((whole as i64 - cycles * cycle) * 1_000_000_000);
    let year: i64 = text.get(..4)?.parse().ok()?;
    Some(format!("{:04}{}Z", year + cycles * 400, text.get(4..)?.strip_suffix("+00:00")?))
}

/// The time of `datetime.fromisoformat(text)` with "Z" for the offset.
pub fn from_iso(text: &str) -> Option<(f64, bool)> {
    let bytes = text.as_bytes();
    if !text.is_ascii() || bytes.len() < 10 { return None; }
    let number = |from: usize, to: usize| -> Option<i64> {
        let part = text.get(from..to)?;
        if part.bytes().all(|b| b.is_ascii_digit()) { part.parse().ok() } else { None }
    };
    let (y, m, d) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let lengths = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if bytes[4] != b'-' || bytes[7] != b'-' || y < 1 || m < 1 || m > 12 || d < 1 || d > lengths[(m - 1) as usize] { return None; }
    let march = if m > 2 { y } else { y - 1 };
    let day = 365 * march + march / 4 - march / 100 + march / 400 + (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1 - 719468;
    let mut seconds = (day * 86400) as f64;
    let mut rest = &text[10..];
    let mut aware = false;
    if !rest.is_empty() {
        let zone = rest[1..].find(|c| c == 'Z' || c == '+' || c == '-').map(|i| i + 1);
        let (clock, zone) = match zone { Some(i) => (&rest[1..i], &rest[i..]), None => (&rest[1..], "") };
        let mut fields = clock.splitn(3, ':');
        let two = |s: Option<&str>, limit: i64| -> Option<i64> { let s = s?; if s.len() != 2 { return None; } s.parse::<i64>().ok().filter(|v| *v >= 0 && *v < limit) };
        seconds += (two(fields.next(), 24)? * 3600) as f64;
        if let Some(minute) = fields.next() { seconds += (two(Some(minute), 60)? * 60) as f64; }
        if let Some(last) = fields.next() {
            let (s, fraction) = match last.split_once('.') { Some((s, f)) => (s, f), None => (last, "") };
            seconds += two(Some(s), 60)? as f64;
            if !fraction.is_empty() { seconds += format!("0.{}", fraction).parse::<f64>().ok()?; }
        }
        rest = zone;
        if rest == "Z" { aware = true; }
        else if !rest.is_empty() {
            let (hours, minutes) = rest[1..].split_once(':')?;
            let offset = (two(Some(hours), 24)? * 3600 + two(Some(minutes), 60)? * 60) as f64;
            seconds -= if rest.starts_with('-') { -offset } else { offset };
            aware = true;
        }
    }
    Some((seconds, aware))
}

/// The bytes that `atomic_write_json` writes.
pub fn json_size(value: &Json) -> i64 { versioning::json_bytes(value).len() as i64 }

pub fn write_json(path: &Path, value: &Json) -> Result<(), Failure> {
    versioning::atomic_write_json(path, value).map_err(|e| Failure::new("OSError", e.message))
}

pub fn is_link(path: &Path) -> bool { std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false) }

pub fn exists(path: &Path) -> bool { path.exists() }

/// `_locked`: the flock of a file that is created here, or None after `wait_ms`.
pub fn locked(path: &Path, wait_ms: i64) -> Result<Option<base::host::Lock>, Failure> {
    versioning::file_lock(path, wait_ms, 50).map_err(|e| Failure::new("OSError", e.message))
}

pub const LOCK_WAIT_MS: i64 = 10_000;

pub fn mkdirs(path: &Path) -> Result<(), Failure> {
    std::fs::create_dir_all(path).map_err(|e| Failure::new("OSError", geom_manifest::os_text(&e, &paths::text(path))))
}

pub fn io(error: std::io::Error, path: &Path) -> Failure { Failure::new("OSError", geom_manifest::os_text(&error, &paths::text(path))) }

/// The names in a folder, in the order that `os.scandir` and `glob` give them.
pub fn names(folder: &Path) -> Vec<String> {
    match std::fs::read_dir(folder) {
        Ok(entries) => entries.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).collect(),
        Err(_) => Vec::new(),
    }
}

pub fn is_hex(text: &str, length: usize) -> bool { text.len() == length && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) }

/// `Path(a) / b`, as text.
pub fn join(folder: &str, name: &str) -> String {
    if name.starts_with('/') { return geom_step::posix(name); }
    geom_step::posix(&format!("{}/{}", folder, name))
}

/// `os.path.abspath`.
pub fn absolute(path: &str) -> String {
    let full = if path.starts_with('/') { path.to_string() } else { format!("{}/{}", paths::text(&paths::cwd()), path) };
    let mut parts: Vec<&str> = Vec::new();
    for part in full.split('/') {
        match part { "" | "." => {} ".." => { parts.pop(); } _ => parts.push(part) }
    }
    format!("/{}", parts.join("/"))
}

pub fn resolve(path: &str) -> String { paths::text(&paths::resolve(Path::new(path))) }

pub fn path_of(text: &str) -> PathBuf { PathBuf::from(text) }

/// `str(Path(p).parent)`.
pub fn parent(path: &str) -> String {
    let shown = geom_step::posix(path);
    match shown.rfind('/') { Some(0) => "/".to_string(), Some(i) => shown[..i].to_string(), None => ".".to_string() }
}
