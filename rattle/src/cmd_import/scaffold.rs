//! `_edit_scaffold`: the edit.py that a new baseline gets. The templates are those of import_cmd.py, with
//! `@STEP@`, `@LABEL@` and `@ORIGINAL@` where Python's f-string has its values.
use base::json::Json;
use base::shlex;

/// One pass, so that a value that holds a marker stays as it is.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match values.iter().find(|(key, _)| rest.starts_with(*key)) {
            Some((key, value)) => { out.push_str(value); rest = &rest[key.len()..]; }
            None => { out.push('@'); rest = &rest[1..]; }
        }
    }
    out.push_str(rest);
    out
}

pub fn edit(version_dir: &str, original: &str, label: &str, runtime: &str, build_dir: Option<&str>, geometry_manifest: bool) -> String {
    let step = Json::from(format!("{}/output.step", version_dir)).dumps();
    let template = if runtime == "cadquery" { include_str!("scaffold_cadquery.txt") } else { include_str!("scaffold_build123d.txt") };
    let mut source = fill(template, &[("@STEP@", &step), ("@LABEL@", label), ("@ORIGINAL@", original)]);
    if runtime != "cadquery" && geometry_manifest {
        let name = geom_step::name(version_dir);
        let token = name.split('_').next().unwrap_or("").to_string();
        let lookup = format!("# Typed IDs are bound to this baseline's geometry_manifest.json.\n# Inspect IDs, images and code selectors refer to this saved baseline.\n# Look up one record: agentcad inspect {} --id face_{}_1\n# Select it with geometry.pick_face('face_v...') or geometry.pick_edge('edge_v...').\n# Selectors address the original baseline; inspect each newly saved version.\n\n# --- Edit here",
            shlex::quote(&format!("{}/output.step", version_dir)), token);
        source = source.replace("from build123d import *", "from build123d import *\nfrom agentcad.geometry_manifest import load_geometry")
            .replace("# load_step() returns the imported baseline as a build123d Part.", "# geometry.shape returns the checked imported baseline as a build123d Part.")
            .replace(&format!("base = load_step({})", step), &format!("geometry = load_geometry({})\nbase = geometry.shape", step))
            .replace("# --- Edit here", &lookup);
    }
    if let Some(build_dir) = build_dir {
        source = source.replace("agentcad run edit.py --label my_edit", &format!("agentcad run edit.py --label my_edit --build-dir {}", shlex::quote(build_dir)));
    }
    source
}
