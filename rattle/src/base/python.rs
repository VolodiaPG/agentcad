//! How to start the Python package that goes with this program.
use crate::paths;

/// `AGENTCAD_PYTHON`, or the interpreter in this program's folder.
pub fn interpreter() -> Option<String> {
    if let Ok(path) = std::env::var("AGENTCAD_PYTHON") { if !path.is_empty() { return Some(path); } }
    let here = std::env::current_exe().ok().map(|p| paths::resolve(&p))?;
    for name in ["python", "python3"] {
        let beside = here.with_file_name(name);
        if beside.exists() { return Some(paths::text(&beside)); }
    }
    None
}

/// The arguments that make an interpreter run `code`.
///
/// `python -c` and `python -m` look for modules in the current folder first, and that is the user's project: a file
/// `click.py` there would run in place of the library. The installed `agentcad` command doesn't do that, so every
/// start of Python goes through here.
pub fn arguments(code: &str) -> Vec<String> {
    vec!["-c".to_string(), format!("import sys\nif sys.path[:1] == ['']: del sys.path[0]\n{}", code)]
}
