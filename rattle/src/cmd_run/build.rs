//! `_run_impl`: from the script to the success response. The order of the commit and of the work after it matters:
//! a version is valid from the commit on, whatever happens to its pictures.
use crate::beside;
use crate::reply::{self, Invocation};
use crate::script;
use crate::text;
use crate::track::{milliseconds, Drawing, Shared};
use crate::{Fail, Run, Step};
use base::json::{self, Json};
use base::{paths, shlex};
use build_core::{artifact_state, Lifecycle};
use cli::Args;
use geom_base::Shape;
use geom_validation::guidance::Part as Contact;
use geom_validation::Options;
use std::path::{Path, PathBuf};
use std::time::Instant;
use versioning::Reservation;

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }
fn text_at<'a>(value: &'a Json, name: &str) -> &'a str { at(value, name).str().unwrap_or("") }

/// A folder that is removed with its files.
struct Staging(PathBuf);
impl Drop for Staging { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

/// One `show_object` result.
struct Shown {
    shape: Shape,
    entry: Json,
    options: Json,
}

fn respond(payload: Json, status: i32) -> Fail { Fail::Respond(payload, status) }

fn command_error(message: String) -> Json {
    json::obj(vec![("command", "run".into()), ("status", "error".into()), ("message", message.into())])
}

/// `re.sub(r"[^a-z0-9]+", "_", value.strip().lower())`, without outer underscores.
fn slug(value: &str) -> Option<String> {
    let mut out = String::new();
    for c in value.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() { out.push(c); }
        else if !out.is_empty() && !out.ends_with('_') { out.push('_'); }
    }
    let out = out.trim_end_matches('_').to_string();
    if out.is_empty() { None } else { Some(out) }
}

fn unused(base: String, used: &mut Vec<String>) -> String {
    let mut candidate = base.clone();
    let mut suffix = 2;
    while used.contains(&candidate) { candidate = format!("{}_{}", base, suffix); suffix += 1; }
    used.push(candidate.clone());
    candidate
}

/// `_assign_part_identity`: (id, id_source) from the author's id, the name or the position.
fn identity(raw: &[Json]) -> Vec<(String, &'static str)> {
    let mut used = Vec::new();
    raw.iter().enumerate().map(|(index, part)| {
        let fallback = format!("part_{}", index);
        let explicit = at(part, "explicit_id");
        if !explicit.is_null() {
            (unused(slug(&versioning::py_str(explicit)).unwrap_or(fallback), &mut used), "explicit")
        } else if at(part, "name").truthy() {
            let (base, source) = match slug(&versioning::py_str(at(part, "name"))) { Some(s) => (s, "name"), None => (fallback, "generated") };
            (unused(base, &mut used), source)
        } else {
            (unused(fallback, &mut used), "generated")
        }
    }).collect()
}

/// The part entries and groups of the response, from what the script showed.
fn describe_parts(raw: &[Json], shapes: &[Shape], whole: Shape, metrics: &Json, warnings: &mut Vec<Json>) -> Step<(Vec<Shown>, Vec<Json>)> {
    let ids = identity(raw);
    let mut groups: Vec<Json> = Vec::new();
    let mut memberships: Vec<Option<String>> = Vec::new();
    for (part, (id, _)) in raw.iter().zip(ids.iter()) {
        let name = if at(part, "part_of").is_null() { String::new() } else { versioning::py_str(at(part, "part_of")).trim().to_string() };
        let group = if name.is_empty() { None } else { slug(&name) };
        memberships.push(group.clone());
        let color = at(part, "group_color");
        let group = match group {
            Some(g) => g,
            None => {
                if !color.is_null() { warnings.push(format!("group_color ignored for ungrouped part {}; set options.part_of to create a group.", versioning::quoted(id)).into()); }
                continue;
            }
        };
        let index = match groups.iter().position(|g| text_at(g, "id") == group.as_str()) {
            Some(i) => i,
            None => { groups.push(json::obj(vec![("id", group.as_str().into()), ("name", name.as_str().into()), ("part_ids", Json::Arr(Vec::new()))])); groups.len() - 1 }
        };
        let row = &mut groups[index];
        row.get_mut("part_ids").unwrap().push(id.as_str().into());
        if color.is_null() { continue; }
        match row.get("color").cloned() {
            None => row.set("color", color.clone()),
            Some(existing) => if existing != *color {
                warnings.push(format!("group {} declares conflicting group_color values ({} and {}); using {}.",
                    versioning::quoted(&group), versioning::py_repr(&existing), versioning::py_repr(color), versioning::py_repr(&existing)).into());
            }
        }
    }
    // A single result is the whole shape; its kernel verdict comes from the written STEP.
    let single = raw.len() == 1;
    let mut shown = Vec::new();
    for (((part, shape), (id, source)), group) in raw.iter().zip(shapes.iter()).zip(ids.into_iter()).zip(memberships.into_iter()) {
        let mut entry = json::obj(vec![("id", id.into()), ("id_source", source.into())]);
        if !at(part, "name").is_null() { entry.set("name", at(part, "name").clone()); }
        let group_color = group.as_ref().and_then(|g| groups.iter().find(|r| text_at(r, "id") == g.as_str())).and_then(|r| r.get("color")).cloned();
        entry.set("part_of", group.clone().into());
        if !at(part, "color").is_null() { entry.set("color", at(part, "color").clone()); }
        else if let (Some(_), Some(c)) = (&group, group_color) { if !c.is_null() { entry.set("color", c); } }
        entry.set("metrics", if single { metrics.clone() } else { geom_metrics::compute(*shape, true)? });
        let options = at(part, "validation_options").clone();
        if options.truthy() { entry.set("validation_options", options.clone()); }
        shown.push(Shown { shape: if single { whole } else { *shape }, entry, options });
    }
    Ok((shown, groups))
}

/// The previews and exports take a part's shape, id and color.
fn render_parts(shown: &[Shown]) -> Vec<render::Part> {
    shown.iter().map(|p| render::Part { shape: Some(p.shape.0), color: at(&p.entry, "color").clone(), material: None }).collect()
}

fn glb_parts(shown: &[Shown]) -> Vec<geom_export::Part> {
    shown.iter().map(|p| geom_export::Part { shape: p.shape, name: text_at(&p.entry, "id").to_string(), color: p.entry.get("color").cloned() }).collect()
}

fn entries(shown: &[Shown]) -> Json { Json::Arr(shown.iter().map(|p| p.entry.clone()).collect()) }

/// The layers that `_layer_structure` alone would compute.
fn structure_of(shape: Shape) -> Result<Json, String> {
    let mut options = Options::new("deliverable");
    options.skip_layers = ["brep_check", "shell_closure", "mesh_manifold", "advisory"].iter().map(|s| s.to_string()).collect();
    let report = geom_validation::validate_shape(shape, &options)?;
    let mut layer = at(at(&report, "layers"), "structure").clone();
    layer.remove("duration_ms");
    Ok(layer)
}

/// The `show_object` expectations of each part, checked on the part as STEP gives it back.
fn expectations(shown: &mut [Shown], validation: &Json, staging: &Path) -> Step<Vec<Json>> {
    let count = shown.len();
    let mut checks = Vec::new();
    for (index, part) in shown.iter_mut().enumerate() {
        if part.options.get("expect_solids").is_none() && part.options.get("expect_shells").is_none() { continue; }
        let structure = if count == 1 {
            at(at(validation, "layers"), "structure").clone()
        } else {
            let path = staging.join(format!("part_{}.step", index));
            match geom_step::write_step(part.shape, &path).and_then(|()| geom_step::load(&paths::text(&path), None)).and_then(structure_of) {
                Ok(layer) => layer,
                Err(e) => json::obj(vec![("status", "error".into()), ("message", format!("Part structure could not be read: {}", e).into())]),
            }
        };
        let found = geom_validation::guidance::structure_checks(&structure, &part.options, part.entry.get("id"));
        let status = if found.iter().any(|c| at(c, "passed").bool() == Some(false)) { "fail" }
            else if found.iter().any(|c| at(c, "passed").is_null()) { "error" } else { "pass" };
        let mut merged = structure;
        merged.set("status", status.into());
        merged.set("gates", true.into());
        merged.set("expectations", Json::Arr(found.clone()));
        part.entry.set("structure", merged);
        checks.extend(found);
    }
    Ok(checks)
}

fn copy_source(run: &Run, script: &Path, target: &Path) -> Step<()> {
    let from = match &run.change { Some(c) => c.run_source(script)?, None => script.to_path_buf() };
    std::fs::copy(&from, target).map_err(|e| Fail::from(versioning::Error::os(e, &from)))?;
    Ok(())
}

/// Registers a version, with the tag of its retry key.
fn commit(run: &Run, reservation: &Reservation, meta: &mut Json, mut entry: Json, advance: bool) -> versioning::Result<()> {
    if let Some(request) = &run.request {
        let fingerprint = request.fingerprint.clone().unwrap_or_default();
        changes_core::requests::mark_core(meta, &mut entry, "run_request", &request.request_id, &fingerprint);
    }
    changes_core::promotion::commit_version(reservation, meta, &entry, advance, run.call.experimental).map(|_| ())
}

fn manifest_entry(reservation: &Reservation, label: &str, status: &str) -> Json {
    json::obj(vec![("version", reservation.number.into()), ("label", label.into()), ("status", status.into()),
        ("path", format!("{}/", reservation.dir_name).into())])
}

fn reserve(run: &Run, label: &str, suffix: &str) -> Step<Reservation> {
    let reservation = versioning::reserve_version(&run.call.layout.build_root, label, suffix)?;
    run.track().reservation = Some(reservation.path.clone());
    Ok(reservation)
}

/// `_record_failure`: the script's error, kept as a version.
fn record_failure(run: &Run, script: &Path, label: &str, error: &str, guidance: &Json) -> Step<Fail> {
    let reservation = reserve(run, label, "_failed")?;
    copy_source(run, script, &reservation.path.join("script.py"))?;
    let runtime = run.call.runtime.clone();
    let mut meta = json::obj(vec![("version", reservation.number.into()), ("label", label.into()), ("status", "failed".into()),
        ("created", base::clock::utc_iso().into()), ("error", error.into()), ("script", format!("{}/script.py", reservation.dir_name).into())]);
    if let Some(r) = &runtime { meta.set("runtime", r.as_str().into()); }
    if let Some(s) = &run.call.runtime_source { meta.set("runtime_source", s.as_str().into()); }
    meta.update(guidance.clone());
    if let Some(change) = &run.change { change.prepare(&mut meta, None)?; }
    commit(run, &reservation, &mut meta, manifest_entry(&reservation, label, "failed"), false)?;
    let mut out = json::obj(vec![("command", "run".into()), ("status", "failed".into()), ("version", reservation.number.into()), ("label", label.into()),
        ("error", error.into()), ("path", format!("{}/", reservation.dir_name).into())]);
    if let Some(r) = &runtime { out.set("runtime", r.as_str().into()); }
    out.update(guidance.clone());
    Ok(respond(out, 1))
}

/// The runtime by precedence: `--runtime`, the project, the imports, build123d.
fn select_runtime(run: &mut Run, args: &Args, source: &str) -> Step<()> {
    let over = args.str("runtime");
    let project = match text_at(&run.manifest, "runtime") { r @ ("cadquery" | "build123d") => Some(r.to_string()), _ => None };
    if let Some(r) = over { run.call.runtime = Some(r.to_string()); run.call.runtime_source = Some("command".to_string()); }
    let pinned = project.clone();
    if !script::needs_detection(source, over, project.as_deref()) {
        let (name, from) = match (over, &project) {
            (Some(r), _) => (r.to_string(), "command"),
            (None, Some(p)) => (p.clone(), "project"),
            (None, None) => ("build123d".to_string(), "detection"),
        };
        run.call.runtime = Some(name);
        run.call.runtime_source = Some(from.to_string());
        return Ok(());
    }
    let request = json::obj(vec![("source", source.into()), ("detect", json::obj(vec![("override", over.map(|s| s.to_string()).into()), ("project_default", project.clone().into())]))]);
    let answer = script::ask(request, !args.flag("no_daemon") && run.request.is_none())?.result;
    match text_at(&answer, "status") {
        "detected" => {
            run.call.runtime = Some(text_at(&answer, "runtime").to_string());
            run.call.runtime_source = Some(text_at(&answer, "runtime_source").to_string());
            Ok(())
        }
        "runtime_error" => {
            let from = text_at(&answer, "runtime_source").to_string();
            // An explicit runtime that isn't installed is reported as such, before anything about the project.
            // The runtime that the command or the project chose is reported with its refusal.
            if from != "detection" {
                run.call.runtime = over.map(|s| s.to_string()).or(pinned);
                run.call.runtime_source = Some(from.clone());
            }
            let mut payload = command_error(text_at(&answer, "message").to_string());
            if over.is_none() { payload.set("runtime_source", from.into()); }
            if let Some(s) = answer.get("suggestion") { payload.set("suggestion", s.clone()); }
            Err(respond(payload, 1))
        }
        _ => Err(Fail::Raise(text_at(&answer, "exception").to_string())),
    }
}

pub fn execute(run: &mut Run, args: &Args) -> Step<Json> {
    let mut started = run.track().start("validation");
    let script_path = PathBuf::from(run.call.script.clone());
    let label = run.call.label.clone().unwrap_or_default();
    let dry_run = run.call.dry_run;
    let profile = args.str("validation_profile").unwrap_or("deliverable").to_string();
    let preview = args.flag("preview");
    let auto_diff = args.flag("auto_diff");
    let open_view = args.flag("open_view");
    let export = args.str("export").map(|s| s.to_string()).filter(|s| !s.is_empty());
    let formats = export.as_ref().map(|e| script::export_formats(e)).unwrap_or_default();
    let render_spec = args.str("render").map(|s| s.to_string()).filter(|s| !s.is_empty());
    let params_text = args.str("params").map(|s| s.to_string()).filter(|s| !s.is_empty());

    let bytes = match &run.request {
        Some(r) => r.source.clone(),
        None => std::fs::read(&script_path).map_err(|_| Fail::Defer)?,
    };
    let source = match String::from_utf8(bytes.clone()) {
        Ok(s) => s,
        Err(e) => {
            // Python's own words for this, when nothing has been written yet.
            if run.request.is_none() { return Err(Fail::Defer); }
            let mut payload = command_error(format!("Cannot read Python script '{}': {}", run.call.script, e));
            payload.set("error_kind", "script_unreadable".into());
            return Err(respond(payload, 1));
        }
    };
    // A region map needs the script's live objects, so Python takes the whole command before anything runs.
    if source.contains("show_regions") && run.request.is_none() { return Err(Fail::Defer); }
    let name = script_path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    run.call.source = Some((bytes.clone(), name.clone()));
    select_runtime(run, args, &source)?;
    let runtime = run.call.runtime.clone().unwrap_or_default();
    let runtime_source = run.call.runtime_source.clone().unwrap_or_default();
    run.track().runtime = Some((runtime.clone(), runtime_source.clone()));

    let versions = at(&run.manifest, "versions").items().to_vec();

    // Errors that are cheap to find come before a version number is used, but after the script's own errors.
    let option_error = params_text.as_ref().and_then(|p| script::param_error(p))
        .or_else(|| render_spec.as_ref().and_then(|r| render::spec::parse_view_spec(r).err()));
    let views = match &render_spec { Some(r) if option_error.is_none() => render::spec::parse_view_spec(r)?, _ => Vec::new() };

    let staging = Staging(geom_validation::worker::scratch("agentcad-stage-").map_err(|e| Fail::Raise(format!("OSError: {}", e)))?);
    let staged_step = staging.0.join("output.step");
    let staged_shapes = staging.0.join("shapes.bin");
    let staged_stl = staging.0.join("output.stl");
    let timeout = crate::track::timeout_seconds();
    let request = json::obj(vec![
        ("source", source.as_str().into()), ("runtime", runtime.as_str().into()), ("params_text", params_text.clone().into()),
        ("step", paths::text(&staged_step).into()), ("shapes", paths::text(&staged_shapes).into()),
        ("stl", if formats.iter().any(|f| f.as_str() == "stl") { paths::text(&staged_stl).into() } else { Json::Null }),
        ("validate_only", option_error.is_some().into()),
        // A little before the watchdog, so that a script that runs too long ends the ordinary way.
        ("timeout_s", timeout.map(|s| (s - run.total.elapsed().as_secs_f64() - 0.25).max(0.05)).into()),
    ]);
    if let Some(change) = run.change.as_mut() {
        script::begin_change(change, &run.call, &bytes, &name, run.request.as_ref())?;
    }
    {
        let mut tracker = run.track();
        tracker.finish("validation", started)?;
        started = tracker.start("script_exec");
    }
    if option_error.is_none() { run.heartbeat(&format!("running script ({})\u{2026}", runtime)); }
    let answer = script::ask(request, !args.flag("no_daemon") && run.request.is_none())?;
    run.call.warm = answer.warm;
    let result = answer.result;
    if let Some(shown) = result.get("stderr").and_then(|s| s.str()) { eprint!("{}", shown); }
    let printed = text_at(&result, "output");
    if !printed.is_empty() { run.call.script_output = bounded_output(printed); }

    match text_at(&result, "status") {
        "success" | "valid" | "execution_error" => {}
        "invalid_source" => {
            // Python checks the script's text before it routes to the daemon.
            if at(&result, "static").truthy() { run.call.warm = false; }
            return Err(respond(json::obj(vec![("command", "run".into()), ("status", "validation_error".into()), ("runtime", runtime.as_str().into()),
                ("checks", at(&result, "errors").clone())]), 1));
        }
        "validation_error" => {
            let mut payload = json::obj(vec![("command", "run".into()), ("status", "error".into()), ("runtime", runtime.as_str().into())]);
            payload.set("message", at(&result, "exception").clone());
            return Err(respond(payload, 1));
        }
        "timeout" => {
            let tracker = run.track();
            tracker.discard_reservation();
            return Err(respond(tracker.timeout_payload(timeout.unwrap_or(0.0)), 1));
        }
        _ => return Err(Fail::Raise(text_at(&result, "exception").to_string())),
    }
    if let Some(message) = option_error { return Err(respond(command_error(message), 1)); }

    if text_at(&result, "status") == "execution_error" {
        let message = text_at(&result, "message").to_string();
        let guidance = at(&result, "guidance").clone();
        if dry_run {
            let mut payload = json::obj(vec![("command", "run".into()), ("status", "error".into()), ("runtime", runtime.as_str().into()), ("message", message.into())]);
            payload.update(guidance);
            return Err(respond(payload, 1));
        }
        return Err(record_failure(run, &script_path, &label, &message, &guidance)?);
    }

    // The script ran.
    let params = at(&result, "params").clone();
    let mut warnings: Vec<Json> = at(&result, "warnings").items().to_vec();
    if !at(&result, "has_shape").truthy() {
        return Err(Fail::Raise("RuntimeError: the script showed no shape; a sketch-only script must name show_regions() directly".to_string()));
    }
    if !at(&result, "region_maps").items().is_empty() {
        warnings.push("Region maps were not written: name show_regions() directly in the script.".into());
    }
    let loaded = kernel::call("load_parts", &json::obj(vec![("path", paths::text(&staged_shapes).into())]))?;
    let shapes: Vec<Shape> = at(&loaded, "shapes").items().iter().filter_map(|s| s.int()).map(Shape).collect();
    let whole = *shapes.first().ok_or_else(|| Fail::Raise("RuntimeError: the script's process handed over no shape".to_string()))?;
    let raw = at(&result, "parts").items().to_vec();
    run.track().finish("script_exec", started)?;

    run.heartbeat("computing metrics\u{2026}");
    started = run.track().start("metrics");
    let mut metrics = geom_metrics::compute(whole, false)?;
    let output_type = match text_at(&result, "output_type") { "" => (if raw.len() > 1 { "assembly" } else { "single_part" }).to_string(), t => t.to_string() };
    let (mut shown, groups) = describe_parts(&raw, &shapes[1..], whole, &metrics, &mut warnings)?;
    run.heartbeat("checking part contacts\u{2026}");
    let contacts_started = Instant::now();
    {
        let contacts: Vec<Contact> = shown.iter().zip(raw.iter()).map(|(p, r)| Contact { shape: p.shape,
            name: at(r, "name").str().map(|s| s.to_string()), explicit_id: !at(r, "explicit_id").is_null(), floating: at(&p.options, "floating").truthy() }).collect();
        let mut public: Vec<Json> = shown.iter().map(|p| p.entry.clone()).collect();
        let found = geom_validation::guidance::part_connections(&contacts, &mut public, 0.01, build_core::overlap::overlaps)?;
        warnings.extend(found.into_iter().map(Json::from));
        for (part, entry) in shown.iter_mut().zip(public.into_iter()) { part.entry = entry; }
    }
    {
        let mut tracker = run.track();
        tracker.mark("contact_checks_ms", milliseconds(contacts_started));
        tracker.finish("metrics", started)?;
    }
    warnings.extend(at(&metrics, "warnings").items().to_vec());

    // The delivered file is judged as a reader of it sees it, so it is validated after it is loaded again.
    run.heartbeat("exporting and validating STEP\u{2026}");
    started = run.track().start("export_step");
    let sub = Instant::now();
    let mut options = Options::new(&profile);
    options.skip_layers = geom_validation::round_trip_skip_layers(whole)?;
    options.skip_reason = Some(geom_validation::ROUND_TRIP_SKIP_REASON.to_string());
    let source_validation = geom_validation::validate_shape(whole, &options)?;
    run.track().mark("source_validation_ms", milliseconds(sub));
    if let Some(change) = &run.change { change.capture_geometry(&staged_step)?; }
    run.track().mark("export_write_ms", Json::Int(0));
    run.heartbeat("validating the written STEP\u{2026}");
    let mut timings = Json::Obj(Vec::new());
    let mut validation = geom_build::validate_delivered_step(&paths::text(&staged_step), &profile, Some(&mut timings), None)?;
    for (key, value) in timings.entries() { run.track().mark(key, value.clone()); }
    let round_trip = geom_export::compare_step_reports(&source_validation, &validation);
    if shown.len() == 1 {
        let layer = at(at(&validation, "layers"), "brep_check").clone();
        let part = &mut shown[0].entry;
        if let Some(m) = part.get_mut("metrics") {
            m.set("is_valid", match text_at(&layer, "status") { "pass" => true.into(), "fail" => false.into(), _ => Json::Null });
            if at(&layer, "errors").truthy() { m.set("validity_errors", at(&layer, "errors").clone()); } else { m.remove("validity_errors"); }
        }
    }
    let checks = expectations(&mut shown, &validation, &staging.0)?;
    validation = geom_validation::guidance::with_structure_checks(&validation, &checks);
    validation.set("step_round_trip", round_trip.clone());
    if at(&round_trip, "matches").bool() != Some(true) { warnings.push(at(&round_trip, "message").clone()); }
    let loaded_files: Vec<String> = at(&result, "loaded_files").items().iter().map(|f| versioning::py_str(f)).collect();
    if at(&validation, "is_valid").bool() == Some(false) && !loaded_files.is_empty() {
        let sub = Instant::now();
        validation = geom_build::annotate_input_provenance(validation, &loaded_files, &profile, Some(&paths::cwd()))?;
        run.track().mark("input_validation_ms", milliseconds(sub));
    }
    run.track().finish("export_step", started)?;
    geom_build::apply_validation(&mut metrics, &validation);
    if let Some(w) = geom_build::validation_warning(&validation) { warnings.push(w.into()); }
    if let Some(w) = geom_build::reliability_warning(&metrics) { warnings.push(w.into()); }
    let parts = entries(&shown);
    let groups = Json::Arr(groups);

    if let Some(mut invalid) = geom_build::invalid_geometry_payload("run", &metrics, Some(&validation)) {
        invalid.set("runtime_source", runtime_source.as_str().into());
        if dry_run {
            invalid.set("runtime", runtime.as_str().into());
            invalid.set("output_type", output_type.as_str().into());
            if parts.truthy() { invalid.set("parts", parts); }
            if groups.truthy() { invalid.set("groups", groups); }
            if !warnings.is_empty() { invalid.set("warnings", Json::Arr(warnings)); }
            run.track().close(&mut invalid, run.total);
            return Err(respond(invalid, 1));
        }
        run.track().close(&mut invalid, run.total);
        let reservation = reserve(run, &label, "_invalid")?;
        copy_source(run, &script_path, &reservation.path.join("script.py"))?;
        let mut meta = invalid.clone();
        meta.set("version_recorded", true.into());
        meta.set("version", reservation.number.into());
        meta.set("label", label.as_str().into());
        meta.set("runtime", runtime.as_str().into());
        meta.set("output_type", output_type.as_str().into());
        meta.set("created", base::clock::utc_iso().into());
        meta.set("script", format!("{}/script.py", reservation.dir_name).into());
        if parts.truthy() { meta.set("parts", parts.clone()); }
        if groups.truthy() { meta.set("groups", groups.clone()); }
        if !warnings.is_empty() { meta.set("warnings", Json::Arr(warnings.clone())); }
        if let Some(change) = &run.change { change.prepare(&mut meta, None)?; }
        commit(run, &reservation, &mut meta, manifest_entry(&reservation, &label, "invalid_geometry"), false)?;
        invalid.set("version_recorded", true.into());
        invalid.set("version", reservation.number.into());
        invalid.set("label", label.as_str().into());
        invalid.set("runtime", runtime.as_str().into());
        invalid.set("output_type", output_type.as_str().into());
        invalid.set("path", format!("{}/", reservation.dir_name).into());
        if parts.truthy() { invalid.set("parts", parts); }
        if groups.truthy() { invalid.set("groups", groups); }
        if !warnings.is_empty() { invalid.set("warnings", Json::Arr(warnings)); }
        return Err(respond(invalid, 1));
    }

    let readiness = geom_build::file_delivery_readiness(&validation, &paths::text(&staged_step))?;
    let mut checked = json::obj(vec![("command", "run".into()), ("status", "success".into()), ("metrics", metrics.clone()), ("validation", validation.clone()),
        ("validation_profile", profile.as_str().into()), ("delivery_readiness", readiness.clone())]);
    if parts.truthy() { checked.set("parts", parts.clone()); }
    if groups.truthy() { checked.set("groups", groups.clone()); }
    if params.truthy() { checked.set("params", params.clone()); }
    if let Some(change) = &run.change {
        if let Some(blocked) = change.assess(&mut checked, &staged_step)? {
            let status = if text_at(&blocked, "status") == "staged" { 0 } else { 1 };
            return Err(respond(blocked, status));
        }
    }

    if dry_run {
        let mut out = json::obj(vec![("command", "run".into()), ("status", "success".into()), ("runtime", runtime.as_str().into()),
            ("output_type", output_type.as_str().into()), ("metrics", metrics), ("validation", validation), ("validation_profile", profile.as_str().into())]);
        if parts.truthy() { out.set("parts", parts); }
        if groups.truthy() { out.set("groups", groups); }
        if !warnings.is_empty() { out.set("warnings", Json::Arr(warnings)); }
        run.track().close(&mut out, run.total);
        return Ok(out);
    }

    let reservation = reserve(run, &label, "")?;
    let version = reservation.number;
    let dir = reservation.dir_name.clone();
    let folder = reservation.path.clone();
    copy_source(run, &script_path, &folder.join("script.py"))?;
    run.heartbeat("exporting STEP\u{2026}");
    move_file(&staged_step, &folder.join("output.step"))?;
    run.track().complete("export_step");

    // The core boundary: the STEP and its metadata are committed before any picture is made.
    let previous = build_core::find_prev_success(&versions).cloned();
    let previous_dir = match &previous { Some(p) => Some(run.call.layout.version_dir(p)?), None => None };
    let previous_step = previous_dir.as_ref().map(|d| d.join("output.step"));
    let comparison = auto_diff && previous_step.as_ref().map(|p| p.exists()).unwrap_or(false);
    let fast = !preview && !auto_diff && !open_view;
    let created = base::clock::utc_iso();
    let mut artifacts = json::obj(vec![
        ("geometry_manifest", artifact_state(true, "")),
        ("mesh_exports", artifact_state(export.is_some(), "No optional mesh exports requested.")),
        ("renders", artifact_state(render_spec.is_some(), "No explicit renders requested.")),
        ("preview", artifact_state(preview, "Preview disabled with --no-preview.")),
        ("parts_preview", artifact_state(preview && !shown.is_empty(), "No per-part preview work requested.")),
        ("viewer_glb", artifact_state(!fast, "Viewer artifacts disabled on the core-only fast path.")),
        ("diff", artifact_state(comparison, if !auto_diff { "Automatic comparison disabled with --no-diff." } else { "No previous successful STEP to compare." })),
        ("viewer", artifact_state(!fast, "Viewer artifacts disabled on the core-only fast path.")),
        ("browser", artifact_state(open_view, "Browser launch disabled with --no-view.")),
    ]);
    let inspect = !legacy_inspection(run);
    if !inspect { artifacts.remove("geometry_manifest"); }
    let step_name = format!("{}/output.step", dir);
    // The lock is not reentrant: each read takes it for one statement.
    let completed = run.track().completed_phases();
    let phase_timings = run.track().timings();
    let mut meta = json::obj(vec![
        ("command", "run".into()), ("status", "success".into()),
        ("core", json::obj(vec![("status", "success".into()), ("committed_at", created.as_str().into())])),
        ("version", version.into()), ("label", label.as_str().into()), ("runtime", runtime.as_str().into()), ("runtime_source", runtime_source.as_str().into()),
        ("output_type", output_type.as_str().into()), ("created", created.as_str().into()), ("script", format!("{}/script.py", dir).into()),
        ("outputs", json::obj(vec![("step", step_name.as_str().into()), ("script", format!("{}/script.py", dir).into())])),
        ("metrics", metrics.clone()), ("validation", validation.clone()), ("validation_profile", profile.as_str().into()),
        ("delivery_readiness", readiness.clone()), ("artifacts", artifacts),
        ("completed_phases", completed), ("phase_timings", phase_timings),
    ]);
    if parts.truthy() { meta.set("parts", parts.clone()); }
    if !at(&readiness, "ready").truthy() { meta.set("message", geom_build::readiness_message(&readiness).into()); }
    if groups.truthy() { meta.set("groups", groups.clone()); }
    if params.truthy() { meta.set("params", params.clone()); }
    if !warnings.is_empty() { meta.set("warnings", Json::Arr(warnings.clone())); }
    if comparison {
        meta.set("comparison_phases", Json::Obj(compare::PHASES.iter().map(|p| (p.to_string(), json::obj(vec![("status", "pending".into())]))).collect()));
    }
    if let Some(change) = &run.change { change.prepare(&mut meta, Some(&folder.join("output.step")))?; }
    if let Err(e) = commit(run, &reservation, &mut meta, manifest_entry(&reservation, &label, "success"), true) {
        if e.reason.as_str() != "promotion_refused" { return Err(e.into()); }
        let _ = std::fs::remove_dir_all(&folder);
        let mut payload = changes_core::promotion::refused_payload("run", &e);
        payload.set("label", label.as_str().into());
        return Err(respond(payload, 1));
    }
    run.track().lifecycle = Some(Lifecycle::new(folder.join("meta.json"), meta));

    let step_path = folder.join("output.step");
    if inspect {
        // IDs come from the delivered STEP. A failure here can't undo the version.
        run.heartbeat("indexing saved geometry IDs\u{2026}");
        started = run.track().start("geometry_manifest");
        let digest = std::fs::read(folder.join("script.py")).map(|d| versioning::sha256_hex(&d)).map_err(|e| e.to_string());
        let found = digest.and_then(|sha| geom_manifest::create_manifest(&step_path, version, &json::obj(vec![
            ("kind", "script".into()), ("filename", name.as_str().into()), ("sha256", sha.into()), ("runtime", runtime.as_str().into()),
            ("assembly_metadata", "derived_normalized_geometry".into())])));
        let shown_step = run.call.layout.response_path(&step_path);
        let mut tracker = run.track();
        if let Some(life) = tracker.lifecycle.as_mut() {
            match found {
                Ok(data) => {
                    if let Some(outputs) = life.meta.get_mut("outputs") { outputs.set("geometry_manifest", format!("{}/geometry_manifest.json", dir).into()); }
                    life.meta.set("geometry_manifest", geom_manifest::summary(&shown_step, &data));
                    life.set_artifact("geometry_manifest", "success", None)?;
                }
                Err(e) => {
                    life.set_artifact("geometry_manifest", "failed", Some(&e))?;
                    warnings.push(format!("Typed-ID inventory unavailable; the saved STEP/script remain usable. Use inspect --ids or import the saved STEP as a new baseline. {}", e).into());
                    life.meta.set("warnings", Json::Arr(warnings.clone()));
                    life.persist()?;
                }
            }
        }
        tracker.finish("geometry_manifest", started)?;
    }

    // Python writes the STL first and draws from the same triangles afterwards. Checking the source meshed our
    // shapes, so take them again, with the STL's triangles.
    let mut whole = whole;
    if staged_stl.exists() {
        let again = kernel::call("load_parts", &json::obj(vec![("path", paths::text(&staged_shapes).into())]))?;
        let fresh: Vec<Shape> = at(&again, "shapes").items().iter().filter_map(|s| s.int()).map(Shape).collect();
        if fresh.len() > shown.len() {
            whole = fresh[0];
            let single = shown.len() == 1;
            for (part, shape) in shown.iter_mut().zip(fresh.iter().skip(1)) { part.shape = if single { whole } else { *shape }; }
        }
    }
    let mut exports = Json::Obj(Vec::new());
    let mut mesh_validation = Json::Obj(Vec::new());
    if export.is_some() {
        run.heartbeat("exporting requested mesh formats\u{2026}");
        started = run.track().start("export_mesh");
        for format in &formats {
            let target = folder.join(format!("output.{}", format));
            match format.as_str() {
                "stl" => { if staged_stl.exists() { move_file(&staged_stl, &target)?; } }
                "glb" => geom_export::glb(whole, &paths::text(&target), geom_export::LINEAR_DEFLECTION, &glb_parts(&shown))?,
                _ => geom_export::obj(whole, &paths::text(&target), geom_export::LINEAR_DEFLECTION)?,
            }
            exports.set(format, format!("{}/output.{}", dir, format).into());
            let report = geom_export::written::validate_written_mesh(&paths::text(&target), None);
            let one = json::obj(vec![(format.as_str(), report.clone())]);
            mesh_validation.set(format, report);
            warnings.extend(geom_export::mesh_warnings(&one).into_iter().map(Json::from));
            let mut tracker = run.track();
            if let Some(life) = tracker.lifecycle.as_mut() {
                if let Some(outputs) = life.meta.get_mut("outputs") { outputs.update(exports.clone()); }
                life.meta.set("mesh_validation", mesh_validation.clone());
                if !warnings.is_empty() { life.meta.set("warnings", Json::Arr(warnings.clone())); }
                life.persist()?;
            }
        }
        run.track().finish("export_mesh", started)?;
    }

    let mut renders = Json::Obj(Vec::new());
    if render_spec.is_some() {
        run.heartbeat("rendering requested views\u{2026}");
        started = run.track().start("render_views");
        std::fs::create_dir_all(folder.join("renders")).map_err(|e| Fail::from(versioning::Error::os(e, &folder.join("renders"))))?;
        let scene = render::Scene::open(whole.0, &render_parts(&shown), render::Settings::new(800, 600))?;
        for view in &views {
            let title = match view {
                render::scene::View::Named(n) => n.clone(),
                render::scene::View::Angle(a, e) => format!("{}_{}", *a as i64, *e as i64),
            };
            scene.look(view, &render::scene::Camera::fitted())?;
            scene.save(&folder.join("renders").join(format!("{}.png", title)))?;
            renders.set(&title, format!("{}/renders/{}.png", dir, title).into());
        }
        let mut tracker = run.track();
        if let Some(life) = tracker.lifecycle.as_mut() { life.meta.set("renders", renders.clone()); }
        tracker.finish("render_views", started)?;
    }

    // With a comparison to draw, a forked copy draws the previews at the same time. It only writes picture files,
    // and the comparison meshes the current shapes itself, so the later mesh exports see the same triangles.
    let mut preview_name: Option<String> = None;
    let mut drawing = None;
    if preview {
        let ids: Vec<String> = shown.iter().map(|p| text_at(&p.entry, "id").to_string()).collect();
        run.heartbeat("rendering preview (4-view composite)\u{2026}");
        if !ids.is_empty() {
            run.heartbeat(&format!("rendering per-part previews ({} part{})\u{2026}", ids.len(), if ids.len() != 1 { "s" } else { "" }));
        }
        let pictures = Pictures { whole, rows: render_parts(&shown), ids, folder: folder.clone() };
        let before = run.track().completed.len();
        let beside = if comparison { beside::Beside::start(&pictures, &staged_shapes, &staging.0) } else { None };
        preview_name = Some(format!("{}/preview.png", dir));
        match beside {
            Some(beside) => {
                run.track().drawing = Some(Drawing { times: beside.times.clone(), at: before, dir: dir.clone(), ids: pictures.ids.clone() });
                drawing = Some((pictures, beside));
            }
            None => draw_here(run, &pictures, &mut shown, &dir)?,
        }
    }

    let parts = entries(&shown);

    let viewer_glb = folder.join("output.glb");
    let glb_name = format!("{}/output.glb", dir);
    if !fast {
        if !viewer_glb.exists() {
            run.heartbeat("exporting viewer GLB\u{2026}");
            started = run.track().start("export_viewer_glb");
            geom_export::glb(whole, &paths::text(&viewer_glb), geom_export::LINEAR_DEFLECTION, &glb_parts(&shown))?;
            let mut tracker = run.track();
            if let Some(life) = tracker.lifecycle.as_mut() { life.meta.set("viewer_glb", glb_name.as_str().into()); }
            tracker.finish("export_viewer_glb", started)?;
        } else {
            let mut tracker = run.track();
            if let Some(life) = tracker.lifecycle.as_mut() {
                life.meta.set("viewer_glb", glb_name.as_str().into());
                life.set_artifact("viewer_glb", "success", None)?;
            }
        }
    }

    let previous_label = previous.as_ref().map(|p| text_at(p, "label").to_string()).unwrap_or_default();
    let mut previous_parts: Vec<Json> = Vec::new();
    let mut part_changes: Option<Json> = None;
    let mut diff = Json::Null;
    let mut recorder = None;
    if comparison {
        let step = previous_step.clone().unwrap_or_default();
        let entries_now = run.track().lifecycle.as_ref().and_then(|l| l.meta.get("comparison_phases").cloned()).unwrap_or(Json::Null);
        let mut record = compare::Recorder::over(entries_now, observer(run.shared.clone()));
        run.heartbeat("loading prior comparison source\u{2026}");
        let mut previous_shape: Option<Shape> = None;
        let mut previous_render: Option<Vec<render::Part>> = None;
        let phase = record.start("source_loading");
        let loaded = (|| -> Result<(), String> {
            let meta_path = previous_dir.clone().unwrap_or_default().join("meta.json");
            let saved = project::read_json(&meta_path).ok();
            previous_parts = saved.as_ref().map(|m| at(m, "parts").items().to_vec()).unwrap_or_default();
            if !previous_parts.iter().all(|p| p.is_obj()) { previous_parts = Vec::new(); }
            part_changes = Some(viewer::render::part_change_summary(&previous_parts, parts.items(), &previous_label));
            let shape = geom_step::load(&paths::text(&step), None)?;
            previous_shape = Some(shape);
            if previous_parts.iter().any(|p| !at(p, "color").is_null()) {
                match render::parts::saved_render_parts(shape.0, &Json::Arr(previous_parts.clone())) {
                    Ok(found) => previous_render = found,
                    Err(e) => warnings.push(format!("Could not restore previous part colors: {}", e).into()),
                }
                if previous_render.is_none() {
                    warnings.push("Previous part colors were not restored: saved measurements did not unambiguously cover the reloaded STEP. The complete previous model is shown without per-part colors.".into());
                }
            }
            Ok(())
        })();
        match loaded {
            Ok(()) => record.finish(phase, "success", ""),
            Err(e) => {
                record.finish(phase, "failed", &e);
                warnings.push(format!("Could not load the prior comparison source: {}", e).into());
            }
        }
        let current_parts = render_parts(&shown);
        let before: Vec<render::Part> = previous_render.unwrap_or_default();
        {
            let input = compare::Automatic { previous: previous_shape, current: whole, previous_parts: &before, current_parts: &current_parts,
                previous_label: &previous_label, label: &label, version_dir: &folder, dir_name: &dir, imported: false };
            let total = run.total;
            diff = compare::automatic(&input, &mut record, &mut |note| match note {
                compare::Note::Heartbeat(message) => eprintln!("[agentcad] {} (+{:.1}s)", message, total.elapsed().as_secs_f64()),
                compare::Note::Warning(w) => warnings.push(w.into()),
            });
        }
        let mut tracker = run.track();
        if let Some(life) = tracker.lifecycle.as_mut() {
            life.meta.set("comparison_phases", record.entries.clone());
            if diff.truthy() && compare::useful(&diff) {
                life.meta.set("diff", diff.clone());
                life.set_artifact("diff", "success", None)?;
            } else {
                life.set_artifact("diff", "unavailable", Some("Comparison artifacts could not be generated."))?;
            }
        }
        recorder = Some(record);
    }

    if let Some((pictures, beside)) = drawing.take() {
        let drawn = beside.join();
        let noted = { let mut tracker = run.track(); if drawn { tracker.settle_previews()?; } tracker.drawing.take().is_none() };
        if drawn && noted {
            for part in shown.iter_mut() { let id = text_at(&part.entry, "id").to_string(); part.entry.set("preview", format!("{}/parts/{}.png", dir, id).into()); }
        } else {
            // The other process failed or hung: draw here, so that a failure is reported as it is without one.
            draw_here(run, &pictures, &mut shown, &dir)?;
        }
    }
    let parts = entries(&shown);

    // The prior GLB for the viewer's comparison modes, made now if that version has none.
    let mut previous_glb: Option<PathBuf> = None;
    if auto_diff {
        if let Some(prior) = &previous_dir {
            let candidate = prior.join("output.glb");
            if candidate.exists() { previous_glb = Some(candidate); }
            else if prior.join("output.step").exists() {
                let made = geom_step::load(&paths::text(&prior.join("output.step")), None)
                    .and_then(|shape| geom_export::glb(shape, &paths::text(&candidate), geom_export::LINEAR_DEFLECTION, &[]));
                if made.is_ok() { previous_glb = Some(candidate); }
            }
        }
    }

    let home = viewer::live::Home::for_layout(&run.call.layout)?;
    let root = run.call.layout.build_root.clone();
    let this_model = json::obj(vec![("version", version.into()), ("label", label.as_str().into())]);
    let models = match (&previous_glb, &previous) {
        (Some(_), Some(p)) => json::obj(vec![("a", json::obj(vec![("version", at(p, "version").clone()), ("label", at(p, "label").clone())])), ("b", this_model)]),
        _ => json::obj(vec![("a", this_model)]),
    };
    let context = viewer::canonical::build_viewer_context(&home, &viewer::canonical::Context { root: Some(root.clone()), label: Some(label.as_str().into()),
        kind: "version".to_string(), version: Some(version.into()), models: Some(models), ensure_live_url: open_view && !fast, ..Default::default() })?;
    if let Some(life) = run.track().lifecycle.as_mut() { life.meta.set("viewer_context", context.clone()); }
    let mut viewer_name: Option<String> = None;
    if !fast {
        run.heartbeat("writing viewer.html\u{2026}");
        let beside = |key: &str, file: &str| -> Option<PathBuf> { if diff.get(key).is_some() { Some(folder.join(file)) } else { None } };
        let both = previous_glb.is_some();
        let page = viewer::render::Page {
            glb_a: Some(previous_glb.clone().unwrap_or(viewer_glb.clone())), glb_b: if both { Some(viewer_glb.clone()) } else { None },
            label_a: Some(if both { previous_label.clone() } else { label.clone() }), label_b: Some(if both { label.clone() } else { String::new() }),
            default_mode: (if both { "side-by-side" } else { "single-a" }).to_string(),
            preview_png: preview_name.as_ref().map(|_| folder.join("preview.png")),
            diff_side_png: beside("side_by_side", "diff_side.png"), diff_overlay_png: beside("overlay", "diff_overlay.png"),
            diff_volume_png: beside("volume_png", "diff_volume.png"), parts: parts.items().to_vec(),
            parts_model: (if both { "b" } else { "a" }).to_string(), part_changes: part_changes.clone(), groups: groups.items().to_vec(),
            viewer_context: Some(context.clone()), previous_parts: previous_parts.clone(), ..Default::default()
        };
        match recorder.as_mut() {
            Some(record) => {
                let phase = record.start("viewer_generation");
                let written = viewer::render::render_unified(&folder.join("viewer.html"), &page);
                match &written { Ok(()) => record.finish(phase, "success", ""), Err(e) => record.finish(phase, "failed", e) }
                written?;
            }
            None => {
                started = run.track().start("viewer_generation");
                viewer::render::render_unified(&folder.join("viewer.html"), &page)?;
                run.track().finish("viewer_generation", started)?;
            }
        }
        viewer_name = Some(format!("{}/viewer.html", dir));
        let mut tracker = run.track();
        if let Some(life) = tracker.lifecycle.as_mut() {
            life.meta.set("viewer", viewer_name.clone().into());
            life.meta.set("viewer_glb", glb_name.as_str().into());
            life.set_artifact("viewer", "success", None)?;
        }
    }

    let started_ns = base::clock::now_ns() - run.total.elapsed().as_nanos() as i64;
    let (project_viewer, opened) = {
        let mut tracker = run.track();
        let life = tracker.lifecycle.as_mut().ok_or_else(|| Fail::Raise("RuntimeError: no committed version".to_string()))?;
        build_core::open_viewer(life, &home, &root, &folder, viewer_name.is_some(), open_view, Some(started_ns))?
    };

    let mut tracker = run.track();
    let completed = tracker.completed_phases();
    let timings_now = tracker.timings();
    let life = tracker.lifecycle.as_mut().ok_or_else(|| Fail::Raise("RuntimeError: no committed version".to_string()))?;
    if parts.truthy() { life.meta.set("parts", parts.clone()); }
    if groups.truthy() { life.meta.set("groups", groups.clone()); }
    if params.truthy() { life.meta.set("params", params.clone()); }
    if !warnings.is_empty() { life.meta.set("warnings", Json::Arr(warnings.clone())); }
    if let Some(p) = &preview_name { life.meta.set("preview", p.as_str().into()); }
    if diff.truthy() { life.meta.set("diff", diff.clone()); }
    if let Some(v) = &viewer_name { life.meta.set("viewer", v.as_str().into()); life.meta.set("viewer_glb", glb_name.as_str().into()); }
    if renders.truthy() { life.meta.set("renders", renders.clone()); }
    life.meta.set("completed_phases", completed);
    life.meta.set("phase_timings", timings_now);
    life.finish_pending("Optional artifact was not needed.")?;

    let mut outputs = json::obj(vec![("step", step_name.as_str().into()), ("script", format!("{}/script.py", dir).into())]);
    if let Some(m) = at(&life.meta, "outputs").get("geometry_manifest") { outputs.set("geometry_manifest", m.clone()); }
    outputs.update(exports);
    let mut out = json::obj(vec![("command", "run".into()), ("status", "success".into()), ("core", at(&life.meta, "core").clone()),
        ("artifacts", at(&life.meta, "artifacts").clone()), ("runtime", runtime.as_str().into()), ("output_type", output_type.as_str().into()),
        ("version", version.into()), ("label", label.as_str().into()), ("outputs", outputs)]);
    if let Some(manifest) = life.meta.get("geometry_manifest") {
        out.set("geometry_manifest", manifest.clone());
        let argument = shlex::quote(&run.call.layout.response_path(&step_path));
        out.set("next_actions", json::arr(vec![Json::from(format!("agentcad inspect {} --report", argument)), at(manifest, "lookup_example").clone()]));
    }
    out.set("metrics", metrics);
    out.set("validation", validation);
    out.set("validation_profile", profile.as_str().into());
    out.set("delivery_readiness", at(&life.meta, "delivery_readiness").clone());
    for field in ["geometry_readiness", "intent_validation"] { if let Some(v) = life.meta.get(field) { out.set(field, v.clone()); } }
    if mesh_validation.truthy() { out.set("mesh_validation", mesh_validation); }
    if parts.truthy() { out.set("parts", parts.clone()); }
    if groups.truthy() { out.set("groups", groups); }
    if params.truthy() { out.set("params", params); }
    if !warnings.is_empty() { out.set("warnings", Json::Arr(warnings)); }
    if let Some(record) = &recorder { out.set("comparison_phases", record.entries.clone()); }
    if let Some(p) = &preview_name { out.set("preview", p.as_str().into()); }
    if diff.truthy() { out.set("diff", diff.clone()); }
    if let Some(v) = &viewer_name {
        out.set("viewer", v.as_str().into());
        out.set("viewer_glb", glb_name.as_str().into());
        out.set("viewer_opened", opened.into());
    }
    if renders.truthy() { out.set("renders", renders); }
    if let Some(v) = &viewer_name {
        let mut hint = if previous_glb.is_some() { format!("Review {} in the browser \u{2014} A is the previous run, B is this run, with side-by-side and overlay ready.", v) }
            else { format!("Review {} in the browser.", v) };
        if let Some(url) = project_viewer.as_ref().and_then(|p| p.get("url")).filter(|u| u.truthy()) {
            hint = format!("Live project: {} \u{2014} updates automatically. Version snapshot: {}", versioning::py_str(url), hint);
        }
        out.set("hint", hint.into());
    }
    if let Some(viewer_row) = &project_viewer {
        let has_parts = parts.truthy() || part_changes.as_ref().map(|c| c.truthy()).unwrap_or(false);
        out.set("project_viewer", viewer_row.clone());
        out.set("viewer_capabilities", viewer::canonical::viewer_capabilities(viewer_row, previous_glb.is_some(), has_parts, preview_name.is_some() || diff.truthy(), false));
        out.set("context", viewer::canonical::viewer_handoff_context(&run.call.layout, &version.into(), None, &label.as_str().into(), None, &[]));
    }
    tracker.close(&mut out, run.total);
    Ok(out)
}

/// What the previews are drawn from.
pub struct Pictures { pub whole: Shape, pub rows: Vec<render::Part>, pub ids: Vec<String>, pub folder: PathBuf }

impl Pictures {
    pub fn composite(&self) -> Result<(), String> {
        render::compose::render_composite_4view(self.whole.0, &self.folder.join("preview.png"), 512, &self.rows, true)
    }

    pub fn each(&self) -> Result<(), String> {
        let parts_dir = self.folder.join("parts");
        std::fs::create_dir_all(&parts_dir).map_err(|e| format!("OSError: {}", e))?;
        for (id, row) in self.ids.iter().zip(self.rows.iter()) {
            render::scene::render_part_previews(&[(id.clone(), row.clone())], &parts_dir)?;
        }
        Ok(())
    }
}

/// The previews drawn by this process, one phase after the other.
fn draw_here(run: &mut Run, pictures: &Pictures, shown: &mut [Shown], dir: &str) -> Step<()> {
    let mut started = run.track().start("preview");
    pictures.composite()?;
    {
        let mut tracker = run.track();
        if let Some(life) = tracker.lifecycle.as_mut() { life.meta.set("preview", format!("{}/preview.png", dir).into()); }
        tracker.finish("preview", started)?;
    }
    if pictures.ids.is_empty() { return Ok(()); }
    started = run.track().start("parts_preview");
    pictures.each()?;
    for part in shown.iter_mut() {
        let id = text_at(&part.entry, "id").to_string();
        part.entry.set("preview", format!("{}/parts/{}.png", dir, id).into());
    }
    let mut tracker = run.track();
    if let Some(life) = tracker.lifecycle.as_mut() { life.meta.set("parts", entries(shown)); }
    tracker.finish("parts_preview", started)?;
    Ok(())
}

/// Keeps a retried key in the mode that it was first run in (`guard_retry`).
fn legacy_inspection(run: &Run) -> bool {
    run.request.as_ref().map(|r| at(&r.semantic, "experimental_inspect").bool() == Some(false)).unwrap_or(false)
}

fn move_file(from: &Path, to: &Path) -> Step<()> {
    if std::fs::rename(from, to).is_ok() { return Ok(()); }
    std::fs::copy(from, to).map_err(|e| Fail::from(versioning::Error::os(e, from)))?;
    let _ = std::fs::remove_file(from);
    Ok(())
}

/// `_bounded_script_output`: the last 4000 characters of what the script printed.
fn bounded_output(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= 4000 { return text.to_string(); }
    let mut tail = &chars[chars.len() - 4000..];
    if let Some(newline) = tail.iter().position(|c| *c == '\n') { if newline + 1 < tail.len() { tail = &tail[newline + 1..]; } }
    let kept: String = tail.iter().collect();
    format!("[{} earlier characters omitted]\n{}", chars.len() - tail.len(), kept)
}

/// Keeps the tracker and `meta.json` in step with the comparison's phases.
fn observer(shared: Shared) -> Box<dyn FnMut(compare::Event)> {
    let mut started: Vec<(String, Instant)> = Vec::new();
    Box::new(move |event| {
        let mut tracker = match shared.lock() { Ok(t) => t, Err(p) => p.into_inner() };
        let _ = tracker.settle_previews();
        match event {
            compare::Event::Started(name) => { started.push((name.to_string(), tracker.start(name))); }
            compare::Event::Finished(name, entries) => {
                let entry = entries.get(name).unwrap_or(entries);
                if let Some(duration) = entry.get("duration_ms") {
                    tracker.mark(&format!("{}_ms", name), duration.clone());
                    if text_at(entry, "status") != "failed" { tracker.complete(name); }
                }
                let completed = tracker.completed_phases();
                let timings = tracker.timings();
                if let Some(life) = tracker.lifecycle.as_mut() {
                    life.meta.set("completed_phases", completed);
                    life.meta.set("phase_timings", timings);
                    if let Some(phases) = life.meta.get_mut("comparison_phases") { phases.set(name, entry.clone()); }
                    let _ = life.persist();
                }
            }
        }
    })
}
