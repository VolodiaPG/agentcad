//! Python behaviors that the viewer needs and `base` has not.
use base::json::Json;
use base::{paths, sha256};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub use base::paths::resolve;

/// `str(Path(text))`: repeated and final separators and "." components go away.
pub fn pure(text: &str) -> String {
    let parts: Vec<&str> = text.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let body = parts.join("/");
    if text.starts_with('/') { format!("/{}", body) } else if body.is_empty() { ".".to_string() } else { body }
}

pub fn file_name(path: &Path) -> String { path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() }

fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 && at + 1 < name.len() => (&name[..at], &name[at..]),
        _ => (name, ""),
    }
}
pub fn stem(path: &Path) -> String { split_name(&file_name(path)).0.to_string() }
pub fn suffix(path: &Path) -> String { split_name(&file_name(path)).1.to_string() }

/// `path.as_uri()`.
pub fn as_uri(path: &Path) -> String {
    let mut out = "file://".to_string();
    for byte in paths::text(path).bytes() {
        if byte.is_ascii_alphanumeric() || b"_.-~/".contains(&byte) { out.push(byte as char); }
        else { out.push_str(&format!("%{:02X}", byte)); }
    }
    out
}

/// `str(OSError)` for a failed call on a path.
pub fn os_error(error: &std::io::Error, path: &Path) -> String {
    match error.raw_os_error() {
        Some(code) => {
            let shown = error.to_string();
            let why = shown.split(" (os error").next().unwrap_or("");
            format!("[Errno {}] {}: {}", code, why, repr_str(&paths::text(path)))
        }
        None => error.to_string(),
    }
}

/// `repr(str)`.
pub fn repr_str(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => { out.push('\\'); out.push(c); }
            c if (c as u32) < 32 || ((c as u32) >= 127 && (c as u32) <= 160) => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// `repr(value)` of a value read from JSON.
pub fn repr(value: &Json) -> String {
    match value {
        Json::Null => "None".to_string(),
        Json::Bool(b) => if *b { "True".to_string() } else { "False".to_string() },
        Json::Int(v) => v.to_string(),
        Json::Float(v) => if v.is_nan() { "nan".to_string() } else if v.is_infinite() { if *v > 0.0 { "inf".to_string() } else { "-inf".to_string() } } else { base::pyfmt::float_repr(*v) },
        Json::Str(s) => repr_str(s),
        Json::Arr(items) => format!("[{}]", items.iter().map(|v| repr(v)).collect::<Vec<String>>().join(", ")),
        Json::Obj(items) => format!("{{{}}}", items.iter().map(|(k, v)| format!("{}: {}", repr_str(k), repr(v))).collect::<Vec<String>>().join(", ")),
    }
}

/// `str(value)`.
pub fn str_of(value: &Json) -> String { match value { Json::Str(s) => s.clone(), other => repr(other) } }

pub use base::pyfmt::strip;

/// `os.urandom(n).hex()`.
pub fn random_hex(bytes: usize) -> String {
    let mut data = vec![0u8; bytes];
    let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut data));
    // Without random bytes there is no secret to hand out.
    if ok.is_err() { eprintln!("agentcad: cannot read /dev/urandom"); std::process::exit(1); }
    let mut out = String::new();
    for b in data { out.push_str(&format!("{:02x}", b)); }
    out
}

fn unhex(text: &str) -> Vec<u8> {
    let digit = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
    text.as_bytes().chunks(2).map(|p| digit(p[0]) * 16 + digit(p[1])).collect()
}

/// `hmac.new(key, message, sha256).hexdigest()`.
pub fn hmac_hex(key: &[u8], message: &[u8]) -> String {
    let mut block = if key.len() > 64 { unhex(&sha256::hex(key)) } else { key.to_vec() };
    while block.len() < 64 { block.push(0); }
    let mut inner: Vec<u8> = block.iter().map(|b| *b ^ 0x36).collect();
    inner.extend_from_slice(message);
    let mut outer: Vec<u8> = block.iter().map(|b| *b ^ 0x5c).collect();
    outer.extend(unhex(&sha256::hex(&inner)));
    sha256::hex(&outer)
}

/// A comparison whose time does not depend on where the texts differ.
pub fn same_secret(a: &str, b: &str) -> bool {
    if a.len() != b.len() { return false; }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) { diff |= x ^ y; }
    diff == 0
}

/// A new file beside `target` that only its owner can read, then renamed over it, as `mkstemp` and `os.replace` do.
pub fn write_private(target: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = target.parent() { std::fs::create_dir_all(parent)?; }
    let temporary = target.with_file_name(format!(".{}.{}.tmp", file_name(target), random_hex(6)));
    let written = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)
        .and_then(|mut file| { file.write_all(data)?; file.sync_all() })
        .and_then(|_| std::fs::rename(&temporary, target));
    if written.is_err() { let _ = std::fs::remove_file(&temporary); }
    written
}

/// `atomic_write_json`.
pub fn write_json(path: &Path, value: &Json) -> Result<(), String> {
    write_private(path, format!("{}\n", value.dumps_indent(2)).as_bytes()).map_err(|e| os_error(&e, path))
}

/// The file's JSON, or None if there is no file.
pub fn read_json(path: &Path) -> Result<Option<Json>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return if e.kind() == std::io::ErrorKind::NotFound { Ok(None) } else { Err(os_error(&e, path)) },
    };
    base::json::parse(&text).map(Some)
}

/// `time.time()`.
pub fn now() -> f64 { base::clock::now_ns() as f64 / 1e9 }
