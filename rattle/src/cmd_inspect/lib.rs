//! `agentcad inspect` (commands/inspect_cmd.py).
mod tier0;
use base::json::{self, Json};
use base::{paths, shlex};
use cli::Args;
use inspection::artifacts::{self, Read};
use inspection::cache::Lease;
use inspection::report::{self, Session};
use inspection::{delivery, jobs, presentation, Delivery, Failure};
use project::{say, Ctx, Fault, Outcome, Stop};
use std::io::Write;
use std::path::{Path, PathBuf};

const DEFAULT_ID_LIMIT: i64 = 100;

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }
fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }

/// What happens to a response between the command and the terminal.
pub struct Out { policy: Option<Json>, source: String, argument: String, previous: Option<Json> }

impl Out {
    /// `_emit`: formats, fits the budgets, prints and logs the complete response.
    pub fn emit(&self, ctx: &mut Ctx, payload: Json, exit: i32) -> Outcome {
        let formatted = presentation::format_response(payload, &ctx.layout);
        let shown = match &self.policy {
            Some(policy) => {
                let wanted = Delivery { policy: policy.clone(), source: self.source.clone(), argument: self.argument.clone(), exit_code: exit };
                delivery::apply(formatted, &ctx.layout, &wanted, self.previous.as_ref())
            }
            None => formatted,
        };
        say(&shown.dumps());
        log(ctx, shown);
        if exit != 0 { return Err(Stop::Exit(exit)); }
        Ok(())
    }
}

/// `Ctx::log` for a response that differs from the printed one.
fn log(ctx: &mut Ctx, result: Json) {
    ctx.quiet = true;
    if !result.truthy() || std::env::var("AGENTCAD_NO_LOG").map(|v| !v.is_empty()).unwrap_or(false) { return; }
    let args = ctx.argv.get(1..).map(|a| a.to_vec()).unwrap_or_default();
    let line = json::obj(vec![("timestamp", base::clock::utc_iso().into()), ("command", ctx.command.as_str().into()),
        ("args", json::obj(vec![("argv", json::arr(args))])), ("result", result)]);
    let folder = ctx.layout.build_root.join(".agentcad");
    if std::fs::create_dir_all(&folder).is_err() { return; }
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).create(true).open(folder.join("session.jsonl")) {
        let _ = file.write_all(format!("{}\n", line.dumps()).as_bytes());
    }
}

fn usage_error(ctx: &mut Ctx, kind: &str, message: &str) -> Stop {
    say(&usage::raised(&cli::spec(), &ctx.argv, kind, message.to_string()).dumps());
    Stop::Exit(2)
}

fn fault_of(failure: &Failure) -> Fault {
    Fault::new(failure.reason.as_deref().unwrap_or(""), failure.message.clone(), String::new())
}

fn derived(ctx: &Ctx, file: &str) -> Result<String, Fault> {
    viewer::render::derived_dir(&ctx.layout, "inspect", &[PathBuf::from(geom_step::posix(file))]).map(|p| paths::text(&p))
}

/// `derived_dir(create=False)`
fn derived_without_creating(ctx: &Ctx, file: &str) -> Result<String, Fault> {
    let shown = geom_step::posix(file);
    let inside = paths::is_relative_to(&paths::resolve(Path::new(&shown)), &ctx.layout.build_root);
    if !ctx.layout.configured() || inside { return derived(ctx, file); }
    let first = paths::resolve(Path::new(&shown));
    let digest = geom_base::sha256(paths::text(&first).as_bytes());
    let name = geom_step::name(&paths::text(&first));
    let stem = match name.rfind('.') { Some(i) if i > 0 && i + 1 < name.len() => &name[..i], _ => name.as_str() };
    let stem: String = stem.chars().map(|c| if c.is_alphanumeric() || c == '_' || c == '.' || c == '-' { c } else { '_' }).take(64).collect();
    Ok(paths::text(&ctx.layout.artifact_path(&format!("derived/inspect/{}-{}", stem, &digest[..16]))?))
}

struct Given {
    file: String,
    entity_id: Option<String>,
    with_image: bool,
    isolate: bool,
    with_report: bool,
    no_images: bool,
    max_images: i64,
    text_budget: i64,
    background: bool,
    wait_timeout: Option<f64>,
    job_id: Option<String>,
    job_action: Option<String>,
    response_snapshot: Option<String>,
    artifact: Option<String>,
    artifact_offset: i64,
    artifact_bytes: i64,
    artifact_sha256: Option<String>,
    artifact_expires_at: Option<String>,
    with_ids: bool,
    with_summary: bool,
    id_limit: i64,
    no_limit: bool,
    validate_only: bool,
    validation_timeout: f64,
    validation_profile: String,
    with_cavity: bool,
}

fn given(args: &Args) -> Given {
    let owned = |name: &str| args.str(name).map(|s| s.to_string());
    let filled = |name: &str| args.str(name).filter(|s| !s.is_empty()).map(|s| s.to_string());
    Given {
        file: args.str("file").unwrap_or("").to_string(), entity_id: filled("entity_id"), with_image: args.flag("with_image"), isolate: args.flag("isolate"),
        with_report: args.flag("with_report"), no_images: args.flag("no_images"), max_images: args.int("max_images").unwrap_or(9),
        text_budget: args.int("text_budget").unwrap_or(2000), background: args.flag("background"), wait_timeout: args.num("wait_timeout"),
        job_id: filled("job_id"), job_action: filled("job_action"), response_snapshot: filled("response_snapshot"), artifact: owned("artifact"),
        artifact_offset: args.int("artifact_offset").unwrap_or(0), artifact_bytes: args.int("artifact_bytes").unwrap_or(3072),
        artifact_sha256: owned("artifact_sha256"), artifact_expires_at: owned("artifact_expires_at"), with_ids: args.flag("with_ids"),
        with_summary: args.flag("with_summary"), id_limit: args.int("id_limit").unwrap_or(DEFAULT_ID_LIMIT), no_limit: args.flag("no_limit"),
        validate_only: args.flag("validate_only"), validation_timeout: args.num("validation_timeout").unwrap_or(90.0),
        validation_profile: args.str("validation_profile").unwrap_or("deliverable").to_string(), with_cavity: args.flag("with_cavity"),
    }
}

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    if !inspection::limits::supported(&ctx.layout.project_root) { return Err(Stop::Defer); }
    let g = given(args);
    let (page_size, search_images) = (args.int("page_size").unwrap_or(10), args.int("search_images").unwrap_or(10));
    let query = args.str("query").map(|s| s.to_string());
    let snapshot = args.str("search_snapshot").map(|s| s.to_string());
    let cursor = args.str("cursor").map(|s| s.to_string());
    let search_id = args.str("search_id").map(|s| s.to_string());
    let searching = query.is_some() || snapshot.is_some() || cursor.is_some() || search_id.is_some() || page_size != 10 || search_images != 10;
    let search_artifact = g.artifact.as_deref().map(|a| a.starts_with("search_")).unwrap_or(false);
    if (searching || search_artifact) && !args.flag("experimental_geometry_search") {
        return Err(Fault::new("experimental_geometry_search_required", "Geometry search is experimental and requires per-call opt-in.".to_string(),
            "Repeat with --experimental-geometry-search (MCP: experimental_geometry_search=true).".to_string()).into());
    }
    if ctx.layout.configured() && ctx.layout.manifest_path().exists() { ctx.layout.read_manifest(false)?; }
    if g.with_image || g.with_report || query.is_some() { ctx.layout.preflight()?; }

    let full_response = args.flag("full_response");
    let budgets = json::obj(["context_window", "response_budget", "response_text_budget", "image_budget", "vision_profile"].iter().map(|k| (*k, args.get(k).clone())).collect());
    let mut policy = delivery::policy_values(&budgets).map_err(|why| Fault::new("invalid_delivery_budget", why,
        "Use agentcad docs editing for inspection budget controls.".to_string()))?;
    let conflict = "--full-response cannot be combined with caller delivery budgets.";
    let in_search = searching && g.artifact.is_none();
    if full_response && policy.is_some() { return Err(usage_error(ctx, "usage_error", conflict)); }
    let mut out = Out { policy: None, source: String::new(), argument: g.file.clone(), previous: None };
    if !in_search {
        if !g.with_report && policy.is_some() { return Err(usage_error(ctx, "usage_error", "Caller delivery budgets require --report.")); }
        if policy.is_none() && g.with_report && !full_response && g.response_snapshot.is_none() { policy = Some(json::obj(vec![])); }
        if policy.is_some() { out.source = paths::text(&paths::resolve(Path::new(&g.file))); }
        out.policy = policy;
    } else {
        let other = g.entity_id.is_some() || g.with_image || g.with_report || g.with_ids || g.with_summary || g.with_cavity || g.validate_only || g.isolate
            || g.background || g.wait_timeout.is_some() || g.job_id.is_some() || g.job_action.is_some() || g.response_snapshot.is_some()
            || g.artifact_offset != 0 || g.artifact_bytes != 3072 || args.str("artifact_sha256").map(|s| !s.is_empty()).unwrap_or(false)
            || args.str("artifact_expires_at").map(|s| !s.is_empty()).unwrap_or(false) || g.max_images != 9 || g.no_limit || g.id_limit != DEFAULT_ID_LIMIT;
        if other { return Err(usage_error(ctx, "usage_error", "Search cannot combine with ID/report/image/job/artifact/legacy controls; use --search-images or --no-images.")); }
        if g.validation_timeout != 90.0 || g.validation_profile.as_str() != "deliverable" {
            return Err(usage_error(ctx, "usage_error", "Search uses a saved baseline, not validation controls; omit --validation-timeout/--validation-profile."));
        }
        let asked = geom_search::Search { query, snapshot_id: snapshot, cursor, object_id: search_id, page_size,
            images: if g.no_images { 0 } else { search_images }, text_budget: g.text_budget, policy, full_response };
        return match geom_search::search(&ctx.layout, &g.file, &asked) {
            Ok(payload) => out.emit(ctx, payload, 0),
            Err(refused) => {
                let mut payload = json::obj(vec![("command", "inspect".into()), ("operation", "geometry_search".into()), ("status", "error".into())]);
                match refused.query {
                    Some(q) => {
                        let resolved = paths::text(&paths::resolve(Path::new(&g.file)));
                        payload.set("restart", geom_search::action(&ctx.layout, &resolved, vec![("query", q)]));
                        payload.set("restart_creates_new_evidence", true.into());
                    }
                    None => payload.set("restart_requires_original_query", true.into()),
                }
                payload.set("reason", refused.failure.reason.as_deref().unwrap_or("geometry_search_unavailable").into());
                payload.set("message", refused.failure.message.as_str().into());
                payload.set("experimental_geometry_search", json::obj(vec![("enabled", true.into()), ("status", "work_in_progress".into())]));
                payload.set("suggestion", "Use the original baseline/build root. Rerun the original --query with the geometry-search flag for new evidence; retained pages are never regenerated.".into());
                out.emit(ctx, payload, 1)
            }
        };
    }

    if g.artifact.is_none() && (g.artifact_offset != 0 || g.artifact_bytes != 3072 || g.artifact_sha256.is_some() || g.artifact_expires_at.is_some()) {
        return Err(usage_error(ctx, "usage_error", "--artifact-offset, --artifact-bytes, --artifact-sha256 and --artifact-expires-at require --artifact."));
    }
    if let Some(artifact) = g.artifact.clone() { return read_bytes(ctx, &out, &g, artifact); }
    if geom_manifest::regions::looks_like_region_map(&g.file) { return region_map(ctx, &out, &g); }
    if g.validate_only && (g.with_ids || g.with_summary || g.with_cavity) {
        return Err(usage_error(ctx, "usage_error", "--validate-only cannot be combined with --ids, --summary, or --cavity; remove --validate-only to request deep feature or cavity extraction."));
    }
    let targeted = g.entity_id.is_some() || g.with_image;
    if targeted && (g.with_ids || g.with_summary || g.validate_only || g.with_cavity) {
        return Err(usage_error(ctx, "usage_error", "--id/--image cannot be combined with --ids, --summary, --cavity, or --validate-only."));
    }
    if g.isolate && !(g.entity_id.is_some() && g.with_image) { return Err(usage_error(ctx, "usage_error", "--isolate requires --id and --image.")); }
    if g.with_report && (targeted || g.with_ids || g.with_summary || g.validate_only || g.isolate || g.with_cavity) {
        return Err(usage_error(ctx, "usage_error", "--report cannot be combined with --id, --image, --ids, --summary, --cavity, or --validate-only."));
    }
    if !g.with_report && (g.no_images || g.max_images != 9 || g.text_budget != 2000) {
        return Err(usage_error(ctx, "usage_error", "--no-images, --max-images and --text-budget require --report."));
    }
    if !g.with_report && (g.background || g.wait_timeout.is_some() || g.job_id.is_some() || g.job_action.is_some()) {
        return Err(usage_error(ctx, "usage_error", "Inspection job controls require --report."));
    }
    if g.wait_timeout.map(|t| !t.is_finite()).unwrap_or(false) {
        return Err(usage_error(ctx, "invalid_value", "Invalid value for --wait-timeout: Use a finite number of seconds."));
    }
    if g.job_action.is_some() && g.job_id.is_none() { return Err(usage_error(ctx, "usage_error", "--job-action requires --job.")); }
    if g.job_id.is_some() && (g.no_images || g.max_images != 9) {
        return Err(usage_error(ctx, "usage_error", "--job uses its saved image configuration; omit --no-images/--max-images."));
    }
    let waits = matches!(g.job_action.as_deref(), Some("status") | Some("wait") | Some("cancel"));
    if g.background && (waits || g.wait_timeout.is_some()) {
        return Err(usage_error(ctx, "usage_error", "--background cannot be combined with a wait deadline or status/wait/cancel action."));
    }
    let action = if g.job_id.is_some() && g.job_action.is_none() { Some("wait".to_string()) } else { g.job_action.clone() };
    if g.background && action.as_deref() == Some("wait") { return Err(usage_error(ctx, "usage_error", "Use --job-action resume with --background to start a saved job.")); }
    if let Some(id) = g.response_snapshot.clone() {
        if !g.with_report || g.job_id.is_some() || g.background || g.wait_timeout.is_some() || g.no_images || g.max_images != 9 || g.text_budget != 2000 {
            return Err(usage_error(ctx, "usage_error", "--response-snapshot requires --report and uses saved content; omit job/report preparation controls. Use --response-text-budget for a new delivery limit."));
        }
        return recorded(ctx, out, &g, &id);
    }
    if g.with_report { return prepare_report(ctx, &out, &g, action); }
    if targeted { return one_target(ctx, &out, &g); }
    tier0::inspect_file(ctx, &out, &g.file, &tier0::Wanted {
        with_ids: g.with_ids, with_summary: g.with_summary, with_cavity: g.with_cavity,
        id_limit: if g.no_limit { None } else { Some(g.id_limit) }, validate_only: g.validate_only,
        timeout: if g.validation_timeout == 0.0 { None } else { Some(g.validation_timeout) }, profile: g.validation_profile.clone(),
    })
}

fn read_bytes(ctx: &mut Ctx, out: &Out, g: &Given, artifact: String) -> Outcome {
    if g.entity_id.is_some() || g.with_image || g.with_report || g.with_ids || g.with_summary || g.with_cavity || g.validate_only || g.isolate || g.background
        || g.wait_timeout.is_some() || g.job_id.is_some() || g.job_action.is_some() || g.response_snapshot.is_some() || g.no_images || g.max_images != 9
        || g.text_budget != 2000 || g.no_limit || g.id_limit != DEFAULT_ID_LIMIT {
        return Err(usage_error(ctx, "usage_error", "--artifact reads saved bytes; omit geometry, report, image and job controls."));
    }
    let read = Read { file: g.file.clone(), artifact, offset: g.artifact_offset, length: g.artifact_bytes,
        expected_sha256: g.artifact_sha256.clone(), expected_expires_at: g.artifact_expires_at.clone() };
    let answer = derived_without_creating(ctx, &g.file).map_err(Failure::from).and_then(|root| {
        artifacts::check_request(&read)?;
        if read.artifact.starts_with("search_") { geom_search::read_artifact(&ctx.layout, &read) } else { artifacts::read_artifact(&ctx.layout, &read, &root) }
    });
    match answer {
        Ok(payload) => out.emit(ctx, payload, 0),
        Err(e) => {
            if e.kind.as_str() == "ProjectError" { return Err(fault_of(&e).into()); }
            out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "error".into()),
                ("reason", e.reason.as_deref().unwrap_or("inspection_artifact_unavailable").into()), ("message", e.message.into()),
                ("suggestion", "Use the original baseline/build root and exact reference. Request a fresh report or image for new evidence; old artifact bytes are never regenerated by retrieval.".into())]), 1)
        }
    }
}

fn region_map(ctx: &mut Ctx, out: &Out, g: &Given) -> Outcome {
    let flags = [("--isolate", g.isolate), ("--report", g.with_report), ("--ids", g.with_ids), ("--summary", g.with_summary), ("--cavity", g.with_cavity),
        ("--validate-only", g.validate_only), ("--no-images", g.no_images), ("--background", g.background), ("--job", g.job_id.is_some()),
        ("--response-snapshot", g.response_snapshot.is_some())];
    let used: Vec<&str> = flags.iter().filter(|f| f.1).map(|f| f.0).collect();
    if !used.is_empty() {
        return Err(usage_error(ctx, "usage_error", &format!("{} do not apply to a region map; use --id, --image, --limit or --no-limit.", used.join(", "))));
    }
    let limit = if g.id_limit == DEFAULT_ID_LIMIT { geom_manifest::regions::DEFAULT_LIMIT } else { g.id_limit };
    let layout = ctx.layout.clone();
    let build = paths::text(&layout.build_root);
    let show = |p: &Path| layout.response_path(p);
    match geom_manifest::regions::inspect_payload(&g.file, g.entity_id.as_deref(), g.with_image, limit, g.no_limit, &show,
        if layout.configured() { Some(build.as_str()) } else { None }) {
        Ok((payload, exit)) => out.emit(ctx, payload, exit),
        Err(e) => out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "error".into()), ("reason", e.reason.into()),
            ("message", e.message.into()), ("suggestion", e.suggestion.into())]), 1),
    }
}

fn recorded(ctx: &mut Ctx, mut out: Out, g: &Given, id: &str) -> Outcome {
    match delivery::read_snapshot(id, &g.file, &ctx.layout) {
        Ok((payload, exit, reference)) => {
            out.previous = Some(reference);
            out.emit(ctx, payload, exit)
        }
        Err(e) => {
            if e.kind.as_str() == "ProjectError" { return Err(fault_of(&e).into()); }
            let baseline = paths::resolve(Path::new(&g.file));
            let mode = if baseline.with_file_name(geom_manifest::MANIFEST_NAME).is_file() { "--report" } else { "--validate-only" };
            let action = shlex::join(&["agentcad", "inspect", &paths::text(&baseline), mode, "--build-dir", &paths::text(&ctx.layout.build_root)]
                .iter().map(|s| s.to_string()).collect::<Vec<String>>());
            out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "error".into()),
                ("reason", e.reason.as_deref().unwrap_or("response_snapshot_unavailable").into()), ("message", e.message.into()),
                ("suggestion", "Request fresh inspection evidence, or restore the original snapshot from backup. A fresh report does not recover the historical response.".into()),
                ("next_actions", json::arr(vec![action]))]), 1)
        }
    }
}

fn prepare_report(ctx: &mut Ctx, out: &Out, g: &Given, action: Option<String>) -> Outcome {
    let controlled = g.background || g.wait_timeout.is_some() || g.job_id.is_some();
    let layout = ctx.layout.clone();
    let attempt = || -> Result<(Json, i32), Failure> {
        let root = derived(ctx, &g.file)?;
        if !controlled {
            let mut cache = Lease::open(&layout, Some(&root), &[])?;
            let options = report::Options { step: g.file.clone(), output_root: root.clone(), images: !g.no_images, max_images: g.max_images,
                text_budget: g.text_budget, meta: None, layout: &layout, relative: true, response_extra: layout.describe() };
            return Ok((report::inspection_report(&options, &mut cache, &mut |_, _, _, _| Ok(()))?.0, 0));
        }
        let request = inspection::Request { step: PathBuf::from(&g.file), output_root: PathBuf::from(&root), layout: &layout, images: !g.no_images,
            max_images: g.max_images, text_budget: g.text_budget, meta: None, background: g.background, wait_timeout: g.wait_timeout,
            job_id: g.job_id.clone(), action: action.clone(), response_extra: layout.describe() };
        let done = jobs::request_report(&request, &mut |_| {})?;
        let status = text(&done.job, "status").to_string();
        let mut payload = json::obj(vec![("command", "inspect".into()), ("status", if status == "complete" { "success" } else { status.as_str() }.into()),
            ("inspection_job", done.job.clone()), ("wait_expired", done.expired.into())]);
        if let Some(result) = done.result { payload.set("inspection", result.0); }
        let observed = !matches!(action.as_deref(), Some("status") | Some("cancel"));
        let failed = ["failed", "stopped", "canceled", "resource_limit"].iter().any(|s| *s == status.as_str());
        Ok((payload, if observed && failed { 1 } else { 0 }))
    };
    match attempt() {
        Ok((payload, exit)) => out.emit(ctx, payload, exit),
        Err(e) => {
            let command = shlex::join(&["agentcad", "inspect", &paths::text(&paths::resolve(Path::new(&g.file))), "--report", "--build-dir", &paths::text(&layout.build_root)]
                .iter().map(|s| s.to_string()).collect::<Vec<String>>());
            out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "error".into()), ("message", e.message.as_str().into()),
                ("reason", e.reason.as_deref().unwrap_or("report_unavailable").into()), ("next_actions", json::arr(vec![command])),
                ("error_kind", if e.kind.as_str() == "ReportBudgetError" { "report_budget_too_small" } else { "report_unavailable" }.into())]), 1)
        }
    }
}

fn one_target(ctx: &mut Ctx, out: &Out, g: &Given) -> Outcome {
    let file = geom_step::posix(&g.file);
    let entity = g.entity_id.as_deref();
    let read = geom_manifest::read_manifest(Path::new(&file)).and_then(|saved| {
        let selected = match entity { Some(id) => geom_manifest::record(&saved, id)?, None => Json::Null };
        Ok((saved, selected))
    });
    let (saved, selected) = match read {
        Ok(found) => found,
        Err(why) => return out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "error".into()), ("message", why.into())]), 1),
    };
    let layout = ctx.layout.clone();
    let recorded = viewer::canonical::resolve_recorded_version_assets(&layout, &g.file);
    let source = layout.response_path(Path::new(&file));
    let build = shlex::quote(&paths::text(&layout.build_root));
    let quoted = shlex::quote(&g.file);
    let mut view = format!("agentcad view {}", quoted);
    if let Some(id) = entity { view.push_str(&format!(" --entity-id {}", shlex::quote(id))); }
    if layout.configured() { view.push_str(&format!(" --build-dir {}", build)); }
    let ids: Vec<String> = entity.map(|i| vec![i.to_string()]).unwrap_or_default();
    let (version, label) = match &recorded { Some(r) => (r.version.clone(), r.label.clone()), None => (Json::Null, Json::Null) };
    let kind = text(&selected, "kind").to_string();
    let selector = match entity {
        Some(id) if (kind == "face" || kind == "edge") && geom_base::list(&selected, "occurrence_ids").len() <= 1 =>
            json::obj(vec![("backend", "build123d".into()), ("call", format!("geometry.pick_{}('{}')", kind, id).into())]),
        _ => Json::Null,
    };
    let mut arguments = json::obj(vec![("file", source.as_str().into()), ("cwd", paths::text(&layout.project_root).into())]);
    if let Some(id) = entity { arguments.set("config", json::obj(vec![("handoff", json::obj(vec![("selected_entity_ids", json::arr(vec![id]))]))])); }
    if layout.configured() { arguments.set("build_dir", paths::text(&layout.build_root).into()); }
    let summary = geom_manifest::summary(&file, &saved);
    let mut image_action = format!("agentcad inspect {}", quoted);
    if let Some(id) = entity { image_action.push_str(&format!(" --id {}", id)); }
    image_action.push_str(" --image");
    if layout.configured() { image_action.push_str(&format!(" --build-dir {}", build)); }
    let mut actions = vec![image_action.clone(), "agentcad docs editing \u{2014} load this baseline with load_geometry; part/occurrence records link to their members".to_string()];
    let mut payload = json::obj(vec![("command", "inspect".into()), ("status", "success".into()), ("geometry_manifest", summary.clone()),
        ("entity", selected), ("selector", selector),
        ("context", viewer::canonical::viewer_handoff_context(&layout, &version, None, &label, Some(&source), &ids)),
        ("viewer_handoff", json::obj(vec![("command", view.into()), ("mcp", json::obj(vec![("tool", "view".into()), ("arguments", arguments)]))])),
        ("next_actions", json::arr(actions.clone()))]);
    if !g.with_image { return out.emit(ctx, payload, 0); }
    let rendered = derived(ctx, &file).map_err(Failure::from).and_then(|root| {
        let mut cache = Lease::open(&layout, Some(&root), &[])?;
        let mut session = Session::default();
        inspection::image::geometry_image(&file, &root, entity, g.isolate, &mut session, &mut cache)
    });
    match rendered {
        Ok(mut image) => {
            for key in ["png", "metadata"] { let shown = layout.response_path(Path::new(text(&image, key))); image.set(key, shown.into()); }
            let mut answer = json::obj(vec![("status", "success".into())]);
            answer.update(image);
            payload.set("image", answer);
            let sample = summary.get("sample_ids").map(|s| field(s, "face")).unwrap_or(Json::Null);
            if entity.is_some() && !g.isolate { actions[0] = format!("{} --isolate", image_action); }
            else if entity.is_none() && sample.truthy() { actions[0] = format!("agentcad inspect {} --id {} --image", quoted, geom_base::py_str(&sample)); }
            payload.set("next_actions", json::arr(actions));
            out.emit(ctx, payload, 0)
        }
        Err(e) => {
            payload.set("status", "error".into());
            payload.set("error_kind", "image_unavailable".into());
            if let Some(reason) = &e.reason { payload.set("reason", reason.as_str().into()); }
            payload.set("image", json::obj(vec![("status", "failed".into()), ("message", e.message.as_str().into())]));
            let first = format!("{}{}", image_action, if g.isolate { " --isolate" } else { "" });
            let second = match entity { Some(id) => format!("agentcad inspect {} --id {}", quoted, id), None => format!("agentcad inspect {} --ids", quoted) };
            payload.set("next_actions", json::arr(vec![first, second]));
            payload.set("suggestion", if e.reason.as_deref() == Some("inspection_cache_resource_limit") {
                "Increase inspection.cache.max_bytes in agentcad.toml and retry the same image request. The geometry record is available without --image."
            } else {
                "Resolve the reported image error and retry, or inspect the record without --image. Headless Linux PNG rendering requires X11/GLX, for example xvfb-run -a."
            }.into());
            out.emit(ctx, payload, 1)
        }
    }
}
