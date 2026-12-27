//! The picture side of agentcad: render.py, section.py, part_rendering.py, label_layout.py, view_spec.py,
//! geometry_images.py and the section specs of viewer_config.py. Shapes are kernel handles (`i64`).
pub mod canvas;
pub mod compose;
pub mod labels;
pub mod parts;
pub mod scene;
pub mod section;
pub mod sheet;
pub mod spec;

use base::json::{self, Json};
pub use canvas::Canvas;
pub use scene::{Part, Scene, Settings};

pub fn point(x: f64, y: f64, z: f64) -> Json { json::arr(vec![x, y, z]) }

/// One kernel operation with these fields.
pub fn ask(operation: &str, fields: Vec<(&str, Json)>) -> Result<Json, String> {
    kernel::call(operation, &json::obj(fields))
}

/// The handle that an operation answers with.
pub fn handle(answer: &Json, key: &str) -> Result<i64, String> {
    answer.get(key).and_then(|v| v.int()).ok_or_else(|| format!("the geometry kernel gave no {}", key))
}

/// step_io.py `load_cad_shape` for a file that exists. The error has Python's message.
pub fn load_cad_shape(path: &std::path::Path) -> Result<i64, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // pathlib's `suffix`
    let suffix = match name.rfind('.') { Some(i) if i > 0 && i + 1 < name.len() => name[i..].to_lowercase(), _ => String::new() };
    let format = match suffix.as_str() {
        ".step" | ".stp" => "step",
        ".brep" => "brep",
        _ => return Err(format!("Unsupported CAD extension '{}' for {}. load_cad_shape handles .step / .stp / .brep — use file_detect for graceful intake of other formats.", suffix, name)),
    };
    let read = || {
        let answer = ask("view_load", vec![("path", base::paths::text(path).into()), ("format", format.into()), ("name", name.as_str().into())])?;
        match answer.get("shape").and_then(|s| s.int()) {
            Some(shape) => Ok(shape),
            None => Err(answer.get("message").and_then(|m| m.str()).unwrap_or("cannot load the file").to_string()),
        }
    };
    if format == "step" { step_cache::load(path, read) } else { read() }
}
