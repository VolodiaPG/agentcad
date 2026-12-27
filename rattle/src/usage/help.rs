//! `agentcad --help`: the command list, then the guide for the project's runtime.
use base::json::Json;
use std::io::IsTerminal;

/// The help texts of src/data/cli.json are wrapped for 80 columns, Click's width when there is no terminal.
pub fn standard_width() -> bool {
    let columns = std::env::var("COLUMNS").ok().and_then(|c| c.trim().parse::<i64>().ok()).unwrap_or(0);
    if columns > 0 { columns == 80 } else { !std::io::stdout().is_terminal() }
}

/// The runtime that the project pins, `build123d` without one, or None for a configuration that Python has to read.
pub fn project_runtime() -> Option<String> {
    let layout = match project::layout::resolve(None, None) { Ok(l) => l, Err(_) => return None };
    let runtime = layout.read_manifest(false).ok().and_then(|m| m.get("runtime").and_then(|r| r.str()).map(|s| s.to_string()));
    Some(match runtime { Some(r) if r.as_str() == "cadquery" => r, _ => "build123d".to_string() })
}

/// The text of `agentcad --help`, without its final newline. None hands the line to Python.
pub fn top_help(spec: &Json) -> Option<String> {
    if !standard_width() { return None; }
    let runtime = project_runtime()?;
    let help = spec.get("help")?.str()?;
    Some(format!("{}\n\n{}", help, data::epilog(&runtime).trim_end_matches('\n')))
}

/// Click's help of a group, as the message of a group without arguments.
pub fn group_help(command: &Json) -> Option<String> {
    if !standard_width() { return None; }
    Some(command.get("help")?.str()?.to_string())
}
