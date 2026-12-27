//! JSON as pydantic writes it: UTF-8 as it is, and floats in the form of Rust's `ryu`.
use base::json::Json;

fn text(value: &str, out: &mut String) {
    out.push('"');
    for c in value.chars() {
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

fn number(v: f64, constants: bool) -> String {
    if !v.is_finite() {
        if !constants { return "null".to_string(); }
        return if v.is_nan() { "NaN".to_string() } else if v > 0.0 { "Infinity".to_string() } else { "-Infinity".to_string() };
    }
    if v == 0.0 { return if v.is_sign_negative() { "-0.0".to_string() } else { "0.0".to_string() }; }
    let shown = format!("{:e}", v);
    let (mantissa, exponent) = shown.split_once('e').unwrap_or((shown.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if exponent >= -5 && exponent < 16 {
        let plain = format!("{}", v);
        if plain.contains('.') { plain } else { format!("{}.0", plain) }
    } else if exponent < 0 {
        format!("{}e{}", mantissa, exponent)
    } else {
        format!("{}e+{}", mantissa, exponent)
    }
}

fn newline(out: &mut String, width: usize) {
    out.push('\n');
    for _ in 0..width { out.push(' '); }
}

/// `indent` of 0 writes one line. `constants` keeps NaN and the infinities, as `to_json` does; the protocol
/// writer makes them null.
fn write(value: &Json, out: &mut String, indent: usize, depth: usize, constants: bool) {
    match value {
        Json::Str(s) => text(s, out),
        Json::Float(v) => out.push_str(&number(*v, constants)),
        Json::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 { out.push(','); }
                if indent > 0 { newline(out, indent * (depth + 1)); }
                write(item, out, indent, depth + 1, constants);
            }
            if indent > 0 && !items.is_empty() { newline(out, indent * depth); }
            out.push(']');
        }
        Json::Obj(items) => {
            out.push('{');
            for (i, (key, item)) in items.iter().enumerate() {
                if i > 0 { out.push(','); }
                if indent > 0 { newline(out, indent * (depth + 1)); }
                text(key, out);
                out.push_str(if indent > 0 { ": " } else { ":" });
                write(item, out, indent, depth + 1, constants);
            }
            if indent > 0 && !items.is_empty() { newline(out, indent * depth); }
            out.push('}');
        }
        other => out.push_str(&other.dumps()),
    }
}

pub fn line(value: &Json) -> String {
    let mut out = String::new();
    write(value, &mut out, 0, 0, false);
    out.push('\n');
    out
}

pub fn pretty(value: &Json) -> String {
    let mut out = String::new();
    write(value, &mut out, 2, 0, true);
    out
}

/// `exclude_none` on a dictionary.
pub fn without_nulls(value: &Json) -> Json {
    match value {
        Json::Obj(items) => Json::Obj(items.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), without_nulls(v))).collect()),
        Json::Arr(items) => Json::Arr(items.iter().map(|v| without_nulls(v)).collect()),
        other => other.clone(),
    }
}
