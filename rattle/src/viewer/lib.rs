//! The viewer without its server: ViewerConfig, the live project viewer's state, and viewer.html.
//!
//! For `run`, `import` and `diff`: `render::render_unified` writes viewer.html, `canonical::build_viewer_context`
//! makes its context, `live::handoff` registers a version, `live::record_failure` a failed attempt, and
//! `live::handoff_view` publishes any other page.
pub mod util;
pub mod proc;
pub mod config;
pub mod live;
pub mod canonical;
pub mod render;

pub fn feedback_url() -> String {
    std::env::var("AGENTCAD_FEEDBACK_URL").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| include_str!("data/feedback_url.txt").to_string())
}
pub fn protocol() -> i64 { include_str!("data/protocol.txt").parse::<i64>().unwrap_or(0) }
pub fn page() -> &'static str { include_str!("data/page.html") }
pub fn favicon_svg() -> &'static str { include_str!("data/favicon.svg") }
/// The argument that starts a program as the viewer service.
pub const SERVICE_ARG: &str = "__viewer-service";
