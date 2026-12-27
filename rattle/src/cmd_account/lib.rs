//! `account connect`, `account status` and `account disconnect` (commands/account.py).
use base::json::{self, Json};
use cli::Args;
use cloud::account::{Client, Error};
use project::{Ctx, Outcome, Stop};

fn suggestion(reason: &str) -> &'static str {
    match reason {
        "not_connected" => "Run agentcad account disconnect --forget, then agentcad account connect.",
        "invalid_state" => "Preserve the state file for recovery or choose a new AGENTCAD_ACCOUNT_STATE path.",
        _ => "Retry the same command when the service is available; keep the saved account state.",
    }
}

fn payload(error: &Error) -> Json {
    json::obj(vec![("command", "account".into()), ("status", "error".into()), ("reason", error.reason.as_str().into()),
        ("message", error.message.as_str().into()), ("suggestion", suggestion(&error.reason).into()), ("more_at", "agentcad docs account".into())])
}

fn finish(result: Result<Json, Error>) -> Outcome {
    let shown = match result { Ok(r) => r, Err(e) => payload(&e) };
    // These responses carry no project fields, and Python leaves no line in the session log for them.
    project::say(&shown.dumps());
    if shown.get("status").and_then(|s| s.str()) == Some("error") { return Err(Stop::Exit(1)); }
    Ok(())
}

pub fn connect(_ctx: &mut Ctx, args: &Args) -> Outcome {
    let mut result = Client::open().and_then(|mut client| client.connect(args.str("name")));
    if let Ok(value) = &mut result {
        let link = value.get("approval_url").and_then(|u| u.str()).map(|u| u.to_string());
        if let Some(link) = link {
            let opened = !args.flag("no_browser") && browser::open(&link);
            value.set("browser_opened", opened.into());
        }
    }
    finish(result)
}

pub fn status(_ctx: &mut Ctx, _args: &Args) -> Outcome {
    finish(Client::open().and_then(|mut client| client.status()))
}

pub fn disconnect(_ctx: &mut Ctx, args: &Args) -> Outcome {
    finish(Client::open().and_then(|mut client| client.disconnect(args.flag("forget"))))
}
