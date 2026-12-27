//! Shape loading and its errors (step_io.py, step_assembly.py, file_detect.py).
pub mod detect;
pub mod assembly;
use base::json::{self, Json};
use base::paths;
use geom_base::Shape;
use std::path::Path;

/// A path as `str(Path(p))` shows it: no `.` parts, doubled or final slashes.
pub fn posix(text: &str) -> String {
    let parts: Vec<&str> = text.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let joined = parts.join("/");
    if text.starts_with('/') { format!("/{}", joined) } else if joined.is_empty() { ".".to_string() } else { joined }
}
/// `Path.name`.
pub fn name(path: &str) -> String {
    let shown = posix(path);
    if shown.as_str() == "." || shown.as_str() == "/" { return String::new(); }
    shown.rsplit('/').next().unwrap_or("").to_string()
}
/// `Path.suffix`, as written.
pub fn suffix(path: &str) -> String {
    let name = name(path);
    match name.rfind('.') { Some(i) if i > 0 && i + 1 < name.len() => name[i..].to_string(), _ => String::new() }
}

fn format_of(path: &str, hint: Option<&str>) -> Result<Option<&'static str>, String> {
    if let Some(hint) = hint {
        let lower = hint.to_lowercase();
        return match lower.trim_start_matches('.') {
            "step" | "stp" => Ok(Some("step")),
            "brep" => Ok(Some("brep")),
            _ => Err(format!("Unsupported CAD format hint '{}'. load_cad_shape accepts 'step' or 'brep'.", hint)),
        };
    }
    let lower = suffix(path).to_lowercase();
    Ok(match lower.as_str() { ".step" | ".stp" => Some("step"), ".brep" => Some("brep"), _ => None })
}

/// `load_cad_shape`: STEP, STP or BREP into the kernel. The error text is Python's `ValueError`. A STEP file that was
/// loaded before comes from the cache.
pub fn load(path: &str, hint: Option<&str>) -> Result<Shape, String> {
    let shown = posix(path);
    if !Path::new(&shown).exists() { return Err(format!("CAD file not found: {}", shown)); }
    let file = name(path);
    let format = match format_of(path, hint)? {
        Some(f) => f,
        None => return Err(format!("Unsupported CAD extension '{}' for {}. load_cad_shape handles .step / .stp / .brep \u{2014} use file_detect for graceful intake of other formats.", suffix(path).to_lowercase(), file)),
    };
    if format == "step" { return step_cache::load(Path::new(&shown), || read(&shown, &file, format)).map(Shape); }
    read(&shown, &file, format).map(Shape)
}

fn read(shown: &str, file: &str, format: &str) -> Result<i64, String> {
    let answer = kernel::call("geom_load", &json::obj(vec![("path", shown.into()), ("format", format.into())]))?;
    let detail = answer.get("detail").and_then(|d| d.str()).unwrap_or("").to_string();
    match answer.get("failure").and_then(|f| f.str()) {
        Some("parse") => return Err(if format == "step" {
            format!("Could not parse STEP file {}: {}. The file may be incomplete or corrupted.", file, detail)
        } else { format!("Could not parse BREP file {}: {}.", file, detail) }),
        Some("no_shapes") => return Err(format!("{} parsed but contains no geometric shapes. The file may be empty or contain only metadata. Try re-exporting with 'include solids' enabled in your CAD tool.", file)),
        Some("brep_false") => return Err(format!("BRepTools.Read returned false for {}. The file may be incomplete or corrupted.", file)),
        Some("null") => return Err(format!("{} parsed but produced a null shape. The file may be truncated or corrupted.", file)),
        _ => {}
    }
    if answer.get("geometry").and_then(|g| g.bool()) != Some(true) {
        return Err(format!("{} parsed but contains no solids, shells, or faces. Common causes: assembly references missing their children, or surfaces-only export from a CAD tool that stripped the solid bodies. Try re-exporting with 'include solids' enabled.", file));
    }
    Ok(geom_base::int(&answer, "shape"))
}

/// `write_step_shape`. The error text is Python's `RuntimeError`.
pub fn write_step(shape: Shape, path: &Path) -> Result<(), String> {
    let answer = geom_base::ask("geom_write_step", shape, vec![("path", paths::text(path).into())])?;
    let status = |key: &str| {
        let names = ["RetVoid", "RetDone", "RetError", "RetFail", "RetStop"];
        format!("IFSelect_ReturnStatus.IFSelect_{}", names.get(geom_base::int(&answer, key) as usize).copied().unwrap_or("RetFail"))
    };
    if answer.get("transfer").and_then(|t: &Json| t.int()) != Some(1) { return Err(format!("OCCT STEP transfer failed with status {}", status("transfer"))); }
    if answer.get("write").and_then(|t| t.int()) != Some(1) { return Err(format!("OCCT STEP write failed with status {}", status("write"))); }
    Ok(())
}
