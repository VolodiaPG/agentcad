//! `format_response`: stored paths become usable from the caller's folder, in the printed response only.
use crate::Layout;
use base::json::Json;
use base::{paths, shlex};

const PATH_KEYS: [&str; 24] = ["path", "registered_path", "step", "script", "viewer", "viewer_glb", "preview", "png", "metadata", "json", "glb", "stl",
    "obj", "html", "overlay", "side_by_side", "overlay_png", "volume_glb", "volume_png", "source_copy", "image_root", "manifest", "report", "bundle"];

/// `^v\d+(?:_|[/\\])`, and a separator somewhere.
fn is_version_path(text: &str) -> bool {
    let rest = match text.strip_prefix("v") { Some(r) => r, None => return false };
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    digits > 0 && rest[digits..].starts_with(|c: char| c == '_' || c == '/' || c == '\\') && text.contains('/')
}

fn visit(value: Json, key: &str, inside: bool, layout: &Layout) -> Json {
    match value {
        Json::Obj(items) => {
            let deeper = key == "outputs" || key == "renders";
            Json::Obj(items.into_iter().map(|(k, v)| { let shown = visit(v, &k, deeper, layout); (k, shown) }).collect())
        }
        Json::Arr(items) => Json::Arr(items.into_iter().map(|v| visit(v, key, inside, layout)).collect()),
        Json::Str(s) => {
            if (inside || PATH_KEYS.iter().any(|k| *k == key)) && is_version_path(&s) {
                if let Ok(path) = layout.artifact_path(&s) { return Json::Str(layout.response_path(&path)); }
            }
            Json::Str(s)
        }
        other => other,
    }
}

fn recovery_commands(value: &mut Json, root: &str) {
    match value {
        Json::Obj(items) => for (k, v) in items.iter_mut() {
            let add = match v { Json::Str(s) if k.as_str() == "recovery_command" && !s.contains("--build-dir") => Some(format!("{} --build-dir {}", s, root)), _ => None };
            match add { Some(text) => *v = Json::Str(text), None => recovery_commands(v, root) }
        },
        Json::Arr(items) => for v in items.iter_mut() { recovery_commands(v, root); },
        _ => {}
    }
}

/// The `import` command has one more step in Python, `_format_import_presentation`, which its port has to add.
pub fn format(payload: Json, layout: &Layout) -> Json {
    let elsewhere = layout.configured() || paths::resolve(&paths::cwd()) != layout.project_root;
    let mut result = if elsewhere { visit(payload, "", false, layout) } else { payload };
    if layout.configured() {
        recovery_commands(&mut result, &shlex::quote(&paths::text(&layout.build_root)));
        if result.get("scaffold").and_then(|s| s.str()) == Some("edit.py") {
            result.set("scaffold", paths::text(&layout.project_root.join("edit.py")).into());
        }
    }
    result.update(layout.describe());
    result
}
