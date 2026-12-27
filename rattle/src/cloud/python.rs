//! The few pieces of Python behavior that the clients rely on and `base` doesn't have.
use base::json::Json;
use base::pyfmt::float_repr;

/// `c.isprintable()`, as near as the characters that matter here: controls, separators and the common invisible
/// format characters are not printable.
pub fn printable(c: char) -> bool {
    let n = c as u32;
    if n < 32 || (127..161).contains(&n) || n == 0xad { return false; }
    if n == 32 { return true; }
    if c.is_whitespace() { return false; }
    !((0x200b..0x2010).contains(&n) || (0x2028..0x2030).contains(&n) || (0x2060..0x2070).contains(&n)
        || (0xe000..0xf900).contains(&n) || n == 0xfeff || (0xfff9..0xfffc).contains(&n) || n >= 0xe0000)
}

/// `repr(str)`.
pub fn repr_str(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for c in text.chars() {
        if c == quote || c == '\\' { out.push('\\'); out.push(c); }
        else if c == '\n' { out.push_str("\\n"); }
        else if c == '\r' { out.push_str("\\r"); }
        else if c == '\t' { out.push_str("\\t"); }
        else if printable(c) { out.push(c); }
        else {
            let n = c as u32;
            if n < 256 { out.push_str(&format!("\\x{:02x}", n)); }
            else if n < 0x10000 { out.push_str(&format!("\\u{:04x}", n)); }
            else { out.push_str(&format!("\\U{:08x}", n)); }
        }
    }
    out.push(quote);
    out
}

/// `repr` of a value that `json.loads` made.
pub fn repr(value: &Json) -> String {
    match value {
        Json::Null => "None".to_string(),
        Json::Bool(b) => if *b { "True".to_string() } else { "False".to_string() },
        Json::Int(v) => v.to_string(),
        Json::Float(v) => if v.is_nan() { "nan".to_string() } else if v.is_infinite() {
            if *v > 0.0 { "inf".to_string() } else { "-inf".to_string() }
        } else { float_repr(*v) },
        Json::Str(s) => repr_str(s),
        Json::Arr(items) => {
            let parts: Vec<String> = items.iter().map(|v| repr(v)).collect();
            format!("[{}]", parts.join(", "))
        }
        Json::Obj(items) => {
            let parts: Vec<String> = items.iter().map(|(k, v)| format!("{}: {}", repr_str(k), repr(v))).collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// `str(value)`.
pub fn str_of(value: &Json) -> String {
    match value { Json::Str(s) => s.clone(), other => repr(other) }
}

pub fn finite(value: &Json) -> bool {
    match value {
        Json::Float(v) => v.is_finite(),
        Json::Arr(items) => items.iter().all(|v| finite(v)),
        Json::Obj(items) => items.iter().all(|(_, v)| finite(v)),
        _ => true,
    }
}

/// `json.dumps(value, ensure_ascii=False, separators=(",", ":"))`, how httpx writes a JSON body.
pub fn body_json(value: &Json) -> String {
    let mut out = String::new();
    write(value, &mut out);
    out
}

fn write_text(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 32 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write(value: &Json, out: &mut String) {
    match value {
        Json::Str(s) => write_text(s, out),
        Json::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 { out.push(','); }
                write(item, out);
            }
            out.push(']');
        }
        Json::Obj(items) => {
            out.push('{');
            for (i, (key, item)) in items.iter().enumerate() {
                if i > 0 { out.push(','); }
                write_text(key, out);
                out.push(':');
                write(item, out);
            }
            out.push('}');
        }
        other => out.push_str(&other.dumps()),
    }
}

fn hex(c: u8) -> bool { c.is_ascii_hexdigit() }

/// Whether every character is a lowercase hexadecimal digit, and there are `count` of them.
pub fn is_hex(text: &str, count: usize) -> bool {
    text.len() == count && text.bytes().all(|c| hex(c) && !c.is_ascii_uppercase())
}

/// Letters, digits and the listed characters only, from `low` to `high` of them.
pub fn made_of(text: &str, extra: &str, low: usize, high: usize) -> bool {
    let n = text.len();
    n >= low && n <= high && text.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

/// A value read from a file or a response, or null.
pub fn field<'a>(value: &'a Json, key: &str) -> &'a Json {
    match value.get(key) { Some(v) => v, None => &Json::Null }
}

/// `value.get(key) == text`.
pub fn is(value: &Json, key: &str, text: &str) -> bool { field(value, key).str() == Some(text) }

pub fn env(name: &str) -> Option<String> {
    std::env::var_os(name).map(|v| v.to_string_lossy().to_string())
}

/// `os.environ.get(name) or None`.
pub fn env_set(name: &str) -> Option<String> {
    match env(name) { Some(v) => if v.is_empty() { None } else { Some(v) }, None => None }
}
