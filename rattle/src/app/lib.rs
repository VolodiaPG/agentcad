//! Runs one command line: natively if the program has the command, else with the Python package.
use cli::{Args, Parsed};
use project::{Ctx, Outcome, Stop};

pub type Command = fn(&mut Ctx, &Args) -> Outcome;
/// The native commands of a program, by path, such as `parts list`.
pub type Table = fn(&str) -> Option<Command>;

/// Runs the Python command in place of this process.
pub fn hand_over(argv: &[String]) -> i32 {
    if std::env::var("AGENTCAD_NATIVE_ONLY").is_ok() {
        eprintln!("agentcad: not native yet: {}", argv.join(" "));
        return 70;
    }
    let (program, mut args) = match base::python::interpreter() {
        Some(p) => (p, Vec::new()),
        None => ("/usr/bin/env".to_string(), vec!["python3".to_string()]),
    };
    args.extend(base::python::arguments("from agentcad.cli import cli; cli(prog_name='agentcad')"));
    for a in argv { args.push(a.clone()); }
    let error = base::host::exec(&program, &args);
    eprintln!("agentcad: cannot start {} (errno {}). Set AGENTCAD_PYTHON to the Python that has agentcad installed.", program, error);
    127
}

fn run(argv: &[String], native: Table) -> i32 {
    let spec = cli::spec();
    let (path, levels) = match cli::parse(&spec, argv) {
        Parsed::Run { path, levels } => (path, levels),
        Parsed::Help { path, text } => {
            // The top-level help ends with a guide that depends on the project's runtime.
            if path.is_empty() { return hand_over(argv); }
            project::say(&text);
            return 0;
        }
        Parsed::Defer => return hand_over(argv),
    };
    let command = match native(&path.join(" ")) { Some(c) => c, None => return hand_over(argv) };
    let args = &levels[levels.len() - 1];
    let build_dir = levels.iter().rev().filter_map(|l| l.str("build_dir")).next().map(|s| s.to_string());
    if path[0].as_str() == "cloud" || path[0].as_str() == "account" {
        return finish(command(&mut Ctx::detached(&path[0], argv), args), argv, &path[0]);
    }
    let mut ctx = match Ctx::new(&path[0], argv, build_dir.as_ref().map(|s| s.as_str())) {
        Ok(c) => c,
        Err(fault) => {
            if fault.reason.as_str() == project::layout::NEEDS_PYTHON { return hand_over(argv); }
            project::say(&fault.payload(&path[0]).dumps());
            return 1;
        }
    };
    match command(&mut ctx, args) {
        Ok(()) => { ctx.log(); 0 }
        Err(Stop::Exit(status)) => { ctx.log(); status }
        Err(Stop::Defer) => hand_over(argv),
        Err(Stop::Fault(fault)) => {
            // Project errors leave no line in the session log.
            let payload = fault.payload(&path[0]);
            ctx.quiet = true;
            ctx.emit(payload);
            1
        }
    }
}

/// The status of a command that belongs to no project and prints its responses itself.
fn finish(outcome: Outcome, argv: &[String], command: &str) -> i32 {
    match outcome {
        Ok(()) => 0,
        Err(Stop::Exit(status)) => status,
        Err(Stop::Defer) => hand_over(argv),
        Err(Stop::Fault(fault)) => { project::say(&fault.payload(command).dumps()); 1 }
    }
}

/// The whole program, but for its table of commands.
pub fn main(native: Table) {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(run(&argv, native));
}
