//! region_inventory.py: saved sketch-region maps.
use base::json::{self, Json};
use base::{paths, shlex};
use std::path::Path;

pub const KIND: &str = "agentcad.region_map";
pub const SCHEMA_VERSION: i64 = 1;
pub const DEFAULT_LIMIT: i64 = 20;

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }
fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }

/// `RegionMapError`.
pub struct Fault { pub reason: &'static str, pub message: String, pub suggestion: String }
fn fault(reason: &'static str, message: String, suggestion: &str) -> Fault { Fault { reason, message, suggestion: suggestion.to_string() } }

/// `looks_like_region_map`: a `.json` file under a `regions/` folder.
pub fn looks_like_region_map(path: &str) -> bool {
    let shown = geom_step::posix(path);
    let mut parts = shown.rsplit('/');
    let _ = parts.next();
    geom_step::suffix(&shown).to_lowercase().as_str() == ".json" && parts.next() == Some("regions")
}

fn read_map(path: &str) -> Result<Json, Fault> {
    let shown = geom_base::py_repr(&Json::from(path));
    let unreadable = |why: String| fault("region_map_unreadable", format!("Cannot read region map {}: {}", shown, why), "Rerun the sketch script to write a fresh map.");
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(fault("region_map_missing",
            format!("Region map {} does not exist.", shown), "Use the regions.<name>.json path from the run response.")),
        Err(e) => return Err(unreadable(crate::os_text(&e, path))),
    };
    let content = String::from_utf8(raw).map_err(|e| unreadable(e.to_string()))?;
    let data = json::parse(&content).map_err(unreadable)?;
    if !data.is_obj() || text(&data, "kind") != KIND {
        return Err(fault("not_a_region_map", format!("{} is not a saved region map (kind '{}').", shown, KIND),
            "Pass the regions.<name>.json path from a run that called show_regions()."));
    }
    let version = field(&data, "schema_version");
    if version.num() != Some(SCHEMA_VERSION as f64) {
        return Err(fault("region_map_schema", format!("Region map schema_version {} is not supported (expected {}).", geom_base::py_repr(&version), SCHEMA_VERSION),
            "Rerun the sketch script with this agentcad to write a current map."));
    }
    Ok(data)
}

/// `_ID`: `^region_v(\d+)_(.+)_(\d+)$`.
fn split_id(id: &str) -> Option<(String, String, String)> {
    let rest = id.strip_prefix("region_v")?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (version, rest) = rest.split_once('_')?;
    // `$` also matches before a final newline.
    let (name, index) = rest.strip_suffix('\n').unwrap_or(rest).rsplit_once('_')?;
    if !digits(version) || !digits(index) || name.is_empty() || name.contains('\n') { return None; }
    Some((version.to_string(), name.to_string(), index.to_string()))
}

fn number(digits: &str) -> String { let cut = digits.trim_start_matches('0'); if cut.is_empty() { "0".to_string() } else { cut.to_string() } }

fn resolve(listing: &Json, entity_id: &str) -> Result<Json, Fault> {
    let version = geom_base::py_str(&field(listing, "version"));
    let name = geom_base::py_str(&field(listing, "map"));
    let prefix = format!("region_v{}_{}_", version, name);
    let count = geom_base::int(listing, "count");
    let span = if count != 0 { format!("{}0 .. {}{}", prefix, prefix, count - 1) } else { "none".to_string() };
    let (other_version, other_name, index) = match split_id(entity_id) {
        Some(found) => found,
        None => return Err(fault("invalid_region_id", format!("{} is not a region ID. IDs look like {}0; this map has {}.",
            geom_base::py_repr(&Json::from(entity_id)), prefix, span), "Copy an id from this map's regions list.")),
    };
    let other_version = number(&other_version);
    if other_version != version || other_name != name {
        let mut places = Vec::new();
        if other_version != version { places.push(format!("version {}, not {}", other_version, version)); }
        if other_name != name { places.push(format!("map {}, not {}", geom_base::py_repr(&Json::from(other_name.as_str())), geom_base::py_repr(&Json::from(name.as_str())))); }
        return Err(fault("region_id_wrong_map", format!("{} belongs to {}. This file is map {} of version {}; its IDs are {}.",
            entity_id, places.join(" and "), geom_base::py_repr(&Json::from(name.as_str())), version, span),
            "Inspect the region map JSON that the ID came from, or copy an id from this map. IDs are map-local, not stable across runs."));
    }
    let index = number(&index);
    match index.parse::<i64>().ok().filter(|i| *i < count).and_then(|i| listing.get("regions").and_then(|r| r.items().get(i as usize))) {
        Some(record) => Ok(record.clone()),
        None => Err(fault("region_id_out_of_range", format!("{} is not on this map: it has {} regions ({}).", entity_id, count, span),
            "Copy an id from this map's regions list.")),
    }
}

fn check_image(listing: &Json, map_path: &str) -> Result<(String, String), Fault> {
    let rerun = "Rerun the sketch script to render the map again.";
    if !listing.get("png").map(|p| p.truthy()).unwrap_or(false) {
        return Err(fault("region_image_unavailable", "This map's PNG was not written when the run rendered it; the region records are complete.".to_string(), rerun));
    }
    let shown = geom_step::posix(map_path);
    let suffix = geom_step::suffix(&shown);
    let path = format!("{}.png", &shown[..shown.len() - suffix.len()]);
    let quoted = geom_base::py_repr(&Json::from(path.as_str()));
    let data = std::fs::read(&path).map_err(|e| fault("region_image_unavailable", format!("Cannot read the map PNG {}: {}", quoted, crate::os_text(&e, &path)), rerun))?;
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") { return Err(fault("region_image_unavailable", format!("{} is not a PNG.", quoted), rerun)); }
    let digest = geom_base::sha256(&data);
    if let Some(expected) = listing.get("png_sha256").filter(|v| v.truthy()) {
        if expected.str() != Some(digest.as_str()) { return Err(fault("region_image_changed", format!("{} no longer matches the PNG saved with this map.", quoted), rerun)); }
    }
    Ok((path, digest))
}

/// `build_listing`: the saved inventory of one map. `items` gain their `id` here; `window` and `hint` are left out
/// when None, and `naming` None means points.
pub fn build_listing(version: i64, label: &Json, name: &str, script: &Json, plane: &Json, dimensions: &Json, items: &[Json],
    png: &Json, png_sha256: &Json, window: Option<&Json>, hint: Option<&str>, naming: Option<&Json>) -> Json {
    let regions: Vec<Json> = items.iter().map(|item| {
        let id = format!("region_v{}_{}_{}", version, name, geom_base::py_str(&field(item, "index")));
        let mut row = json::obj(vec![("id", id.into())]);
        row.update(item.clone());
        row
    }).collect();
    let mut listing = json::obj(vec![("kind", KIND.into()), ("schema_version", SCHEMA_VERSION.into()), ("version", version.into()), ("label", label.clone()),
        ("map", name.into()), ("script", script.clone()), ("units", "mm".into()), ("plane", plane.clone()), ("dimensions", dimensions.clone()),
        ("naming", naming.filter(|n| n.truthy()).cloned().unwrap_or_else(|| json::obj(vec![("strategy", "points".into())]))),
        ("count", regions.len().into()), ("png", png.clone()), ("png_sha256", png_sha256.clone()), ("regions", Json::Arr(regions))]);
    if let Some(window) = window.filter(|w| !w.is_null()) { listing.set("window", window.clone()); }
    if let Some(hint) = hint.filter(|h| !h.is_empty()) { listing.set("hint", hint.into()); }
    listing
}

/// `inspect_payload`: (payload, exit status). `response_path` shows a path to the caller.
pub fn inspect_payload(map_path: &str, entity_id: Option<&str>, image: bool, limit: i64, no_limit: bool,
    response_path: &dyn Fn(&Path) -> String, build_dir: Option<&str>) -> Result<(Json, i32), Fault> {
    let listing = read_map(map_path)?;
    let map_arg = response_path(&paths::resolve(Path::new(map_path)));
    let action = |extra: &[&str]| -> String {
        let mut words = vec!["agentcad".to_string(), "inspect".to_string(), map_arg.clone()];
        words.extend(extra.iter().map(|s| s.to_string()));
        if let Some(dir) = build_dir { words.push("--build-dir".to_string()); words.push(dir.to_string()); }
        shlex::join(&words)
    };
    let regions: Vec<Json> = listing.get("regions").map(|r| r.items().to_vec()).unwrap_or_default();
    let mut info = json::obj(vec![]);
    for key in ["kind", "version", "label", "map", "script", "units", "plane", "dimensions", "naming", "count", "window"] {
        if let Some(value) = listing.some(key) { info.set(key, value.clone()); }
    }
    info.set("json", map_arg.as_str().into());
    info.set("id_prefix", format!("region_v{}_{}_", geom_base::py_str(&field(&listing, "version")), geom_base::py_str(&field(&listing, "map"))).into());
    let mut payload = json::obj(vec![("command", "inspect".into()), ("status", "success".into()), ("region_map", info)]);
    let source = listing.get("script").filter(|s| s.truthy()).map(geom_base::py_str).unwrap_or("the source".to_string());
    let named_curves = listing.get("naming").and_then(|n| n.get("curves")).map(|c| c.truthy()).unwrap_or(false);
    let note = if named_curves {
        format!("Paste into the script (regions = the sketch_regions(...) list from {}). regions.where(...) describes the region by the named curves, so it keeps picking it after edits that keep the same curves crossing, and raises when the description stops matching exactly one region. IDs and indexes are local to this saved map.", source)
    } else {
        format!("Paste into the same script (regions = the sketch_regions(...) list from {}) with the same sketch and parameters. IDs and indexes are local to this saved map; after changing the sketch, rerun and inspect the new map.", source)
    };
    let mut selected_index = Json::Null;
    if let Some(entity_id) = entity_id {
        let record = resolve(&listing, entity_id)?;
        payload.set("region", record.clone());
        selected_index = field(&record, "index");
        let mut selector = json::obj(vec![("backend", "build123d".into()), ("call", field(&record, "selector"))]);
        if let Some(point) = record.get("point_selector").filter(|p| p.truthy()) { selector.set("point_call", point.clone()); }
        selector.set("index_call", format!("regions[{}]", geom_base::py_str(&selected_index)).into());
        selector.set("note", note.as_str().into());
        payload.set("selector", selector);
        payload.set("next_actions", json::arr(if image { Vec::<String>::new() } else { vec![action(&["--id", entity_id, "--image"])] }));
    } else {
        let shown = if no_limit { regions.len() } else { regions.len().min(limit.max(0) as usize) };
        let keys = ["id", "index", "area", "perimeter", "bounds", "interior", "holes", "signature", "selector"];
        payload.set("regions", Json::Arr(regions[..shown].iter().map(|r| {
            Json::Obj(keys.iter().filter_map(|k| r.get(k).map(|v| (k.to_string(), v.clone()))).collect())
        }).collect()));
        if shown < regions.len() {
            payload.set("truncation", json::obj(vec![("returned", shown.into()), ("total", regions.len().into()), ("next_action", action(&["--no-limit"]).into())]));
        }
        payload.set("selector_note", note.as_str().into());
        let first = regions.first().map(|r| geom_base::py_str(&field(r, "id")));
        payload.set("next_actions", json::arr(match &first { Some(id) => vec![action(&["--id", id, "--image"])], None => Vec::new() }));
    }
    if image {
        let (png, digest) = match check_image(&listing, map_path) {
            Ok(found) => found,
            Err(e) => {
                payload.set("status", "error".into());
                payload.set("error_kind", "image_unavailable".into());
                payload.set("reason", e.reason.into());
                payload.set("image", json::obj(vec![("status", "failed".into()), ("message", e.message.into())]));
                payload.set("suggestion", format!("{} The region records and selectors above are still usable.", e.suggestion).into());
                return Ok((payload, 1));
            }
        };
        let tail = if entity_id.is_some() { format!("; the selected region is labeled {}.", geom_base::py_str(&selected_index)) } else { ".".to_string() };
        payload.set("image", json::obj(vec![("status", "success".into()), ("png", response_path(Path::new(&png)).into()), ("png_sha256", digest.into()),
            ("scope", "full_map".into()),
            ("note", format!("The image is the whole saved map {} with every region numbered by its index{}", geom_base::py_repr(&field(&listing, "map")), tail).into())]));
    }
    Ok((payload, 0))
}
