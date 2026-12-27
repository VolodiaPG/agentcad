//! inspection_report.py and inspection_samples.py: a bounded summary with a retrievable sample bundle.
use crate::cache::Lease;
use crate::util;
use crate::Failure;
use base::json::{self, Json};
use base::{paths, pyfmt, shlex};
use geom_manifest::{digest, Baseline, MANIFEST_NAME};
use project::Layout;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const REPORT_REVISION: &str = "inspection-report-v2";
pub const DEFAULT_TEXT_BUDGET: i64 = 2000;
pub const MAX_IMAGES: i64 = 9;

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }
fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }

/// A verified baseline that several images of one report share.
#[derive(Default)]
pub struct Session { pub context: Option<Baseline>, pub report_scope: bool }

impl Session {
    pub fn context(&mut self, step: &str, manifest_id: &str) -> Result<&Baseline, Failure> {
        if self.context.as_ref().map(|c| c.manifest_id() != manifest_id).unwrap_or(true) {
            self.context = Some(Baseline::load(Path::new(step)).map_err(Failure::value)?);
        }
        self.context.as_ref().ok_or_else(|| Failure::value("no baseline".to_string()))
    }
}

fn quality(meta: &Json) -> Json {
    let empty = json::obj(vec![]);
    let validation = meta.get("validation").filter(|v| v.is_obj()).unwrap_or(&empty);
    let metrics = meta.get("metrics").filter(|v| v.truthy()).unwrap_or(&empty);
    let layers = validation.get("layers").filter(|v| v.truthy() && v.is_obj()).unwrap_or(&empty);
    let statuses: Vec<(String, Json)> = layers.entries().iter().filter(|(_, l)| l.is_obj()).map(|(n, l)| (n.clone(), field(l, "status"))).collect();
    json::obj(vec![("status", if validation.truthy() { "available" } else { "not_available" }.into()), ("profile", field(validation, "profile")),
        ("is_valid", field(validation, "is_valid")), ("reliable", if metrics.is_obj() { field(metrics, "reliable") } else { Json::Null }),
        ("layers", Json::Obj(statuses))])
}

pub fn read_meta(step: &str) -> Json {
    std::fs::read_to_string(geom_manifest::sibling(step, "meta.json")).ok().and_then(|t| json::parse(&t).ok()).filter(|d| d.is_obj())
        .unwrap_or_else(|| json::obj(vec![]))
}

/// `analysis_inputs`
pub fn analysis_inputs(saved: &Json, meta: &Json) -> Json {
    let source = field(saved, "source");
    let recorded = meta.get("geometry_manifest").filter(|v| v.truthy());
    let matches = if text(&source, "kind") == "script" {
        // Generated quality describes the delivered STEP, not Python bytes.
        text(meta, "command") == "run" && recorded.map(|r| r.is_obj()
            && r.get("manifest_id") == saved.get("manifest_id")
            && r.get("baseline_sha256") == saved.get("baseline").and_then(|b| b.get("sha256"))).unwrap_or(false)
    } else {
        source.get("sha256").map(|s| s.truthy() && meta.get("sha256") == Some(s)).unwrap_or(false)
    };
    let same_version = meta.get("version").and_then(|v| v.num()) == saved.get("version").and_then(|v| v.num());
    let empty = json::obj(vec![]);
    let meta = if matches && same_version { meta } else { &empty };
    json::obj(vec![("revision", REPORT_REVISION.into()), ("manifest_id", field(saved, "manifest_id")), ("quality", quality(meta))])
}

fn dimensions(bbox: &Json) -> Vec<(String, f64)> {
    ["x", "y", "z"].iter().map(|a| {
        let limits = bbox.get(a).map(|v| v.items()).unwrap_or(&[]);
        let at = |i: usize| limits.get(i).and_then(|v| v.num()).unwrap_or(0.0);
        (a.to_string(), pyfmt::round(at(1) - at(0), 6))
    }).collect()
}

fn dimensions_json(bbox: &Json) -> Json { Json::Obj(dimensions(bbox).into_iter().map(|(k, v)| (k, v.into())).collect()) }

fn number(row: &Json, key: &str) -> f64 { row.get(key).and_then(|v| v.num()).unwrap_or(0.0) }

fn signature(entry: &Json) -> Vec<f64> {
    let kind = text(entry, "kind");
    let mut sides: Vec<f64> = if kind == "part" || kind == "face" {
        dimensions(entry.get("bbox").unwrap_or(&Json::Null)).iter().map(|d| pyfmt::round(d.1, 3)).collect()
    } else { Vec::new() };
    sides.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    if kind == "part" { return sides; }
    if kind == "face" { sides.insert(0, pyfmt::round(number(entry, "area"), 3)); return sides; }
    let ends = geom_base::list(entry, "endpoints");
    let squares: Vec<f64> = ["x", "y", "z"].iter().map(|a| {
        let at = |i: usize| ends.get(i).map(|e| number(e, a)).unwrap_or(0.0);
        (at(0) - at(1)) * (at(0) - at(1))
    }).collect();
    vec![pyfmt::round(number(entry, "length"), 3), pyfmt::round(geom_base::sum(&squares).sqrt(), 3)]
}

fn id_number(entry: &Json) -> i64 { text(entry, "id").rsplit('_').next().and_then(|n| n.parse().ok()).unwrap_or(0) }

fn varied<'a>(entries: &[&'a Json], count: i64, weight: &dyn Fn(&Json) -> f64) -> Vec<&'a Json> {
    let mut picked: Vec<&'a Json> = Vec::new();
    if count <= 0 { return picked; }
    let mut ranked: Vec<(f64, i64, &'a Json)> = entries.iter().map(|e| (-weight(e), id_number(e), *e)).collect();
    ranked.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
    let mut seen: Vec<Vec<f64>> = Vec::new();
    let mut chosen: HashSet<&str> = HashSet::new();
    for (_, _, entry) in &ranked {
        let sign = signature(entry);
        if !seen.contains(&sign) { picked.push(entry); chosen.insert(text(entry, "id")); seen.push(sign); }
        if picked.len() as i64 == count { return picked; }
    }
    for (_, _, entry) in &ranked {
        if !chosen.contains(text(entry, "id")) { picked.push(entry); chosen.insert(text(entry, "id")); }
        if picked.len() as i64 == count { break; }
    }
    picked
}

/// `select_samples`: ({id, reason} of the parts, {id, part_repetitions, reason} of the faces and edges).
pub fn select_samples(saved: &Json) -> (Vec<Json>, Vec<Json>) {
    let entities: Vec<&Json> = geom_manifest::entities(saved).iter().map(|e| &e.1).collect();
    let of = |kind: &str| -> Vec<&Json> { entities.iter().copied().filter(|e| text(e, "kind") == kind).collect() };
    let parts: Vec<&Json> = of("part").into_iter().filter(|e| text(e, "definition_kind") == "part").collect();
    let faces = of("face");
    // Collapsed edges (sphere poles) have IDs but no visible curve.
    let edges: Vec<&Json> = of("edge").into_iter().filter(|e| number(e, "length") > 0.0).collect();
    let by_id: HashMap<&str, &Json> = geom_manifest::entities(saved).iter().map(|e| (e.0.as_str(), &e.1)).collect();
    let repetitions: HashMap<&str, i64> = of("occurrence").into_iter().map(|e| (text(e, "id"),
        by_id.get(text(e, "part_id")).map(|p| geom_base::list(p, "occurrence_ids").len() as i64).unwrap_or(0))).collect();
    let repeated = |entry: &Json| -> i64 {
        geom_base::list(entry, "occurrence_ids").iter().filter_map(|v| v.str()).filter_map(|v| repetitions.get(v).copied()).max().unwrap_or(1)
    };
    let priority = |entry: &Json, measure: &str| number(entry, measure) * (1.0 + (repeated(entry).max(1) as f64).log2());
    let selected_parts = varied(&parts, 4, &|e| number(e, "volume").abs() * (geom_base::list(e, "occurrence_ids").len().max(1) as f64));
    let mut selected_faces = varied(&faces, if edges.is_empty() { 4 } else { 2 }, &|e| priority(e, "area"));
    let selected_edges = varied(&edges, 4 - selected_faces.len() as i64, &|e| priority(e, "length"));
    if selected_faces.len() + selected_edges.len() < 4 {
        let taken: HashSet<&str> = selected_faces.iter().map(|e| text(e, "id")).collect();
        let remaining: Vec<&Json> = faces.iter().copied().filter(|e| !taken.contains(text(e, "id"))).collect();
        let more = varied(&remaining, 4 - (selected_faces.len() + selected_edges.len()) as i64, &|e| priority(e, "area"));
        selected_faces.extend(more);
    }
    let parts = selected_parts.iter().map(|e| json::obj(vec![("id", field(e, "id")),
        ("reason", "prominent placed volume; preference for varied measured dimensions".into())])).collect();
    let features = selected_faces.iter().chain(selected_edges.iter()).map(|e| json::obj(vec![("id", field(e, "id")),
        ("part_repetitions", repeated(e).into()),
        ("reason", if text(e, "kind") == "face" { "face area weighted by part repetition; varied measured sizes" }
            else { "edge length weighted by part repetition; varied lengths and endpoint spans" }.into())])).collect();
    (parts, features)
}

fn covers_model(saved: &Json, part_id: &str) -> bool {
    let occurrences: HashSet<&str> = saved.get("entities").and_then(|e| e.get(part_id)).map(|p| geom_base::list(p, "occurrence_ids")).unwrap_or(&[])
        .iter().filter_map(|v| v.str()).collect();
    geom_manifest::entities(saved).iter().all(|(_, e)| {
        !matches!(text(e, "kind"), "solid" | "face" | "edge")
            || geom_base::list(e, "occurrence_ids").iter().any(|v| v.str().map(|s| occurrences.contains(s)).unwrap_or(false))
    })
}

fn analysis(step: &str, output_root: &str, saved: &Json, meta: &Json, session: &mut Session, cache: &mut Lease) -> Result<(Json, String), Failure> {
    let inputs = analysis_inputs(saved, meta);
    let revision = digest(&inputs);
    let path = util::join(output_root, &format!("inspection/report_{}.json", &revision[..16]));
    if let Some(mut cached) = std::fs::read_to_string(&path).ok().and_then(|t| json::parse(&t).ok()).filter(|c| c.is_obj()) {
        if let Some(checksum) = cached.remove("sha256") {
            if text(&cached, "analysis_revision") == revision.as_str() && checksum.str() == Some(digest(&cached).as_str()) { return Ok((cached, path)); }
        }
    }
    let (plan_parts, plan_features) = select_samples(saved);
    session.context = Some(Baseline::load(Path::new(step)).map_err(Failure::value)?);
    let context = session.context.as_ref().ok_or_else(|| Failure::value("no baseline".to_string()))?;
    let parts: Vec<Json> = geom_manifest::entities(saved).iter().map(|e| &e.1)
        .filter(|e| text(e, "kind") == "part" && text(e, "definition_kind") == "part")
        .map(|e| json::obj(vec![("id", field(e, "id")), ("name", field(e, "name")), ("name_status", field(e, "name_status")),
            ("definition_dimensions", dimensions_json(e.get("bbox").unwrap_or(&Json::Null))), ("definition_frame", "definition_local".into()),
            ("occurrence_count", geom_base::list(e, "occurrence_ids").len().into())])).collect();
    let reused: Option<String> = match parts.as_slice() { [only] if covers_model(saved, text(only, "id")) => Some(text(only, "id").to_string()), _ => None };
    let entities = saved.get("entities");
    let mut groups = Vec::new();
    for (name, selected) in [("parts", plan_parts), ("features", plan_features)] {
        let mut rows = Vec::new();
        for selection in selected {
            let id = text(&selection, "id").to_string();
            let entity = entities.and_then(|e| e.get(&id)).cloned().unwrap_or(Json::Null);
            let mut row = selection;
            row.set("kind", field(&entity, "kind"));
            let shape = context.image_shape(&id).map_err(Failure::value)?;
            row.update(render::sheet::bounds(shape.0).map_err(Failure::value)?);
            for key in ["area", "length"] { if let Some(v) = entity.get(key) { row.set(key, v.clone()); } }
            row.set("coordinate_frame", "assembly".into());
            row.set("units", "mm".into());
            let whole = reused.as_deref() == Some(id.as_str());
            row.set("image_id", if whole { "overall" } else { id.as_str() }.into());
            row.set("image_mode", if whole { "overall_reuse" } else { "isolated" }.into());
            rows.push(row);
        }
        groups.push((name, Json::Arr(rows)));
    }
    let samples = json::obj(groups);
    let data = json::obj(vec![("analysis_revision", revision.as_str().into()), ("revision", REPORT_REVISION.into()),
        ("manifest_id", field(saved, "manifest_id")), ("version", field(saved, "version")),
        ("baseline_sha256", saved.get("baseline").map(|b| field(b, "sha256")).unwrap_or(Json::Null)), ("status", "complete".into()),
        ("quality", field(&inputs, "quality")), ("provenance", field(saved, "source")), ("units", "mm".into()), ("coordinate_frame", "assembly".into()),
        ("model", render::sheet::bounds(context.shape().0).map_err(Failure::value)?), ("counts", field(saved, "counts")),
        ("recognition", json::obj(vec![("status", "not_available".into()), ("recognized_feature_count", Json::Null)])),
        ("parts", Json::Arr(parts)), ("samples", samples), ("overall_reused_for", reused.into())]);
    // A report is derived; creating it must not change the durable ID registry.
    let now = geom_manifest::read_manifest(Path::new(step)).map_err(Failure::value)?;
    if now.get("manifest_id") != saved.get("manifest_id") { return Err(Failure::value("Baseline changed while preparing the inspection report.".to_string())); }
    let mut published = data.clone();
    published.set("sha256", digest(&data).into());
    cache.publish_json(&path, &published)?;
    Ok((data, path))
}

/// The images to prepare: (id, role, target, isolate).
fn media_order(data: &Json) -> Vec<(String, String, Option<String>)> {
    let mut out = vec![("overall".to_string(), "overall".to_string(), None)];
    let samples = field(data, "samples");
    let longest = geom_base::list(&samples, "parts").len().max(geom_base::list(&samples, "features").len());
    for i in 0..longest {
        for group in ["parts", "features"] {
            let values = geom_base::list(&samples, group);
            let selected = match values.get(i) { Some(v) => v, None => continue };
            if selected.get("id") == data.get("overall_reused_for") { continue; }
            let id = text(selected, "id").to_string();
            out.push((id.clone(), group.to_string(), Some(id)));
        }
    }
    out
}

/// `_estimated_tokens`: compact JSON with the characters themselves, in UTF-8 bytes, over 3.
pub fn estimated_tokens(payload: &Json) -> i64 { (utf8_size(payload) + 2) / 3 }

fn text_size(text: &str) -> i64 {
    2 + text.chars().map(|c| match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if (c as u32) < 32 => 6,
        c => c.len_utf8() as i64,
    }).sum::<i64>()
}

fn utf8_size(value: &Json) -> i64 {
    match value {
        Json::Str(s) => text_size(s),
        Json::Arr(items) => 2 + (items.len() as i64 - 1).max(0) + items.iter().map(utf8_size).sum::<i64>(),
        Json::Obj(items) => 2 + (items.len() as i64 - 1).max(0) + items.iter().map(|(k, v)| text_size(k) + 1 + utf8_size(v)).sum::<i64>(),
        other => other.dumps().len() as i64,
    }
}

pub fn budget_error() -> Failure {
    Failure::of("ReportBudgetError", "Text budget is too small for required identity, status and retrieval references; increase --text-budget.".to_string(), "")
}

fn pop(value: Option<&mut Json>) -> bool { match value { Some(Json::Arr(v)) => v.pop().is_some(), _ => false } }
fn sample<'a>(payload: &'a mut Json, group: &str) -> Option<&'a mut Json> { payload.get_mut("samples").and_then(|s| s.get_mut(group)) }
fn count(payload: &Json, key: &str) -> usize { payload.get(key).map(|v| v.items().len()).unwrap_or(0) }

fn any_sample(payload: &Json, key: &str) -> bool {
    payload.get("samples").map(|s| s.entries().iter().any(|(_, rows)| rows.items().iter().any(|r| r.get(key).is_some()))).unwrap_or(false)
}

fn drop_sample_key(payload: &mut Json, key: &str) {
    if let Some(Json::Obj(groups)) = payload.get_mut("samples") {
        for (_, rows) in groups.iter_mut() { if let Json::Arr(rows) = rows { for row in rows { row.remove(key); } } }
    }
}

fn set_in(payload: &mut Json, section: &str, key: &str, value: Json) { if let Some(s) = payload.get_mut(section) { s.set(key, value); } }

/// `compact_report`: bounds a detached presentation.
pub fn compact_report(report: &Json) -> Result<Json, Failure> {
    let mut payload = report.clone();
    let budget = field(&payload, "budget");
    let summary = field(&payload, "media_summary");
    let text_budget = budget.get("text_tokens").and_then(|v| v.int()).unwrap_or(0);
    let reserve = geom_base::int(&budget, "transport_reserve_tokens");
    let prepared = geom_base::int(&summary, "prepared");
    let omitted_by_images = geom_base::int(&summary, "omitted") - geom_base::int(&budget, "media_omitted_by_text");
    let disabled = text(&summary, "state") == "disabled";
    let limit = text_budget.saturating_sub(reserve);
    loop {
        let parts = count(&payload, "parts");
        let media = count(&payload, "media");
        let samples = Json::Obj(payload.get("samples").map(|s| s.entries().iter().map(|(k, v)| (k.clone(), v.items().len().into())).collect()).unwrap_or_default());
        set_in(&mut payload, "budget", "parts_returned", parts.into());
        set_in(&mut payload, "budget", "media_references_returned", media.into());
        set_in(&mut payload, "budget", "samples_returned", samples);
        let omitted = omitted_by_images + prepared - media as i64;
        let failed = payload.get("media_summary").and_then(|s| s.get("failed")).map(|f| f.truthy()).unwrap_or(false);
        set_in(&mut payload, "media_summary", "returned", media.into());
        set_in(&mut payload, "media_summary", "omitted", omitted.into());
        set_in(&mut payload, "media_summary", "state",
            if failed { "partial_failure" } else if disabled { "disabled" } else if omitted != 0 { "bounded" } else { "complete" }.into());
        set_in(&mut payload, "budget", "media_omitted_by_text", (prepared - media as i64).into());
        for _ in 0..2 {
            let estimate = estimated_tokens(&payload);
            set_in(&mut payload, "budget", "estimated_text_tokens", estimate.into());
        }
        if estimated_tokens(&payload) <= limit { break; }
        set_in(&mut payload, "budget", "truncated", true.into());
        if any_sample(&payload, "reason") { drop_sample_key(&mut payload, "reason"); }
        else if any_sample(&payload, "bbox") { drop_sample_key(&mut payload, "bbox"); }
        else if count(&payload, "parts") > 4 { pop(payload.get_mut("parts")); }
        else if pop(sample(&mut payload, "features")) || pop(sample(&mut payload, "parts")) || pop(payload.get_mut("media"))
            || pop(payload.get_mut("parts")) || pop(payload.get_mut("next_actions")) {}
        else { return Err(budget_error()); }
    }
    let estimate = estimated_tokens(&payload);
    set_in(&mut payload, "budget", "estimated_text_tokens", estimate.into());
    Ok(payload)
}

/// The arguments of `inspection_report`.
pub struct Options<'a> {
    pub step: String,
    pub output_root: String,
    pub images: bool,
    pub max_images: i64,
    pub text_budget: i64,
    pub meta: Option<Json>,
    pub layout: &'a Layout,
    /// Turns paths into the caller's form; None keeps them as they are.
    pub relative: bool,
    pub response_extra: Json,
}

impl<'a> Options<'a> {
    fn show(&self, path: &str) -> String { if self.relative { self.layout.response_path(Path::new(path)) } else { path.to_string() } }
}

/// Told about each stage as (name, status, files).
pub type Checkpoint<'a> = dyn FnMut(&mut Lease, &str, &str, &[String]) -> Result<(), Failure> + 'a;

/// `inspection_report`: (payload, prepared). The caller holds the cache.
pub fn inspection_report(options: &Options, cache: &mut Lease, checkpoint: &mut Checkpoint) -> Result<(Json, Json), Failure> {
    let (mut payload, prepared) = build(options, cache, checkpoint)?;
    let mut used = vec![text(&prepared, "report").to_string(), text(&prepared, "bundle").to_string()];
    for row in geom_base::list(&prepared, "media") {
        let png = text(row, "png");
        used.push(if png.starts_with('/') { png.to_string() } else { util::join(&options.output_root, &format!("inspection/{}", geom_step::name(png))) });
    }
    cache.use_paths(&used)?;
    payload.set("retention", cache.reference()?);
    Ok((compact_report(&payload)?, prepared))
}

fn build(options: &Options, cache: &mut Lease, checkpoint: &mut Checkpoint) -> Result<(Json, Json), Failure> {
    if options.max_images < 0 || options.max_images > MAX_IMAGES { return Err(Failure::value("max_images must be between 0 and 9.".to_string())); }
    if options.text_budget < 1 { return Err(Failure::value("text_budget must be positive.".to_string())); }
    let step = geom_step::posix(&options.step);
    let output_root = geom_step::posix(&options.output_root);
    let saved = geom_manifest::read_manifest(Path::new(&step)).map_err(Failure::value)?;
    let mut session = Session { context: None, report_scope: true };
    checkpoint(cache, "analysis", "running", &[])?;
    let meta = match &options.meta { Some(m) => m.clone(), None => read_meta(&step) };
    let (data, path) = analysis(&step, &output_root, &saved, &meta, &mut session, cache)?;
    cache.use_paths(&[path.clone()])?;
    checkpoint(cache, "analysis", "complete", &[path.clone()])?;

    let mut media: Vec<Json> = Vec::new();
    let mut shown: Vec<Json> = Vec::new();
    let mut omitted: Vec<Json> = Vec::new();
    let allowed = if options.images { options.max_images } else { 0 };
    for (id, role, target) in media_order(&data) {
        if media.len() as i64 >= allowed {
            omitted.push(json::obj(vec![("id", id.into()), ("reason", if options.images { "image_cap" } else { "images_disabled" }.into())]));
            continue;
        }
        let stage = format!("image:{}", id);
        checkpoint(cache, &stage, "running", &[])?;
        let isolate = target.is_some();
        match crate::image::geometry_image(&step, &output_root, target.as_deref(), isolate, &mut session, cache) {
            Err(e) if e.kind.as_str() == "CacheResourceLimit" => return Err(e),
            Err(e) => {
                omitted.push(json::obj(vec![("id", id.into()), ("reason", "image_failed".into()), ("message", e.message.chars().take(240).collect::<String>().into())]));
                checkpoint(cache, &stage, "failed", &[])?;
            }
            Ok(sheet) => {
                let png = text(&sheet, "png").to_string();
                checkpoint(cache, &stage, "complete", &[png.clone(), text(&sheet, "metadata").to_string()])?;
                let row = json::obj(vec![("id", id.into()), ("role", role.into()), ("png", options.show(&png).into()), ("sha256", field(&sheet, "png_sha256"))]);
                let mut short = row.clone();
                short.set("png", geom_step::name(&png).into());
                media.push(row);
                shown.push(short);
            }
        }
    }
    // The full catalogue is published separately, so truncation never hides what was chosen.
    let reused = if media.iter().any(|r| text(r, "id") == "overall") { field(&data, "overall_reused_for") } else { Json::Null };
    let catalogue = json::obj(vec![("analysis_revision", field(&data, "analysis_revision")), ("manifest_id", field(&data, "manifest_id")),
        ("baseline_sha256", field(&data, "baseline_sha256")), ("media", Json::Arr(media.clone())), ("omitted", Json::Arr(omitted.clone())),
        ("overall_reused_for", reused.clone())]);
    let catalogue_id = digest(&catalogue);
    let catalogue_path = util::join(&output_root, &format!("inspection/bundle_{}.json", &catalogue_id[..16]));
    checkpoint(cache, "catalogue", "running", &[])?;
    cache.publish_json(&catalogue_path, &catalogue)?;
    checkpoint(cache, "catalogue", "complete", &[catalogue_path.clone()])?;
    let manifest_path = options.show(&geom_manifest::sibling(&step, MANIFEST_NAME));
    let report_path = options.show(&path);
    let mut command = format!("agentcad inspect {}", shlex::quote(&options.show(&step)));
    if options.layout.configured() { command.push_str(&format!(" --build-dir {}", shlex::quote(&paths::text(&options.layout.build_root)))); }
    let provenance = field(&data, "provenance");
    let filename = provenance.get("filename").map(geom_base::py_str).unwrap_or_default();
    let long = filename.chars().count() > 80;
    let mut provenance = provenance;
    provenance.set("filename", filename.chars().take(80).collect::<String>().into());
    if long { provenance.set("filename_truncated", true.into()); }
    let all_parts = geom_base::list(&data, "parts");
    let mut truncated = all_parts.len() > 10 || long;
    let parts: Vec<Json> = all_parts.iter().take(10).map(|p| {
        let mut part = p.clone();
        if let Some(name) = part.get("name").and_then(|n| n.str()).map(|n| n.to_string()) {
            if name.chars().count() > 80 { part.set("name_truncated", true.into()); truncated = true; }
            if !name.is_empty() { part.set("name", name.chars().take(80).collect::<String>().into()); }
        }
        part
    }).collect();
    let samples = field(&data, "samples");
    let failed = omitted.iter().filter(|r| text(r, "reason") == "image_failed").count();
    let mut payload = json::obj(vec![
        ("command", "inspect".into()), ("status", "success".into()), ("analysis_revision", field(&data, "analysis_revision")),
        ("manifest_id", field(&data, "manifest_id")), ("version", field(&data, "version")), ("baseline_sha256", field(&data, "baseline_sha256")),
        ("quality", field(&data, "quality")), ("units", "mm".into()), ("coordinate_frame", "assembly".into()),
        ("model", field(&data, "model")), ("counts", field(&data, "counts")), ("recognition", field(&data, "recognition")),
        ("provenance", provenance),
        ("inventory", json::obj(vec![("manifest", manifest_path.into()), ("report", report_path.into()), ("bundle", options.show(&catalogue_path).into()),
            ("parts_total", all_parts.len().into()), ("retrieve", json::obj(vec![("artifact", "manifest".into())])),
            ("image_root", options.show(&util::join(&output_root, "inspection")).into())])),
        ("parts", Json::Arr(parts)), ("samples", samples.clone()),
        ("sample_totals", json::obj(vec![("parts", geom_base::list(&samples, "parts").len().into()), ("features", geom_base::list(&samples, "features").len().into())])),
        ("media", Json::Arr(shown)), ("media_path_basis", "inventory.image_root".into()),
        ("media_summary", json::obj(vec![("prepared", media.len().into()), ("returned", media.len().into()), ("omitted", omitted.len().into()),
            ("failed", failed.into()), ("reused_overall_for", reused), ("state", if options.images { "complete" } else { "disabled" }.into())])),
        ("next_actions", json::arr(vec![format!("{} --id ID --image", command), format!("{} --report --no-images", command)])),
        ("budget", json::obj(vec![("scope", "inspection_report".into()), ("text_tokens", options.text_budget.into()), ("max_images", allowed.into()),
            ("image_size", json::arr(vec![Json::Int(1024), Json::Int(1024)])), ("image_tokens", "unknown".into()), ("context_window", "unknown".into()),
            ("text_estimation", "ceil(compact UTF-8 JSON bytes / 3)".into()), ("estimated_text_tokens", Json::Int(0)),
            ("transport_reserve_tokens", Json::Int(10)), ("truncated", truncated.into()), ("parts_returned", Json::Int(0)),
            ("media_references_returned", media.len().into())])),
    ]);
    payload.update(options.response_extra.clone());
    let payload = compact_report(&payload)?;
    let prepared = json::obj(vec![("report", path.into()), ("bundle", catalogue_path.into()), ("media", Json::Arr(media)),
        ("omitted", Json::Arr(omitted)), ("analysis", data)]);
    Ok((payload, prepared))
}
