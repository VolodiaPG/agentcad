//! Numbers as Python prints them.

/// `repr(float)`: the shortest digits that read back as the same value.
pub fn float_repr(v: f64) -> String {
    if v.is_nan() { return "NaN".to_string(); }
    if v.is_infinite() { return if v > 0.0 { "Infinity".to_string() } else { "-Infinity".to_string() }; }
    if v == 0.0 { return if v.is_sign_negative() { "-0.0".to_string() } else { "0.0".to_string() }; }
    let shown = format!("{:e}", v);
    let (mantissa, exponent) = shown.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if exponent >= -4 && exponent < 16 {
        let plain = format!("{}", v);
        if plain.contains('.') { plain } else { format!("{}.0", plain) }
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{}{:02}", mantissa, sign, exponent.abs())
    }
}

/// `round(v, digits)`: rounds the exact binary value, ties to even, as Python does.
pub fn round(v: f64, digits: usize) -> f64 {
    if !v.is_finite() { return v; }
    let shown = format!("{:.*}", digits, v);
    shown.parse().unwrap_or(v)
}

/// `f"{v:.{digits}f}"`.
pub fn fixed(v: f64, digits: usize) -> String { format!("{:.*}", digits, v) }

/// `f"{v:g}"`: six significant digits, no trailing zeros.
pub fn general(v: f64) -> String { general_digits(v, 6) }

/// `f"{v:.{digits}g}"`.
pub fn general_digits(v: f64, digits: usize) -> String {
    if v.is_nan() { return "nan".to_string(); }
    if v.is_infinite() { return if v > 0.0 { "inf".to_string() } else { "-inf".to_string() }; }
    if v == 0.0 { return if v.is_sign_negative() { "-0".to_string() } else { "0".to_string() }; }
    let digits = if digits == 0 { 1 } else { digits };
    let shown = format!("{:.*e}", digits - 1, v);
    let (mantissa, exponent) = shown.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if exponent < -4 || exponent >= digits as i32 {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{}{:02}", trim(mantissa), sign, exponent.abs())
    } else {
        let places = (digits as i32 - 1 - exponent) as usize;
        trim(&format!("{:.*}", places, v)).to_string()
    }
}

fn trim(text: &str) -> &str {
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { text }
}

/// `str.isspace()` for one character.
pub fn is_space(c: char) -> bool { c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c) }
/// `str.strip()`.
pub fn strip(text: &str) -> &str { text.trim_matches(is_space) }
