//! `format_response` with `_format_import_presentation` (project.py), which `project::respond` leaves out.
use crate::report::{compact_report, estimated_tokens};
use base::json::{self, Json};
use base::{paths, shlex};
use project::Layout;

fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }

pub fn format_response(payload: Json, layout: &Layout) -> Json {
    let step = if text(&payload, "command") == "import" && (layout.configured() || paths::resolve(&paths::cwd()) != layout.project_root) {
        Some(payload.get("outputs").and_then(|o| o.get("step")).and_then(|s| s.str()).map(|s| s.to_string()))
    } else { None };
    let mut result = project::respond::format(payload, layout);
    if let Some(step) = step { import_presentation(&mut result, step.as_deref(), layout); }
    result
}

/// `os.path.relpath`
fn relative(path: &str, from: &str) -> String {
    let a: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let b: Vec<&str> = from.split('/').filter(|p| !p.is_empty()).collect();
    let same = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<&str> = vec![".."; b.len() - same];
    parts.extend_from_slice(&a[same..]);
    if parts.is_empty() { ".".to_string() } else { parts.join("/") }
}

/// Relocates generated actions, then accounts for the final inline report.
pub fn import_presentation(result: &mut Json, original_step: Option<&str>, layout: &Layout) {
    let original = original_step.filter(|s| !s.is_empty());
    if let Some(original) = original {
        let step = match layout.artifact_path(original) { Ok(p) => paths::text(&p), Err(_) => return };
        let root_option = format!(" --build-dir {}", shlex::quote(&paths::text(&layout.build_root)));
        let report_step = relative(&step, &paths::text(&paths::resolve(&paths::cwd())));
        let relocate = |action: &str, target: &str| -> String {
            for verb in ["inspect", "measure", "view"] {
                for previous in [original.to_string(), geom_step::posix(original), step.clone()] {
                    let prefix = format!("agentcad {} {}", verb, shlex::quote(&previous));
                    let suffix = match action.strip_prefix(prefix.as_str()) { Some(s) if s.is_empty() || s.starts_with(' ') => s, _ => continue };
                    let root = if layout.configured() && !suffix.contains(&root_option) { root_option.as_str() } else { "" };
                    return format!("agentcad {} {}{}{}", verb, shlex::quote(target), root, suffix);
                }
            }
            action.to_string()
        };
        for name in ["lookup_example", "image_example"] {
            if let Some(geometry) = result.get_mut("geometry_manifest") {
                if let Some(value) = geometry.get(name).and_then(|v| v.str()).map(|v| relocate(v, &step)) { geometry.set(name, value.into()); }
            }
        }
        let map = |container: &mut Json, target: &str| {
            if let Some(Json::Arr(actions)) = container.get_mut("next_actions") {
                for action in actions.iter_mut() { if let Json::Str(s) = action { *s = relocate(s, target); } }
            }
        };
        map(result, &step);
        if let Some(inner) = result.get_mut("inspection") { map(inner, &report_step); }
    }
    let report = match result.get("inspection") {
        Some(r) if r.get("budget").map(|b| text(b, "scope") == "inspection_report").unwrap_or(false) => r.clone(),
        _ => return,
    };
    match compact_report(&report) {
        Ok(compact) => result.set("inspection", compact),
        Err(error) => omit_import_report(result, &report, original_step.unwrap_or(""), layout, &error.message),
    }
}

/// Keeps committed CAD success when caller-specific report additions overflow.
fn omit_import_report(result: &mut Json, report: &Json, original_step: &str, layout: &Layout, error: &str) {
    result.remove("inspection");
    let budget = report.get("budget").map(|b| geom_base::int(b, "text_tokens")).unwrap_or(0);
    let mut described = report.clone();
    described.update(layout.describe());
    let recovery = 2000.max(budget * 2).max(estimated_tokens(&described) * 2 + 256);
    let step = layout.artifact_path(original_step).map(|p| paths::text(&p)).unwrap_or_default();
    let command = shlex::join(&["agentcad", "inspect", &step, "--report", "--no-images", "--text-budget", &recovery.to_string(), "--build-dir",
        &paths::text(&layout.build_root)].iter().map(|s| s.to_string()).collect::<Vec<String>>());
    result.set("inspection_delivery", json::obj(vec![("status", "omitted".into()), ("reason", "text_budget_too_small".into()),
        ("text_tokens", budget.into()), ("message", error.into()), ("next_actions", json::arr(vec![command]))]));
}
