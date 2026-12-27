//! geometry_images.py: lazy four-view images whose targets are the issued baseline geometry IDs.
use crate::cache::Lease;
use crate::report::Session;
use crate::util;
use crate::Failure;
use base::json::{self, Json};
use geom_manifest::{digest, record};
use render::sheet;
use std::path::Path;

fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }

/// `geometry_image`: a checked, ID-bound sheet under the cache policy that the caller holds.
pub fn geometry_image(step: &str, output_root: &str, object_id: Option<&str>, isolate: bool, session: &mut Session, cache: &mut Lease) -> Result<Json, Failure> {
    let mut image = build(step, output_root, object_id, isolate, session, cache)?;
    cache.use_paths(&[text(&image, "png").to_string(), text(&image, "metadata").to_string()])?;
    if !session.report_scope { image.set("retention", cache.reference()?); }
    Ok(image)
}

fn cached(png: &str, metadata: &str, key: &Json) -> Option<Json> {
    let mut saved = json::parse(&std::fs::read_to_string(metadata).ok()?).ok()?;
    if !saved.is_obj() { return None; }
    let checksum = saved.remove("metadata_sha256")?;
    if !geom_manifest::same(saved.get("request")?, key) || checksum.str() != Some(digest(&saved).as_str()) { return None; }
    if geom_base::sha256(&std::fs::read(png).ok()?) != text(&saved, "png_sha256") { return None; }
    Some(saved)
}

fn build(step: &str, output_root: &str, object_id: Option<&str>, isolate: bool, session: &mut Session, cache: &mut Lease) -> Result<Json, Failure> {
    let step = geom_step::posix(step);
    let value = |why: String| Failure::value(why);
    let saved = geom_manifest::read_manifest(Path::new(&step)).map_err(value)?;
    if let Some(id) = object_id { record(&saved, id).map_err(value)?; }
    if isolate && object_id.is_none() { return Err(value("--isolate requires --id so the isolated target is explicit.".to_string())); }
    let mode = if isolate { "isolated" } else if object_id.is_some() { "highlighted" } else { "overall" };
    let manifest_id = text(&saved, "manifest_id").to_string();
    let key = json::obj(vec![
        ("manifest_id", manifest_id.as_str().into()), ("baseline_sha256", saved.get("baseline").and_then(|b| b.get("sha256")).cloned().unwrap_or(Json::Null)),
        ("renderer", sheet::IMAGE_REVISION.into()), ("object_id", object_id.map(|s| s.to_string()).into()), ("mode", mode.into()),
        ("size", json::arr(vec![Json::Int(sheet::IMAGE_SIZE), Json::Int(sheet::IMAGE_SIZE)])), ("views", json::arr(sheet::IMAGE_VIEWS.to_vec())),
    ]);
    let directory = util::join(output_root, "inspection");
    let stem = format!("{}_{}_{}", object_id.unwrap_or("overall"), mode, &digest(&key)[..16]);
    let png = util::join(&directory, &format!("{}.png", stem));
    let metadata = util::join(&directory, &format!("{}.json", stem));
    if let Some(found) = cached(&png, &metadata, &key) { return Ok(sheet::image_response(&found, &png, &metadata)); }

    let context = session.context(&step, &manifest_id)?;
    let overall = context.shape();
    let target = match object_id { Some(id) => Some(context.image_shape(id).map_err(value)?), None => None };
    let frame = match target { Some(t) if isolate => t, _ => overall };
    let ids: Vec<String> = match object_id {
        Some(id) => vec![id.to_string()],
        None => { let (parts, features) = crate::report::select_samples(&saved); parts.iter().chain(features.iter()).map(|e| text(e, "id").to_string()).collect() }
    };
    let mut annotations = Vec::new();
    for id in &ids {
        let shape = context.image_shape(id).map_err(value)?;
        annotations.push(json::obj(vec![("id", id.as_str().into()), ("point", sheet::anchor(shape.0).map_err(value)?)]));
    }
    let bounds = sheet::bounds(frame.0).map_err(value)?;
    let part_scope: Option<String> = match object_id {
        Some(id) if text(&record(&saved, id).map_err(value)?, "kind") == "part" => Some("all placed occurrences".to_string()),
        _ => None,
    };
    let labelled = ids.len();
    let inventory = geom_manifest::entities(&saved).len();
    let model = sheet::bounds(overall.0).map_err(value)?;
    let aimed = match target { Some(t) => sheet::bounds(t.0).map_err(value)?, None => Json::Null };
    let title = match object_id {
        Some(id) if part_scope.is_some() => format!("{} | ALL PLACED OCCURRENCES", id),
        Some(id) => id.to_string(),
        None => format!("MODEL v{}", geom_base::int(&saved, "version")),
    };
    let annotations = Json::Arr(annotations);
    let mut result = json::obj(vec![("request", key), ("coordinate_frame", "assembly".into()), ("units", "mm".into()), ("model", model),
        ("target", aimed), ("frame", bounds.clone()), ("annotations", annotations.clone()),
        ("labels", json::obj(vec![("returned", labelled.into()), ("inventory_total", inventory.into()),
            ("scope", if object_id.is_some() { "selected_target" } else { "sample" }.into()),
            ("complete", (object_id.is_some() || labelled == inventory).into())])),
        ("highlight_style", if target.is_some() && !isolate { "orange target shown through gray model".into() } else { Json::Null }),
        ("part_scope", part_scope.into())]);
    util::mkdirs(Path::new(&directory))?;
    let scratch = util::join(&directory, &format!(".render-{}", versioning::token_hex(8).map_err(|e| Failure::new("OSError", e.message))?));
    util::mkdirs(Path::new(&scratch))?;
    let done = (|| -> Result<(), Failure> {
        let temporary = util::join(&scratch, "sheet.png");
        let empty = json::obj(vec![]);
        let projections = sheet::render_geometry_sheet(frame.0, Path::new(&temporary), &annotations,
            bounds.get("dimensions").unwrap_or(&empty), &title, if isolate { None } else { target.map(|t| t.0) }).map_err(value)?;
        result.set("projections", projections);
        let data = std::fs::read(&temporary).map_err(|e| util::io(e, Path::new(&temporary)))?;
        result.set("png_sha256", geom_base::sha256(&data).into());
        // An input altered while rendering must not be published as the original.
        let now = geom_manifest::read_manifest(Path::new(&step)).map_err(value)?;
        if text(&now, "manifest_id") != manifest_id.as_str() { return Err(value("Baseline changed during image rendering; retry with the original version.".to_string())); }
        let mut published = result.clone();
        published.set("metadata_sha256", digest(&result).into());
        cache.publish_image(&temporary, &png, &metadata, &published)
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    done?;
    Ok(sheet::image_response(&result, &png, &metadata))
}
