//! geometry_search.py: exact search, immutable pages and bounded delivery.
pub mod index;
pub mod query;
pub mod store;
use base::json::{self, Json};
use base::{paths, shlex};
use inspection::artifacts;
use inspection::cache::Lease;
use inspection::delivery::{estimate, RESERVE};
use inspection::image::geometry_image;
use inspection::report::Session;
use inspection::util;
use inspection::Failure;
use project::Layout;
use query::invalid;
use std::path::{Path, PathBuf};
use store::{unavailable, Refused, SearchStore};

pub const FLAG: &str = "--experimental-geometry-search";
pub const MARKER: &str = "experimental_geometry_search";

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }
fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }

/// `_action`: the same request as a command line and as an MCP call.
pub fn action(layout: &Layout, step: &str, arguments: Vec<(&str, Json)>) -> Json {
    let build = paths::text(&layout.build_root);
    let mut args = json::obj(vec![("file", step.into()), ("cwd", paths::text(&layout.project_root).into()), ("build_dir", build.as_str().into()), (MARKER, true.into())]);
    let mut words: Vec<String> = ["agentcad", "inspect", step, FLAG, "--build-dir", &build].iter().map(|s| s.to_string()).collect();
    for (key, value) in arguments {
        let option = format!("--{}", key.replace("_", "-"));
        match &value {
            Json::Bool(b) => if *b { words.push(option); },
            Json::Str(s) => { words.push(option); words.push(s.clone()); }
            other => { words.push(option); words.push(other.dumps()); }
        }
        args.set(key, value);
    }
    json::obj(vec![("cli", shlex::join(&words).into()), ("mcp", json::obj(vec![("tool", "inspect".into()), ("arguments", args)]))])
}

fn cursor_of(snapshot_id: &str, offset: i64) -> String {
    let body = format!("{}:{}", snapshot_id, offset);
    let check = geom_base::sha256(body.as_bytes());
    format!("{}:{}", body, &check[..16])
}

fn parse_cursor(cursor: &str) -> Result<(String, i64), Failure> {
    let bad = || invalid("Use the returned pagination cursor without modification.");
    let parts: Vec<&str> = cursor.split(':').collect();
    if cursor.chars().count() > 160 || parts.len() != 3 { return Err(bad()); }
    let id = parts[0].strip_prefix("search_").map(|h| util::is_hex(h, 64)).unwrap_or(false);
    let digits = parts[1].len() <= 10 && !parts[1].is_empty() && parts[1].bytes().all(|b| b.is_ascii_digit()) && (parts[1] == "0" || !parts[1].starts_with('0'));
    if !id || !digits || !util::is_hex(parts[2], 16) { return Err(bad()); }
    let offset: i64 = parts[1].parse().map_err(|_| bad())?;
    if cursor_of(parts[0], offset).as_str() != cursor { return Err(bad()); }
    Ok((parts[0].to_string(), offset))
}

fn compact(entry: &Json) -> Json {
    let dropped = ["coordinate_frame", "units", "bbox", "part_ids", "occurrence_ids", "selector_status", "name", "members"];
    let mut result = Json::Obj(entry.entries().iter().filter(|(k, v)| !v.is_null() && !dropped.iter().any(|d| *d == k.as_str())).cloned().collect());
    let parts = geom_base::list(entry, "part_ids");
    if parts.len() > 1 {
        result.set("part_ids", Json::Arr(parts.iter().take(10).cloned().collect()));
        if parts.len() > 10 { result.set("parts", json::obj(vec![("returned", Json::Int(10)), ("total", parts.len().into()), ("truncated", true.into())])); }
    }
    let occurrences = geom_base::list(entry, "occurrence_ids");
    if entry.some("occurrence_id").is_none() && !occurrences.is_empty() {
        result.set("occurrence_ids", Json::Arr(occurrences.iter().take(10).cloned().collect()));
        if occurrences.len() > 10 { result.set("occurrences", json::obj(vec![("returned", Json::Int(10)), ("total", occurrences.len().into()), ("truncated", true.into())])); }
    }
    if let Some(members) = entry.get("members") {
        result.set("member_counts", Json::Obj(members.entries().iter().map(|(k, v)| (k.clone(), v.items().len().into())).collect()));
    }
    if entry.some("selector").is_none() { result.set("selector_status", field(entry, "selector_status")); }
    result
}

fn failure_row(id: &Json, message: String) -> Json { json::obj(vec![("id", id.clone()), ("message", message.into())]) }

fn prepare_media(layout: &Layout, step: &str, results: &[Json], count: usize, session: &mut Session) -> Result<(Vec<Json>, Vec<Json>), Failure> {
    let (mut media, mut failures) = (Vec::new(), Vec::new());
    if count == 0 || results.is_empty() { return Ok((media, failures)); }
    let output = paths::text(&viewer::render::derived_dir(layout, "inspect", &[PathBuf::from(step)])?);
    // One lease keeps this bundle's earlier images while later ones are prepared.
    let mut cache = Lease::open(layout, Some(&output), &[])?;
    for entry in results.iter().take(count) {
        let grouped = entry.get("distinct_occurrence_count").is_some();
        let target = if grouped { entry.get("occurrence_ids").and_then(|o| o.items().first()).and_then(|v| v.str()).unwrap_or("") } else { text(entry, "id") }.to_string();
        match geometry_image(step, &output, Some(&target), false, session, &mut cache) {
            Ok(image) => media.push(json::obj(vec![("id", field(entry, "id")), ("target_id", target.as_str().into()),
                ("scope", if grouped { "representative_matched_occurrence" } else { "selected_target" }.into()),
                ("png", field(&image, "png")), ("metadata", field(&image, "metadata")), ("sha256", field(&image, "png_sha256"))])),
            Err(e) => failures.push(failure_row(&field(entry, "id"), e.message)),
        }
    }
    if !media.is_empty() {
        let retention = cache.reference()?;
        for item in media.iter_mut() { item.set("retention", retention.clone()); }
    }
    Ok((media, failures))
}

/// A bounded stand-in, identical in the budget plan and in the live response.
fn unavailable_image(id: &Json) -> Json {
    json::obj(vec![("id", id.clone()), ("status", "unavailable".into()),
        ("message", "Saved image bytes are unavailable; request a new image for fresh evidence.".into())])
}

fn retained_media(layout: &Layout, data: &Json, ids: &[Json]) -> Result<(Vec<Json>, Vec<Json>), Failure> {
    let (mut media, mut failures) = (Vec::new(), Vec::new());
    for item in geom_base::list(data, "media") {
        if !ids.contains(&field(item, "id")) { continue; }
        let check = || -> Result<(), Failure> {
            let png = text(item, "png").to_string();
            let mut cache = Lease::open(layout, Some(&util::parent(&util::parent(&png))), &[])?;
            let expires = item.get("retention").and_then(|r| r.get("expires_at")).and_then(|e| e.str()).map(|s| s.to_string());
            cache.validate(&[png.clone(), text(item, "metadata").to_string()], expires.as_deref())?;
            let bytes = std::fs::read(&png).map_err(|e| util::io(e, Path::new(&png)))?;
            if geom_base::sha256(&bytes) != text(item, "sha256") { return Err(Failure::value("Image hash changed.".to_string())); }
            Ok(())
        };
        match check() {
            Ok(()) => media.push(item.clone()),
            Err(e) if e.kind.as_str() == "ProjectError" => return Err(e),
            Err(_) => failures.push(unavailable_image(&field(item, "id"))),
        }
    }
    failures.extend(geom_base::list(data, "media_failures").iter().filter(|f| ids.contains(&field(f, "id"))).cloned());
    Ok((media, failures))
}

/// (policy, combined allowance, text allowance)
fn allowances(settings: &Json) -> (Json, Option<i64>, i64) {
    let policy = settings.get("policy").filter(|p| p.truthy()).cloned().unwrap_or_else(|| json::obj(vec![]));
    let number = |key: &str| policy.some(key).and_then(|v| v.int());
    let combined = number("response_budget").or_else(|| number("context_window").map(|w| (w / 20).max(1)));
    let budget = geom_base::int(settings, "text_budget");
    let mut limit = budget.min(number("response_text_budget").filter(|v| *v != 0).or(combined.filter(|v| *v != 0)).unwrap_or(budget));
    if let Some(c) = combined { limit = limit.min(c); }
    (policy, combined, limit)
}

/// The arguments of `search`.
pub struct Search {
    pub query: Option<String>,
    pub snapshot_id: Option<String>,
    pub cursor: Option<String>,
    pub object_id: Option<String>,
    pub page_size: i64,
    pub images: i64,
    pub text_budget: i64,
    pub policy: Option<Json>,
    pub full_response: bool,
}

fn with_message(failure: &Json) -> Json {
    let mut out = failure.clone();
    let short: String = text(failure, "message").chars().take(160).collect();
    out.set("message", short.into());
    out
}

fn measured(payload: &Json, layout: &Layout) -> i64 {
    let mut shown = inspection::presentation::format_response(payload.clone(), layout);
    shown.set("_exit_code", Json::Int(0));
    estimate(&shown)
}

fn set(payload: &mut Json, key: &str, value: Json) { if let Some(audit) = payload.get_mut("delivery") { audit.set(key, value); } }

/// `search`
pub fn search(layout: &Layout, file: &str, asked: &Search) -> Result<Json, Refused> {
    let step = util::resolve(file);
    let mut offset = 0i64;
    let mut snapshot_id = asked.snapshot_id.clone();
    if let Some(cursor) = &asked.cursor {
        let (from_cursor, at) = parse_cursor(cursor)?;
        if snapshot_id.as_ref().map(|s| *s != from_cursor).unwrap_or(false) { return Err(invalid("cursor and search_snapshot refer to different queries.").into()); }
        offset = at;
        snapshot_id = Some(from_cursor);
    }
    if asked.query.is_some() && (snapshot_id.is_some() || asked.object_id.is_some()) {
        return Err(invalid("Use query for a new search, or a returned snapshot/cursor for retained results.").into());
    }
    let normalized = match &asked.query { Some(q) => Some(query::parse(q)?), None => None };
    if normalized.is_none() && snapshot_id.is_none() { return Err(invalid("Use --query JSON, --search-snapshot ID or a returned --cursor.").into()); }
    let store = SearchStore::new(layout)?;
    let saved = geom_manifest::read_manifest(Path::new(&step)).map_err(Failure::value)?;
    let baseline_sha = saved.get("baseline").map(|b| field(b, "sha256")).unwrap_or(Json::Null);
    let asked_policy = asked.policy.clone().filter(|p| p.truthy());
    let loaded = if let Some(normalized) = normalized {
        let (results, coverage, failures, index) = index::evaluate(&step, &saved, &normalized)?;
        // Long evaluation must still address the same bytes.
        let now = geom_manifest::read_manifest(Path::new(&step)).map_err(Failure::value)?;
        if now.get("manifest_id") != saved.get("manifest_id") { return Err(unavailable("Baseline changed while filtering; restore the original bytes.".to_string()).into()); }
        let settings = json::obj(vec![("page_size", asked.page_size.into()), ("images", asked.images.into()), ("text_budget", asked.text_budget.into()),
            ("policy", asked_policy.clone().unwrap_or_else(|| json::obj(vec![]))), ("full_response", asked.full_response.into())]);
        let (requested, combined, _) = allowances(&settings);
        let profile = requested.some("vision_profile").map(|p| geom_base::int(p, "tokens_per_image"));
        let image_budget = requested.some("image_budget").and_then(|v| v.int());
        let mut allowed = asked.images.min(asked.page_size);
        if profile.is_none() && (combined.is_some() || image_budget.is_some()) { allowed = 0; }
        if let (Some(tokens), Some(budget)) = (profile, image_budget) { allowed = allowed.min(budget / tokens); }
        // Text is preserved first; final delivery enforces the exact serialized allowance.
        if let (Some(tokens), Some(c)) = (profile, combined) { allowed = allowed.min((c - asked.text_budget.min(c)).max(0) / tokens); }
        let allowed = allowed.max(0) as usize;
        let mut session = Session { context: index.context, report_scope: false };
        let (media, media_failures) = match prepare_media(layout, &step, &results, allowed, &mut session) {
            Ok(done) => done,
            Err(e) if e.kind.as_str() == "ProjectError" => return Err(e.into()),
            Err(e) => (Vec::new(), results.iter().take(allowed).map(|r| failure_row(&field(r, "id"), e.message.clone())).collect()),
        };
        let identity = json::obj(vec![("manifest", field(&saved, "manifest_id")), ("index", index::INDEX_REVISION.into())]);
        store.publish(json::obj(vec![("baseline", step.as_str().into()), ("manifest_id", field(&saved, "manifest_id")), ("baseline_sha256", baseline_sha.clone()),
            ("version", field(&saved, "version")), ("analysis_revision", geom_manifest::digest(&identity).into()), ("index_revision", index::INDEX_REVISION.into()),
            ("query", normalized), ("settings", settings), ("results", Json::Arr(results)), ("filter_coverage", coverage), ("failures", Json::Arr(failures)),
            ("media", Json::Arr(media)), ("media_failures", Json::Arr(media_failures))]))?
    } else {
        let id = snapshot_id.clone().unwrap_or_default();
        let loaded = store.read(&id)?;
        let data = &loaded.data;
        if data.get("baseline").and_then(|b| b.str()) != Some(step.as_str()) || data.get("manifest_id") != saved.get("manifest_id")
            || field(data, "baseline_sha256") != baseline_sha {
            return Err(unavailable("Search snapshot belongs to another baseline or version; use its original file/build root.".to_string()).into());
        }
        let settings = field(data, "settings");
        for (name, value, default) in [("page_size", asked.page_size, 10), ("images", asked.images, 10), ("text_budget", asked.text_budget, 2000)] {
            if value != default && value != geom_base::int(&settings, name) {
                return Err(invalid("Retained pages use their saved delivery settings. Start a new query to change them.").into());
            }
        }
        let other_policy = asked_policy.as_ref().map(|p| !geom_manifest::same(p, &field(&settings, "policy"))).unwrap_or(false);
        if other_policy || (asked.full_response && !field(&settings, "full_response").truthy()) {
            return Err(invalid("Retained pages use their saved delivery budgets. Start a new query to change them.").into());
        }
        loaded
    };
    let snapshot_id = text(&loaded.reference, "id").to_string();
    Ok(page(layout, &step, &snapshot_id, &loaded.data, &loaded.reference, offset, asked)?)
}

/// One page of a retained result set that fits its saved budget.
fn page(layout: &Layout, step: &str, snapshot_id: &str, data: &Json, reference: &Json, mut offset: i64, asked: &Search) -> Result<Json, Failure> {
    let results = geom_base::list(data, "results");
    let total = results.len() as i64;
    if offset != 0 && offset >= total { return Err(invalid("Cursor offset is outside this retained result set.")); }
    if let Some(id) = &asked.object_id {
        if asked.cursor.is_some() { return Err(invalid("search_id cannot be combined with cursor.")); }
        offset = results.iter().position(|e| text(e, "id") == id.as_str()).ok_or_else(|| invalid("search_id is not a match in this retained query."))? as i64;
    }
    let settings = field(data, "settings");
    let page_size = if asked.object_id.is_some() { 1 } else { geom_base::int(&settings, "page_size") };
    let mut count = page_size.min(total - offset).max(0);
    let full = field(&settings, "full_response").truthy();
    let (policy, combined, text_limit) = allowances(&settings);
    let profile = policy.some("vision_profile").map(|p| geom_base::int(p, "tokens_per_image"));
    let slice = |count: i64| -> &[Json] { &results[offset as usize..(offset + count) as usize] };
    // The plan uses immutable evidence only, so live cache failures never move the slice or the cursor.
    let candidates: Vec<Json> = slice(count).iter().map(|r| field(r, "id")).collect();
    let mut media: Vec<Json> = geom_base::list(data, "media").iter().filter(|m| candidates.contains(&field(m, "id"))).cloned().collect();
    let mut image_failures: Vec<Json> = geom_base::list(data, "media_failures").iter().filter(|f| candidates.contains(&field(f, "id"))).cloned().collect();
    image_failures.extend(media.iter().map(|m| unavailable_image(&field(m, "id"))));
    let requested_media = media.len();
    let saved_query = field(data, "query");
    let images = geom_base::int(&settings, "images");
    let image_budget = policy.some("image_budget").and_then(|v| v.int());
    let coverage = field(data, "filter_coverage");
    let mut limitations = vec!["Raw geometry only; no named-feature recognition or shape-similarity ranking.",
        "Bounds and dimensions use axis-aligned boxes; location is the box center.",
        "Only the initial page prepares images; saved image bytes are never regenerated by page retrieval."];
    if data.get("failures").map(|f| f.truthy()).unwrap_or(false) { limitations.push("Some candidates could not be evaluated; failure IDs/reasons are in the candidate manifest."); }
    let limits = json::obj(vec![("text_tokens", if full { Json::Null } else { text_limit.into() }), ("combined_tokens", combined.into()),
        ("image_tokens", field(&policy, "image_budget")), ("max_images", field(&settings, "images")), ("image_size", json::arr(vec![Json::Int(1024), Json::Int(1024)]))]);
    let mut payload = json::obj(vec![("command", "inspect".into()), ("status", "success".into()), ("operation", "geometry_search".into()),
        (MARKER, json::obj(vec![("enabled", true.into()), ("status", "work_in_progress".into())])),
        ("version", field(data, "version")), ("manifest_id", field(data, "manifest_id")), ("baseline_sha256", field(data, "baseline_sha256")),
        ("analysis_revision", field(data, "analysis_revision")), ("index_revision", field(data, "index_revision")),
        ("applied_query", saved_query.clone()), ("result_mode", field(&saved_query, "result_mode")),
        ("coordinate_frame", if text(&saved_query, "result_mode") == "definitions" { "definition_local" } else { "assembly" }.into()), ("units", "mm".into()),
        ("ranking_mode", "not_applicable".into()), ("ranking_complete", Json::Null), ("comparison_counts", Json::Null), ("shape_comparison_calls", Json::Int(0)),
        ("recognition", json::obj(vec![("status", "not_available".into()), ("recognized_feature_count", Json::Null)])),
        ("filter_coverage", coverage.clone()), ("match_count", total.into()), ("match_count_complete", (text(&coverage, "status") == "complete").into()),
        ("search_snapshot", json::obj(vec![("id", field(reference, "id")), ("retention", field(reference, "retention"))])),
        ("candidate_manifest", json::obj(vec![("id", snapshot_id.into()), ("sha256", field(reference, "sha256")),
            ("retrieve", action(layout, step, vec![("artifact", snapshot_id.into())]))])),
        ("limitations", json::arr(limitations)), ("media", Json::Arr(media.clone())), ("image_failures", Json::Arr(image_failures.clone())),
        ("delivery", json::obj(vec![("scope", "geometry_search".into()), ("limits", limits), ("text_estimation", "ceil(emitted JSON UTF-8 bytes / 3)".into()),
            ("transport_reserve_tokens", RESERVE.into()), ("vision_estimation", if profile.is_some() { "caller_supplied_fixed_1024_square" } else { "unknown" }.into()),
            ("estimated_text_tokens", Json::Int(0)), ("estimated_image_tokens", Json::Null), ("budget_satisfied", true.into())]))]);
    if results.is_empty() {
        payload.set("suggestions", json::arr(vec!["Check the selected baseline, units, tolerances and placement filters. Filters were not relaxed."]));
    }
    loop {
        let shown: Vec<Json> = slice(count).iter().map(compact).collect();
        let ids: Vec<Json> = shown.iter().map(|r| field(r, "id")).collect();
        payload.set("results", Json::Arr(shown));
        let attached: Vec<Json> = media.iter().filter(|m| ids.contains(&field(m, "id"))).cloned().collect();
        let attached_count = attached.len() as i64;
        payload.set("media", Json::Arr(attached));
        payload.set("image_failures", Json::Arr(image_failures.iter().filter(|f| ids.contains(&field(f, "id"))).map(with_message).collect()));
        let next_offset = offset + count;
        let has_more = asked.object_id.is_none() && next_offset < total;
        let next = if has_more { action(layout, step, vec![("cursor", cursor_of(snapshot_id, next_offset).into())]) } else { Json::Null };
        payload.set("page", json::obj(vec![("offset", offset.into()), ("requested", page_size.into()), ("returned", count.into()), ("has_more", has_more.into()), ("next", next)]));
        let image_estimate = |count: i64| -> Json { match profile { Some(t) => (count * t).into(), None => if count != 0 { Json::Null } else { Json::Int(0) } } };
        set(&mut payload, "estimated_image_tokens", image_estimate(attached_count));
        // The widest allowed count and reason fields are reserved too.
        set(&mut payload, "images_returned", Json::Int(10));
        set(&mut payload, "images_omitted", Json::Int(10));
        set(&mut payload, "image_omission_reason", "retained_image_unavailable".into());
        for _ in 0..4 {
            let tokens = measured(&payload, layout);
            set(&mut payload, "estimated_text_tokens", tokens.into());
        }
        let used = payload.get("delivery").map(|d| geom_base::int(d, "estimated_text_tokens")).unwrap_or(0) + RESERVE;
        let image_tokens = profile.map(|t| attached_count * t).unwrap_or(0);
        if full || used <= text_limit && combined.map(|c| used + image_tokens <= c).unwrap_or(true) {
            let planned: Vec<Json> = geom_base::list(&payload, "media").iter().map(|m| field(m, "id")).collect();
            let (available, failures) = retained_media(layout, data, &ids)?;
            let kept: Vec<Json> = available.into_iter().filter(|m| planned.contains(&field(m, "id"))).collect();
            let returned = kept.len();
            let failed = !failures.is_empty();
            payload.set("media", Json::Arr(kept));
            payload.set("image_failures", Json::Arr(failures.iter().map(with_message).collect()));
            set(&mut payload, "images_returned", returned.into());
            set(&mut payload, "images_omitted", (requested_media as i64 - returned as i64).into());
            let reason: Json = if failed { "retained_image_unavailable".into() }
                else if requested_media > returned { "text_or_combined_budget".into() }
                else if images == 0 { "caller_disabled".into() }
                else if profile.is_none() && (combined.is_some() || image_budget.is_some()) { "vision_profile_required".into() }
                else if image_budget == Some(0) { "image_budget_zero".into() }
                else { Json::Null };
            set(&mut payload, "image_omission_reason", reason);
            set(&mut payload, "estimated_image_tokens", image_estimate(returned as i64));
            for _ in 0..4 {
                let tokens = measured(&payload, layout);
                set(&mut payload, "estimated_text_tokens", tokens.into());
            }
            // Unrelated changes may make saved evidence undeliverable. Fail rather than resize it.
            let last = payload.get("delivery").map(|d| geom_base::int(d, "estimated_text_tokens")).unwrap_or(0) + RESERVE;
            let images = profile.map(|t| returned as i64 * t).unwrap_or(0);
            if !full && (last > text_limit || combined.map(|c| last + images > c).unwrap_or(false)) {
                return Err(too_small("Saved search page no longer fits its delivery budget; start a new query with a larger budget.".to_string()));
            }
            return Ok(payload);
        }
        if !media.is_empty() { media.pop(); }
        else if count > 1 { count -= 1; }
        else {
            return Err(too_small(format!("Required search evidence exceeds the {}-token delivery limit. Start a new query with a larger --text-budget/--response-text-budget. Retained manifest: {}.", text_limit, snapshot_id)));
        }
    }
}

fn too_small(message: String) -> Failure { Failure::of("SearchBudgetError", message, "geometry_search_budget_too_small") }

/// `read_search_artifact`
pub fn read_artifact(layout: &Layout, read: &artifacts::Read) -> Result<Json, Failure> {
    let step = util::absolute(&read.file);
    artifacts::regular(&step, &util::parent(&step))?;
    let (saved, _) = artifacts::manifest(&step)?;
    let loaded = SearchStore::new(layout)?.read(&read.artifact).map_err(|r| r.failure)?;
    if loaded.data.get("baseline").and_then(|b| b.str()) != Some(step.as_str()) || loaded.data.get("manifest_id") != saved.get("manifest_id") {
        return Err(unavailable("Search artifact belongs to another baseline; use the original file/build root.".to_string()));
    }
    let digest = text(&loaded.reference, "sha256").to_string();
    let retention = field(&loaded.reference, "retention");
    let expires = text(&retention, "expires_at").to_string();
    if read.expected_sha256.as_ref().map(|s| *s != digest).unwrap_or(false) { return Err(unavailable("Search artifact hash changed; no replacement evidence was returned.".to_string())); }
    if read.expected_expires_at.as_ref().map(|s| *s != expires).unwrap_or(false) {
        return Err(unavailable("Search artifact expiry changed; restart the read without combining old and new chunks.".to_string()));
    }
    if read.offset != 0 && read.expected_expires_at.is_none() { return Err(unavailable("Continuation requires artifact_expires_at; copy next.cli/next.mcp.".to_string())); }
    let size = loaded.raw.len() as i64;
    if read.offset >= size { return Err(unavailable("artifact_offset must be smaller than the artifact byte count.".to_string())); }
    let chunk = &loaded.raw[read.offset as usize..size.min(read.offset + read.length) as usize];
    let next_offset = read.offset + chunk.len() as i64;
    let complete = next_offset == size;
    let next = if complete { Json::Null } else {
        action(layout, &step, vec![("artifact", read.artifact.as_str().into()), ("artifact_sha256", digest.as_str().into()),
            ("artifact_offset", next_offset.into()), ("artifact_bytes", read.length.into()), ("artifact_expires_at", expires.as_str().into())])
    };
    Ok(json::obj(vec![("command", "inspect".into()), ("status", "success".into()), ("manifest_id", field(&saved, "manifest_id")),
        (MARKER, json::obj(vec![("enabled", true.into()), ("status", "work_in_progress".into())])),
        ("artifact", json::obj(vec![("reference", read.artifact.as_str().into()), ("sha256", digest.as_str().into()), ("total_bytes", size.into()),
            ("mime_type", "application/json".into()), ("encoding", "base64".into()), ("offset", read.offset.into()), ("returned_bytes", chunk.len().into()),
            ("data", viewer::proc::base64(chunk).into()), ("complete", complete.into()), ("retention", retention)])),
        ("next", next)]))
}
