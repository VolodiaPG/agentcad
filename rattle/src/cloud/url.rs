//! `urllib.parse.urlsplit`, and the parts of its result that the two clients look at.
use crate::python::printable;

pub struct Url {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub query: String,
    pub fragment: String,
    pub hostname: Option<String>,
    /// None without a port. `parsed.port` raises for a bad one, so `split` refuses it.
    pub port: Option<u32>,
    pub has_username: bool,
    pub username_set: bool,
    pub password_set: bool,
}

/// None where Python raises ValueError.
pub fn split(value: &str) -> Option<Url> {
    let trimmed = value.trim_matches(|c: char| (c as u32) <= 32);
    let clean: String = trimmed.chars().filter(|c| *c != '\t' && *c != '\r' && *c != '\n').collect();
    let mut rest: String = clean;
    let mut scheme = String::new();
    if let Some((head, tail)) = rest.split_once(':') {
        if !head.is_empty() && head.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
            && head.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.') {
            scheme = head.to_ascii_lowercase();
            rest = tail.to_string();
        }
    }
    let mut netloc = String::new();
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(|c: char| c == '/' || c == '?' || c == '#').unwrap_or(after.len());
        netloc = after[..end].to_string();
        rest = after[end..].to_string();
        if netloc.contains('[') != netloc.contains(']') { return None; }
    }
    let mut fragment = String::new();
    if let Some((head, tail)) = rest.split_once('#') { fragment = tail.to_string(); rest = head.to_string(); }
    let mut query = String::new();
    if let Some((head, tail)) = rest.split_once('?') { query = tail.to_string(); rest = head.to_string(); }
    let mut has_username = false;
    let mut username_set = false;
    let mut password_set = false;
    let mut place = netloc.clone();
    if let Some((user, host)) = netloc.rsplit_once('@') {
        has_username = true;
        match user.split_once(':') {
            Some((name, password)) => { username_set = !name.is_empty(); password_set = !password.is_empty(); }
            None => username_set = !user.is_empty(),
        }
        place = host.to_string();
    }
    let (host, port_text) = if let Some(open) = place.strip_prefix("[") {
        let (inside, after) = open.split_once(']')?;
        // Python checks that brackets hold an IPv6 address.
        let address = inside.split('%').next().unwrap_or("");
        if address.parse::<std::net::Ipv6Addr>().is_err() { return None; }
        let port = match after.split_once(':') { Some((_, p)) => p.to_string(), None => String::new() };
        (inside.to_string(), port)
    } else {
        match place.split_once(':') { Some((h, p)) => (h.to_string(), p.to_string()), None => (place.clone(), String::new()) }
    };
    let port = if port_text.is_empty() { None } else {
        if !port_text.bytes().all(|c| c.is_ascii_digit()) { return None; }
        let number = port_text.parse::<u32>().ok()?;
        if number > 65535 { return None; }
        Some(number)
    };
    let hostname = if host.is_empty() { None } else { Some(host.to_lowercase()) };
    Some(Url { scheme, netloc, path: rest, query, fragment, hostname, port, has_username, username_set, password_set })
}

/// `value.isprintable() and value.strip() == value`.
pub fn plain(value: &str) -> bool { value.chars().all(|c| printable(c)) && value.trim() == value }

/// Whether libcurl is sure to read this host and port as `urlsplit` does. Names outside ASCII would need the
/// IDNA step that httpx has, and other characters are read in different ways by different parsers.
pub fn simple_netloc(netloc: &str) -> bool {
    netloc.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:[]%".contains(c))
}

/// `ipaddress.ip_address(host).is_loopback`.
pub fn loopback_address(host: &str) -> bool {
    if let Ok(v4) = host.parse::<std::net::Ipv4Addr>() { return v4.octets()[0] == 127; }
    if let Ok(v6) = host.split('%').next().unwrap_or("").parse::<std::net::Ipv6Addr>() {
        let o = v6.octets();
        if o[..15].iter().all(|b| *b == 0) && o[15] == 1 { return true; }
        return o[..10].iter().all(|b| *b == 0) && o[10] == 0xff && o[11] == 0xff && o[12] == 127;
    }
    false
}

/// `urllib.parse.quote(text, safe=safe)`.
pub fn quote(text: &str, safe: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        let c = b as char;
        if b.is_ascii_alphanumeric() || "_.-~".contains(c) || (b < 128 && safe.contains(c)) { out.push(c); }
        else { out.push_str(&format!("%{:02X}", b)); }
    }
    out
}

/// `urllib.parse.unquote` finds a slash or a backslash in `name` once it is decoded.
pub fn hides_separator(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    name.contains('\\') || name.contains('/') || low.contains("%2f") || low.contains("%5c")
}
