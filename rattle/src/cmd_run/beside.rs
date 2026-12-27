//! A second process that draws the previews while this one draws the comparison. It only writes picture files.
//! A forked copy would be cheaper, but macOS aborts a forked process that starts to draw.
use crate::build::Pictures;
use crate::track::milliseconds;
use base::json::{self, Json};
use base::paths;
use geom_base::Shape;
use std::os::darwin::process::{Command, Stdio};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The first argument of the program when it is started to draw. No command starts with it.
const ARGUMENT: &str = "__run-previews";
const BUDGET: Duration = Duration::from_secs(60);

pub struct Beside { child: std::os::darwin::process::Child, pub times: PathBuf }

impl Beside {
    /// `shapes` is the file that the script's process handed over: the whole result, then each part.
    pub fn start(pictures: &Pictures, shapes: &Path, folder: &Path) -> Option<Beside> {
        let request = folder.join("previews-request.json");
        let times = folder.join("previews.json");
        let body = json::obj(vec![
            ("shapes", paths::text(shapes).into()), ("folder", paths::text(&pictures.folder).into()), ("times", paths::text(&times).into()),
            ("ids", json::arr(pictures.ids.clone())), ("colors", Json::Arr(pictures.rows.iter().map(|r| r.color.clone()).collect())),
        ]);
        std::fs::write(&request, body.dumps()).ok()?;
        let program = std::env::current_exe().ok()?;
        let mut command = Command::new(&paths::text(&program));
        command.arg(ARGUMENT).arg(&paths::text(&request)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        Some(Beside { child: command.spawn().ok()?, times })
    }

    /// False if the drawing failed or hung.
    pub fn join(mut self) -> bool {
        let started = Instant::now();
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return status.code() == Some(0),
                Ok(None) if started.elapsed() < BUDGET => std::thread::sleep(Duration::from_millis(2)),
                _ => { let _ = self.child.kill(); let _ = self.child.wait(); return false; }
            }
        }
    }
}

fn draw(request: &str) -> Result<(), String> {
    let request = project::read_json(Path::new(request))?;
    let text = |name: &str| request.get(name).and_then(|v| v.str()).unwrap_or("").to_string();
    let started = Instant::now();
    let loaded = kernel::call("load_parts", &json::obj(vec![("path", text("shapes").into())]))?;
    let shapes: Vec<Shape> = loaded.get("shapes").map(|s| s.items().iter().filter_map(|s| s.int()).map(Shape).collect()).unwrap_or_default();
    let whole = *shapes.first().ok_or("no shape")?;
    let ids: Vec<String> = request.get("ids").map(|i| i.items().iter().filter_map(|v| v.str()).map(|s| s.to_string()).collect()).unwrap_or_default();
    let colors = request.get("colors").map(|c| c.items().to_vec()).unwrap_or_default();
    let single = colors.len() == 1;
    let rows: Vec<render::Part> = colors.into_iter().enumerate()
        .map(|(i, color)| render::Part { shape: if single { Some(whole.0) } else { shapes.get(i + 1).map(|s| s.0) }, color, material: None }).collect();
    let pictures = Pictures { whole, rows, ids, folder: PathBuf::from(text("folder")) };
    pictures.composite()?;
    let composite = milliseconds(started);
    let started = Instant::now();
    if !pictures.ids.is_empty() { pictures.each()?; }
    let times = text("times");
    let part = format!("{}.part", times);
    std::fs::write(&part, json::arr(vec![composite, milliseconds(started)]).dumps()).and_then(|()| std::fs::rename(&part, &times)).map_err(|e| e.to_string())
}

/// What a program with `run` calls first: it draws and ends if it was started for that.
pub fn maybe_draw() {
    let mut words = std::env::args().skip(1);
    if words.next().as_deref() != Some(ARGUMENT) { return; }
    let drawn = words.next().ok_or("no request".to_string()).and_then(|request| draw(&request));
    std::process::exit(if drawn.is_ok() { 0 } else { 1 });
}
