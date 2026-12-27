//! The native agentcad. A ported command adds its line here.
fn native(path: &str) -> Option<app::Command> {
    match path {
        "account connect" => Some(cmd_account::connect),
        "account disconnect" => Some(cmd_account::disconnect),
        "account status" => Some(cmd_account::status),
        "changes compare" => Some(cmd_changes::compare),
        "changes list" => Some(cmd_changes::list),
        "changes repair" => Some(cmd_changes::repair),
        "changes restore" => Some(cmd_changes::restore),
        "changes show" => Some(cmd_changes::show),
        "check-spec" => Some(cmd_check_spec::run),
        "cloud activity" => Some(cmd_cloud::activity),
        "cloud billing prices" => Some(cmd_cloud::billing_prices),
        "cloud billing statement" => Some(cmd_cloud::billing_statement),
        "cloud billing status" => Some(cmd_cloud::billing_status),
        "cloud billing top-up" => Some(cmd_cloud::billing_top_up),
        "cloud billing top-up-status" => Some(cmd_cloud::billing_top_up_status),
        "cloud changes download" => Some(cmd_cloud::changes_download),
        "cloud changes run" => Some(cmd_cloud::changes_run),
        "cloud changes show" => Some(cmd_cloud::changes_show),
        "cloud check-spec" => Some(cmd_cloud::check_spec),
        "cloud diff" => Some(cmd_cloud::diff),
        "cloud docs" => Some(cmd_cloud::docs),
        "cloud download" => Some(cmd_cloud::download),
        "cloud export" => Some(cmd_cloud::export),
        "cloud import" => Some(cmd_cloud::import),
        "cloud inspect" => Some(cmd_cloud::inspect),
        "cloud job" => Some(cmd_cloud::job),
        "cloud measure" => Some(cmd_cloud::measure),
        "cloud projects create" => Some(cmd_cloud::projects_create),
        "cloud projects get" => Some(cmd_cloud::projects_get),
        "cloud projects list" => Some(cmd_cloud::projects_list),
        "cloud render" => Some(cmd_cloud::render),
        "cloud retention preview" => Some(cmd_cloud::retention_preview),
        "cloud retention set" => Some(cmd_cloud::retention_set),
        "cloud retention status" => Some(cmd_cloud::retention_status),
        "cloud run" => Some(cmd_cloud::run),
        "context" => Some(cmd_context::run),
        "diff" => Some(cmd_diff::run),
        "docs" => Some(cmd_docs::run),
        "export" => Some(cmd_export::run),
        "feedback" => Some(cmd_feedback::run),
        "import" => Some(cmd_import::run),
        "init" => Some(cmd_setup::init),
        "inspect" => Some(cmd_inspect::run),
        "instructions install" => Some(cmd_setup::instructions_install),
        "instructions show" => Some(cmd_setup::instructions_show),
        "measure" => Some(cmd_measure::run),
        "parts list" => Some(cmd_parts::list),
        "parts show" => Some(cmd_parts::show),
        "parts view" => Some(cmd_viewer::parts_view::run),
        "promote" => Some(cmd_promote::run),
        "recover" => Some(cmd_recover::run),
        "render" => Some(cmd_render::run),
        "review comment" => Some(cmd_review::comment),
        "review list" => Some(cmd_review::list),
        "review mark-addressed" => Some(cmd_review::mark_addressed),
        "review reopen" => Some(cmd_review::reopen),
        "review reply" => Some(cmd_review::reply),
        "review resolve" => Some(cmd_review::resolve),
        "review show" => Some(cmd_review::show),
        "review submit" => Some(cmd_review::submit),
        "run" => Some(cmd_run::run),
        "skill install" => Some(cmd_setup::skill_install),
        "skill show" => Some(cmd_setup::skill_show),
        "subscribe" => Some(cmd_feedback::subscribe),
        "view" => Some(cmd_viewer::view::run),
        "viewer" => Some(cmd_viewer::viewer_cmd::run),
        _ => None,
    }
}

fn main() {
    // This program also runs as the viewer's service, as the worker of a background inspection, and as the process
    // that draws the previews of a run.
    viewer_server::maybe_serve();
    inspection::jobs::maybe_work();
    cmd_run::maybe_draw();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let spec = cli::spec();
    match cli::parse(&spec, &argv) {
        // The other help texts are stored for the standard width only.
        cli::Parsed::Help { path, .. } if !path.is_empty() && !usage::help::standard_width() => std::process::exit(app::hand_over(&argv)),
        cli::Parsed::Help { path, .. } if path.is_empty() => {
            if let Some(text) = usage::help::top_help(&spec) {
                project::say(&text);
                return;
            }
        }
        // A `Run` line can still be refused: cli.json leaves out a bound of 0, environment variables and callbacks.
        cli::Parsed::Defer | cli::Parsed::Run { .. } => {
            if let Some((payload, status)) = usage::check(&spec, &argv) {
                project::say(&payload.dumps());
                std::process::exit(status);
            }
        }
        _ => {}
    }
    app::main(native)
}
