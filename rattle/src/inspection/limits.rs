//! The `[inspection.NAME]` tables of agentcad.toml.
use base::paths;
use std::path::Path;

pub enum Value { Int(i64), Other }

/// What a table holds, or that only a whole TOML parser could tell.
pub enum Table { Keys(Vec<(String, Value)>), Unsupported }

fn integer(text: &str) -> Option<i64> {
    let (sign, digits) = match text.strip_prefix('-') { Some(r) => (-1, r), None => (1, text.strip_prefix('+').unwrap_or(text)) };
    let bytes = digits.as_bytes();
    if bytes.is_empty() || bytes[0] == b'_' || bytes[bytes.len() - 1] == b'_' || digits.contains("__") { return None; }
    let clean: String = digits.chars().filter(|c| *c != '_').collect();
    let (radix, body) = if let Some(r) = clean.strip_prefix("0x") { (16, r) } else if let Some(r) = clean.strip_prefix("0o") { (8, r) }
        else if let Some(r) = clean.strip_prefix("0b") { (2, r) } else if clean.len() > 1 && clean.starts_with('0') { return None } else { (10, clean.as_str()) };
    if !body.chars().all(|c| c.is_digit(radix)) { return None; }
    i64::from_str_radix(body, radix).ok().map(|v| v * sign)
}

/// A key or table header without its spaces and quotes. None for quoted parts that hold a dot.
fn dotted(text: &str) -> Option<Vec<String>> {
    text.split('.').map(|part| {
        let part = part.trim();
        let bare = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if bare(part) { return Some(part.to_string()); }
        for quote in ['"', '\''] {
            if let Some(inner) = part.strip_prefix(quote).and_then(|r| r.strip_suffix(quote)) {
                if !inner.contains(quote) && !inner.contains('\\') { return Some(inner.to_string()); }
            }
        }
        None
    }).collect()
}

/// The text of a value without its comment, if it is complete on this line.
fn whole_value(text: &str) -> Option<&str> {
    let mut quote = None;
    let mut depth = 0i64;
    for (i, c) in text.char_indices() {
        match quote {
            Some(q) => if c == q { quote = None; },
            None => match c {
                '"' | '\'' => quote = Some(c),
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                '#' if depth == 0 => return Some(text[..i].trim()),
                _ => {}
            },
        }
    }
    if quote.is_none() && depth == 0 { Some(text.trim()) } else { None }
}

/// `tomllib.loads(text).get("inspection", {}).get(name, {})`.
pub fn read(config: &Path, name: &str) -> Table {
    if !config.exists() { return Table::Keys(Vec::new()); }
    let content = match std::fs::read(config).ok().and_then(|b| String::from_utf8(b).ok()) { Some(t) => t, None => return Table::Unsupported };
    if content.contains("\"\"\"") || content.contains("'''") { return Table::Unsupported; }
    let mut table: Vec<String> = Vec::new();
    let mut keys: Vec<(String, Value)> = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        if line.starts_with('[') {
            let head = match whole_value(line) { Some(h) => h, None => return Table::Unsupported };
            let array = head.starts_with("[[");
            let inner = head.trim_start_matches('[').trim_end_matches(']');
            table = match dotted(inner) { Some(t) => t, None => return Table::Unsupported };
            if table.first().map(|t| t.as_str()) == Some("inspection") {
                if array && table.len() <= 2 { return Table::Unsupported; }
                if table.len() > 2 && table[1].as_str() == name && !keys.iter().any(|k| k.0 == table[2]) { keys.push((table[2].clone(), Value::Other)); }
            }
            continue;
        }
        let (key, value) = match line.split_once('=') { Some(kv) => kv, None => return Table::Unsupported };
        let key = match dotted(key) { Some(k) => k, None => return Table::Unsupported };
        let value = match whole_value(value.trim()) { Some(v) if !v.is_empty() => v, _ => return Table::Unsupported };
        let mut path = table.clone();
        path.extend(key);
        if path.first().map(|t| t.as_str()) != Some("inspection") { continue; }
        // Inline tables and plain values where a table belongs are left to Python.
        if path.len() < 3 { return Table::Unsupported; }
        if path[1].as_str() != name { continue; }
        if keys.iter().any(|k| k.0 == path[2]) { return Table::Unsupported; }
        let value = match integer(value) { Some(v) if path.len() == 3 => Value::Int(v), _ => Value::Other };
        keys.push((path[2].clone(), value));
    }
    Table::Keys(keys)
}

/// Whether the three tables of this project can be read here.
pub fn supported(project_root: &Path) -> bool {
    let config = project_root.join("agentcad.toml");
    ["cache", "snapshots", "search"].iter().all(|name| !matches!(read(&config, name), Table::Unsupported))
}

/// (max_age_seconds, max_bytes) of one table. The error is the text after "Invalid [inspection.NAME] in PATH: ".
pub fn retention(project_root: &Path, name: &str, max_age: i64, max_bytes: i64) -> Result<(i64, i64), String> {
    let config = project_root.join("agentcad.toml");
    let wrap = |why: String| format!("Invalid [inspection.{}] in {}: {}", name, paths::text(&config), why);
    let keys = match read(&config, name) { Table::Keys(k) => k, Table::Unsupported => return Err(wrap("this file needs the Python agentcad".to_string())) };
    if keys.iter().any(|(k, _)| k.as_str() != "max_age_seconds" && k.as_str() != "max_bytes") {
        return Err(wrap("expected only max_age_seconds and max_bytes".to_string()));
    }
    let (mut age, mut bytes) = (max_age, max_bytes);
    for (key, value) in keys {
        let value = match value { Value::Int(v) if v >= 1 => v, _ => return Err(wrap(format!("{} must be a positive integer", key))) };
        if key.as_str() == "max_age_seconds" { age = value; } else { bytes = value; }
    }
    Ok((age, bytes))
}
