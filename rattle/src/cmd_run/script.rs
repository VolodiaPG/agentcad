//! Option values, runtime selection and the call to the script's Python process.
use crate::reply::Invocation;
use crate::{Fail, Step};
use base::json::{self, Json};
use changes_core::requests::RunRequest;
use changes_core::retention::Change;
use cli::Args;

/// `parse_export_formats`
pub fn export_formats(text: &str) -> Vec<String> {
    text.split(',').map(|f| f.trim()).filter(|f| !f.is_empty()).map(|f| f.to_string()).collect()
}

/// The options that a retry key pins.
pub fn semantic(args: &Args, label: &Option<String>, requirements: &Json) -> Json {
    let value = |name: &str| args.get(name).clone();
    json::obj(vec![("label", label.clone().into()), ("render", value("render")), ("export", value("export")), ("preview", value("preview")),
        ("auto_diff", value("auto_diff")), ("open_view", value("open_view")), ("params", value("params")), ("runtime", value("runtime")),
        ("validation_profile", value("validation_profile")), ("requirements", requirements.clone()),
        ("defer_checks", args.flag("defer_checks").into()), ("stage", args.flag("stage").into())])
}

/// `begin_run_change`: retains the attempt before the script runs, once.
pub fn begin_change(change: &mut Change, call: &Invocation, source: &[u8], name: &str, request: Option<&RunRequest>) -> versioning::Result<()> {
    if change.start_error.is_some() { return Ok(()); }
    let label = call.label.clone().unwrap_or("unlabeled".to_string());
    let mut model = call.model.clone();
    model.set("runtime", call.runtime.clone().into());
    if change.begin("run", &label, source, name, &model, None)? {
        if let (Some(request), Some(attempt)) = (request, &change.attempt) { request.bind_attempt(attempt)?; }
        if let Ok(home) = viewer::live::Home::for_layout(&call.layout) { let _ = change_geometry::enable(&home, &call.layout.build_root); }
    }
    Ok(())
}

/// Whether the text alone settles the runtime: no other library's name is in it, so there is nothing to parse.
pub fn needs_detection(source: &str, over: Option<&str>, project: Option<&str>) -> bool {
    let chosen = over.or(project);
    if chosen == Some("cadquery") || !source.is_ascii() { return true; }
    if over.is_some() { return false; }
    let bytes = source.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    source.contains("cadquery") || bytes.windows(2).enumerate().any(|(i, w)| w == b"cq" && (i == 0 || !word(bytes[i - 1])) && bytes.get(i + 2).map(|b| !word(*b)).unwrap_or(true))
}

/// One request to the script's process.
pub fn ask(request: Json, use_daemon: bool) -> Step<worker::Answer> {
    let answer = worker::run(request, use_daemon).map_err(Fail::Raise)?;
    if answer.warm && !answer.version.is_empty() && answer.version.as_str() != data::version().trim() {
        eprintln!("warning: daemon is running agentcad v{}; installed agentcad is v{}. Run `agentcad daemon restart` to refresh.",
            answer.version, data::version().trim());
    }
    Ok(answer)
}

/// `--params` pairs need an `=`, as `_parse_params` requires.
pub fn param_error(raw: &str) -> Option<String> {
    raw.split(',').map(|p| p.trim()).find(|p| !p.contains('=')).map(|p| format!("Invalid param format: '{}'. Expected key=value.", p))
}
