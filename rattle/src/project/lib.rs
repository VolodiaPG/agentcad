//! Project discovery, the response pipeline and the session log (project.py, manifest.py, session_log.py, cli.py).
pub mod layout;
pub mod respond;
pub use layout::{Fault, Layout};
use base::json::{self, Json};
use base::paths;
use std::io::Write;

/// Why a command stopped.
pub enum Stop {
    /// The response is already out. Exit with this status.
    Exit(i32),
    /// An actionable project error, printed as the command's response.
    Fault(Fault),
    /// Nothing was printed or changed: run the Python command instead. Only return this before the first side effect.
    Defer,
}
impl From<Fault> for Stop { fn from(f: Fault) -> Stop { Stop::Fault(f) } }
pub type Outcome = Result<(), Stop>;

/// One invocation of one command.
pub struct Ctx {
    pub command: String,
    /// The command line after the program's name.
    pub argv: Vec<String>,
    pub layout: Layout,
    /// Set by commands whose Python version leaves no line in the session log.
    pub quiet: bool,
    last: Option<Json>,
}

impl Ctx {
    pub fn new(command: &str, argv: &[String], build_dir: Option<&str>) -> Result<Ctx, Fault> {
        Ok(Ctx { command: command.to_string(), argv: argv.to_vec(), layout: layout::resolve(build_dir, None)?, quiet: false, last: None })
    }

    /// For commands that belong to no project: they work wherever they are started, also beside a broken agentcad.toml.
    pub fn detached(command: &str, argv: &[String]) -> Ctx {
        let here = paths::resolve(&paths::cwd());
        let layout = Layout { project_root: here.clone(), build_root: here, source: "default".to_string() };
        Ctx { command: command.to_string(), argv: argv.to_vec(), layout, quiet: true, last: None }
    }

    /// Prints a response, with the paths and project fields that every command's response has.
    pub fn emit(&mut self, payload: Json) {
        let shown = if payload.get("command").is_some() { respond::format(payload, &self.layout) } else { payload };
        say(&shown.dumps());
        self.last = Some(shown);
    }

    /// Prints a response and stops with status 1.
    pub fn fail(&mut self, payload: Json) -> Stop { self.emit(payload); Stop::Exit(1) }

    /// The manifest, or the error response for a project that isn't initialized.
    pub fn manifest(&mut self) -> Result<Json, Stop> {
        if !self.layout.manifest_path().exists() {
            if self.layout.configured() { return Err(self.layout.missing_manifest().into()); }
            if self.command.as_str() == "run" { return Err(Stop::Defer); }
            let command = self.command.clone();
            return Err(self.fail(json::obj(vec![
                ("command", command.into()), ("status", "error".into()),
                ("message", "agentcad.json not found. Run 'agentcad init' first.".into()),
                ("next_actions", json::arr(vec!["agentcad init"])),
            ])));
        }
        Ok(self.layout.read_manifest(self.command.as_str() == "context")?)
    }

    /// Appends the invocation to `.agentcad/session.jsonl`. A failure to log never fails the command.
    pub fn log(&self) {
        let result = match &self.last { Some(r) if r.truthy() => r, _ => return };
        if self.quiet || std::env::var("AGENTCAD_NO_LOG").map(|v| !v.is_empty()).unwrap_or(false) { return; }
        let args = self.argv.get(1..).map(|a| a.to_vec()).unwrap_or_default();
        let line = json::obj(vec![
            ("timestamp", base::clock::utc_iso().into()), ("command", self.command.as_str().into()),
            ("args", json::obj(vec![("argv", json::arr(args))])), ("result", result.clone()),
        ]);
        let folder = self.layout.build_root.join(".agentcad");
        if std::fs::create_dir_all(&folder).is_err() { return; }
        if let Ok(mut file) = std::fs::OpenOptions::new().append(true).create(true).open(folder.join("session.jsonl")) {
            let _ = file.write_all(format!("{}\n", line.dumps()).as_bytes());
        }
    }
}

/// One line on standard output. A reader that has gone away is not an error.
pub fn say(text: &str) {
    let mut out = std::io::stdout();
    let _ = out.write_all(text.as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

pub fn read_json(path: &std::path::Path) -> Result<Json, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {}", paths::text(path), e))?;
    json::parse(&text)
}
