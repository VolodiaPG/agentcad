//! cloud_docs.py: the public guides. No account or key is read.
use crate::account::{self, DEFAULT_SITE};
use crate::http::{self, Request};
use crate::python::{env_set, field};
use base::json::{self, Json};

const MAX_BYTES: usize = 1024 * 1024;

fn guide_id(text: &str) -> bool {
    !text.is_empty() && text.split('-').all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
}

const UNREACHABLE: &str = "Could not reach the documentation service. Retry or read https://agentcad.dev/docs/cloud.";
const UNSUPPORTED: &str = "The documentation service returned an unsupported response. Retry or use the website.";

fn fetch(site: &str, page: Option<&str>) -> Result<Json, (&'static str, &'static str)> {
    if let Some(p) = page {
        if p.chars().count() > 100 || !guide_id(p) { return Err(("invalid_guide", "Use a guide ID returned by agentcad cloud docs.")); }
    }
    let lost = ("docs_unavailable", UNREACHABLE);
    let bad = ("invalid_docs_response", UNSUPPORTED);
    let path = match page { Some(p) => format!("/api/docs/cloud/{}", p), None => "/api/docs/cloud".to_string() };
    let request = Request {
        method: "GET", url: format!("{}{}", site, path), body: None, timeout: 15.0,
        headers: vec![("Accept".to_string(), "application/json".to_string()), ("Cache-Control".to_string(), "no-cache".to_string()),
            ("User-Agent".to_string(), crate::client::agent())],
    };
    let mut response = http::send(&request).map_err(|_| lost)?;
    if response.status == 404 { return Err(("guide_not_found", "Guide not found. Run agentcad cloud docs to list available guides.")); }
    if response.status != 200 { return Err(("docs_unavailable", "The documentation service is unavailable. Retry or read https://agentcad.dev/docs/cloud.")); }
    let raw = response.body(MAX_BYTES).map_err(|_| lost)?.ok_or(bad)?;
    let result = crate::client::loads(&raw).ok_or(bad)?;
    let mut valid = result.is_obj() && matches!(field(&result, "schema_version").num().or(field(&result, "schema_version").bool().map(|b| if b { 1.0 } else { 0.0 })), Some(v) if v == 1.0);
    match page {
        Some(p) => valid = valid && field(&result, "id").str() == Some(p) && field(&result, "content").str().map(|c| !c.trim().is_empty()).unwrap_or(false),
        None => valid = valid && matches!(field(&result, "pages"), Json::Arr(_)) && field(&result, "pages").items().iter().all(|item| {
            item.is_obj() && field(item, "id").str().map(|i| i.chars().count() <= 100 && guide_id(i)).unwrap_or(false)
                && ["title", "url", "availability"].iter().all(|k| field(item, k).str().is_some())
        }),
    }
    if valid { Ok(result) } else { Err(bad) }
}

pub fn read(page: Option<&str>) -> Json {
    let chosen = env_set("AGENTCAD_DOCS_URL").unwrap_or_else(|| DEFAULT_SITE.to_string());
    let outcome = match account::origin(&Json::from(chosen)) {
        Ok(site) => fetch(&site, page).map_err(|(reason, message)| (reason.to_string(), message.to_string())),
        Err(error) => Err((error.reason, error.message)),
    };
    match outcome {
        Ok(mut result) => {
            result.set("command", "cloud".into());
            result.set("operation", "docs".into());
            result.set("mode", "cloud".into());
            result.set("status", "success".into());
            result
        }
        Err((reason, message)) => json::obj(vec![("command", "cloud".into()), ("operation", "docs".into()), ("mode", "cloud".into()),
            ("status", "error".into()), ("reason", reason.into()), ("message", message.into()), ("more_at", "https://agentcad.dev/docs/cloud".into())]),
    }
}
