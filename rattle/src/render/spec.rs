//! view_spec.py, and `parse_section_spec` of viewer_config.py.
use crate::scene::View;

pub const ALL_VIEWS: [&str; 4] = ["front", "right", "top", "iso"];
pub const NAMED_VIEWS: [&str; 8] = ["front", "back", "left", "right", "top", "bottom", "iso", "lower_iso"];
/// `', '.join(sorted(NAMED_VIEWS))`
const SORTED: &str = "back, bottom, front, iso, left, lower_iso, right, top";

fn named(word: &str) -> bool { NAMED_VIEWS.iter().any(|v| *v == word) }

/// Python's `float()`, without its underscores between digits, which the caller hands over.
pub fn float(text: &str) -> Option<f64> { text.trim().parse::<f64>().ok() }

/// `parse_view_spec`. An angle that is not finite is refused: Python stops with a traceback when it names the file.
pub fn parse_view_spec(spec: &str) -> Result<Vec<View>, String> {
    let parts: Vec<&str> = spec.split(',').map(|p| p.trim()).collect();
    if parts.len() == 1 && parts[0] == "all" { return Ok(ALL_VIEWS.iter().map(|v| View::Named(v.to_string())).collect()); }
    if parts.iter().all(|p| named(p)) { return Ok(parts.iter().map(|p| View::Named(p.to_string())).collect()); }
    let angle = |a: &str, e: &str| match (float(a), float(e)) {
        (Some(a), Some(e)) if a.is_finite() && e.is_finite() => Some(View::Angle(a, e)),
        _ => None,
    };
    if parts.iter().any(|p| p.contains(':')) {
        let mut result = Vec::new();
        for p in &parts {
            if named(p) { result.push(View::Named(p.to_string())); continue; }
            match p.split_once(':') {
                Some((a, e)) => match angle(a, e) {
                    Some(v) => result.push(v),
                    None => return Err(format!("Invalid angle spec '{}'. Use 'azimuth:elevation'.", p)),
                },
                None => return Err(format!("Invalid view '{}' in spec '{}'. Named views: {}. Custom angles: 'azimuth:elevation'.", p, spec, SORTED)),
            }
        }
        return Ok(result);
    }
    if parts.len() == 2 { if let Some(v) = angle(parts[0], parts[1]) { return Ok(vec![v]); } }
    Err(format!("Invalid view spec '{}'. Use named views ({}), 'all', or 'azimuth:elevation'.", spec, SORTED))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section { pub axis: char, pub flip: bool, pub offset_mm: Option<f64> }

/// `(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d+)?` after an optional sign, as a whole.
fn is_number(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = if matches!(b.first(), Some(b'+') | Some(b'-')) { 1 } else { 0 };
    let digits = |i: &mut usize| { let start = *i; while *i < b.len() && b[*i].is_ascii_digit() { *i += 1; } *i - start };
    let whole = digits(&mut i);
    let mut fraction = 0;
    if i < b.len() && b[i] == b'.' { i += 1; fraction = digits(&mut i); }
    if whole == 0 && fraction == 0 { return false; }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') { i += 1; }
        if digits(&mut i) == 0 { return false; }
    }
    i == b.len()
}

/// `parse_section_spec` for ASCII text. None stands for `off`.
pub fn parse_section_spec(spec: &str, flip: Option<bool>) -> Result<Option<Section>, String> {
    // Python's `\s` and `str.strip` also count these four controls.
    let blank = |c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c);
    let cleaned = spec.trim_matches(blank);
    if cleaned.is_empty() { return Err("Section spec must be non-empty (e.g. 'x', 'y=0', 'z=12.5', '-x=5', or 'off').".to_string()); }
    if ["off", "none", "false", "disable", "disabled"].iter().any(|w| *w == cleaned.to_lowercase().as_str()) {
        if flip == Some(true) { return Err("Cannot combine --section off with --section-flip.".to_string()); }
        return Ok(None);
    }
    let invalid = || format!("Invalid section spec '{}'. Expected AXIS[=OFFSET_MM] such as 'x', 'y=0', 'z=10.5', '-x=5', or 'off'.", spec);
    let minus = cleaned.starts_with('-');
    let rest = if minus || cleaned.starts_with('+') { cleaned[1..].trim_start_matches(blank) } else { cleaned };
    let axis = match rest.chars().next() { Some(c) if "xyzXYZ".contains(c) => c.to_ascii_lowercase(), _ => return Err(invalid()) };
    let rest = rest[1..].trim_start_matches(blank);
    let offset_mm = if rest.is_empty() { None } else {
        let number = match rest.strip_prefix('=') { Some(n) => n.trim_start_matches(blank), None => return Err(invalid()) };
        if !is_number(number) { return Err(invalid()); }
        let value = number.parse::<f64>().map_err(|_| invalid())?;
        if !value.is_finite() { return Err(format!("Invalid section offset in '{}'. Expected a finite number in mm.", spec)); }
        Some(value)
    };
    let flip = match flip { None => minus, Some(f) => minus != f };
    Ok(Some(Section { axis, flip, offset_mm }))
}
