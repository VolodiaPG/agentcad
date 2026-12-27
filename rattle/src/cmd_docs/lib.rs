//! `agentcad docs` (commands/docs.py). The texts are in docs_*.json, from tools/extract_docs.py.
use base::json::{self, Json};
use cli::Args;
use project::{Ctx, Outcome};

pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let runtime = agent_setup::runtime(ctx, args.str("runtime"));
    let text = if runtime.as_str() == "cadquery" { include_str!("docs_cadquery.json") } else { include_str!("docs_build123d.json") };
    let docs = json::parse(text).unwrap_or(Json::Null);
    let sections = docs.get("sections").map(|s| s.entries()).unwrap_or(&[]);
    let mut names: Vec<String> = sections.iter().map(|(k, _)| k.clone()).collect();
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    let head = |status: &str| json::obj(vec![("command", "docs".into()), ("status", status.into()), ("runtime", runtime.as_str().into())]);
    let mut response;
    match args.str("section") {
        Some(section) => match sections.iter().find(|(k, _)| k.as_str() == section) {
            Some((_, content)) => {
                response = head("success");
                response.set("section", section.into());
                response.set("content", content.clone());
            }
            None => {
                response = head("error");
                response.set("message", format!("Unknown section '{}'. Available: {}", section, names.join(", ")).into());
                return Err(ctx.fail(response));
            }
        },
        None => {
            response = head("success");
            response.set("sections", json::arr(names));
            response.set("content", docs.get("full").cloned().unwrap_or(Json::Null));
        }
    }
    ctx.emit(response);
    Ok(())
}
