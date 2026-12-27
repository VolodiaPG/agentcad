//! Small pieces of Python's text behavior that messages depend on.

pub use base::pyfmt::{is_space, strip};
pub fn rstrip(text: &str) -> &str { text.trim_end_matches(is_space) }

/// `repr(str)`.
pub fn repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for c in text.chars() {
        let code = c as u32;
        if c == quote || c == '\\' { out.push('\\'); out.push(c); }
        else if c == '\n' { out.push_str("\\n"); }
        else if c == '\r' { out.push_str("\\r"); }
        else if c == '\t' { out.push_str("\\t"); }
        else if code < 32 || (0x7f..0xa1).contains(&code) || code == 0xad { out.push_str(&format!("\\x{:02x}", code)); }
        else if (c.is_whitespace() && c != ' ') || (0x200b..0x2010).contains(&code) || (0x2028..0x202f).contains(&code) || (0x2060..0x2070).contains(&code) || code == 0xfeff { out.push_str(&format!("\\u{:04x}", code)); }
        else { out.push(c); }
    }
    out.push(quote);
    out
}

/// What `int()` accepts, or None for anything this can't settle.
pub fn int(word: &str) -> Option<Result<i64, ()>> {
    let text = strip(word);
    if !text.is_ascii() { return None; }
    let digits = text.strip_prefix('+').or_else(|| text.strip_prefix('-')).unwrap_or(text);
    if digits.is_empty() || !digits.split('_').all(|g| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit())) { return Some(Err(())); }
    let plain: String = text.chars().filter(|c| *c != '_').collect();
    match plain.parse::<i64>() { Ok(v) => Some(Ok(v)), Err(_) => None }
}

/// What `float()` accepts, or None for anything this can't settle.
pub fn float(word: &str) -> Option<Result<f64, ()>> {
    let text = strip(word);
    if !text.is_ascii() { return None; }
    let bytes = text.as_bytes();
    let mut plain = String::new();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'_' {
            let between = i > 0 && bytes[i - 1].is_ascii_digit() && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit();
            if !between { return Some(Err(())); }
        } else { plain.push(*b as char); }
    }
    Some(plain.parse::<f64>().map_err(|_| ()))
}

/// `str(Path(text))`.
pub fn path(text: &str) -> String {
    let parts: Vec<&str> = text.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let joined = parts.join("/");
    if text.starts_with("//") && !text.starts_with("///") { format!("//{}", joined) }
    else if text.starts_with('/') { format!("/{}", joined) }
    else if joined.is_empty() { ".".to_string() }
    else { joined }
}

/// `strerror` of an I/O error, without Rust's "(os error N)".
pub fn strerror(error: &std::io::Error) -> String {
    let shown = error.to_string();
    match shown.find(" (os error ") { Some(at) => shown[..at].to_string(), None => shown }
}

/// `str(OSError)` for an error about one file.
pub fn os_error(error: &std::io::Error, name: &str) -> String {
    match error.raw_os_error() {
        Some(code) => format!("[Errno {}] {}: {}", code, strerror(error), repr(name)),
        None => error.to_string(),
    }
}

/// `str(UnicodeDecodeError)` for bytes that are not UTF-8.
pub fn utf8(bytes: &[u8]) -> Result<String, String> {
    let error = match std::str::from_utf8(bytes) { Ok(text) => return Ok(text.to_string()), Err(e) => e };
    let at = error.valid_up_to();
    let first = bytes[at];
    let length = match error.error_len() { Some(n) => n, None => bytes.len() - at };
    let reason = if error.error_len().is_none() { "unexpected end of data" }
        else if (0x80..0xc2).contains(&first) || first >= 0xf5 { "invalid start byte" }
        else { "invalid continuation byte" };
    let span = if length == 1 { format!("byte 0x{:02x} in position {}", first, at) } else { format!("bytes in position {}-{}", at, at + length - 1) };
    Err(format!("'utf-8' codec can't decode {}: {}", span, reason))
}

/// Text mode's universal newlines.
pub fn newlines(text: String) -> String {
    if !text.contains('\r') { return text; }
    text.replace("\r\n", "\n").replace('\r', "\n")
}
