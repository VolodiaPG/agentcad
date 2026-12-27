//! ViewerConfig (viewer_config.py). Every Err is the text of Python's ValueError.
use crate::util::{random_hex, repr, strip};
use base::json::{self, Json};

const MODES: [&str; 7] = ["agent-view", "overlay", "parts", "side-by-side", "single-a", "single-b", "spec"];
const PRESETS: [&str; 8] = ["back", "bottom", "front", "iso", "left", "lower_iso", "right", "top"];
const TOP_KEYS: [&str; 8] = ["camera", "config_nonce", "handoff", "mode", "panels", "parts", "schema_version", "section"];

pub fn make_config_nonce() -> String { format!("cfg_{}", random_hex(8)) }

fn name_ok(text: &str) -> bool {
    !text.is_empty() && text.len() <= 80 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn require_bool(value: &Json, field: &str) -> Result<Json, String> {
    match value { Json::Bool(_) => Ok(value.clone()), _ => Err(format!("{} must be a boolean", field)) }
}

fn require_vec3(value: &Json, field: &str) -> Result<Json, String> {
    let items = match value { Json::Arr(v) if v.len() == 3 => v, _ => return Err(format!("{} must be a 3-element [x, y, z] array", field)) };
    let mut out = Vec::new();
    for item in items {
        let number = item.num().filter(|n| n.is_finite()).ok_or_else(|| format!("{} values must be finite numbers", field))?;
        out.push(Json::Float(number));
    }
    Ok(Json::Arr(out))
}

fn str_list(value: &Json, field: &str, max_items: usize, max_len: usize) -> Result<Json, String> {
    let items = match value { Json::Arr(v) => v, _ => return Err(format!("{} must be an array of strings", field)) };
    if items.len() > max_items { return Err(format!("{} exceeds maximum length of {}", field, max_items)); }
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let text = item.str().map(|s| strip(s)).filter(|s| !s.is_empty()).ok_or_else(|| format!("{} items must be non-empty strings", field))?;
        if text.chars().count() > max_len { return Err(format!("{} item exceeds {} characters", field, max_len)); }
        if !out.iter().any(|s| s.as_str() == text) { out.push(text.to_string()); }
    }
    Ok(json::arr(out))
}

fn optional_str(value: &Json, field: &str, max_len: usize) -> Result<Json, String> {
    if value.is_null() { return Ok(Json::Null); }
    let text = strip(value.str().ok_or_else(|| format!("{} must be a string", field))?);
    if text.is_empty() { return Ok(Json::Null); }
    if text.chars().count() > max_len { return Err(format!("{} exceeds {} characters", field, max_len)); }
    Ok(text.into())
}

fn only(value: &Json, name: &str, allowed: &[&str]) -> Result<(), String> {
    if !value.is_obj() { return Err(format!("{} must be an object", name)); }
    let mut unknown: Vec<&str> = value.entries().iter().map(|(k, _)| k.as_str()).filter(|k| !allowed.iter().any(|a| a == k)).collect();
    if unknown.is_empty() { return Ok(()); }
    unknown.sort();
    Err(format!("Unknown {} keys: {}. Allowed keys: {}", name, unknown.join(", "), allowed.join(", ")))
}

fn filled(value: Json) -> Option<Json> { if value.entries().is_empty() { None } else { Some(value) } }

pub fn normalize(raw: &Json, generate_nonce: bool) -> Result<Json, String> {
    if !raw.is_obj() { return Err("viewer_config must be a JSON object".to_string()); }
    only(raw, "viewer_config", &TOP_KEYS)?;
    if let Some(version) = raw.get("schema_version") {
        if version.int() != Some(1) { return Err(format!("Unsupported viewer_config schema_version: {}", repr(version))); }
    }
    let mut result = json::obj(vec![("schema_version", Json::Int(1))]);
    match raw.some("config_nonce") {
        Some(nonce) => {
            if !nonce.str().map(|s| name_ok(s)).unwrap_or(false) { return Err("config_nonce must match [a-zA-Z0-9_-]{1,80}".to_string()); }
            result.set("config_nonce", nonce.clone());
        }
        None => if generate_nonce { result.set("config_nonce", make_config_nonce().into()); },
    }
    if let Some(mode) = raw.some("mode") {
        if !mode.str().map(|s| MODES.iter().any(|m| *m == s)).unwrap_or(false) {
            return Err(format!("Invalid mode {}; expected one of: {}", repr(mode), MODES.join(", ")));
        }
        result.set("mode", mode.clone());
    }
    if let Some(cam) = raw.some("camera") {
        only(cam, "camera", &["position", "preset", "target"])?;
        let mut out = json::obj(vec![]);
        let preset = cam.some("preset");
        let position = cam.some("position");
        let target = cam.some("target");
        if preset.is_some() && (position.is_some() || target.is_some()) { return Err("Specify camera.preset OR camera.position/target, not both".to_string()); }
        if let Some(preset) = preset {
            if !preset.str().map(|s| PRESETS.iter().any(|p| *p == s)).unwrap_or(false) {
                return Err(format!("Invalid camera.preset {}; expected one of: {}", repr(preset), PRESETS.join(", ")));
            }
            out.set("preset", preset.clone());
        } else if position.is_some() || target.is_some() {
            let (position, target) = match (position, target) { (Some(p), Some(t)) => (p, t), _ => return Err("camera.position and camera.target must be provided together".to_string()) };
            out.set("position", require_vec3(position, "camera.position")?);
            out.set("target", require_vec3(target, "camera.target")?);
        }
        if let Some(out) = filled(out) { result.set("camera", out); }
    }
    if let Some(parts) = raw.some("parts") {
        only(parts, "parts", &["focus", "focus_group", "ghost_rest", "hidden", "hidden_groups", "isolated", "isolated_groups", "selected"])?;
        let mut out = json::obj(vec![]);
        for key in ["selected", "focus", "focus_group"] {
            if let Some(value) = parts.get(key) { out.set(key, optional_str(value, &format!("parts.{}", key), 200)?); }
        }
        for key in ["isolated", "hidden", "isolated_groups", "hidden_groups"] {
            if let Some(value) = parts.some(key) { out.set(key, str_list(value, &format!("parts.{}", key), 200, 160)?); }
        }
        if let Some(value) = parts.some("ghost_rest") { out.set("ghost_rest", require_bool(value, "parts.ghost_rest")?); }
        if let Some(out) = filled(out) { result.set("parts", out); }
    }
    if let Some(section) = raw.some("section") {
        only(section, "section", &["axis", "enabled", "flip", "offset_mm"])?;
        let mut out = json::obj(vec![]);
        if let Some(value) = section.some("enabled") { out.set("enabled", require_bool(value, "section.enabled")?); }
        if let Some(axis) = section.some("axis") {
            let lower = axis.str().map(|s| s.to_lowercase()).unwrap_or_default();
            if !["x", "y", "z"].iter().any(|a| *a == lower.as_str()) { return Err("section.axis must be 'x', 'y', or 'z'".to_string()); }
            out.set("axis", lower.into());
        }
        if let Some(value) = section.some("offset_mm") {
            let number = value.num().filter(|n| n.is_finite()).ok_or_else(|| "section.offset_mm must be a finite number".to_string())?;
            out.set("offset_mm", Json::Float(number));
        }
        if let Some(value) = section.some("flip") { out.set("flip", require_bool(value, "section.flip")?); }
        if let Some(mut out) = filled(out) {
            if out.get("enabled").is_none() { out.set("enabled", true.into()); }
            result.set("section", out);
        }
    }
    if let Some(panels) = raw.some("panels") {
        only(panels, "panels", &["comments_open", "spec_open"])?;
        let mut out = json::obj(vec![]);
        for key in ["spec_open", "comments_open"] {
            if let Some(value) = panels.some(key) { out.set(key, require_bool(value, &format!("panels.{}", key))?); }
        }
        if let Some(out) = filled(out) { result.set("panels", out); }
    }
    if let Some(handoff) = raw.some("handoff") {
        only(handoff, "handoff", &["label", "note", "selected_entity_ids"])?;
        let mut out = json::obj(vec![]);
        for (key, limit) in [("label", 200usize), ("note", 1000usize)] {
            let value = optional_str(handoff.get(key).unwrap_or(&Json::Null), &format!("handoff.{}", key), limit)?;
            if !value.is_null() { out.set(key, value); }
        }
        if let Some(value) = handoff.some("selected_entity_ids") { out.set("selected_entity_ids", str_list(value, "handoff.selected_entity_ids", 100, 160)?); }
        if let Some(out) = filled(out) { result.set("handoff", out); }
    }
    Ok(result)
}

/// `[-+]?(\d+(\.\d*)?|\.\d+)([eE][-+]?\d+)?`
fn is_number(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize| { let start = *i; while *i < b.len() && b[*i].is_ascii_digit() { *i += 1; } *i - start };
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') { i += 1; }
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

pub fn parse_section_spec(spec: &str, flip: Option<bool>) -> Result<Json, String> {
    let cleaned = strip(spec);
    if cleaned.is_empty() { return Err("Section spec must be non-empty (e.g. 'x', 'y=0', 'z=12.5', '-x=5', or 'off').".to_string()); }
    let lower = cleaned.to_lowercase();
    if ["off", "none", "false", "disable", "disabled"].iter().any(|w| *w == lower.as_str()) {
        if flip == Some(true) { return Err("Cannot combine --section off with --section-flip.".to_string()); }
        return Ok(json::obj(vec![("enabled", false.into())]));
    }
    let bad = || format!("Invalid section spec {}. Expected AXIS[=OFFSET_MM] such as 'x', 'y=0', 'z=10.5', '-x=5', or 'off'.", format!("'{}'", spec));
    let mut rest = cleaned;
    let sign = rest.starts_with('-');
    if rest.starts_with('-') || rest.starts_with('+') { rest = strip(&rest[1..]); }
    let axis = match rest.chars().next() { Some(c) if "xyzXYZ".contains(c) => c.to_ascii_lowercase(), _ => return Err(bad()) };
    rest = strip(&rest[1..]);
    let mut offset = None;
    if !rest.is_empty() {
        let number = strip(rest.strip_prefix('=').ok_or_else(bad)?);
        if !is_number(number) { return Err(bad()); }
        let value = number.parse::<f64>().map_err(|_| bad())?;
        if !value.is_finite() { return Err(format!("Invalid section offset in '{}'. Expected a finite number in mm.", spec)); }
        offset = Some(value);
    }
    let resolved = match flip { None => sign, Some(f) => sign != f };
    let mut result = json::obj(vec![("enabled", true.into()), ("axis", axis.to_string().into()), ("flip", resolved.into())]);
    if let Some(value) = offset { result.set("offset_mm", Json::Float(value)); }
    Ok(result)
}

/// The explicit flags of one command line.
pub struct Flags {
    pub config_json: Option<String>,
    pub mode: Option<String>,
    pub camera_preset: Option<String>,
    pub isolate_ids: Vec<String>,
    pub hide_ids: Vec<String>,
    pub focus_id: Option<String>,
    pub isolate_group_ids: Vec<String>,
    pub hide_group_ids: Vec<String>,
    pub focus_group_id: Option<String>,
    pub ghost_rest: Option<bool>,
    pub comments_open: Option<bool>,
    pub spec_open: Option<bool>,
    pub section_spec: Option<String>,
    pub section_flip: Option<bool>,
    pub label: Option<String>,
    pub note: Option<String>,
    pub entity_ids: Vec<String>,
}

fn sub(merged: &Json, key: &str) -> Result<Json, String> {
    match merged.get(key) {
        Some(value) if value.truthy() => if value.is_obj() { Ok(value.clone()) } else { Err(format!("{} must be an object", key)) },
        _ => Ok(json::obj(vec![])),
    }
}

/// `build_viewer_config`: None when no configuration was given.
pub fn build(flags: &Flags) -> Result<Option<Json>, String> {
    let mut merged = json::obj(vec![]);
    if let Some(text) = &flags.config_json {
        let parsed = json::parse(text).map_err(|e| format!("Invalid --config-json: {}", e))?;
        if !parsed.is_obj() { return Err("--config-json must decode to a JSON object".to_string()); }
        merged = parsed;
    }
    if let Some(mode) = &flags.mode { merged.set("mode", mode.as_str().into()); }
    if let Some(preset) = &flags.camera_preset { merged.set("camera", json::obj(vec![("preset", preset.as_str().into())])); }

    let mut parts = sub(&merged, "parts")?;
    if !flags.isolate_ids.is_empty() { parts.set("isolated", json::arr(flags.isolate_ids.clone())); }
    if !flags.hide_ids.is_empty() { parts.set("hidden", json::arr(flags.hide_ids.clone())); }
    if let Some(id) = &flags.focus_id { parts.set("focus", id.as_str().into()); }
    if !flags.isolate_group_ids.is_empty() { parts.set("isolated_groups", json::arr(flags.isolate_group_ids.clone())); }
    if !flags.hide_group_ids.is_empty() { parts.set("hidden_groups", json::arr(flags.hide_group_ids.clone())); }
    if let Some(id) = &flags.focus_group_id { parts.set("focus_group", id.as_str().into()); }
    if let Some(ghost) = flags.ghost_rest { parts.set("ghost_rest", ghost.into()); }
    if parts.truthy() { merged.set("parts", parts); }

    let mut panels = sub(&merged, "panels")?;
    if let Some(open) = flags.comments_open { panels.set("comments_open", open.into()); }
    if let Some(open) = flags.spec_open { panels.set("spec_open", open.into()); }
    if panels.truthy() { merged.set("panels", panels); }

    if let Some(spec) = &flags.section_spec {
        let section = parse_section_spec(spec, flags.section_flip)?;
        merged.set("section", section);
    } else if let Some(flip) = flags.section_flip {
        let existing = merged.get("section").filter(|s| s.is_obj() && s.truthy()).cloned();
        let mut section = existing.ok_or_else(|| "--section-flip / --no-section-flip requires --section or a config section.".to_string())?;
        if section.get("enabled") == Some(&Json::Bool(false)) { return Err("Cannot combine --section-flip / --no-section-flip with a disabled section.".to_string()); }
        section.set("flip", flip.into());
        merged.set("section", section);
    }

    let mut handoff = sub(&merged, "handoff")?;
    if let Some(label) = &flags.label { handoff.set("label", label.as_str().into()); }
    if let Some(note) = &flags.note { handoff.set("note", note.as_str().into()); }
    if !flags.entity_ids.is_empty() { handoff.set("selected_entity_ids", json::arr(flags.entity_ids.clone())); }
    if handoff.truthy() { merged.set("handoff", handoff); }

    if !merged.truthy() { return Ok(None); }
    Ok(Some(normalize(&merged, true)?))
}
