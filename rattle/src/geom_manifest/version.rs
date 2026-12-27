//! `importlib.metadata.version("cadquery-ocp")` of the Python that goes with this program.
use base::paths;
use std::path::{Path, PathBuf};

fn in_site(site: &Path) -> Option<String> {
    for entry in std::fs::read_dir(site).ok()? {
        let name = entry.ok()?.file_name().to_string_lossy().to_string();
        if let Some(version) = name.strip_prefix("cadquery_ocp-").and_then(|r| r.strip_suffix(".dist-info")) { return Some(version.to_string()); }
    }
    None
}

fn of_interpreter(python: &str) -> Option<String> {
    // A virtual environment keeps its packages beside its `bin`, which the link must not be followed out of.
    let lib = PathBuf::from(python).parent()?.parent()?.join("lib");
    for entry in std::fs::read_dir(&lib).ok()? {
        let entry = entry.ok()?;
        if entry.file_name().to_string_lossy().starts_with("python") {
            if let Some(v) = in_site(&entry.path().join("site-packages")) { return Some(v); }
        }
    }
    None
}

/// The packages that build.sh took OpenCascade from.
fn of_build() -> Option<String> {
    let here = std::env::current_exe().ok().map(|p| paths::resolve(&p))?;
    let done = std::fs::read_to_string(here.parent()?.parent()?.join("occt").join("done")).ok()?;
    in_site(Path::new(done.trim()))
}

fn asked() -> Option<String> {
    use std::os::darwin::process::Command;
    let python = base::python::interpreter().unwrap_or("python3".to_string());
    let words = base::python::arguments("import importlib.metadata as m; print(m.version('cadquery-ocp'))");
    let words: Vec<&str> = words.iter().map(|w| w.as_str()).collect();
    let done = Command::new(&python).args(&words).output().ok()?;
    if !done.status.success() { return None; }
    Some(String::from_utf8_lossy(&done.stdout).trim().to_string())
}

pub fn kernel_version() -> Result<String, String> {
    base::python::interpreter().and_then(|p| of_interpreter(&p)).or_else(of_build).or_else(asked)
        .ok_or_else(|| "No package metadata was found for cadquery-ocp".to_string())
}
