//! Shared human and agent review comments in `.agentcad/reviews/comments.json` (reviews.py).
use base::json::{self, Json};
use base::pyfmt::strip;
use base::paths;
use std::path::{Path, PathBuf};
use versioning::{need, Error, Kind, Result};

const REVIEW_FILE: &str = ".agentcad/reviews/comments.json";
pub const STATUSES: [&str; 4] = ["draft", "open", "addressed", "resolved"];

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

fn now() -> String { base::clock::utc_iso() }

pub fn review_path(project_dir: &Path) -> PathBuf { project_dir.join(REVIEW_FILE) }

fn review_lock(project_dir: &Path) -> Result<base::host::Lock> {
    let state = project_dir.join(".agentcad");
    std::fs::create_dir_all(&state).map_err(|e| Error::os(e, &state))?;
    let lock = versioning::file_lock(&state.join("reviews-write.lock"), 5000, 10)?;
    lock.ok_or_else(|| { let mut e = Error::value("Review is busy; retry shortly"); e.kind = Kind::Os; e })
}

/// `load_reviews`: the whole store, with its defaults.
pub fn load(project_dir: &Path) -> Result<Json> {
    let path = review_path(project_dir);
    if !path.exists() {
        return Ok(json::obj(vec![("schema_version", Json::Int(1)), ("next_comment", Json::Int(1)), ("next_batch", Json::Int(1)), ("comments", Json::Arr(Vec::new()))]));
    }
    let mut data = versioning::read_json(&path).map_err(|e| Error::value(&format!("Could not read review comments: {}", e.message)))?;
    let count = match data.get("comments") { Some(Json::Arr(items)) if items.iter().all(|c| c.is_obj()) => items.len(), _ => return Err(Error::value("Review comments file has an invalid shape")) };
    if data.get("schema_version").is_none() { data.set("schema_version", Json::Int(1)); }
    if data.get("next_comment").is_none() { data.set("next_comment", Json::Int(count as i64 + 1)); }
    if data.get("next_batch").is_none() { data.set("next_batch", Json::Int(1)); }
    Ok(data)
}

fn save(project_dir: &Path, data: &Json) -> Result<()> { versioning::atomic_write_json(&review_path(project_dir), data) }

/// `int(value)` of a stored counter.
fn counter(data: &Json, name: &str) -> Result<i64> {
    let bad = |text: &str| Error::value(&format!("invalid literal for int() with base 10: {}", versioning::quoted(text)));
    let found = match need(data, name)? {
        Json::Int(v) => *v,
        Json::Float(v) => *v as i64,
        Json::Bool(v) => if *v { 1 } else { 0 },
        Json::Str(s) => strip(s).parse::<i64>().map_err(|_| bad(s))?,
        _ => return Err(Error::wrong_type()),
    };
    if found == i64::MAX { Err(Error::value(&format!("Review counter {} is too large", name))) } else { Ok(found) }
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 { return None; }
    let body = text.trim_end_matches('=');
    if bytes.len() - body.len() > 2 { return None; }
    let mut out = Vec::new();
    let (mut bits, mut size) = (0u32, 0);
    for c in body.bytes() {
        let value = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'+' => 62, b'/' => 63, _ => return None };
        bits = ((bits << 6) | value as u32) & 0xffffff;
        size += 6;
        if size >= 8 { size -= 8; out.push((bits >> size) as u8); }
    }
    Some(out)
}

fn store_screenshot(project_dir: &Path, comment_id: &str, value: &Json) -> Result<Json> {
    if !value.truthy() { return Ok(Json::Null); }
    let url = match value.str() { Some(s) if s.starts_with("data:image/") => s, _ => return Err(Error::value("Comment screenshot must be an image data URL")) };
    let decoded = url.split_once(',').and_then(|(header, encoded)| {
        let mime = header.split(';').next()?.split_once(':')?.1;
        let suffix = match mime.split(':').next()? { "image/jpeg" => ".jpg", "image/png" => ".png", _ => return None };
        Some((suffix, base64(encoded)?))
    });
    let (suffix, image) = decoded.ok_or_else(|| Error::value("Comment screenshot is not a valid JPEG or PNG data URL"))?;
    if image.len() > 1_000_000 { return Err(Error::value("Comment screenshot exceeds the 1 MB limit")); }
    let relative = format!(".agentcad/reviews/screenshots/{}{}", comment_id, suffix);
    let target = project_dir.join(&relative);
    versioning::make_parent(&target)?;
    let temp = versioning::temporary(&target, &image, "")?;
    std::fs::rename(&temp, &target).map_err(|e| { let _ = std::fs::remove_file(&temp); Error::os(e, &target) })?;
    Ok(relative.into())
}

pub fn list_comments(project_dir: &Path, status: Option<&str>) -> Result<Vec<Json>> {
    if let Some(s) = status { if !STATUSES.contains(&s) { return Err(Error::value(&format!("Unknown review status '{}'", s))); } }
    let data = load(project_dir)?;
    Ok(at(&data, "comments").items().iter().filter(|c| status.map(|s| at(c, "status").str() == Some(s)).unwrap_or(true)).cloned().collect())
}

pub fn get_comment(project_dir: &Path, comment_id: &str) -> Result<Option<Json>> {
    Ok(list_comments(project_dir, None)?.into_iter().find(|c| at(c, "id").str() == Some(comment_id)))
}

fn finite_vector(value: &Json, size: usize) -> bool {
    value.is_null() || (matches!(value, Json::Arr(_)) && value.items().len() == size
        && value.items().iter().all(|n| n.num().map(|v| v.is_finite()).unwrap_or(false)))
}

/// `value in {None, *allowed}`. Python can't look up a list or an object in a set.
fn one_of(value: &Json, allowed: &[&str]) -> Result<bool> {
    match value {
        Json::Null => Ok(true),
        Json::Str(s) => Ok(allowed.contains(&s.as_str())),
        Json::Arr(_) | Json::Obj(_) => Err(Error::wrong_type()),
        _ => Ok(false),
    }
}

fn validate_payload(payload: &Json) -> Result<()> {
    let fail = |message: &str| -> Result<()> { Err(Error::value(message)) };
    if !payload.is_obj() { return fail("Comment must be an object"); }
    let text = at(payload, "text").str();
    if !text.map(|t| !t.trim_matches(base::pyfmt::is_space).is_empty() && t.chars().count() <= 20000).unwrap_or(false) { return fail("Comment text is required (maximum 20000 characters)"); }
    let anchor = at(payload, "anchor");
    if at(anchor, "kind").is_null() || !one_of(at(anchor, "kind"), &["surface", "part", "view"])? { return fail("Comment anchor must be surface, part, or view"); }
    for (key, size) in [("point_mm", 3), ("normal", 3), ("part_relative", 3), ("screen", 2)] {
        if !finite_vector(at(anchor, key), size) { return fail(&format!("Anchor {} must contain {} finite numbers", key, size)); }
    }
    if at(anchor, "kind").str() == Some("surface") && at(anchor, "point_mm").is_null() { return fail("Surface anchors require point_mm"); }
    let target = at(payload, "target");
    if target.truthy() && !target.is_obj() { return fail("Invalid comment target"); }
    if !one_of(at(target, "model"), &["a", "b", "both"])? { return fail("Invalid comment target"); }
    if !one_of(at(target, "scope"), &["current", "previous", "both"])? { return fail("Invalid comment scope"); }
    if !one_of(at(target, "source_model"), &["a", "b"])? { return fail("Invalid source model"); }
    if !at(target, "part_id").is_null() && at(target, "part_id").str().is_none() { return fail("Part id must be a string"); }
    if at(anchor, "kind").str() == Some("part") && !at(target, "part_id").truthy() { return fail("Part anchors require a part id"); }
    let view = payload.get("view");
    if view.map(|v| !v.is_obj()).unwrap_or(false) { return fail("Comment view must be an object"); }
    let view = at(payload, "view");
    for key in ["position", "target"] {
        if !finite_vector(at(view, key), 3) { return fail(&format!("View {} must contain three finite numbers", key)); }
    }
    let revision = at(payload, "source_revision");
    if !revision.is_null() && !revision.str().map(|r| r.len() == 34 && r.starts_with("r_") && lower_hex(&r[2..])).unwrap_or(false) {
        return fail("source_revision must be a retained revision id (r_<32-hex>)");
    }
    let receipt = at(payload, "source_receipt_sha256");
    if !receipt.is_null() && !receipt.str().map(|r| r.len() == 64 && lower_hex(r)).unwrap_or(false) {
        return fail("source_receipt_sha256 must be a 64-character hex digest");
    }
    let source = at(payload, "source_path");
    if !source.is_null() && !source.str().map(|s| !s.trim_matches(base::pyfmt::is_space).is_empty() && s.chars().count() <= 1000).unwrap_or(false) {
        return fail("source_path must be a non-empty string (maximum 1000 characters)");
    }
    Ok(())
}

fn lower_hex(text: &str) -> bool { text.bytes().all(|b| b.is_ascii_digit() || (b >= b'a' && b <= b'f')) }

fn truthy_or_empty(value: &Json) -> Json { if value.truthy() { value.clone() } else { Json::Obj(Vec::new()) } }

const EXTRA: [&str; 3] = ["source_revision", "source_receipt_sha256", "source_path"];

fn comments_mut(data: &mut Json) -> Result<&mut Vec<Json>> {
    match data.get_mut("comments") { Some(Json::Arr(items)) => Ok(items), _ => Err(Error::value("Review comments file has an invalid shape")) }
}

/// The position of a comment. A missing one is Python's `KeyError`.
fn position(data: &Json, comment_id: &str) -> Result<usize> {
    at(data, "comments").items().iter().position(|c| at(c, "id").str() == Some(comment_id)).ok_or_else(|| Error::key(comment_id))
}

fn push(comment: &mut Json, list: &str, item: Json) {
    let mut items = at(comment, list).items().to_vec();
    items.push(item);
    comment.set(list, Json::Arr(items));
}

pub fn create_comment(project_dir: &Path, payload: &Json, actor: &str, status: Option<&str>) -> Result<Json> {
    validate_payload(payload)?;
    let text = strip(at(payload, "text").str().unwrap_or("")).to_string();
    if text.is_empty() { return Err(Error::value("Comment text is required")); }
    if actor != "human" && actor != "agent" { return Err(Error::value("Comment actor must be human or agent")); }
    let initial = status.unwrap_or(if actor == "agent" { "open" } else { "draft" });
    if initial != "draft" && initial != "open" { return Err(Error::value("A new comment must be draft or open")); }
    let _lock = review_lock(project_dir)?;
    let mut data = load(project_dir)?;
    let number = counter(&data, "next_comment")?;
    let id = format!("C{}", number);
    data.set("next_comment", Json::Int(number + 1));
    let now = now();
    let screenshot = store_screenshot(project_dir, &id, at(payload, "screenshot"))?;
    let mut comment = json::obj(vec![
        ("id", id.into()), ("status", initial.into()), ("author", actor.into()), ("text", text.into()),
        ("source_version", at(payload, "source_version").clone()), ("source_label", at(payload, "source_label").clone()),
        ("target", truthy_or_empty(at(payload, "target"))), ("anchor", at(payload, "anchor").clone()), ("view", truthy_or_empty(at(payload, "view"))),
        ("screenshot", screenshot), ("created_at", now.as_str().into()), ("updated_at", now.as_str().into()),
        ("events", Json::Arr(vec![json::obj(vec![("action", "created".into()), ("at", now.as_str().into()), ("actor", actor.into())])])),
        ("replies", Json::Arr(Vec::new())),
    ]);
    for key in EXTRA { if !at(payload, key).is_null() { comment.set(key, at(payload, key).clone()); } }
    comments_mut(&mut data)?.push(comment.clone());
    save(project_dir, &data)?;
    Ok(comment)
}

/// Loads, changes one comment and saves, under the review lock.
fn change(project_dir: &Path, comment_id: &str, edit: impl FnOnce(&mut Json) -> Result<()>) -> Result<Json> {
    let _lock = review_lock(project_dir)?;
    let mut data = load(project_dir)?;
    let index = position(&data, comment_id)?;
    let comments = comments_mut(&mut data)?;
    edit(&mut comments[index])?;
    let comment = comments[index].clone();
    save(project_dir, &data)?;
    Ok(comment)
}

/// `version` is Json::Null for none.
pub fn reply_to_comment(project_dir: &Path, comment_id: &str, text: &str, actor: &str, version: &Json) -> Result<Json> {
    if text.chars().count() > 20000 { return Err(Error::value("Reply must be text (maximum 20000 characters)")); }
    let message = strip(text).to_string();
    if message.is_empty() { return Err(Error::value("Reply text is required")); }
    if actor != "human" && actor != "agent" { return Err(Error::value("Reply actor must be human or agent")); }
    change(project_dir, comment_id, |comment| {
        if at(comment, "status").str() == Some("draft") { return Err(Error::value("Send the draft before replying to it")); }
        if at(comment, "status").str() == Some("resolved") { return Err(Error::value("Reopen the comment before replying to it")); }
        let now = now();
        let mut reply = json::obj(vec![("actor", actor.into()), ("text", message.as_str().into()), ("at", now.as_str().into())]);
        if !version.is_null() { reply.set("version", version.clone()); }
        push(comment, "replies", reply);
        if at(comment, "status").str() == Some("addressed") {
            comment.set("status", "open".into());
            comment.remove("addressed_in");
        }
        comment.set("updated_at", now.as_str().into());
        let mut event = json::obj(vec![("action", "replied".into()), ("at", now.as_str().into()), ("actor", actor.into())]);
        if !version.is_null() { event.set("version", version.clone()); }
        push(comment, "events", event);
        Ok(())
    })
}

pub fn update_draft_comment(project_dir: &Path, comment_id: &str, payload: &Json) -> Result<Json> {
    validate_payload(payload)?;
    let text = strip(at(payload, "text").str().unwrap_or("")).to_string();
    if text.is_empty() { return Err(Error::value("Comment text is required")); }
    change(project_dir, comment_id, |comment| {
        if at(comment, "status").str() != Some("draft") {
            return Err(Error::value(&format!("Only draft comments can be edited; {} is {}", comment_id, versioning::py_str(at(comment, "status")))));
        }
        let now = now();
        comment.update(json::obj(vec![
            ("text", text.as_str().into()), ("source_version", at(payload, "source_version").clone()),
            ("source_label", at(payload, "source_label").clone()), ("target", truthy_or_empty(at(payload, "target"))),
            ("anchor", at(payload, "anchor").clone()), ("view", truthy_or_empty(at(payload, "view"))), ("updated_at", now.as_str().into()),
        ]));
        for key in EXTRA {
            if !at(payload, key).is_null() { comment.set(key, at(payload, key).clone()); } else { comment.remove(key); }
        }
        if at(payload, "screenshot").truthy() {
            let stored = store_screenshot(project_dir, comment_id, at(payload, "screenshot"))?;
            comment.set("screenshot", stored);
        }
        push(comment, "events", json::obj(vec![("action", "edited".into()), ("at", now.as_str().into()), ("actor", "human".into())]));
        Ok(())
    })
}

pub fn delete_draft_comment(project_dir: &Path, comment_id: &str) -> Result<Json> {
    let _lock = review_lock(project_dir)?;
    let mut data = load(project_dir)?;
    let index = position(&data, comment_id)?;
    let comment = at(&data, "comments").items()[index].clone();
    if at(&comment, "status").str() != Some("draft") {
        return Err(Error::value(&format!("Only draft comments can be deleted; {} is {}", comment_id, versioning::py_str(at(&comment, "status")))));
    }
    comments_mut(&mut data)?.remove(index);
    save(project_dir, &data)?;
    if let Some(screenshot) = at(&comment, "screenshot").str() {
        if !screenshot.is_empty() {
            let candidate = paths::resolve(&project_dir.join(screenshot));
            if candidate.starts_with(paths::resolve(&project_dir.join(".agentcad/reviews/screenshots"))) { let _ = std::fs::remove_file(&candidate); }
        }
    }
    Ok(comment)
}

/// Sends the drafts as one batch. An empty list of ids means all of them.
pub fn submit_drafts(project_dir: &Path, comment_ids: &[String]) -> Result<Json> {
    let _lock = review_lock(project_dir)?;
    let mut data = load(project_dir)?;
    let wanted = |c: &Json| at(c, "status").str() == Some("draft")
        && (comment_ids.is_empty() || at(c, "id").str().map(|id| comment_ids.iter().any(|w| w.as_str() == id)).unwrap_or(false));
    if !at(&data, "comments").items().iter().any(|c| wanted(c)) { return Err(Error::value("No draft comments to submit")); }
    let number = counter(&data, "next_batch")?;
    let batch = format!("R{}", number);
    data.set("next_batch", Json::Int(number + 1));
    let now = now();
    let mut sent = Vec::new();
    for comment in comments_mut(&mut data)?.iter_mut() {
        if !wanted(comment) { continue; }
        comment.set("status", "open".into());
        comment.set("batch_id", batch.as_str().into());
        comment.set("updated_at", now.as_str().into());
        push(comment, "events", json::obj(vec![("action", "submitted".into()), ("at", now.as_str().into()), ("actor", "human".into()), ("batch_id", batch.as_str().into())]));
        sent.push(comment.clone());
    }
    save(project_dir, &data)?;
    Ok(json::obj(vec![("batch_id", batch.into()), ("comments", Json::Arr(sent))]))
}

/// `address`, `resolve` or `reopen`. `version` is Json::Null and `message` empty for none.
pub fn transition_comment(project_dir: &Path, comment_id: &str, action: &str, version: &Json, actor: Option<&str>, message: &str) -> Result<Json> {
    if message.chars().count() > 20000 { return Err(Error::value("Message must be text (maximum 20000 characters)")); }
    let (allowed, new_status, default_actor, past): (&[&str], &str, &str, &str) = match action {
        "address" => (&["open"], "addressed", "agent", "addressed"),
        "resolve" => (&["open", "addressed"], "resolved", "human", "resolved"),
        "reopen" => (&["addressed", "resolved"], "open", "human", "reopened"),
        _ => return Err(Error::value(&format!("Unknown review action '{}'", action))),
    };
    let event_actor = actor.unwrap_or(default_actor);
    change(project_dir, comment_id, |comment| {
        if !at(comment, "status").str().map(|s| allowed.contains(&s)).unwrap_or(false) {
            return Err(Error::value(&format!("Comment {} cannot be {} from status '{}'", comment_id, past, versioning::py_str(at(comment, "status")))));
        }
        if action == "address" && version.is_null() { return Err(Error::value("An addressed comment requires a version")); }
        let now = now();
        comment.set("status", new_status.into());
        comment.set("updated_at", now.as_str().into());
        if action == "address" { comment.set("addressed_in", version.clone()); }
        else if action == "reopen" { comment.remove("addressed_in"); }
        let mut event = json::obj(vec![("action", action.into()), ("at", now.as_str().into()), ("actor", event_actor.into())]);
        if !version.is_null() { event.set("version", version.clone()); }
        let note = strip(message);
        if !note.is_empty() {
            let mut reply = json::obj(vec![("actor", event_actor.into()), ("text", note.into()), ("at", now.as_str().into()), ("action", action.into())]);
            if !version.is_null() { reply.set("version", version.clone()); }
            push(comment, "replies", reply);
            event.set("message", note.into());
        }
        push(comment, "events", event);
        Ok(())
    })
}

pub fn review_summary(project_dir: &Path) -> Result<Json> {
    let comments = list_comments(project_dir, None)?;
    // Python builds these keys from a set, so their order is not fixed there.
    let mut counts = json::obj(Vec::new());
    for status in STATUSES { counts.set(status, comments.iter().filter(|c| at(c, "status").str() == Some(status)).count().into()); }
    let batch = comments.iter().filter(|c| matches!(at(c, "status").str(), Some("open") | Some("addressed")))
        .map(|c| at(c, "batch_id")).filter(|b| b.truthy()).last().cloned().unwrap_or(Json::Null);
    let open = at(&counts, "open").clone();
    let addressed = at(&counts, "addressed").clone();
    Ok(json::obj(vec![("counts", counts), ("open_review_comments", open), ("addressed_review_comments", addressed), ("pending_review_batch", batch)]))
}
