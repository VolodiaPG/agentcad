//! `agentcad measure` (commands/measure.py).
use base::json::{self, Json};
use std::path::Path;
use base::{paths, pyfmt, shlex};
use geom_base::{ask, list, num, point, Shape};
use project::{say, Ctx, Outcome, Stop};

pub const DEFAULT_FEATURE_LIMIT: i64 = 100;

/// The keyword arguments of `measure_tier0_payload`.
pub struct Options {
    pub with_features: bool,
    pub cylinders_only: bool,
    pub diameter: Option<f64>,
    pub diameter_tolerance: f64,
    pub axis: Option<String>,
    /// None for `--no-limit`.
    pub feature_limit: Option<i64>,
    pub probe_boxes: Vec<Json>,
    pub precise_cylinders: bool,
}

impl Options {
    pub fn new() -> Options {
        Options { with_features: false, cylinders_only: false, diameter: None, diameter_tolerance: 0.5, axis: None,
            feature_limit: Some(DEFAULT_FEATURE_LIMIT), probe_boxes: Vec::new(), precise_cylinders: false }
    }
}

fn round_to(value: f64, precision: f64) -> f64 { pyfmt::round(geom_base::round_even(value / precision) * precision, 6) }

struct Cylinder { diameter: f64, direction: [f64; 3], center: [f64; 3], label: &'static str }

fn axis_label(d: [f64; 3]) -> &'static str {
    let axes: [(&str, [f64; 3]); 3] = [("+x", [1.0, 0.0, 0.0]), ("+y", [0.0, 1.0, 0.0]), ("+z", [0.0, 0.0, 1.0])];
    for (label, a) in axes { if geom_base::sum(&[d[0] * a[0], d[1] * a[1], d[2] * a[2]]) > 0.99 { return label; } }
    "other"
}

/// `_cylindrical_features`: cylinders grouped by diameter and axis. Split faces of one hole count once.
pub fn cylindrical_features(shape: Shape) -> Result<Vec<Json>, String> {
    let precision = 0.1;
    let answer = ask("geom_cylinders", shape, vec![("explorer", true.into())])?;
    let mut unique: Vec<Cylinder> = Vec::new();
    for face in list(&answer, "rows") {
        let raw = point(face.get("direction"));
        let at = point(face.get("location"));
        let mut coords = raw;
        if let Some(first) = coords.iter().copied().find(|v| v.abs() > 1e-9) { if first < 0.0 { coords = [-coords[0], -coords[1], -coords[2]]; } }
        let direction = [round_to(coords[0], precision), round_to(coords[1], precision), round_to(coords[2], precision)];
        let dot = geom_base::sum(&[at[0] * raw[0], at[1] * raw[1], at[2] * raw[2]]);
        let center = [round_to(at[0] - dot * raw[0], precision), round_to(at[1] - dot * raw[1], precision), round_to(at[2] - dot * raw[2], precision)];
        let diameter = round_to(num(face, "radius") * 2.0, precision);
        if unique.iter().any(|c| c.diameter == diameter && c.direction == direction && c.center == center) { continue; }
        unique.push(Cylinder { diameter, direction, center, label: axis_label(direction) });
    }
    let mut buckets: Vec<(f64, &str, [f64; 3], Vec<[f64; 3]>)> = Vec::new();
    for item in &unique {
        let at = match buckets.iter().position(|b| b.0 == item.diameter && b.1 == item.label && b.2 == item.direction) {
            Some(i) => i,
            None => { buckets.push((item.diameter, item.label, item.direction, Vec::new())); buckets.len() - 1 }
        };
        buckets[at].3.push(item.center);
    }
    buckets.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(b.1)));
    Ok(buckets.into_iter().map(|(diameter, label, direction, mut centers)| {
        centers.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut row = json::obj(vec![("diameter_mm", diameter.into()), ("count", centers.len().into()), ("axis", label.into()),
            ("representative_centers", Json::Arr(centers.iter().map(|c| geom_base::xyz(*c)).collect()))]);
        if label == "other" { row.set("direction", geom_base::xyz(direction)); }
        row
    }).collect())
}

/// `validity_from_metrics`: the compact validity section of the review commands.
pub fn validity_from_metrics(metrics: &Json, report: Option<&Json>) -> Json {
    let mut summary = json::obj(vec![("is_valid", metrics.get("is_valid").cloned().unwrap_or(Json::Null))]);
    if let Some(report) = report {
        summary.set("first_failure", report.get("first_failure").cloned().unwrap_or(Json::Null));
        summary.set("profile", report.get("profile").cloned().unwrap_or(Json::Null));
        if report.get("is_valid").and_then(|v| v.bool()) != Some(true) {
            if let Some(m) = report.get("message").filter(|m| m.truthy()) { summary.set("message", m.clone()); }
        }
    }
    summary
}

/// `measure_tier0_payload`: the measurement of a STEP or BREP file. The error is the exception's text.
pub fn payload(file_path: &str, detection: &Json, options: &Options) -> Result<Json, String> {
    // Validate and hash one private copy, so that the verdict is about the bytes that were loaded.
    let scratch = geom_validation::worker::scratch("agentcad-measure-").map_err(|e| e.to_string())?;
    let measured = measure_snapshot(file_path, detection, options, &scratch);
    let _ = std::fs::remove_dir_all(&scratch);
    measured
}

fn measure_snapshot(file_path: &str, detection: &Json, options: &Options, scratch: &std::path::Path) -> Result<Json, String> {
    let snapshot = paths::text(&scratch.join(format!("source{}", geom_step::suffix(file_path))));
    std::fs::copy(file_path, &snapshot).map_err(|e| e.to_string())?;
    let format = detection.get("format").and_then(|f| f.str());
    let shape = geom_step::load(&snapshot, format)?;
    let (metrics, report) = geom_build::validated_metrics(shape, "deliverable", None)?;
    let mut readiness = geom_build::file_delivery_readiness(&report, &snapshot)?;
    let solid_count = geom_base::int(&geom_topo::topology_counts(shape)?, "solids");
    let cylinders: Vec<Json> = cylindrical_features(shape)?.into_iter().filter(|f| {
        if let Some(d) = options.diameter { if (num(f, "diameter_mm") - d).abs() > options.diameter_tolerance { return false; } }
        match &options.axis { Some(a) => f.get("axis").and_then(|x| x.str()) == Some(a.as_str()), None => true }
    }).collect();

    let next: Vec<String> = if options.cylinders_only {
        vec!["read cylindrical_features for diameter, count, axis, and representative centers".to_string(),
            format!("agentcad measure {} --features --limit 500 \u{2014} include bounded face/edge measurements", file_path)]
    } else {
        vec!["read metrics.dimensions and feature_summary \u{2014} use the included measurement fields before switching to inspect".to_string(),
            format!("agentcad inspect {} --ids \u{2014} get feature IDs for targeted edits", file_path)]
    };
    let field = |key: &str| detection.get(key).cloned().unwrap_or(Json::Null);
    let mut payload = json::obj(vec![
        ("command", "measure".into()), ("status", "success".into()), ("file", file_path.into()), ("format_detected", field("format")),
        ("extension", field("extension")), ("size_bytes", field("size_bytes")), ("metrics", metrics.clone()), ("validation", report),
        ("delivery_readiness", readiness.clone()), ("cylindrical_features", Json::Arr(cylinders)), ("next_actions", json::arr(next)), ("more_at", "agentcad docs measure".into()),
    ]);
    if options.precise_cylinders { payload.set("precise_cylinders", Json::Arr(geom_features::extract_cylinders(shape)?)); }
    if !options.probe_boxes.is_empty() { payload.set("material_volumes", Json::Arr(geom_features::material_volumes(shape, &options.probe_boxes)?)); }

    let errors: Vec<String> = list(&metrics, "validity_errors").iter().filter_map(|e| e.str().map(|s| s.to_string())).collect();
    let risk = geom_risk::classify(geom_base::int(&metrics, "face_count"), geom_base::int(&metrics, "edge_count"),
        metrics.get("is_valid").map(|v| v.truthy()).unwrap_or(false), 0, &errors);
    let high = risk.as_ref().and_then(|r| r.get("edit_risk")).and_then(|r| r.str()) == Some("high");
    if let Some(risk) = risk {
        payload.update(risk);
        if high {
            payload.set("next_actions", json::arr(vec!["read metrics.is_valid and edit_risk \u{2014} this input is high edit-risk",
                "follow recommended_workflow before attempting any edit; do not start with load_step() + boolean/fillet"]));
        }
    }
    if solid_count == 0 {
        payload.set("notes", json::arr(vec![geom_risk::NO_SOLID_BODY_NOTE]));
        let rebuild = if high { "follow recommended_workflow \u{2014} rebuild a solid from usable profiles or faces instead of attempting normal solid edits" }
            else { "agentcad docs helpers \u{2014} rebuild a solid with an extrusion, loft_sections, or another parametric construction" };
        payload.set("next_actions", json::arr(vec![format!("agentcad view {} \u{2014} inspect which surfaces or profiles are usable", file_path), rebuild.to_string()]));
    }
    if options.diameter.is_some() || options.axis.is_some() || options.cylinders_only {
        let mut query = json::obj(vec![]);
        if let Some(d) = options.diameter { query.set("diameter_mm", d.into()); query.set("diameter_tolerance_mm", options.diameter_tolerance.into()); }
        if let Some(a) = &options.axis { query.set("axis", a.as_str().into()); }
        if options.cylinders_only { query.set("cylinders_only", true.into()); }
        payload.set("query", query);
    }

    let mut truncations: Vec<Json> = Vec::new();
    if !options.cylinders_only {
        let summary = geom_topo::summary_entries(shape, options.feature_limit)?;
        if let Some(cut) = summary.get("id_truncation") {
            for field in list(cut, "fields") {
                let get = |key: &str| field.get(key).cloned().unwrap_or(Json::Null);
                truncations.push(json::obj(vec![("path", format!("feature_summary.{}.ids", field.get("path").and_then(|p| p.str()).unwrap_or("")).into()),
                    ("limit_per_cluster", get("limit_per_cluster")), ("truncated_clusters", get("truncated_clusters")), ("omitted", get("omitted_ids"))]));
            }
        }
        payload.set("feature_summary", summary);
    }
    if options.with_features && !options.cylinders_only {
        let counts = geom_topo::topology_counts(shape)?;
        let limit = options.feature_limit;
        let solids = geom_topo::solid_entries(shape, limit)?;
        let faces = geom_topo::face_entries(shape, limit, false)?;
        let edges = geom_topo::edge_entries(shape, limit)?;
        if limit.is_some() {
            for (name, returned) in [("solids", solids.len()), ("faces", faces.len()), ("edges", edges.len())] {
                let total = geom_base::int(&counts, name);
                let returned = returned as i64;
                if returned < total {
                    truncations.push(json::obj(vec![("path", format!("features.{}", name).into()), ("returned", returned.into()), ("total", total.into()), ("omitted", (total - returned).into())]));
                }
            }
        }
        payload.set("features", json::obj(vec![("solids", Json::Arr(solids)), ("faces", Json::Arr(faces)), ("edges", Json::Arr(edges))]));
    }
    if !truncations.is_empty() {
        let mut commands = vec![format!("agentcad measure {} --cylinders-only", file_path)];
        let flag = if options.with_features { " --features" } else { "" };
        commands.push(format!("agentcad measure {}{} --limit 500", file_path, flag));
        commands.push(format!("agentcad measure {}{} --no-limit", file_path, flag));
        payload.set("truncation", json::obj(vec![("limited", true.into()), ("limit", options.feature_limit.into()), ("fields", Json::Arr(truncations)),
            ("recommended_commands", json::arr(commands))]));
    }

    let unchanged = geom_build::file_sha256(file_path).ok().as_ref().map(|s| s.as_str()) == readiness.get("artifact_sha256").and_then(|s| s.str());
    if !unchanged {
        readiness.set("ready", false.into());
        let mut reasons = list(&readiness, "blocking_reasons").to_vec();
        reasons.push("source_changed_during_measurement".into());
        readiness.set("blocking_reasons", Json::Arr(reasons));
        payload.set("delivery_readiness", readiness);
        payload.set("message", "The source file changed during measurement; not ready for delivery. These measurements and the receipt hash describe the earlier snapshot. Rerun measure on the current file before using it.".into());
        payload.set("next_actions", json::arr(vec![format!("agentcad measure {} --no-daemon \u{2014} measure the current file again", shlex::quote(file_path))]));
    } else {
        payload.set("message", geom_build::readiness_message(&readiness).into());
    }
    changes_core::intent::project_intent(&mut payload, Path::new(file_path)).map_err(|e| e.message)?;
    Ok(payload)
}

/// The response for a file whose first bytes disagree with its extension.
pub fn malformed(command: &str, detection: &Json) -> Json {
    let word = |key: &str| detection.get(key).map(|v| geom_base::py_str(v)).unwrap_or("None".to_string());
    let (expected, actual) = (word("expected_format"), word("format"));
    let (message, suggestion) = if actual.as_str() == "html" {
        (format!("Extension is .{} but content is HTML \u{2014} likely a failed download (error page saved instead of the CAD file).", expected),
            "Re-download the file; verify the source URL returns the CAD file, not HTML.".to_string())
    } else {
        (format!("Extension claims '{}' but content looks like '{}'. File appears mislabeled or corrupted.", expected, actual),
            format!("Re-export as {} from your CAD tool, or rename to match the real format.", expected))
    };
    let field = |key: &str| detection.get(key).cloned().unwrap_or(Json::Null);
    json::obj(vec![("command", command.into()), ("status", "malformed".into()), ("format_detected", field("format")), ("expected_format", field("expected_format")),
        ("extension", field("extension")), ("size_bytes", field("size_bytes")), ("message", message.into()), ("suggestion", suggestion.into())])
}

/// The response when a recognized file can't be measured.
pub fn unparsed(command: &str, detection: &Json, why: &str) -> Json {
    let field = |key: &str| detection.get(key).cloned().unwrap_or(Json::Null);
    let format = detection.get("format").map(|v| geom_base::py_str(v)).unwrap_or_default();
    json::obj(vec![("command", command.into()), ("status", "malformed".into()), ("format_detected", field("format")), ("extension", field("extension")),
        ("size_bytes", field("size_bytes")),
        ("message", format!("Recognized as {} but the parser couldn't measure it: {}. The file may be incomplete or corrupted.", format, why).into()),
        ("suggestion", "Re-export from your CAD tool; the file may be incomplete or corrupted.".into())])
}

/// `Path(p).absolute()`.
fn absolute(file: &str) -> String {
    let shown = geom_step::posix(file);
    if shown.starts_with('/') { return shown; }
    let cwd = paths::text(&paths::cwd());
    if shown.as_str() == "." { cwd } else { format!("{}/{}", cwd.trim_end_matches('/'), shown) }
}

pub fn run(ctx: &mut Ctx, args: &cli::Args) -> Outcome {
    let file = args.str("file").unwrap_or("").to_string();
    let detection = geom_step::detect::detect(&file);
    let category = detection.get("category").and_then(|c| c.str()).unwrap_or("").to_string();
    let format = detection.get("format").cloned().unwrap_or(Json::Null);
    let extension = detection.get("extension").cloned().unwrap_or(Json::Null);
    let size = detection.get("size_bytes").cloned().unwrap_or(Json::Null);
    let report = |status: &str, format: Json, rest: Vec<(&str, Json)>| {
        let mut items = vec![("command", Json::from("measure")), ("status", status.into()), ("format_detected", format)];
        for item in rest { items.push(item); }
        json::obj(items)
    };
    let extra = |message: String, suggestion: &str| vec![("extension", extension.clone()), ("size_bytes", size.clone()), ("message", message.into()), ("suggestion", suggestion.into())];
    let name = format.str().unwrap_or("").to_string();
    let shown = extension.str().unwrap_or("").to_string();
    match category.as_str() {
        "missing" => Err(ctx.fail(report("error", Json::Null, vec![("message", format!("File '{}' not found.", file).into()), ("suggestion", "Check the path and pass a STEP/STP/BREP file.".into())]))),
        "not_a_file" => {
            let reason = detection.get("reason").and_then(|r| r.str()).unwrap_or("not_a_regular_file").to_string();
            Err(ctx.fail(report("error", Json::Null, vec![("message", format!("Path '{}' is not a regular file ({}).", file, reason).into()), ("suggestion", "Pass a path to a STEP/STP/BREP file.".into())])))
        }
        "empty" => Err(ctx.fail(report("empty", format.clone(), vec![("extension", extension.clone()), ("size_bytes", Json::Int(0)), ("message", format!("File '{}' is empty.", file).into()),
            ("suggestion", "Re-export from your CAD tool; the file may be a failed write.".into())]))),
        "malformed" => Err(ctx.fail(malformed("measure", &detection))),
        "unknown_format" => { ctx.emit(report("unknown_format", format.clone(), extra(format!("agentcad doesn't recognize extension '{}'.", shown), "Supported measurement formats: .step .stp .brep."))); Ok(()) }
        "display_format" => { ctx.emit(report("display_format", format.clone(), extra(format!("{} is a display/export format, not source CAD geometry.", name.to_uppercase()), "Measure the source STEP/STP/BREP file instead."))); Ok(()) }
        "tier2_recognized" => { ctx.emit(report("recognized_deferred", format.clone(), extra(format!("Format '{}' is recognized but not measurable in agentcad's v0 scope.", name), "Convert to STEP/STP/BREP first, then run `agentcad measure`."))); Ok(()) }
        "tier1_mesh" => {
            let mut rest = extra("STL is a triangle mesh; agentcad measure reports B-rep dimensions from STEP/STP/BREP source geometry.".to_string(), "Re-export the model as STEP/STP/BREP for semantic measurements.");
            rest.insert(2, ("editable", false.into()));
            ctx.emit(report("limited", format.clone(), rest));
            Ok(())
        }
        "tier0_brep" => {
            let path = absolute(&file);
            let mut options = Options::new();
            options.with_features = args.flag("with_features");
            options.cylinders_only = args.flag("cylinders_only");
            options.diameter = args.num("diameter");
            options.diameter_tolerance = args.num("diameter_tolerance").unwrap_or(0.5);
            options.axis = args.str("axis").map(|s| s.to_string());
            options.feature_limit = if args.flag("no_limit") { None } else { Some(args.int("feature_limit").unwrap_or(DEFAULT_FEATURE_LIMIT)) };
            match payload(&path, &detection, &options) {
                Ok(p) => { ctx.emit(p); Ok(()) }
                Err(why) => Err(ctx.fail(unparsed("measure", &detection, &why))),
            }
        }
        other => Err(ctx.fail(report("error", Json::Null, vec![("message", format!("Unhandled file category '{}'.", other).into())]))),
    }
}
