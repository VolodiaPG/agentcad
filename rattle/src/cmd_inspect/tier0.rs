//! The file classes of `inspect` and the topology report of STEP and BREP files.
use crate::Out;
use base::json::{self, Json};
use base::{paths, pyfmt, shlex};
use geom_base::Shape;
use geom_step::detect;
use project::{Ctx, Outcome, Stop};
use std::path::{Path, PathBuf};
use std::time::Instant;

const LARGE_FILE_PROGRESS_BYTES: i64 = 5_000_000;
const PHASES: [&str; 4] = ["native_load", "structural_validation", "topology_extraction", "feature_extraction"];

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }
fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }

pub struct Wanted {
    pub with_ids: bool,
    pub with_summary: bool,
    pub with_cavity: bool,
    pub id_limit: Option<i64>,
    pub validate_only: bool,
    pub timeout: Option<f64>,
    pub profile: String,
}

pub fn inspect_file(ctx: &mut Ctx, out: &Out, file: &str, wanted: &Wanted) -> Outcome {
    let detection = detect::detect(file);
    let category = text(&detection, "category").to_string();
    let format = field(&detection, "format");
    let extension = field(&detection, "extension");
    let size = field(&detection, "size_bytes");
    let plain = |status: &str, message: String, suggestion: &str| json::obj(vec![("command", "inspect".into()), ("status", status.into()),
        ("format_detected", format.clone()), ("extension", extension.clone()), ("size_bytes", size.clone()), ("message", message.into()), ("suggestion", suggestion.into())]);
    match category.as_str() {
        "missing" => out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "error".into()), ("format_detected", Json::Null),
            ("message", format!("File '{}' not found.", file).into()),
            ("suggestion", "Check the path \u{2014} the file does not exist at this location. If you expected it from a download, verify the source returned the file.".into())]), 1),
        "not_a_file" => {
            let reason = detection.get("reason").map(geom_base::py_str).unwrap_or("not_a_regular_file".to_string());
            out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "error".into()), ("format_detected", Json::Null),
                ("message", format!("Path '{}' is not a regular file ({}).", file, reason).into()), ("suggestion", "Pass a path to a real CAD file.".into())]), 1)
        }
        "empty" => out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "empty".into()), ("format_detected", format.clone()),
            ("extension", extension.clone()), ("size_bytes", Json::Int(0)), ("message", format!("File '{}' is empty.", file).into()),
            ("suggestion", "Re-export from your CAD tool; the file may be a failed write.".into())]), 1),
        "malformed" => {
            let expected = detection.some("expected_format").filter(|v| v.truthy()).or_else(|| detection.some("extension").filter(|v| v.truthy()))
                .map(geom_base::py_str).unwrap_or("CAD".to_string()).to_uppercase();
            let actual = format.str().unwrap_or("");
            let name = geom_step::name(file);
            let reason = if actual == "html" {
                format!("{} contains HTML instead of {} CAD, likely because a download saved an error page.", name, expected)
            } else {
                format!("{} claims to be {} CAD but its content looks like {}.", name, expected, if actual.is_empty() { "an unknown format" } else { actual })
            };
            malformed(ctx, out, &detection, &reason)
        }
        "unknown_format" => out.emit(ctx, plain("unknown_format", format!("agentcad doesn't recognize extension '{}'.", geom_base::py_str(&extension)),
            "Supported formats: .step .stp .brep (full edit), .stl (inspect-only). If this is a CAD file, re-export as STEP."), 0),
        "display_format" => out.emit(ctx, plain("display_format", format!("{} is an export/display format, not a source CAD format.", geom_base::py_str(&format).to_uppercase()),
            "Ask the original tool to export STEP \u{2014} that's the format agentcad edits."), 0),
        "tier2_recognized" => out.emit(ctx, plain("recognized_deferred", format!("Format '{}' is recognized but not in agentcad's v0 edit scope.", geom_base::py_str(&format)),
            "Convert to STEP (lossless for B-rep formats) or run `agentcad feedback` if support would unblock you."), 0),
        "tier1_mesh" => out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "limited".into()), ("format_detected", format.clone()),
            ("extension", extension.clone()), ("size_bytes", size.clone()), ("editable", false.into()),
            ("message", "STL is a triangle mesh \u{2014} agentcad's edit pipeline is B-rep. Faces and edges in a mesh are facets, not semantic features, so fillet, shell, and face-extrude don't apply.".into()),
            ("suggestion", "Recreate parametrically (run `agentcad docs patterns` for examples), or ask the original tool to export STEP.".into())]), 0),
        "tier0_brep" => {
            let shown = geom_step::posix(file);
            // `str(Path.absolute())`
            let absolute = if shown.starts_with('/') { shown } else if shown.as_str() == "." { paths::text(&paths::cwd()) } else { format!("{}/{}", paths::text(&paths::cwd()), shown) };
            brep(ctx, out, &absolute, &detection, wanted)
        }
        other => out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "error".into()), ("format_detected", Json::Null),
            ("message", format!("Unhandled file category '{}'.", other).into())]), 1),
    }
}

fn malformed(ctx: &mut Ctx, out: &Out, detection: &Json, reason: &str) -> Outcome {
    let mut action = "agentcad docs quickstart".to_string();
    for script in ["edit.py", "script.py"] {
        if Path::new(script).is_file() {
            let run = format!("agentcad run {} --label recovered", shlex::quote(script));
            action = if ctx.layout.manifest_path().is_file() { run } else { format!("agentcad init --name recovered && {}", run) };
            break;
        }
    }
    out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "malformed".into()), ("error_kind", "malformed_cad".into()),
        ("format_detected", field(detection, "format")), ("expected_format", field(detection, "expected_format")), ("extension", field(detection, "extension")),
        ("size_bytes", field(detection, "size_bytes")),
        ("message", format!("{} Do not create or repair STEP by writing or truncating text; use AgentCAD's CAD-kernel-backed run workflow or import a valid CAD export.", reason).into()),
        ("next_actions", json::arr(vec![action]))]), 1)
}

/// `_ValidationPhaseTracker`. The budget is checked when a phase ends.
struct Tracker { budget: Option<f64>, progress: bool, started: Instant, entries: Vec<(&'static str, Json)> }

enum Halt { Timeout, Failed(String) }
impl From<String> for Halt { fn from(why: String) -> Halt { Halt::Failed(why) } }

fn milliseconds(since: Instant) -> f64 { pyfmt::round(since.elapsed().as_secs_f64() * 1000.0, 3) }

impl Tracker {
    fn set(&mut self, phase: &str, entry: Json) { for e in self.entries.iter_mut() { if e.0 == phase { e.1 = entry; break; } } }
    fn json(&self) -> Json { json::obj(self.entries.iter().map(|e| (e.0, e.1.clone())).collect()) }
    fn skip(&mut self, phase: &str, message: &str) { self.set(phase, json::obj(vec![("status", "skipped".into()), ("message", message.into())])); }
    fn expired(&self) -> bool { self.budget.map(|b| self.started.elapsed().as_secs_f64() >= b).unwrap_or(false) }

    fn observe<T>(&mut self, phase: &str, work: impl FnOnce() -> Result<T, String>) -> Result<T, Halt> {
        let started = Instant::now();
        if self.progress { eprintln!("[agentcad] inspect phase: {}\u{2026}", phase.replace("_", " ")); }
        match work() {
            Err(why) => {
                self.set(phase, json::obj(vec![("status", "failed".into()), ("duration_ms", milliseconds(started).into()), ("message", format!("RuntimeError: {}", why).into())]));
                Err(Halt::Failed(why))
            }
            Ok(value) => {
                let duration = milliseconds(started);
                if self.expired() {
                    self.set(phase, json::obj(vec![("status", "timeout".into()), ("duration_ms", duration.into())]));
                    for name in PHASES {
                        if self.entries.iter().any(|e| e.0 == name && text(&e.1, "status") == "pending") { self.skip(name, &format!("Not reached after {} timed out.", phase)); }
                    }
                    return Err(Halt::Timeout);
                }
                self.set(phase, json::obj(vec![("status", "success".into()), ("duration_ms", duration.into())]));
                Ok(value)
            }
        }
    }
}

fn brep(ctx: &mut Ctx, out: &Out, file: &str, detection: &Json, wanted: &Wanted) -> Outcome {
    let mut tracker = Tracker { budget: wanted.timeout, progress: geom_base::int(detection, "size_bytes") >= LARGE_FILE_PROGRESS_BYTES,
        started: Instant::now(), entries: PHASES.iter().map(|p| (*p, json::obj(vec![("status", "pending".into())]))).collect() };
    match report(ctx, out, file, detection, wanted, &mut tracker) {
        Ok(done) => done,
        Err(Halt::Timeout) => timed_out(ctx, out, file, detection, wanted, &tracker),
        Err(Halt::Failed(why)) => Err(broken(ctx, why)),
    }
}

/// A failure that Python would show as a traceback.
fn broken(ctx: &mut Ctx, message: String) -> Stop {
    ctx.fail(json::obj(vec![("command", "inspect".into()), ("status", "error".into()), ("message", message.into())]))
}

fn timed_out(ctx: &mut Ctx, out: &Out, file: &str, detection: &Json, wanted: &Wanted, tracker: &Tracker) -> Outcome {
    let phase = tracker.entries.iter().find(|e| text(&e.1, "status") == "timeout").map(|e| e.0).unwrap_or("native_load");
    let budget = tracker.budget.unwrap_or(0.0);
    let retry = pyfmt::general((budget * 2.0).max(180.0));
    let quoted = shlex::quote(file);
    out.emit(ctx, json::obj(vec![("command", "inspect".into()), ("status", "validation_timeout".into()), ("error_kind", "validation_timeout".into()),
        ("file", file.into()), ("retryable", true.into()), ("timed_out_phase", phase.into()),
        ("elapsed_s", pyfmt::round(tracker.started.elapsed().as_secs_f64(), 6).into()), ("validation_budget_s", budget.into()),
        ("validation_mode", if wanted.validate_only { "structural_only" } else { "deep" }.into()), ("validation_phases", tracker.json()),
        ("format_detected", field(detection, "format")), ("extension", field(detection, "extension")), ("size_bytes", field(detection, "size_bytes")),
        ("message", format!("CAD validation exceeded its {}s budget during {}. The file was not classified as malformed.", pyfmt::general(budget), phase.replace("_", " ")).into()),
        ("next_actions", json::arr(vec![format!("agentcad inspect {} --validate-only --validation-timeout {}", quoted, retry),
            format!("agentcad inspect {} --validation-timeout {}", quoted, retry)]))]), 1)
}

/// The report itself. A file that the kernel can't read or check is answered as malformed.
fn report(ctx: &mut Ctx, out: &Out, file: &str, detection: &Json, wanted: &Wanted, tracker: &mut Tracker) -> Result<Outcome, Halt> {
    let format = detection.get("format").and_then(|f| f.str()).map(|s| s.to_string());
    let loaded = load(file, format.as_deref(), wanted, tracker);
    let (shape, mut payload) = match loaded {
        Ok(found) => found,
        Err(Halt::Timeout) => return Err(Halt::Timeout),
        Err(Halt::Failed(_)) => {
            let reason = format!("AgentCAD's CAD kernel could not read {} as {} CAD.", geom_step::name(file),
                geom_base::py_str(&field(detection, "format")).to_uppercase());
            return Ok(malformed(ctx, out, detection, &reason));
        }
    };
    let quoted = shlex::quote(file);
    let versioned = is_recorded_version_file(ctx, file);
    for key in ["format", "extension", "size_bytes"] { payload.set(if key == "format" { "format_detected" } else { key }, field(detection, key)); }
    payload.set("validation_mode", if wanted.validate_only { "structural_only" } else { "deep" }.into());
    payload.set("validation_budget_s", match tracker.budget { Some(b) if b != 0.0 => b.into(), _ => Json::Int(0) });
    payload.set("validation_phases", Json::Null);
    let budget = pyfmt::general(tracker.budget.unwrap_or(0.0));
    if wanted.validate_only {
        tracker.skip("feature_extraction", "Skipped by --validate-only.");
        payload.set("validation_phases", tracker.json());
        payload.set("next_actions", json::arr(vec![format!("agentcad inspect {} --validation-timeout {}", quoted, budget)]));
        payload.set("more_at", "agentcad docs inspect".into());
        return Ok(out.emit(ctx, payload, 0));
    }
    if versioned {
        payload.set("next_actions", json::arr(vec![format!("agentcad view {} \u{2014} open in a browser to inspect or share with humans", quoted),
            format!("agentcad measure {} \u{2014} get dimensions, edge lengths, and hole diameters", quoted)]));
        payload.set("more_at", "agentcad docs inspect".into());
    } else {
        payload.set("next_actions", json::arr(vec![format!("agentcad import {} \u{2014} adopt the existing CAD as a versioned baseline and create edit.py", quoted),
            format!("agentcad inspect {} --ids \u{2014} get feature IDs for targeted edits", quoted)]));
        payload.set("more_at", "agentcad docs editing".into());
    }
    if wanted.with_ids || wanted.with_summary {
        let features = tracker.observe("feature_extraction", || features(file, shape, wanted))?;
        payload.update(features);
        if versioned {
            payload.set("next_actions", json::arr(vec!["agentcad docs editing \u{2014} use the returned IDs with pick_face/pick_edge in the existing edit script"]));
        } else {
            payload.set("next_actions", json::arr(vec![format!("agentcad import {} \u{2014} adopt the existing CAD as a versioned baseline and create edit.py", quoted),
                "agentcad docs editing \u{2014} use the returned IDs with pick_face/pick_edge in edit.py".to_string()]));
        }
        payload.set("more_at", "agentcad docs editing".into());
        let saved = field(&payload, "geometry_manifest");
        if saved.get("manifest_id").map(|m| m.truthy()).unwrap_or(false) {
            payload.set("notes", json::arr(vec!["id is the legacy integer for pick_face/pick_edge; object_id is the typed baseline ID for geometry.pick_face/pick_edge after load_geometry."]));
            payload.set("next_actions", json::arr(vec![field(&saved, "lookup_example"),
                Json::from("agentcad docs editing \u{2014} use object_id strings with the baseline geometry selection context")]));
        }
    } else {
        tracker.skip("feature_extraction", "Not requested; use --ids or --summary for feature details.");
    }
    // Surfaces can't go through the edit flow, and a high edit risk argues against it.
    let high = text(&payload, "edit_risk") == "high";
    if payload.get("solid_count").and_then(|v| v.int()) == Some(0) {
        let rebuild = if high { "follow recommended_workflow \u{2014} rebuild a solid from usable profiles or faces instead of attempting normal solid edits" }
            else { "agentcad docs helpers \u{2014} rebuild a solid with an extrusion, loft_sections, or another parametric construction" };
        payload.set("next_actions", json::arr(vec![format!("agentcad view {} \u{2014} inspect which surfaces or profiles are usable", file), rebuild.to_string()]));
    } else if high {
        payload.set("next_actions", json::arr(vec![format!("agentcad view {} \u{2014} look at the geometry before deciding how to edit", file),
            "follow recommended_workflow \u{2014} do not start with load_step() + boolean/fillet edits on this input".to_string()]));
    }
    if wanted.with_cavity {
        let cavity = render::section::analyze_cavity_evidence(shape.0)?;
        let x = cavity.get("measured_facts").and_then(|f| f.get("bbox_mm")).and_then(|b| b.get("x")).map(|v| v.items().iter().filter_map(|n| n.num()).collect::<Vec<f64>>()).unwrap_or_default();
        let middle = pyfmt::general(pyfmt::round((x.first().copied().unwrap_or(0.0) + x.get(1).copied().unwrap_or(0.0)) / 2.0, 3));
        let mut actions = vec![Json::from(format!("agentcad render {} --view iso,bottom,lower_iso --section x={} \u{2014} render B-rep cutaway and underside evidence", quoted, middle)),
            Json::from(format!("agentcad view {} --section x={} --camera lower_iso \u{2014} open sliced in the canonical live 3D viewer", quoted, middle))];
        actions.extend(geom_base::list(&payload, "next_actions").to_vec());
        payload.set("cavity_evidence", cavity);
        payload.set("next_actions", Json::Arr(actions));
    }
    let mut notes = notes(&payload);
    if wanted.with_ids || wanted.with_summary {
        notes.push("Feature IDs are 1-indexed and stable within this shape (OCP topology-traversal order) but not across edits \u{2014} even a small boolean or fillet can renumber faces and edges. Re-run `inspect --ids` (or `--summary`) after each edit to get current IDs.".to_string());
    }
    if !notes.is_empty() { payload.set("notes", json::arr(notes)); }
    let layout = ctx.layout.clone();
    let recorded = viewer::canonical::resolve_recorded_version_assets(&layout, file);
    let (version, label) = match &recorded { Some(r) => (r.version.clone(), r.label.clone()), None => (Json::Null, Json::Null) };
    let source = layout.response_path(Path::new(file));
    payload.set("context", viewer::canonical::viewer_handoff_context(&layout, &version, None, &label, Some(&source), &[]));
    payload.set("validation_phases", tracker.json());
    Ok(out.emit(ctx, payload, 0))
}

/// Loading, validation and topology counts.
fn load(file: &str, format: Option<&str>, wanted: &Wanted, tracker: &mut Tracker) -> Result<(Shape, Json), Halt> {
    let shape = tracker.observe("native_load", || geom_step::load(file, format))?;
    let native = tracker.entries[0].1.get("duration_ms").cloned();
    let remaining = tracker.budget.map(|b| (b - tracker.started.elapsed().as_secs_f64()).max(0.001));
    let report = tracker.observe("structural_validation", || {
        let mut options = geom_validation::Options::new(&wanted.profile);
        // The mesh worker stops when the command's budget does, if that is sooner than its own.
        let own = std::env::var("AGENTCAD_MESH_VALIDATION_TIMEOUT_S").ok().and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(60.0);
        if let Some(left) = remaining { if own <= 0.0 || left < own { options.mesh_timeout_s = Some(left); } }
        let mut report = geom_validation::validate_shape(shape, &options)?;
        if let Some(duration) = &native {
            if let Some(load) = report.get_mut("layers").and_then(|l| l.get_mut("kernel_load")) { load.set("duration_ms", duration.clone()); }
        }
        Ok(report)
    })?;
    let is_valid = field(&report, "is_valid");
    let errors: Vec<Json> = report.get("layers").and_then(|l| l.get("brep_check")).map(|b| geom_base::list(b, "errors").to_vec()).unwrap_or_default();
    let mut payload = json::obj(vec![("command", "inspect".into()), ("status", "success".into()), ("file", file.into()), ("is_valid", is_valid.clone()), ("validation", report)]);
    if !errors.is_empty() { payload.set("validity_errors", Json::Arr(errors.clone())); }
    if wanted.validate_only {
        tracker.skip("topology_extraction", "Skipped by --validate-only.");
        return Ok((shape, payload));
    }
    let counts = tracker.observe("topology_extraction", || geom_base::ask("insp_topology", shape, vec![]))?;
    let shells = geom_base::list(&counts, "shells");
    let (faces, edges, free) = (geom_base::int(&counts, "faces"), geom_base::int(&counts, "edges"), geom_base::int(&counts, "free_edges"));
    payload.set("solid_count", field(&counts, "solids"));
    payload.set("shell_count", shells.len().into());
    payload.set("shells", Json::Arr(shells.to_vec()));
    payload.set("face_count", faces.into());
    payload.set("face_orientations", json::obj(vec![("forward", field(&counts, "forward")), ("reversed", field(&counts, "reversed"))]));
    payload.set("edge_count", edges.into());
    payload.set("free_edge_count", free.into());
    let errors: Vec<String> = errors.iter().filter_map(|e| e.str().map(|s| s.to_string())).collect();
    if let Some(risk) = geom_risk::classify(faces, edges, is_valid.truthy(), free, &errors) { payload.update(risk); }
    Ok((shape, payload))
}

/// What `--ids` and `--summary` add.
fn features(file: &str, shape: Shape, wanted: &Wanted) -> Result<Json, String> {
    let limit = wanted.id_limit;
    let mut out = json::obj(vec![]);
    let mut truncations: Vec<Json> = Vec::new();
    if wanted.with_ids {
        let counts = geom_base::ask("insp_topology", shape, vec![])?;
        let lists = [("solids", geom_topo::solid_entries(shape, limit)?), ("faces", geom_topo::face_entries(shape, limit, false)?),
            ("edges", geom_topo::edge_entries(shape, limit)?), ("vertices", geom_topo::vertex_entries(shape, limit)?)];
        for (name, rows) in lists {
            let total = if name == "solids" { geom_base::int(&geom_topo::topology_counts(shape)?, "solids") } else { geom_base::int(&counts, name) };
            let returned = rows.len() as i64;
            if limit.is_some() && returned < total {
                truncations.push(json::obj(vec![("path", name.into()), ("returned", returned.into()), ("total", total.into()), ("omitted", (total - returned).into())]));
            }
            out.set(name, Json::Arr(rows));
        }
    }
    if wanted.with_summary {
        let summary = geom_topo::summary_entries(shape, limit)?;
        if let Some(cut) = summary.get("id_truncation") {
            for part in geom_base::list(cut, "fields") {
                truncations.push(json::obj(vec![("path", format!("summary.{}.ids", text(part, "path")).into()), ("limit_per_cluster", field(part, "limit_per_cluster")),
                    ("truncated_clusters", field(part, "truncated_clusters")), ("omitted", field(part, "omitted_ids"))]));
            }
        }
        out.set("summary", summary);
    }
    if !truncations.is_empty() {
        out.set("truncation", json::obj(vec![("limited", true.into()), ("limit", limit.into()), ("fields", Json::Arr(truncations)),
            ("recommended_commands", json::arr(limit_commands(file, wanted)))]));
    }
    let saved_beside = PathBuf::from(geom_manifest::sibling(file, geom_manifest::MANIFEST_NAME)).is_file() && geom_step::name(file) == "output.step";
    if wanted.with_ids && saved_beside {
        match annotate(file, &mut out) {
            Ok(summary) => out.set("geometry_manifest", summary),
            Err(why) => {
                // A partly annotated list would suggest that some selectors are safe.
                for plural in ["solids", "faces", "edges"] {
                    if let Some(Json::Arr(rows)) = out.get_mut(plural) { for row in rows.iter_mut() { row.remove("object_id"); } }
                }
                out.set("geometry_manifest", json::obj(vec![("status", "unavailable".into()), ("message", why.into())]));
            }
        }
    }
    Ok(out)
}

fn annotate(file: &str, out: &mut Json) -> Result<Json, String> {
    let saved = geom_manifest::read_manifest(Path::new(file))?;
    let version = geom_base::py_str(&field(&saved, "version"));
    let entities = saved.get("entities").cloned().unwrap_or(Json::Null);
    for (plural, kind) in [("solids", "solid"), ("faces", "face"), ("edges", "edge")] {
        if let Some(Json::Arr(rows)) = out.get_mut(plural) {
            for row in rows.iter_mut() {
                let typed = format!("{}_v{}_{}", kind, version, geom_base::int(row, "id"));
                let issued = entities.get(&typed).ok_or_else(|| format!("'{}'", typed))?;
                if row.entries().iter().any(|(k, v)| k.as_str() != "id" && !issued.get(k).map(|i| geom_manifest::same(i, v)).unwrap_or(v.is_null())) {
                    return Err("Inspection loader disagrees with the saved ID map; use --id or re-import.".to_string());
                }
                row.set("object_id", typed.into());
            }
        }
    }
    Ok(geom_manifest::summary(file, &saved))
}

fn limit_commands(file: &str, wanted: &Wanted) -> Vec<String> {
    let mut commands = Vec::new();
    for (on, flag) in [(wanted.with_summary, "--summary"), (wanted.with_ids, "--ids")] {
        if on {
            commands.push(format!("agentcad inspect {} {} --limit 500", file, flag));
            commands.push(format!("agentcad inspect {} {} --no-limit", file, flag));
        }
    }
    if !wanted.with_summary { commands.insert(0, format!("agentcad inspect {} --summary", file)); }
    commands
}

fn is_recorded_version_file(ctx: &Ctx, file: &str) -> bool {
    let path = ctx.layout.manifest_path();
    if !path.is_file() { return false; }
    let manifest = match std::fs::read_to_string(&path).ok().and_then(|t| json::parse(&t).ok()) { Some(m) if m.is_obj() => m, _ => return false };
    let target = paths::resolve(Path::new(file));
    for version in geom_base::list(&manifest, "versions") {
        let recorded = match version.get("path").and_then(|p| p.str()) { Some(p) if !p.is_empty() => p, _ => continue };
        match ctx.layout.artifact_path(recorded) {
            Ok(folder) => if paths::is_relative_to(&target, &folder) { return true; },
            Err(_) => return false,
        }
    }
    false
}

/// `_compute_notes`
fn notes(payload: &Json) -> Vec<String> {
    let mut notes = Vec::new();
    let number = |key: &str| payload.get(key).and_then(|v| v.int()).unwrap_or(0);
    let truthy = |key: &str| payload.get(key).map(|v| v.truthy()).unwrap_or(false);
    let valid = truthy("is_valid");
    if payload.get("solid_count").and_then(|v| v.int()) == Some(0) { notes.push(geom_manifest::NO_SOLID_BODY_NOTE.to_string()); }
    let orientation = |key: &str| payload.get("face_orientations").map(|o| geom_base::int(o, key)).unwrap_or(0);
    let (forward, reversed) = (orientation("forward"), orientation("reversed"));
    if valid && number("free_edge_count") == 0 && forward != reversed && forward + reversed > 0 {
        notes.push("face_orientations asymmetry (forward vs reversed counts differ) on a closed valid solid is normal \u{2014} it reflects how OCCT oriented faces during import, not a defect. is_valid: true with free_edge_count: 0 confirms the topology is sound.".to_string());
    }
    let validation = payload.get("validation").cloned().unwrap_or(Json::Null);
    let closure = validation.get("layers").and_then(|l| l.get("shell_closure")).map(|s| text(s, "status")).unwrap_or("");
    if valid && number("free_edge_count") > 0 {
        if text(&validation, "profile") == "kernel" || closure == "skipped" {
            notes.push("is_valid: true under the kernel profile means only the kernel consistency check ran; shell closure and mesh manifoldness were not checked. free_edge_count > 0 with an open shell in shells[] means this is a surface or open body, not a closed solid.".to_string());
        } else {
            notes.push("is_valid: true means every shell is closed and the surface meshes as a closed manifold, so free_edge_count > 0 here counts seam edges or shared-edge bookkeeping, not holes.".to_string());
        }
    }
    let (solids, shells) = (number("solid_count"), number("shell_count"));
    if solids >= 1 && shells > solids {
        notes.push(format!("{} shells across {} solid(s) ({} inner shell(s)): indicates a sealed internal void. Run `agentcad inspect <file> --cavity` or `agentcad render <file> --view iso,bottom,lower_iso --section x` to inspect whether a bottom/outer face closes the cavity.", shells, solids, shells - solids));
    }
    if valid && solids > 1 {
        notes.push(format!("{} separate closed solids: deliverable, but not one connected body. Bodies that only touch along an edge or at a corner stay separate after a fuse; overlap them if you want one solid.", solids));
    }
    if payload.get("is_valid").and_then(|v| v.bool()) == Some(false) && validation.get("first_failure").map(|f| f.truthy()).unwrap_or(false) {
        notes.push(format!("is_valid: false because the {} layer failed: {}", geom_base::py_str(&field(&validation, "first_failure")), geom_base::py_str(&field(&validation, "message"))));
    }
    if payload.get("is_valid").map(|v| v.is_null()).unwrap_or(true) {
        notes.push("is_valid: null means a validation layer could not finish inside its budget; see validation.undetermined_layer. The shape was not classified as invalid.".to_string());
    }
    notes
}
