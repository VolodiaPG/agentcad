//! What every response of `run` has (`_run_contract_payload`, `_run_retry_command` and the CLI's finishing steps).
use crate::text;
use base::json::{self, Json};
use base::{paths, shlex};
use changes_core::retention::Change;
use changes_core::requests::RunRequest;
use changes_core::{experimental, intent};
use cli::Args;
use project::Layout;

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

/// What the invocation was, and what is known about it so far.
#[derive(Clone)]
pub struct Invocation {
    pub layout: Layout,
    pub argv: Vec<String>,
    pub script: String,
    pub label: Option<String>,
    pub legacy_output: bool,
    pub runtime: Option<String>,
    pub runtime_source: Option<String>,
    pub script_output: String,
    pub stage: bool,
    pub experimental: bool,
    pub dry_run: bool,
    pub warm: bool,
    /// The command of a failed run without a STEP: this invocation with a label.
    pub recovery: String,
    /// The script as read, once it is, with its file name.
    pub source: Option<(Vec<u8>, String)>,
    /// What a retained attempt records about the model.
    pub model: Json,
}

/// `_run_retry_command`: the invocation again, with inputs replaced or left out.
pub fn retry_command(call: &Invocation, args: &Args, script: Option<&str>, omit: &[&str], overrides: &[(&str, Option<String>)]) -> String {
    let value = |name: &str| -> Json {
        match overrides.iter().find(|o| o.0 == name) { Some((_, v)) => v.clone().into(), None => args.get(name).clone() }
    };
    let mut script = script.map(|s| s.to_string()).unwrap_or_else(|| value("script").str().unwrap_or("").to_string());
    if script.starts_with('-') { script = format!("./{}", script); }
    let mut argv = vec!["agentcad".to_string(), "run".to_string(), script];
    let label = { let l = value("label"); if l.truthy() { l } else { value("legacy_output") } };
    let off = |name: &str| value(name).bool() == Some(false);
    let text_of = |v: Json| -> Option<String> { v.str().map(|s| s.to_string()) };
    let flag = |b: bool| -> Option<Option<String>> { if b { Some(None) } else { None } };
    let given = |v: Json| -> Option<Option<String>> { text_of(v).map(Some) };
    let profile = value("validation_profile");
    let options: Vec<(&str, Option<Option<String>>)> = vec![
        ("--label", given(label)), ("--render", given(value("render"))), ("--export", given(value("export"))),
        ("--no-preview", flag(off("preview"))), ("--no-diff", flag(off("auto_diff"))), ("--no-view", flag(off("open_view"))),
        ("--params", given(value("params"))), ("--checks", given(value("checks_file"))),
        ("--defer-checks", flag(value("defer_checks").truthy())), ("--stage", flag(value("stage").truthy())),
        ("--idempotency-key", if args.given("idempotency_key") { None } else { given(value("idempotency_key")) }),
        ("--dry-run", flag(value("dry_run").truthy())), ("--runtime", given(value("runtime"))),
        ("--validation-profile", if profile.str() == Some("deliverable") { None } else { given(profile) }),
        ("--no-daemon", flag(value("no_daemon").truthy())), ("--experimental-changes", flag(value("experimental_changes").truthy())),
    ];
    let build_dir = paths::text(&call.layout.build_root);
    let mut all = options;
    if call.layout.configured() { all.push(("--build-dir", Some(Some(build_dir)))); }
    for (option, given) in all {
        if omit.iter().any(|o| *o == option) { continue; }
        match given {
            None => {}
            Some(None) => argv.push(option.to_string()),
            Some(Some(v)) => if v.starts_with('-') { argv.push(format!("{}={}", option, v)); } else { argv.push(option.to_string()); argv.push(v); },
        }
    }
    shlex::join(&argv)
}

/// `_run_contract_payload`.
pub fn contract(mut payload: Json, call: &Invocation) -> Json {
    if at(&payload, "validation").is_obj() && payload.get("delivery_readiness").is_none() {
        let readiness = geom_build::delivery_readiness(at(&payload, "validation"), None);
        payload.set("delivery_readiness", readiness);
    }
    let readiness = at(&payload, "delivery_readiness").clone();
    let success = at(&payload, "status").str() == Some("success");
    if readiness.truthy() && success {
        let checks = at(&payload, "intent_validation");
        let message = if checks.truthy() && at(checks, "status").str() != Some("pass") { intent::intent_message(checks) }
            else { geom_build::readiness_message(&readiness) };
        payload.set("message", message.into());
    }
    if let Some(r) = &call.runtime { if payload.get("runtime").is_none() { payload.set("runtime", r.as_str().into()); } }
    if let Some(r) = &call.runtime_source { if payload.get("runtime_source").is_none() { payload.set("runtime_source", r.as_str().into()); } }
    if payload.get("label").is_none() { payload.set("label", call.label.clone().into()); }
    if !call.script_output.is_empty() && payload.get("script_output").is_none() { payload.set("script_output", call.script_output.as_str().into()); }

    let mut outputs = if at(&payload, "outputs").is_obj() { at(&payload, "outputs").clone() } else { Json::Obj(Vec::new()) };
    if outputs.get("step").is_none() { outputs.set("step", Json::Null); }
    let step = at(&outputs, "step").clone();
    payload.set("outputs", outputs);
    payload.set("artifact_created", (!step.is_null()).into());
    if readiness.truthy() && success && step.truthy() {
        let mut actions = at(&payload, "next_actions").items().to_vec();
        let intent_status = at(at(&payload, "intent_validation"), "status").str();
        let action = if at(&readiness, "ready").truthy() {
            "agentcad docs check-spec \u{2014} verify task requirements before delivery".to_string()
        } else if !matches!(intent_status, None | Some("pass") | Some("unchecked")) {
            "agentcad docs check-spec \u{2014} repair unmet requirements and recheck the same specification before delivery".to_string()
        } else {
            let path = step.str().and_then(|s| call.layout.artifact_path(s).ok()).map(|p| call.layout.response_path(&p)).unwrap_or_default();
            format!("agentcad measure {} --no-daemon \u{2014} inspect full geometry validation before delivery; keep intentional surfaces intermediate", shlex::quote(&path))
        };
        if !actions.iter().any(|a| a.str() == Some(action.as_str())) { actions.push(action.into()); }
        payload.set("next_actions", Json::Arr(actions));
    }

    if at(&payload, "artifact_created").bool() == Some(false)
        && matches!(at(&payload, "status").str(), Some("validation_error") | Some("failed") | Some("invalid_geometry"))
        && !call.script.is_empty() {
        let recovery = call.recovery.clone();
        let existing = at(&payload, "message").str().unwrap_or("").to_string();
        let inherited = at(at(&payload, "validation"), "inherited_from_input");
        let (message, actions) = if inherited.is_obj() && at(inherited, "path").truthy() {
            let input = at(inherited, "path").str().unwrap_or("").to_string();
            (format!("No STEP was created. The loaded input {} already fails validation; repair or replace it, then rerun the command.", input),
                vec![format!("agentcad inspect {} --ids", shlex::quote(&input)), recovery])
        } else {
            (format!("No STEP was created. Fix {} and rerun the command.", call.script), vec![recovery])
        };
        let message = if existing.is_empty() { message } else { format!("{} {}", existing, message) };
        payload.set("message", message.into());
        if payload.get("next_actions").is_none() { payload.set("next_actions", json::arr(actions)); }
    }
    if call.legacy_output { payload.set("deprecation", text::OUTPUT_DEPRECATION.into()); }
    payload
}

/// The finishing steps of `cli.py` and `format_response`: the retained change, the opt-in's decoration, the saved
/// reply of a retry key, the paths, and `via`.
pub fn finish(mut payload: Json, call: &Invocation, change: Option<&mut Change>, request: Option<&RunRequest>, open_view: bool) -> Json {
    if let Some(change) = change {
        // A response without an attempt yet gets one, so that the failure is retained too.
        if let Some((source, name)) = &call.source { let _ = crate::script::begin_change(change, call, source, name, request); }
        payload = change.attach(payload);

        if let Some(attempt) = &change.attempt { payload = change_geometry::finish_response(&call.layout, &attempt.store.root, &attempt.revision_id, open_view, payload); }
    }
    if call.experimental { payload = experimental::present(payload); }
    if let Some(request) = request { payload = request.finish_response(payload); }
    let mut shown = project::respond::format(payload, &call.layout);
    if call.warm { shown.set("via", "daemon".into()); }
    shown
}
