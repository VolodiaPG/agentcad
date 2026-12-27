//! Texts taken from the Python package by tools/extract_cli.py and tools/extract_text.py.

/// The text for a runtime: every one but `cadquery` gets the build123d text, as in guide.py.
fn pick(runtime: &str, build123d: &'static str, cadquery: &'static str) -> &'static str { if runtime == "cadquery" { cadquery } else { build123d } }

pub fn version() -> &'static str { include_str!("version.txt") }
pub fn commands() -> &'static str { include_str!("cli.json") }
pub fn fingerprint(runtime: &str) -> &'static str { pick(runtime, include_str!("fingerprint_build123d.txt"), include_str!("fingerprint_cadquery.txt")) }
/// The managed block of AGENTS.md and CLAUDE.md.
pub fn instructions(runtime: &str) -> &'static str { pick(runtime, include_str!("instructions_build123d.md"), include_str!("instructions_cadquery.md")) }
pub fn skill(runtime: &str) -> &'static str { pick(runtime, include_str!("skill_build123d.md"), include_str!("skill_cadquery.md")) }
/// The guide that ends `agentcad --help`.
pub fn epilog(runtime: &str) -> &'static str { pick(runtime, include_str!("epilog_build123d.txt"), include_str!("epilog_cadquery.txt")) }
