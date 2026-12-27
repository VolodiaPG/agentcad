//! Usage errors as cli.py words them: `_usage_error_payload`, `run`'s recovery, and Click 8.5.1's parser behind them.
//!
//! `check` returns None for a line that has no usage error, and for one where it can't be sure of Python's answer.
pub mod difflib;
pub mod help;
pub mod py;
use base::json::{self, Json};
use base::{paths, sha256, shlex};
use std::path::Path;

const HELPERS: [&str; 10] = ["boss", "chamfer_edges", "cut_pocket", "fillet_edges", "load_step", "load_step_shape", "pick_edge", "pick_face", "shell_faces", "split_by_plane"];
const RUN_FORM: &str = "agentcad run SCRIPT --label LABEL";
const DEPRECATION: &str = "--output is deprecated because it names a version, not a destination; use --label LABEL instead. The generated STEP path is returned in outputs.step.";
const EXIT: i32 = 2;

unsafe extern "C" { fn access(path: *const u8, mode: i32) -> i32; }

fn readable(path: &str) -> bool {
    let mut name = path.as_bytes().to_vec();
    name.push(0);
    unsafe { access(name.as_ptr(), 4) == 0 }
}

/// A usage error before cli.py adds its own words.
pub struct Problem { pub kind: String, pub message: String, pub invalid_option: Option<String>, pub usage: String }

fn problem(kind: &str, message: String, invalid_option: Option<String>) -> Problem {
    Problem { kind: kind.to_string(), message, invalid_option, usage: String::new() }
}

fn text<'a>(value: &'a Json, key: &str) -> &'a str { value.get(key).and_then(|v| v.str()).unwrap_or("") }
fn yes(value: &Json, key: &str) -> bool { value.get(key).and_then(|v| v.bool()).unwrap_or(false) }
fn list<'a>(value: &'a Json, key: &str) -> Vec<&'a str> { value.get(key).map(|v| v.items().iter().filter_map(|o| o.str()).collect()).unwrap_or_default() }
fn params(command: &Json) -> &[Json] { command.get("params").map(|p| p.items()).unwrap_or(&[]) }
fn subcommand<'a>(command: &'a Json, name: &str) -> Option<&'a Json> {
    command.get("commands").and_then(|c| c.items().iter().find(|c| text(c, "name") == name))
}

fn possibilities(found: &[String]) -> String {
    let mut names: Vec<String> = found.to_vec();
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    let shown: Vec<String> = names.iter().map(|n| py::repr(n)).collect();
    if names.len() == 1 { format!("Did you mean {}?", shown[0]) } else { format!("(Did you mean one of: {}?)", shown.join(", ")) }
}

/// One level of the line: the options in order, and the words that are not options.
struct Level { given: Vec<(usize, Option<String>)>, words: Vec<String>, help: bool }

const HELP: usize = usize::MAX;

/// Click's `_OptionParser`. agentcad has no short options.
fn scan(command: &Json, argv: &[String], group: bool) -> Result<Level, Problem> {
    let known = params(command);
    let mut level = Level { given: Vec::new(), words: Vec::new(), help: false };
    let mut i = 0;
    while i < argv.len() {
        let word = argv[i].as_str();
        i += 1;
        if word == "--" { for w in &argv[i..] { level.words.push(w.clone()); } break; }
        if !word.starts_with('-') || word.len() < 2 {
            level.words.push(word.to_string());
            if group { for w in &argv[i..] { level.words.push(w.clone()); } break; }
            continue;
        }
        let (name, attached) = match word.split_once('=') { Some((n, v)) => (n, Some(v.to_string())), None => (word, None) };
        let at = if name == "--help" { Some(HELP) } else {
            known.iter().position(|p| list(p, "opts").iter().any(|o| *o == name) || list(p, "off").iter().any(|o| *o == name))
        };
        let at = match at {
            Some(a) => a,
            None => {
                if !word.starts_with("--") {
                    let short: String = word.chars().take(2).collect();
                    return Err(problem("unknown_option", format!("No such option {}.", py::repr(&short)), Some(short)));
                }
                let mut all: Vec<String> = Vec::new();
                for p in known { for o in list(p, "opts") { if o.starts_with('-') { all.push(o.to_string()); } } for o in list(p, "off") { all.push(o.to_string()); } }
                all.push("--help".to_string());
                let found = difflib::close_matches(name, &all);
                let mut message = format!("No such option {}.", py::repr(name));
                if !found.is_empty() { message = format!("{} {}", message, possibilities(&found)); }
                return Err(problem("unknown_option", message, Some(name.to_string())));
            }
        };
        if at == HELP || yes(&known[at], "flag") {
            if attached.is_some() { return Err(problem("usage_error", format!("Option {} does not take a value.", py::repr(name)), Some(name.to_string()))); }
            if at == HELP { level.help = true; continue; }
            let off = list(&known[at], "off").iter().any(|o| *o == name);
            level.given.push((at, Some(if off { "0" } else { "1" }.to_string())));
        } else {
            let value = match attached {
                Some(v) => v,
                None => match argv.get(i) {
                    Some(v) => { i += 1; v.clone() }
                    None => return Err(problem("missing_parameter", format!("Option {} requires an argument.", py::repr(name)), Some(name.to_string()))),
                },
            };
            level.given.push((at, Some(value)));
        }
    }
    Ok(level)
}

/// Why a value can't be used. None: not sure. Some(None): it can.
fn refusal(param: &Json, fact: Option<&Json>, key: &str, word: &str) -> Option<Option<String>> {
    let fact_type = fact.map(|f| text(f, "type")).unwrap_or("");
    if fact_type == "file" {
        if word == "-" { return Some(None); }
        let failed = if Path::new(word).is_dir() { Some("Is a directory".to_string()) } else {
            std::fs::File::open(word).err().map(|e| py::strerror(&e))
        };
        return Some(failed.map(|why| format!("'{}': {}", word, why)));
    }
    let kind = text(param, "type");
    let bounds = fact.filter(|f| !text(f, "type").is_empty());
    let number_name = |plain: &'static str| -> String { bounds.map(|f| text(f, "type").to_string()).unwrap_or_else(|| plain.to_string()) };
    match kind {
        "int" | "float" => {
            let (value, shown) = if kind == "int" {
                match py::int(word)? { Ok(v) => (v as f64, v.to_string()), Err(()) => return Some(Some(format!("{} is not a valid {}.", py::repr(word), number_name("integer")))) }
            } else {
                match py::float(word)? { Ok(v) => (v, base::pyfmt::float_repr(v)), Err(()) => return Some(Some(format!("{} is not a valid {}.", py::repr(word), number_name("float")))) }
            };
            let bounds = match bounds { Some(b) => b, None => return Some(None) };
            let (low, high) = (bounds.get("min").and_then(|m| m.num()), bounds.get("max").and_then(|m| m.num()));
            let below = low.map(|l| value < l || (yes(bounds, "min_open") && value == l)).unwrap_or(false);
            let above = high.map(|h| value > h || (yes(bounds, "max_open") && value == h)).unwrap_or(false);
            if !below && !above { return Some(None); }
            let (lower, upper) = (if yes(bounds, "min_open") { "<" } else { "<=" }, if yes(bounds, "max_open") { "<" } else { "<=" });
            let show = |v: Option<&Json>| v.map(|j| j.dumps()).unwrap_or_default();
            let range = if low.is_none() { format!("x{}{}", upper, show(bounds.get("max"))) }
                else if high.is_none() { format!("x{}{}", if yes(bounds, "min_open") { ">" } else { ">=" }, show(bounds.get("min"))) }
                else { format!("{}{}x{}{}", show(bounds.get("min")), lower, upper, show(bounds.get("max"))) };
            Some(Some(format!("{} is not in the range {}.", shown, range)))
        }
        "choice" => {
            let choices = list(param, "choices");
            if choices.iter().any(|c| *c == word) { return Some(None); }
            let shown: Vec<String> = choices.iter().map(|c| py::repr(c)).collect();
            Some(Some(format!("{} is not one of {}.", py::repr(word), shown.join(", "))))
        }
        "path" => {
            if let Ok(found) = std::fs::metadata(word) {
                let (file, dir) = (yes(param, "file_okay"), yes(param, "dir_okay"));
                let name = if file && !dir { "File" } else if dir && !file { "Directory" } else { "Path" };
                let why = if !file && found.is_file() { "is a file" } else if !dir && found.is_dir() { "is a directory" }
                    else if !readable(word) { "is not readable" } else { return Some(None) };
                return Some(Some(format!("{} {} {}.", name, py::repr(word), why)));
            }
            Some(None)
        }
        "text" if key == "render:size" => size(word),
        "text" | "bool" => Some(None),
        _ => None,
    }
}

/// commands/render.py `_parse_size`.
fn size(word: &str) -> Option<Option<String>> {
    if !word.is_ascii() { return None; }
    let wrong = Some(Some("expected WIDTHxHEIGHT, for example 2400x1800".to_string()));
    let (w, h) = match word.split_once(|c| c == 'x' || c == 'X') { Some(x) => x, None => return wrong };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(w) || !digits(h) { return wrong; }
    let too_long = Some(Some("width and height must not exceed 8192 pixels".to_string()));
    if w.len() > 5 || h.len() > 5 { return too_long; }
    let (w, h) = (w.parse::<i64>().ok()?, h.parse::<i64>().ok()?);
    if w < 1 || h < 1 { return Some(Some("width and height must be positive".to_string())); }
    if w > 8192 || h > 8192 { return too_long; }
    if w * h > 32_000_000 { return Some(Some("output size must not exceed 32 million pixels".to_string())); }
    Some(None)
}

/// The name of a positional argument in the usage line.
fn metavar(param: &Json) -> String {
    let required = yes(param, "required");
    let mut out = if let Some(shown) = param.get("metavar").and_then(|m| m.str()) { return shown.to_string() }
        else if text(param, "type") == "choice" {
            let joined = list(param, "choices").join("|");
            if required { format!("{{{}}}", joined) } else { format!("[{}]", joined) }
        } else { text(param, "name").to_uppercase() };
    if !required && !(out.starts_with('[') && out.ends_with(']')) { out = format!("[{}]", out); }
    if param.get("nargs").and_then(|n| n.int()) != Some(1) { out.push_str("..."); }
    out
}

fn hint(param: &Json) -> String {
    if !yes(param, "option") { return format!("'{}'", metavar(param)); }
    let quoted: Vec<String> = list(param, "opts").iter().map(|o| format!("'{}'", o)).collect();
    quoted.join(" / ")
}

fn missing(param: &Json) -> Problem {
    let noun = if yes(param, "option") { "option" } else { "argument" };
    let mut message = format!("Missing {} {}.", noun, hint(param));
    if text(param, "type") == "choice" { message = format!("{} Choose from:\n\t{}", message, list(param, "choices").join(",\n\t")); }
    problem("missing_parameter", message, None)
}

/// Converts the values of one level in Click's order. None: not sure.
fn process(command: &Json, path: &str, level: &Level, facts: &Json) -> Option<Result<Vec<String>, Problem>> {
    let known = params(command);
    let group = command.get("commands").is_some();
    // The arguments follow the options in the order of processing.
    let mut order: Vec<usize> = Vec::new();
    for (at, _) in &level.given { if !order.contains(at) { order.push(*at); } }
    let mut arguments: Vec<(usize, Vec<String>)> = Vec::new();
    let mut at_word = 0;
    if !group {
        for (at, p) in known.iter().enumerate() {
            if yes(p, "option") { continue; }
            let mut taken = Vec::new();
            if p.get("nargs").and_then(|n| n.int()) == Some(-1) { while at_word < level.words.len() { taken.push(level.words[at_word].clone()); at_word += 1; } }
            else if at_word < level.words.len() { taken.push(level.words[at_word].clone()); at_word += 1; }
            arguments.push((at, taken));
            order.push(at);
        }
    }
    for at in 0..known.len() { if !order.contains(&at) { order.push(at); } }
    for at in order {
        let p = &known[at];
        let name = text(p, "name");
        let key = format!("{}:{}", path, name);
        let fact = facts.get(&key);
        let mut values: Vec<String> = match arguments.iter().find(|(a, _)| *a == at) {
            Some((_, taken)) => taken.clone(),
            None => level.given.iter().filter(|(a, _)| *a == at).filter_map(|(_, v)| v.clone()).collect(),
        };
        if !yes(p, "multiple") && p.get("nargs").and_then(|n| n.int()) != Some(-1) && values.len() > 1 { values = vec![values[values.len() - 1].clone()]; }
        if values.is_empty() {
            if let Some(variable) = fact.and_then(|f| f.get("envvar")).and_then(|v| v.str()) {
                if let Ok(value) = std::env::var(variable) { if !value.is_empty() { values.push(value); } }
            }
        }
        if values.is_empty() {
            if yes(p, "required") { return Some(Err(missing(p))); }
            continue;
        }
        if yes(p, "flag") { continue; }
        for value in &values {
            if let Some(why) = refusal(p, fact, &key, value)? {
                let mut hinted = hint(p);
                if let Some(f) = fact { if yes(f, "show_envvar") { hinted = format!("{} (env var: '{}')", hinted, text(f, "envvar")); } }
                let option = if yes(p, "option") { list(p, "opts").first().map(|o| o.to_string()) } else { None };
                return Some(Err(problem("invalid_value", format!("Invalid value for {}: {}", hinted, why), option)));
            }
        }
    }
    if !group && at_word < level.words.len() {
        let rest = level.words[at_word..].to_vec();
        let noun = if rest.len() == 1 { "argument" } else { "arguments" };
        return Some(Err(problem("usage_error", format!("Got unexpected extra {} ({})", noun, rest.join(" ")), None)));
    }
    Some(Ok(level.words.clone()))
}

/// The first usage error of a line. Ok(None): there is none, or this can't tell.
fn find(spec: &Json, argv: &[String]) -> Option<Problem> {
    let facts = json::parse(include_str!("params.json")).ok()?;
    let mut command = spec;
    let mut path: Vec<String> = Vec::new();
    let mut rest = argv.to_vec();
    // The `--build-dir` of a group whose callback reads the project before its subcommand is parsed.
    let mut build_dir: Option<String> = None;
    loop {
        let group = command.get("commands").is_some();
        let usage = text(command, "usage").to_string();
        let found = |mut p: Problem| -> Option<Problem> {
            p.usage = usage.clone();
            if path.len() > 1 && !callbacks_pass(&path[0], build_dir.as_ref().map(|s| s.as_str())) { return None; }
            Some(p)
        };
        if group && rest.is_empty() {
            let message = if path.is_empty() { help::top_help(spec)? } else { help::group_help(command)? };
            return found(problem("usage_error", message, None));
        }
        let level = match scan(command, &rest, group) { Ok(l) => l, Err(p) => return found(p) };
        if level.help { return None; }
        let words = match process(command, &path.join(" "), &level, &facts)? { Ok(w) => w, Err(p) => return found(p) };
        if !group { return None; }
        if path.len() == 1 {
            let at = params(command).iter().position(|p| text(p, "name") == "build_dir");
            build_dir = level.given.iter().filter(|(a, _)| Some(*a) == at).filter_map(|(_, v)| v.clone()).last();
        }
        if words.is_empty() {
            let mut p = problem("usage_error", "Missing command.".to_string(), None);
            p.usage = usage.clone();
            return Some(p);
        }
        match subcommand(command, &words[0]) {
            Some(next) => command = next,
            None => {
                if words[0].starts_with('-') { return None; }
                let names: Vec<String> = command.get("commands")?.items().iter().map(|c| text(c, "name").to_string()).collect();
                let close = difflib::close_matches(&words[0], &names);
                let mut message = format!("No such command {}.", py::repr(&words[0]));
                if !close.is_empty() { message = format!("{} {}", message, possibilities(&close)); }
                let mut p = problem("unknown_command", message, None);
                p.usage = usage.clone();
                return Some(p);
            }
        }
        path.push(words[0].clone());
        rest = words[1..].to_vec();
    }
}

/// Whether the group's own callback would get through, so that the usage error is what Python prints.
fn callbacks_pass(group: &str, build_dir: Option<&str>) -> bool {
    if group == "changes" { return false; }
    if !["instructions", "skill", "parts", "review"].contains(&group) { return true; }
    let layout = match project::layout::resolve(build_dir, None) { Ok(l) => l, Err(_) => return false };
    let reads = layout.configured() && (group == "parts" || layout.manifest_path().exists());
    !reads || layout.read_manifest(false).is_ok()
}

/// The usage error of a command line, if it has one: the payload to print and the exit status.
pub fn check(spec: &Json, argv: &[String]) -> Option<(Json, i32)> {
    let found = find(spec, argv)?;
    let first = argv.first().map(|a| a.as_str()).unwrap_or("");
    // Python turns a usage error of `import` into an internal error, and `run` may also update the live viewer.
    if first == "import" || (first == "run" && viewer_follows()) { return None; }
    let payload = payload(spec, argv, found)?;
    Some((payload, EXIT))
}

/// Whether Python would record a failed build for this folder in the live viewer.
fn viewer_follows() -> bool {
    let home = match std::env::var("AGENTCAD_VIEWER_HOME") {
        Ok(h) => h,
        Err(_) => format!("{}/.cache/agentcad/viewer", std::env::var("HOME").unwrap_or_default()),
    };
    let home = Path::new(&home);
    let config = match project::read_json(&home.join("config.json")) { Ok(c) => c, Err(_) => return home.join("config.json").exists() };
    let token = hmac(text(&config, "secret").as_bytes(), paths::text(&paths::resolve(&paths::cwd())).as_bytes());
    home.join(format!("project-{}.json", token)).exists()
}

fn hmac(key: &[u8], message: &[u8]) -> String {
    let unhex = |h: String| -> Vec<u8> { (0..h.len() / 2).map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap_or(0)).collect() };
    let mut key = if key.len() > 64 { unhex(sha256::hex(key)) } else { key.to_vec() };
    while key.len() < 64 { key.push(0); }
    let mut inner: Vec<u8> = key.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(message);
    let mut outer: Vec<u8> = key.iter().map(|b| b ^ 0x5c).collect();
    outer.extend(unhex(sha256::hex(&inner)));
    sha256::hex(&outer)
}

/// The payload of a `click.UsageError` that a command raises itself. It exits with status 2.
pub fn raised(spec: &Json, argv: &[String], kind: &str, message: String) -> Json {
    let mut found = problem(kind, message, None);
    let name = argv.first().map(|a| a.as_str()).unwrap_or("");
    found.usage = subcommand(spec, name).map(|c| text(c, "usage").to_string()).unwrap_or_default();
    payload(spec, argv, found).unwrap_or(Json::Null)
}

/// `_usage_error_payload`.
fn payload(spec: &Json, argv: &[String], found: Problem) -> Option<Json> {
    let command = argv.first().filter(|a| !a.starts_with('-')).map(|a| a.to_string());
    let name = command.clone().unwrap_or_default();
    let mut message = found.message;
    let (usage, mut next_actions) = match command.as_ref().and_then(|c| subcommand(spec, c)) {
        Some(c) => (text(c, "usage").to_string(), vec![format!("agentcad {} --help", name)]),
        None => (found.usage, vec!["agentcad --help".to_string()]),
    };
    if found.kind.as_str() == "unknown_command" && !name.is_empty() {
        message = if HELPERS.iter().any(|h| *h == name.as_str()) {
            format!("`{}` is a script helper, not a top-level AgentCAD command. Call it inside edit.py, then run the script to create a STEP.", name)
        } else {
            format!("`{}` is not a top-level AgentCAD command. AgentCAD geometry edits are written in a Python script such as edit.py, then executed with `agentcad run`.", name)
        };
        next_actions = if Path::new("edit.py").is_file() {
            let layout = project::layout::resolve(None, None).ok()?;
            let run = "agentcad run edit.py --label recovered-edit";
            vec![if layout.manifest_path().is_file() { run.to_string() } else { format!("agentcad init --name recovered && {}", run) }]
        } else { vec!["agentcad docs editing".to_string()] };
    }
    let mut out = json::obj(vec![
        ("command", command.into()), ("status", "error".into()), ("error_kind", found.kind.as_str().into()),
        ("message", message.into()), ("usage", usage.into()), ("invalid_option", found.invalid_option.into()),
        ("next_actions", json::arr(next_actions)),
    ]);
    if name.as_str() == "run" {
        let (label, deprecated) = run_label(argv);
        out.set("label", label.clone().into());
        out.set("artifact_created", false.into());
        out.set("outputs", json::obj(vec![("step", Json::Null)]));
        if deprecated { out.set("deprecation", DEPRECATION.into()); }
        recover_run(spec, argv, label, &mut out)?;
    }
    Some(out)
}

fn run_label(argv: &[String]) -> (Option<String>, bool) {
    let mut label: Option<String> = None;
    let mut deprecated = false;
    for (i, token) in argv.iter().enumerate() {
        for option in ["--label", "--output"] {
            let value = if token.as_str() == option { argv.get(i + 1).filter(|v| !v.starts_with('-')).map(|v| v.to_string()) }
                else { match token.strip_prefix(option).and_then(|r| r.strip_prefix('=')) { Some(v) => Some(v.to_string()), None => continue } };
            if option == "--label" { label = value; } else { deprecated = true; if label.is_none() { label = value; } }
        }
    }
    (label, deprecated)
}

const SCRIPT_SPELLINGS: [&str; 3] = ["--script", "--file", "--path"];

/// `_recover_run_argv`: the script and the options worth keeping.
fn recover_argv(args: &[String], values: &[&str], flags: &[&str], invalid: Option<&str>) -> (Option<String>, Vec<String>) {
    let mut tokens: Vec<String> = Vec::new();
    let mut attached: Vec<bool> = Vec::new();
    for token in args {
        match token.split_once('=') {
            Some((name, value)) if name.starts_with("--") => { tokens.push(name.to_string()); tokens.push(value.to_string()); attached.push(false); attached.push(true); }
            _ => { tokens.push(token.clone()); attached.push(false); }
        }
    }
    let mut script: Option<String> = None;
    let mut kept: Vec<String> = Vec::new();
    let (mut ambiguous_script, mut after_unknown) = (false, false);
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i].clone();
        let t = token.as_str();
        if attached[i] || !t.starts_with('-') {
            let ambiguous = after_unknown;
            after_unknown = false;
            if !ambiguous && (script.is_none() || ambiguous_script) { script = Some(token.clone()); ambiguous_script = false; }
            else if ambiguous && script.is_none() && Path::new(t).is_file() { script = Some(token.clone()); ambiguous_script = true; }
            i += 1;
            continue;
        }
        after_unknown = false;
        let spelled = SCRIPT_SPELLINGS.iter().any(|s| *s == t);
        let takes = values.iter().any(|v| *v == t) || spelled;
        let has_attached = i + 1 < tokens.len() && attached[i + 1];
        let value = if takes && i + 1 < tokens.len() && (attached[i + 1] || !tokens[i + 1].starts_with('-')) { Some(tokens[i + 1].clone()) } else { None };
        let flag = flags.iter().any(|f| *f == t);
        if spelled {
            if let Some(v) = &value { if !v.is_empty() && (script.is_none() || ambiguous_script) { script = Some(v.clone()); ambiguous_script = false; } }
        } else if !values.iter().any(|v| *v == t) && !flag && t != "--help" {
            after_unknown = true;
        } else if invalid != Some(t) && t != "--label" && t != "--output" && t != "--help" && (flag || value.is_some()) {
            match &value {
                Some(v) if v.starts_with('-') => kept.push(format!("{}={}", t, v)),
                _ => { kept.push(token.clone()); if let Some(v) = &value { kept.push(v.clone()); } }
            }
        }
        i += if value.is_some() || has_attached { 2 } else { 1 };
    }
    (script, kept)
}

/// commands/run.py `candidate_scripts`.
fn candidate_scripts() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(".") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".py") && entry.path().is_file() { names.push(name); }
        }
    }
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    names.truncate(5);
    names
}

/// `_add_run_recovery`.
fn recover_run(spec: &Json, argv: &[String], label: Option<String>, out: &mut Json) -> Option<()> {
    let run = subcommand(spec, "run")?;
    let mut values: Vec<&str> = Vec::new();
    let mut flags: Vec<&str> = Vec::new();
    for p in params(run) {
        if !yes(p, "option") { continue; }
        let mut spellings = list(p, "opts");
        spellings.extend(list(p, "off"));
        if yes(p, "flag") { flags.extend(spellings); } else { values.extend(spellings); }
    }
    let invalid = out.get("invalid_option").and_then(|v| v.str()).map(|s| s.to_string());
    let kind = text(out, "error_kind").to_string();
    let (mut script, kept) = recover_argv(argv.get(1..).unwrap_or(&[]), &values, &flags, invalid.as_ref().map(|s| s.as_str()));
    let mut message = py::rstrip(text(out, "message")).to_string();
    if !(message.ends_with('.') || message.ends_with('?') || message.ends_with('!')) { message.push('.'); }
    let candidates = if script.is_none() { candidate_scripts() } else { Vec::new() };
    if script.is_none() && candidates.len() == 1 {
        script = Some(candidates[0].clone());
        message.push_str(&format!(" Using the only Python script here: {}.", candidates[0]));
    } else if script.is_none() {
        message.push_str(" Replace SCRIPT with the path to your Python CAD script.");
        if !candidates.is_empty() { message.push_str(&format!(" Python scripts here: {}.", candidates.join(", "))); }
    }
    let dry = kept.iter().any(|k| k.as_str() == "--dry-run");
    if label.is_none() && !dry { message.push_str(" --label names this version; replace LABEL with any short name, for example v1."); }
    if invalid.as_ref().map(|s| s.as_str()) == Some("--runtime") && kind.as_str() == "invalid_value" {
        let mut build_dir: Option<String> = None;
        for (i, token) in kept.iter().enumerate() {
            if token.as_str() == "--build-dir" && i + 1 < kept.len() { build_dir = Some(kept[i + 1].clone()); }
            else if let Some(v) = token.strip_prefix("--build-dir=") { build_dir = Some(v.to_string()); }
        }
        let layout = project::layout::resolve(build_dir.as_ref().map(|s| s.as_str()), None).ok()?;
        let configured = layout.read_manifest(false).ok().and_then(|m| m.get("runtime").and_then(|r| r.str()).map(|s| s.to_string()));
        message.push_str(" --runtime names the CAD library, not the language; scripts are always Python. Omit it to use the project runtime.");
        match configured.as_ref().map(|s| s.as_str()) {
            Some("build123d") => message.push_str(" This project uses build123d (--runtime build123d)."),
            Some("cadquery") => message.push_str(" This project uses cadquery (--runtime cadquery)."),
            _ => message.push_str(" Unpinned projects detect source syntax, then default to build123d; supported runtimes are build123d and cadquery."),
        }
    } else if kind.as_str() == "unknown_option" && invalid.as_ref().map(|s| SCRIPT_SPELLINGS.iter().any(|o| *o == s.as_str())).unwrap_or(false) {
        message.push_str(" The script path is the positional argument after `run`, not an option.");
    } else if kind.as_str() == "usage_error" && message.starts_with("Got unexpected extra argument") {
        message.push_str(" `run` takes exactly one script path.");
    }
    let mut command = vec!["agentcad".to_string(), "run".to_string(), script.unwrap_or_else(|| "SCRIPT".to_string())];
    match &label {
        Some(l) if l.starts_with('-') => command.push(format!("--label={}", l)),
        Some(l) => { command.push("--label".to_string()); command.push(l.clone()); }
        None if !dry => { command.push("--label".to_string()); command.push("LABEL".to_string()); }
        None => {}
    }
    command.extend(kept);
    out.set("message", format!("{} Canonical form: {}.", message, RUN_FORM).into());
    out.set("canonical_command", RUN_FORM.into());
    let mut actions = vec![Json::from(shlex::join(&command))];
    actions.extend(out.get("next_actions").map(|a| a.items().to_vec()).unwrap_or_default());
    out.set("next_actions", Json::Arr(actions));
    Some(())
}
