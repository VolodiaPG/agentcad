//! viewer.html (commands/view.py `_render_unified` and its callers).
use crate::proc::base64;
use crate::util::{self, str_of};
use base::json::{self, Json};
use base::{paths, pyfmt, sha256};
use project::{Fault, Layout};
use std::path::{Path, PathBuf};

const TEMPLATE: &str = include_str!("data/viewer.html");
const FAVICON: &str = include_str!("data/favicon_uri.txt");

/// What goes into one page. What is left empty or None is absent from it.
#[derive(Default)]
pub struct Page {
    pub glb_a: Option<PathBuf>,
    pub glb_b: Option<PathBuf>,
    pub label_a: Option<String>,
    pub label_b: Option<String>,
    /// Empty means "single-a".
    pub default_mode: String,
    pub preview_png: Option<PathBuf>,
    pub diff_side_png: Option<PathBuf>,
    pub diff_overlay_png: Option<PathBuf>,
    pub diff_volume_png: Option<PathBuf>,
    pub parts: Vec<Json>,
    /// Empty means "a".
    pub parts_model: String,
    pub part_changes: Option<Json>,
    pub groups: Vec<Json>,
    pub review: Option<Json>,
    pub part_review: Option<Json>,
    pub viewer_context: Option<Json>,
    pub viewer_config: Option<Json>,
    pub previous_parts: Vec<Json>,
}

fn data_uri(path: &Option<PathBuf>) -> Result<String, String> {
    let path = match path { Some(p) => p, None => return Ok(String::new()) };
    let data = std::fs::read(path).map_err(|e| util::os_error(&e, path))?;
    let mime = if paths::text(path).ends_with(".png") { "image/png" } else { "application/octet-stream" };
    Ok(format!("data:{};base64,{}", mime, base64(&data)))
}

fn keep(items: &[Json], fields: &[&str]) -> Json {
    Json::Arr(items.iter().map(|item| {
        Json::Obj(fields.iter().filter_map(|k| item.get(k).map(|v| (k.to_string(), v.clone()))).collect())
    }).collect())
}

fn safe(value: &Option<Json>) -> String {
    match value { Some(v) if v.truthy() => v.dumps().replace("</", "<\\/"), _ => "null".to_string() }
}

fn plain(value: &Option<Json>) -> String { match value { Some(v) if v.truthy() => v.dumps(), _ => "null".to_string() } }

fn label(given: &Option<String>, glb: &Option<PathBuf>) -> String {
    match given { Some(s) if !s.is_empty() => s.clone(), _ => glb.as_ref().map(|p| util::file_name(p)).unwrap_or_default() }
}

/// Python replaces one key after the other, so that a key inside an inserted label is replaced too. That is only
/// needed if a value holds "__"; otherwise one pass over the template gives the same page without copying the
/// embedded models once for every key.
fn fill(replacements: &[(&str, String)]) -> String {
    // The data URIs are base64, which has no "_".
    if replacements.iter().any(|(key, value)| !key.ends_with("_URL__") && value.contains("__")) {
        let mut html = TEMPLATE.to_string();
        for (key, value) in replacements { if html.contains(key) { html = html.replace(key, value); } }
        return html;
    }
    let mut html = String::with_capacity(TEMPLATE.len() + replacements.iter().map(|r| r.1.len()).sum::<usize>());
    let bytes = TEMPLATE.as_bytes();
    let mut done = 0;
    let mut at = 0;
    while at + 1 < bytes.len() {
        if bytes[at] == b'_' && bytes[at + 1] == b'_' {
            if let Some((key, value)) = replacements.iter().find(|(key, _)| bytes[at..].starts_with(key.as_bytes())) {
                html.push_str(&TEMPLATE[done..at]);
                html.push_str(value);
                at += key.len();
                done = at;
                continue;
            }
        }
        at += 1;
    }
    html.push_str(&TEMPLATE[done..]);
    html
}

pub fn render_unified(out: &Path, page: &Page) -> Result<(), String> {
    const PART: [&str; 6] = ["id", "id_source", "name", "color", "part_of", "connection"];
    let or = |text: &str, default: &str| if text.is_empty() { default.to_string() } else { text.to_string() };
    let replacements: Vec<(&str, String)> = vec![
        ("__FAVICON_URL__", FAVICON.to_string()),
        ("__MODEL_A_URL__", data_uri(&page.glb_a)?),
        ("__MODEL_B_URL__", data_uri(&page.glb_b)?),
        ("__LABEL_A__", label(&page.label_a, &page.glb_a)),
        ("__LABEL_B__", label(&page.label_b, &page.glb_b)),
        ("__PREVIEW_PNG_URL__", data_uri(&page.preview_png)?),
        ("__DIFF_SIDE_PNG_URL__", data_uri(&page.diff_side_png)?),
        ("__DIFF_OVERLAY_PNG_URL__", data_uri(&page.diff_overlay_png)?),
        ("__DIFF_VOLUME_PNG_URL__", data_uri(&page.diff_volume_png)?),
        ("__DEFAULT_MODE__", or(&page.default_mode, "single-a")),
        ("__PARTS_MODEL__", or(&page.parts_model, "a")),
        ("__PARTS_JSON__", keep(&page.parts, &PART).dumps()),
        ("__PART_CHANGES_JSON__", plain(&page.part_changes)),
        ("__GROUPS_JSON__", keep(&page.groups, &["id", "name", "color", "part_ids"]).dumps()),
        ("__REVIEW_JSON__", safe(&page.review)),
        ("__PART_REVIEW_JSON__", plain(&page.part_review)),
        ("__VIEWER_CONTEXT_JSON__", page.viewer_context.clone().filter(|c| c.truthy()).unwrap_or_else(|| json::obj(vec![])).dumps()),
        ("__VIEWER_CONFIG_JSON__", safe(&page.viewer_config)),
        ("__COMMENT_PARTS_JSON__", keep(&page.previous_parts, &PART).dumps()),
    ];
    let html = fill(&replacements);
    std::fs::write(out, html.as_bytes()).map_err(|e| util::os_error(&e, out))
}

/// project.py `derived_dir`: beside the first input, or inside a configured build root.
pub fn derived_dir(layout: &Layout, command: &str, inputs: &[PathBuf]) -> Result<PathBuf, Fault> {
    let first = util::resolve(&inputs[0]);
    if !layout.configured() { return Ok(PathBuf::from(util::pure(&paths::text(inputs[0].parent().unwrap_or(Path::new(".")))))); }
    if inputs.iter().all(|p| paths::is_relative_to(&util::resolve(p), &layout.build_root)) {
        return layout.artifact_path(&paths::text(first.parent().unwrap_or(Path::new("/"))));
    }
    let joined: Vec<String> = inputs.iter().map(|p| paths::text(&util::resolve(p))).collect();
    let digest = sha256::hex(joined.join("\0").as_bytes());
    let stem: String = util::stem(&first).chars().map(|c| if c.is_alphanumeric() || c == '_' || c == '.' || c == '-' { c } else { '_' }).take(64).collect();
    let result = layout.artifact_path(&format!("derived/{}/{}-{}", command, stem, &digest[..16]))?;
    if let Err(e) = std::fs::create_dir_all(&result) {
        return Err(Fault::new("build_root_unwritable", format!("Cannot create derived directory {}: {}", paths::text(&result), util::os_error(&e, &result)),
            "Choose a writable directory with --build-dir or fix its permissions.".to_string()));
    }
    Ok(result)
}

/// `_diff_name_parts`
pub fn diff_name_parts(a: &Path, b: &Path) -> (String, String) {
    let (x, y) = (util::stem(a), util::stem(b));
    if x != y { return (x, y); }
    let parent = |p: &Path| p.parent().map(|d| util::file_name(d)).unwrap_or_default();
    (format!("{}_{}", parent(a), x), format!("{}_{}", parent(b), y))
}

/// `_diff_display_labels`
pub fn diff_display_labels(a: &Path, b: &Path) -> (String, String) {
    let (x, y) = (util::file_name(a), util::file_name(b));
    if x != y { return (x, y); }
    let parent = |p: &Path| p.parent().map(|d| util::file_name(d)).unwrap_or_default();
    (format!("{}/{}", parent(a), x), format!("{}/{}", parent(b), y))
}

fn normalized(value: &Json) -> Json {
    match value {
        Json::Float(v) => Json::Float(pyfmt::round(*v, 6)),
        Json::Obj(items) => Json::Obj(items.iter().map(|(k, v)| (k.clone(), normalized(v))).collect()),
        Json::Arr(items) => Json::Arr(items.iter().map(|v| normalized(v)).collect()),
        other => other.clone(),
    }
}

/// Python's `==`: 1 equals 1.0, and objects ignore key order.
fn equal(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Obj(x), Json::Obj(y)) => x.len() == y.len() && x.iter().all(|(k, v)| b.get(k).map(|w| equal(v, w)).unwrap_or(false)),
        (Json::Arr(x), Json::Arr(y)) => x.len() == y.len() && x.iter().zip(y).all(|(v, w)| equal(v, w)),
        _ => match (a.num(), b.num()) { (Some(x), Some(y)) => x == y, _ => a == b },
    }
}

/// commands/run.py `_part_change_summary`: the stable-id part delta that viewer.html shows.
pub fn part_change_summary(previous: &[Json], current: &[Json], previous_label: &str) -> Json {
    fn by_id(parts: &[Json]) -> Vec<(String, Json)> {
        let mut out: Vec<(String, Json)> = Vec::new();
        for part in parts {
            if let Some(id) = part.some("id") {
                let key = str_of(id);
                match out.iter().position(|(k, _)| *k == key) { Some(i) => out[i].1 = part.clone(), None => out.push((key, part.clone())) }
            }
        }
        out.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        out
    }
    let before = by_id(previous);
    let after = by_id(current);
    let find = |list: &[(String, Json)], id: &str| list.iter().find(|(k, _)| k.as_str() == id).map(|(_, v)| v.clone());
    let named = |part: &Json| part.get("name").filter(|n| n.truthy()).cloned();
    let snapshot = |id: &str, part: &Json| {
        let mut out = json::obj(vec![("id", id.into())]);
        if let Some(name) = named(part) { out.set("name", name); }
        out
    };
    let added: Vec<Json> = after.iter().filter(|(id, _)| find(&before, id).is_none()).map(|(id, p)| snapshot(id, p)).collect();
    let removed: Vec<Json> = before.iter().filter(|(id, _)| find(&after, id).is_none()).map(|(id, p)| snapshot(id, p)).collect();
    let mut renamed = Vec::new();
    let mut changed = Vec::new();
    for (id, old) in &before {
        let new = match find(&after, id) { Some(p) => p, None => continue };
        let get = |part: &Json, key: &str| part.get(key).cloned().unwrap_or(Json::Null);
        let shown = |part: &Json| named(part).unwrap_or(Json::from(id.as_str()));
        if !equal(&get(old, "name"), &get(&new, "name")) {
            renamed.push(json::obj(vec![("id", id.as_str().into()), ("from", shown(old)), ("to", shown(&new))]));
        }
        let mut fields = Vec::new();
        if !equal(&normalized(&get(old, "metrics")), &normalized(&get(&new, "metrics"))) { fields.push("geometry"); }
        if !equal(&get(old, "part_of"), &get(&new, "part_of")) { fields.push("group"); }
        if !equal(&get(old, "color"), &get(&new, "color")) { fields.push("color"); }
        if !fields.is_empty() { changed.push(json::obj(vec![("id", id.as_str().into()), ("name", shown(&new)), ("fields", json::arr(fields))])); }
    }
    let counts = [(added.len(), "added"), (removed.len(), "removed"), (renamed.len(), "renamed"), (changed.len(), "changed")];
    let total: usize = counts.iter().map(|c| c.0).sum();
    let summary = if total == 0 { "No named part changes".to_string() }
        else { counts.iter().filter(|c| c.0 > 0).map(|c| format!("{} {}", c.0, c.1)).collect::<Vec<String>>().join(" \u{b7} ") };
    json::obj(vec![("against", previous_label.into()), ("summary", summary.into()), ("added", Json::Arr(added)),
        ("removed", Json::Arr(removed)), ("renamed", Json::Arr(renamed)), ("changed", Json::Arr(changed))])
}

/// `_render_diff`: the page of two models. `page` carries everything but the paths of the models and the file.
/// Returns (file, mode). `glb_a` must be resolved.
pub fn render_diff(glb_a: &Path, glb_b: &Path, overlay: bool, out_dir: Option<&Path>, mut page: Page) -> Result<(PathBuf, String), String> {
    let mode = if page.review.as_ref().map(|r| r.truthy()).unwrap_or(false) { "spec" } else if overlay { "overlay" } else { "side-by-side" };
    let (name_a, name_b) = diff_name_parts(glb_a, glb_b);
    let (default_a, default_b) = diff_display_labels(glb_a, glb_b);
    let label_a = page.label_a.clone().filter(|s| !s.is_empty()).unwrap_or(default_a);
    let label_b = page.label_b.clone().filter(|s| !s.is_empty()).unwrap_or(default_b);
    if page.part_changes.is_none() && (!page.previous_parts.is_empty() || !page.parts.is_empty()) {
        page.part_changes = Some(part_change_summary(&page.previous_parts, &page.parts, &label_a));
    }
    let folder = match out_dir { Some(d) => d.to_path_buf(), None => glb_a.parent().unwrap_or(Path::new("/")).to_path_buf() };
    let html = folder.join(format!("diff_{}_{}.html", name_a, name_b));
    page.glb_a = Some(glb_a.to_path_buf());
    page.glb_b = Some(glb_b.to_path_buf());
    page.label_a = Some(label_a);
    page.label_b = Some(label_b);
    page.default_mode = mode.to_string();
    page.parts_model = "b".to_string();
    render_unified(&html, &page)?;
    Ok((html, mode.to_string()))
}
