//! step_assembly.py: names, references, placements and geometry from STEP, without flattening the parts.
use base::json::{self, Json};
use base::paths;
use geom_base::Shape;
use std::path::Path;

/// `StepAssembly`. `definitions` and `occurrences` have the field names of the Python data classes.
pub struct Assembly { pub shape: Shape, pub definitions: Vec<Json>, pub definition_shapes: Vec<Shape>, pub occurrences: Vec<Json>, pub source_length_units: Vec<String>, pub hierarchy_status: String }

/// A label with a name that a person probably didn't write.
fn name_status(name: Option<&str>) -> &'static str {
    let name = match name { Some(n) => n, None => return "missing" };
    let reference = name.strip_prefix("=>[").and_then(|r| r.strip_suffix(']')).map(|r| !r.is_empty() && !r.contains(']')).unwrap_or(false);
    let translator = name.strip_prefix("Open CASCADE STEP translator ").map(|r| !r.contains('\n')).unwrap_or(false);
    if reference || translator { "generated_pattern" } else { "document_label" }
}

/// `read_step_assembly`. The error text is Python's `ValueError`.
pub fn read(path: &str) -> Result<Assembly, String> {
    let shown = crate::posix(path);
    if !Path::new(&shown).is_file() { return Err(format!("CAD file not found: {}", shown)); }
    let fail = |why: String| format!("Could not read STEP assembly {}: {}", crate::name(path), why);
    let answer = kernel::call("geom_assembly_read", &json::obj(vec![("path", shown.as_str().into())])).map_err(fail)?;
    if let Some(why) = answer.get("failure").and_then(|f| f.str()) { return Err(fail(why.to_string())); }
    let field = |row: &Json, key: &str| row.get(key).cloned().unwrap_or(Json::Null);
    let assembly = |row: &Json| row.get("assembly").and_then(|a| a.bool()) == Some(true);
    let definitions: Vec<Json> = geom_base::list(&answer, "definitions").iter().map(|d| {
        let name = field(d, "name");
        json::obj(vec![("source_id", field(d, "source_id")), ("name_status", name_status(name.str()).into()), ("name", name),
            ("kind", if assembly(d) { "assembly" } else { "part" }.into())])
    }).collect();
    let rows = geom_base::list(&answer, "occurrences");
    if rows.is_empty() { return Err(fail("file has no addressable assembly roots".to_string())); }
    // A face that two occurrences own can't name either of them.
    let mut owners: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    let mut shared = vec![false; rows.len()];
    for (i, row) in rows.iter().enumerate() {
        for face in geom_base::list(row, "face_ids") {
            let id = face.int().unwrap_or(0);
            match owners.get(&id) { Some(first) => { let first = *first; shared[first] = true; shared[i] = true; } None => { owners.insert(id, i); } }
        }
    }
    let occurrences = rows.iter().enumerate().map(|(i, r)| {
        let name = field(r, "name");
        let status = if shared[i] { "shared_topology" } else if assembly(r) { "assembly" } else { "source_exact" };
        json::obj(vec![("source_id", field(r, "source_id")), ("definition_id", field(r, "definition_id")), ("parent_id", field(r, "parent_id")),
            ("name_status", name_status(name.str()).into()), ("name", name), ("placement", field(r, "placement")),
            ("solid_ids", field(r, "solid_ids")), ("face_ids", field(r, "face_ids")), ("edge_ids", field(r, "edge_ids")), ("mapping_status", status.into())])
    }).collect();
    let nested = definitions.iter().any(|d| d.get("kind").and_then(|k| k.str()) == Some("assembly"));
    Ok(Assembly {
        shape: Shape(geom_base::int(&answer, "shape")), definitions, occurrences,
        definition_shapes: geom_base::list(&answer, "definitions").iter().map(|d| Shape(geom_base::int(d, "shape"))).collect(),
        source_length_units: geom_base::list(&answer, "units").iter().filter_map(|u| u.str().map(|s| s.to_string())).collect(),
        hierarchy_status: if nested { "assembly_structure" } else { "flat_roots" }.to_string(),
    })
}

/// `write_step_assembly`: the retained document, with its names and tree.
pub fn write(assembly: &Assembly, path: &Path) -> Result<(), String> {
    let answer = kernel::call("geom_assembly_write", &json::obj(vec![("document", Json::Int(assembly.shape.0)), ("path", paths::text(path).into())]))?;
    if answer.get("transfer").and_then(|t| t.bool()) != Some(true) { return Err("STEP assembly transfer did not complete".to_string()); }
    if answer.get("write").and_then(|t| t.bool()) != Some(true) { return Err(format!("STEP assembly write did not complete: {}", paths::text(path))); }
    Ok(())
}
