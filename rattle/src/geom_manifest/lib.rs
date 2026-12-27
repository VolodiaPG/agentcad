//! geometry_manifest.py, geometry_notes.py and region_inventory.py: the issued IDs of a saved baseline.
pub mod regions;
pub mod version;
use base::json::{self, Json};
use base::{paths, shlex};
use geom_base::Shape;
use std::path::{Path, PathBuf};

pub const MANIFEST_NAME: &str = "geometry_manifest.json";
pub const SCHEMA_VERSION: i64 = 1;
pub const INVENTORY_REVISION: i64 = 2;
pub const NO_SOLID_BODY_NOTE: &str = "No solid body was detected. volume, surface_area, and center_of_mass are not physical quantities for surface, shell, or wire geometry (reliable: false), and zero-thickness dimensions are expected. Solid-body operations such as fillet, chamfer, and boolean edits do not apply to this input; rebuild a solid from usable profiles or faces, for example by extruding or lofting sections, before editing.";
const EXISTS: &str = "Geometry manifest already exists; issued identities cannot be overwritten.";
const KINDS: [&str; 3] = ["solid", "face", "edge"];

/// `_digest`: SHA-256 of the canonical JSON.
pub fn digest(value: &Json) -> String { geom_base::sha256(value.dumps_canonical().as_bytes()) }

fn field(row: &Json, key: &str) -> Json { row.get(key).cloned().unwrap_or(Json::Null) }
fn text<'a>(row: &'a Json, key: &str) -> &'a str { row.get(key).and_then(|v| v.str()).unwrap_or("") }

/// `str(OSError)` for a file that can't be read.
pub fn os_text(error: &std::io::Error, path: &str) -> String {
    let full = error.to_string();
    let why = full.split(" (os error").next().unwrap_or("");
    format!("[Errno {}] {}: {}", error.raw_os_error().unwrap_or(0), why, geom_base::py_repr(&Json::from(path)))
}

/// `Path.with_name`.
pub fn sibling(path: &str, name: &str) -> String {
    let shown = geom_step::posix(path);
    match shown.rfind('/') { Some(i) => format!("{}/{}", &shown[..i], name), None => name.to_string() }
}

fn inventory(shape: Shape, legacy_normals: bool) -> Result<[Vec<Json>; 3], String> {
    Ok([geom_topo::solid_entries(shape, None)?, geom_topo::face_entries(shape, None, legacy_normals)?, geom_topo::edge_entries(shape, None)?])
}

/// `create_manifest`: issues the IDs of the STEP file and writes the manifest beside it.
/// `source` is Python's dict (kind, filename, sha256, ...). The error text is Python's `ValueError`.
pub fn create_manifest(step_path: &Path, version: i64, source: &Json) -> Result<Json, String> {
    let step = geom_step::posix(&paths::text(step_path));
    if version < 1 { return Err("Geometry version must be a positive integer.".to_string()); }
    let destination = PathBuf::from(sibling(&step, MANIFEST_NAME));
    if destination.exists() { return Err(EXISTS.to_string()); }
    let document = geom_step::assembly::read(&step)?;
    let listed = inventory(document.shape, false)?;
    let origin = field(source, "assembly_metadata");
    let mut entities: Vec<(String, Json)> = Vec::new();
    let mut position: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let add = |position: &mut std::collections::HashMap<String, usize>, entities: &mut Vec<(String, Json)>, id: String, entry: Json| { position.insert(id.clone(), entities.len()); entities.push((id, entry)); };
    for (kind, entries) in KINDS.iter().zip(listed.iter()) {
        for entry in entries {
            let index = field(entry, "id");
            let object_id = format!("{}_v{}_{}", kind, version, index.int().unwrap_or(0));
            let mut record = entry.clone();
            record.set("id", object_id.as_str().into());
            record.set("kind", (*kind).into());
            record.set("index", index);
            record.set("units", "mm".into());
            record.set("coordinate_frame", "assembly".into());
            record.set("occurrence_ids", Json::Arr(Vec::new()));
            add(&mut position, &mut entities, object_id, record);
        }
    }
    let mut definitions: Vec<(String, String)> = Vec::new();
    for (i, (definition, shape)) in document.definitions.iter().zip(document.definition_shapes.iter()).enumerate() {
        let object_id = format!("part_v{}_{}", version, i + 1);
        definitions.push((text(definition, "source_id").to_string(), object_id.clone()));
        let tight = geom_base::ask("geom_tight_box", *shape, vec![])?;
        let limits = geom_base::list(&tight, "box");
        let at = |i: usize| geom_base::round4(limits.get(i).and_then(|v| v.num()).unwrap_or(f64::NAN));
        let bbox = json::obj(vec![("x", json::arr(vec![at(0), at(3)])), ("y", json::arr(vec![at(1), at(4)])), ("z", json::arr(vec![at(2), at(5)]))]);
        let volume = geom_base::num(&geom_base::ask("geom_volume", *shape, vec![])?, "volume");
        let record = json::obj(vec![("id", object_id.as_str().into()), ("kind", "part".into()), ("definition_kind", field(definition, "kind")),
            ("document_label", field(definition, "source_id")), ("name", field(definition, "name")), ("name_status", field(definition, "name_status")),
            ("metadata_origin", origin.clone()), ("bbox", bbox), ("volume", volume.into()), ("units", "mm".into()),
            ("coordinate_frame", "definition_local".into()), ("occurrence_ids", Json::Arr(Vec::new()))]);
        add(&mut position, &mut entities, object_id, record);
    }
    let occurrences: std::collections::HashMap<String, String> = document.occurrences.iter().enumerate()
        .map(|(i, o)| (text(o, "source_id").to_string(), format!("occurrence_v{}_{}", version, i + 1))).collect();
    let mut order: Vec<String> = Vec::new();
    for occurrence in &document.occurrences {
        let object_id = occurrences[text(occurrence, "source_id")].clone();
        order.push(object_id.clone());
        let ids = |key: &str, kind: &str| -> Vec<String> {
            geom_base::list(occurrence, key).iter().map(|i| format!("{}_v{}_{}", kind, version, i.int().unwrap_or(0))).collect()
        };
        let members = [ids("solid_ids", "solid"), ids("face_ids", "face"), ids("edge_ids", "edge")];
        let definition = text(occurrence, "definition_id");
        let part_id = definitions.iter().find(|d| d.0.as_str() == definition).map(|d| d.1.clone()).unwrap_or_default();
        let status = text(occurrence, "mapping_status");
        let parent: Option<String> = occurrence.get("parent_id").and_then(|p| p.str()).and_then(|p| occurrences.get(p).cloned());
        let record = json::obj(vec![("id", object_id.as_str().into()), ("kind", "occurrence".into()), ("part_id", part_id.as_str().into()),
            ("parent_id", parent.into()), ("document_path", field(occurrence, "source_id")), ("name", field(occurrence, "name")),
            ("name_status", field(occurrence, "name_status")), ("placement", field(occurrence, "placement")), ("units", "mm".into()),
            ("coordinate_frame", "assembly".into()), ("mapping_status", if status == "source_exact" { "baseline_exact" } else { status }.into()),
            ("members", json::obj(vec![("solid", json::arr(members[0].clone())), ("face", json::arr(members[1].clone())), ("edge", json::arr(members[2].clone()))])),
            ("metadata_origin", origin.clone()), ("children", Json::Arr(Vec::new()))]);
        add(&mut position, &mut entities, object_id.clone(), record);
        let owners = std::iter::once(part_id).chain(members.into_iter().flatten());
        for owner in owners {
            if let Some(at) = position.get(&owner) {
                if let Some(list) = entities[*at].1.get_mut("occurrence_ids") { list.push(object_id.as_str().into()); }
            }
        }
    }
    for object_id in &order {
        let parent = entities[position[object_id]].1.get("parent_id").and_then(|p| p.str()).map(|p| p.to_string());
        if let Some(parent) = parent {
            if let Some(children) = entities[position[&parent]].1.get_mut("children") { children.push(object_id.as_str().into()); }
        }
    }
    let data = std::fs::read(&step).map_err(|e| os_text(&e, &step))?;
    let count = |assembly: bool| document.definitions.iter().filter(|d| (text(d, "kind") == if assembly { "assembly" } else { "part" })).count();
    let placed = |assembly: bool| document.occurrences.iter().filter(|o| (text(o, "mapping_status") == "assembly") == assembly).count();
    let counts = json::obj(vec![("solids", listed[0].len().into()), ("faces", listed[1].len().into()), ("edges", listed[2].len().into()),
        ("part_definitions", count(false).into()), ("assembly_definitions", count(true).into()),
        ("part_occurrences", placed(false).into()), ("assembly_occurrences", placed(true).into())]);
    let mut payload = json::obj(vec![("schema_version", SCHEMA_VERSION.into()), ("inventory_revision", INVENTORY_REVISION.into()), ("version", version.into()),
        ("baseline", json::obj(vec![("file", geom_step::name(&step).into()), ("sha256", geom_base::sha256(&data).into())])),
        ("kernel_version", version::kernel_version()?.into()), ("source", source.clone()), ("hierarchy_status", document.hierarchy_status.as_str().into()),
        ("recognition", json::obj(vec![("status", "not_available".into())])), ("counts", counts), ("entities", Json::Obj(entities))]);
    let manifest_id = digest(&payload);
    payload.set("manifest_id", manifest_id.into());
    match versioning::publish_new(&destination, &versioning::json_bytes(&payload)) {
        Ok(true) => Ok(payload),
        Ok(false) => Err(EXISTS.to_string()),
        Err(e) => Err(e.message),
    }
}

/// The checks of `read_manifest` inside its `try`. The first of the pair is true for errors that Python words as
/// "Cannot read geometry manifest".
fn checked(step: &str, path: &str) -> Result<Json, (bool, String)> {
    let cannot = |why: String| (true, why);
    let raw = std::fs::read(path).map_err(|e| cannot(os_text(&e, path)))?;
    let content = String::from_utf8(raw).map_err(|e| (false, e.to_string()))?;
    let mut payload = json::parse(&content).map_err(cannot)?;
    if !payload.is_obj() { return Err(cannot("list indices must be integers or slices, not str".to_string())); }
    let need = |row: &Json, key: &str| row.get(key).cloned().ok_or_else(|| cannot(format!("'{}'", key)));
    if need(&payload, "schema_version")?.num() != Some(SCHEMA_VERSION as f64) { return Err((false, "Unsupported geometry manifest schema; re-import the source.".to_string())); }
    let revision = payload.get("inventory_revision").cloned().unwrap_or(Json::Int(1));
    if !matches!(revision, Json::Int(1) | Json::Int(2)) { return Err((false, "Unsupported geometry inventory revision; re-import before selecting.".to_string())); }
    let manifest_id = payload.remove("manifest_id").ok_or_else(|| cannot("'manifest_id'".to_string()))?;
    if Some(digest(&payload).as_str()) != manifest_id.str() { return Err((false, "Geometry manifest integrity check failed; restore the original manifest.".to_string())); }
    payload.set("manifest_id", manifest_id);
    let baseline = need(&payload, "baseline")?;
    let mismatch = || (false, "Baseline does not match its geometry manifest; use the original version or re-import.".to_string());
    if need(&baseline, "file")?.str() != Some(geom_step::name(step).as_str()) { return Err(mismatch()); }
    let data = std::fs::read(step).map_err(|e| cannot(os_text(&e, step)))?;
    if need(&baseline, "sha256")?.str() != Some(geom_base::sha256(&data).as_str()) { return Err(mismatch()); }
    if need(&payload, "kernel_version")?.str() != Some(version::kernel_version().map_err(cannot)?.as_str()) {
        return Err((false, "Geometry manifest uses another CAD kernel version; re-import before using its selectors.".to_string()));
    }
    Ok(payload)
}

/// `read_manifest`: the checked payload.
pub fn read_manifest(step_path: &Path) -> Result<Json, String> {
    let step = geom_step::posix(&paths::text(step_path));
    checked(&step, &sibling(&step, MANIFEST_NAME)).map_err(|(wrapped, why)| if wrapped {
        format!("Cannot read geometry manifest for {}: {}. Import the geometry to issue IDs.", geom_step::name(&step), why)
    } else { why })
}

/// The kind, version digits and number of a typed ID such as `face_v1_1`.
pub fn parse_id(object_id: &str) -> Option<(&str, &str, &str)> {
    let (kind, rest) = object_id.split_once("_v")?;
    if !["part", "occurrence", "solid", "face", "edge"].iter().any(|k| *k == kind) { return None; }
    let (version, number) = rest.split_once('_')?;
    let whole = |s: &str| !s.is_empty() && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit());
    if whole(version) && whole(number) { Some((kind, version, number)) } else { None }
}

/// `record`.
pub fn record(payload: &Json, object_id: &str) -> Result<Json, String> {
    let (_, version, _) = parse_id(object_id).ok_or_else(|| "Use a typed ID from this version's geometry manifest, such as face_v1_1.".to_string())?;
    let own = geom_base::py_str(&field(payload, "version"));
    if version != own.as_str() { return Err(format!("ID {} belongs to another version; this baseline is v{}.", object_id, own)); }
    let mut result = payload.get("entities").and_then(|e| e.get(object_id)).cloned()
        .ok_or_else(|| format!("Unknown geometry ID {}; inspect this baseline's geometry manifest.", object_id))?;
    if text(&result, "kind") == "face" && payload.get("inventory_revision").and_then(|r| r.int()).unwrap_or(1) == 1 {
        result.set("normal_coordinate_frame", "surface_local".into());
    }
    Ok(result)
}

/// The entities of a manifest, in its order.
pub fn entities(payload: &Json) -> &[(String, Json)] { match payload.get("entities") { Some(e) => e.entries(), None => &[] } }

/// `summary`. `step_path` is the path as the examples show it.
pub fn summary(step_path: &str, payload: &Json) -> Json {
    let step = geom_step::posix(step_path);
    let mut roots: Vec<String> = entities(payload).iter()
        .filter(|(_, e)| text(e, "kind") == "occurrence" && e.get("parent_id").map(|p| p.is_null()).unwrap_or(true))
        .map(|(_, e)| text(e, "id").to_string()).collect();
    roots.sort_by_key(|id| id.rsplit('_').next().and_then(|n| n.parse::<i64>().ok()).unwrap_or(0));
    let first = |kind: &str| -> Json { entities(payload).iter().find(|(_, e)| text(e, "kind") == kind).map(|(_, e)| field(e, "id")).unwrap_or(Json::Null) };
    let face = first("face");
    let example = roots.first().cloned().unwrap_or(geom_base::py_str(&face));
    let total = roots.len();
    roots.truncate(10);
    json::obj(vec![("path", sibling(&step, MANIFEST_NAME).into()), ("manifest_id", field(payload, "manifest_id")), ("version", field(payload, "version")),
        ("baseline_sha256", payload.get("baseline").map(|b| field(b, "sha256")).unwrap_or(Json::Null)), ("counts", field(payload, "counts")),
        ("recognition", field(payload, "recognition")), ("root_occurrence_ids", json::arr(roots)), ("root_occurrences_total", total.into()),
        ("sample_ids", json::obj(vec![("face", face), ("edge", first("edge"))])), ("id_scope", "version_local".into()),
        ("cross_version_correspondence", "not_available".into()),
        ("lookup_example", format!("agentcad inspect {} --id {}", shlex::quote(&step), example).into()),
        ("image_example", format!("agentcad inspect {} --image", shlex::quote(&step)).into())])
}

/// Numbers compare by value, as Python's `==` does.
pub fn same(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Arr(x), Json::Arr(y)) => x.len() == y.len() && x.iter().zip(y.iter()).all(|(x, y)| same(x, y)),
        (Json::Obj(x), Json::Obj(_)) => x.len() == b.entries().len() && x.iter().all(|(k, v)| b.get(k).map(|w| same(v, w)).unwrap_or(false)),
        (Json::Str(x), Json::Str(y)) => x == y,
        (Json::Bool(x), Json::Bool(y)) => x == y,
        (Json::Null, Json::Null) => true,
        _ => match (a.num(), b.num()) { (Some(x), Some(y)) => x == y, _ => false },
    }
}

fn matches_issued(listed: &[Vec<Json>; 3], expected: &[Vec<Json>; 3]) -> bool {
    listed.iter().zip(expected.iter()).all(|(a, b)| a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| same(x, y)))
}

/// `BaselineGeometry`: a verified baseline whose typed IDs name its topology.
pub struct Baseline { manifest: Json, shape: Shape }

impl Baseline {
    pub fn load(step_path: &Path) -> Result<Baseline, String> {
        let step = geom_step::posix(&paths::text(step_path));
        let manifest = read_manifest(step_path)?;
        let document = geom_step::assembly::read(&step)?;
        let mut expected: [Vec<Json>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for (_, entry) in entities(&manifest) {
            let kind = match KINDS.iter().position(|k| *k == text(entry, "kind")) { Some(i) => i, None => continue };
            let mut row = entry.clone();
            for key in ["kind", "units", "coordinate_frame", "occurrence_ids"] { row.remove(key); }
            let index = row.remove("index").ok_or_else(|| "'index'".to_string())?;
            row.set("id", index);
            expected[kind].push(row);
        }
        for entries in expected.iter_mut() { entries.sort_by_key(|e| e.get("id").and_then(|i| i.int()).unwrap_or(0)); }
        let legacy = manifest.get("inventory_revision").and_then(|r| r.int()).unwrap_or(1) == 1;
        if !matches_issued(&inventory(document.shape, legacy)?, &expected) {
            return Err("Reloaded geometry no longer matches the issued ID mapping; re-import before selecting.".to_string());
        }
        let flat = geom_base::ask("insp_flat", document.shape, vec![])?;
        let shape = Shape(geom_base::int(&flat, "shape"));
        // The same members in the same order measure the same, so only a difference is worth a second pass.
        if flat.get("same").and_then(|s| s.bool()) != Some(true) && !matches_issued(&inventory(shape, legacy)?, &expected) {
            return Err("Build123d baseline container changed the issued ID mapping; re-import before selecting.".to_string());
        }
        Ok(Baseline { manifest, shape })
    }

    pub fn manifest(&self) -> &Json { &self.manifest }
    pub fn manifest_id(&self) -> &str { text(&self.manifest, "manifest_id") }
    pub fn shape(&self) -> Shape { self.shape }

    /// `image_shape`: a kernel handle of the ID's geometry in assembly coordinates.
    pub fn image_shape(&self, object_id: &str) -> Result<Shape, String> {
        let entry = record(&self.manifest, object_id)?;
        let kind = text(&entry, "kind").to_string();
        if KINDS.iter().any(|k| *k == kind.as_str()) {
            let answer = geom_base::ask("insp_member", self.shape, vec![("kind", kind.as_str().into()), ("index", field(&entry, "index"))])?;
            return Ok(Shape(geom_base::int(&answer, "shape")));
        }
        let all = self.manifest.get("entities");
        let entity = |id: &str| all.and_then(|e| e.get(id));
        let mut pending: Vec<String> = if kind.as_str() == "occurrence" { vec![object_id.to_string()] }
            else { geom_base::list(&entry, "occurrence_ids").iter().filter_map(|v| v.str().map(|s| s.to_string())).collect() };
        let mut members: [std::collections::BTreeSet<i64>; 3] = [Default::default(), Default::default(), Default::default()];
        let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
        while let Some(current) = pending.pop() {
            if !visited.insert(current.clone()) { continue; }
            let occurrence = entity(&current).ok_or_else(|| format!("'{}'", current))?;
            pending.extend(geom_base::list(occurrence, "children").iter().filter_map(|v| v.str().map(|s| s.to_string())));
            for (at, name) in KINDS.iter().enumerate() {
                for value in geom_base::list(occurrence.get("members").unwrap_or(&Json::Null), name) {
                    let id = value.str().unwrap_or("");
                    let member = entity(id).ok_or_else(|| format!("'{}'", id))?;
                    members[at].insert(geom_base::int(member, "index"));
                }
            }
        }
        let list = |at: usize| json::arr(members[at].iter().copied().collect::<Vec<i64>>());
        let answer = geom_base::ask("insp_compound", self.shape, vec![("solids", list(0)), ("faces", list(1)), ("edges", list(2))])?;
        Ok(Shape(geom_base::int(&answer, "shape")))
    }
}
