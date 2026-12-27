//! inspection_report.py, inspection_delivery.py, inspection_jobs.py and the modules under them.
//! `run` and `import` use what is in this file.
pub mod artifacts;
pub mod cache;
pub mod delivery;
pub mod image;
pub mod jobs;
pub mod limits;
pub mod png;
pub mod presentation;
pub mod report;
pub mod snapshots;
pub mod util;
pub mod words;
use base::json::Json;
use project::Layout;
use std::path::PathBuf;

/// A Python exception: its type's name, `str(exc)` and, where the class has one, `exc.reason`.
#[derive(Debug, Clone)]
pub struct Failure { pub kind: String, pub message: String, pub reason: Option<String> }

impl Failure {
    pub fn new(kind: &str, message: String) -> Failure { Failure { kind: kind.to_string(), message, reason: None } }
    pub fn of(kind: &str, message: String, reason: &str) -> Failure {
        Failure { kind: kind.to_string(), message, reason: if reason.is_empty() { None } else { Some(reason.to_string()) } }
    }
    pub fn value(message: String) -> Failure { Failure::new("ValueError", message) }
}

impl From<project::Fault> for Failure {
    fn from(f: project::Fault) -> Failure { Failure::of("ProjectError", f.message, &f.reason) }
}

/// The arguments of `request_report`.
pub struct Request<'a> {
    pub step: PathBuf,
    pub output_root: PathBuf,
    pub layout: &'a Layout,
    pub images: bool,
    pub max_images: i64,
    pub text_budget: i64,
    /// None reads the meta.json beside the STEP file.
    pub meta: Option<Json>,
    pub background: bool,
    pub wait_timeout: Option<f64>,
    pub job_id: Option<String>,
    pub action: Option<String>,
    /// `get_project().describe()` or an empty object.
    pub response_extra: Json,
}

/// What `request_report` returns. `result` is (payload, prepared); `prepared` has report, bundle (paths as text),
/// media, omitted and analysis.
pub struct Outcome { pub job: Json, pub result: Option<(Json, Json)>, pub expired: bool }

/// `request_report`. `on_prepared` gets the job's status before it starts.
pub fn request_report(request: &Request, on_prepared: &mut dyn FnMut(&Json)) -> Result<Outcome, Failure> { jobs::request_report(request, on_prepared) }

/// `policy_values`: the checked budgets, or None when the caller gave none.
/// `values` has the keys context_window, response_budget, response_text_budget, image_budget, vision_profile.
pub fn policy_values(values: &Json) -> Result<Option<Json>, String> { delivery::policy_values(values) }

/// What `delivery_options` puts into the click context.
pub struct Delivery {
    pub policy: Json,
    /// `str(Path(file).resolve())`
    pub source: String,
    pub argument: String,
    pub exit_code: i32,
}

/// `apply_delivery`: saves the response snapshot and fits the printed response into the budgets.
/// `payload` is already formatted for printing.
pub fn apply_delivery(payload: Json, layout: &Layout, delivery: &Delivery) -> Json { delivery::apply(payload, layout, delivery, None) }

/// `compact_report`. The error is the text of `ReportBudgetError`.
pub fn compact_report(report: &Json) -> Result<Json, String> { report::compact_report(report).map_err(|e| e.message) }

/// `_estimated_tokens`: the report's estimate of a payload.
pub fn estimated_tokens(payload: &Json) -> i64 { report::estimated_tokens(payload) }
