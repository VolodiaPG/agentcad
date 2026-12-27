//! `_emit_non_tier0`: the answer for a file that import doesn't take.
use base::json::{self, Json};

fn at<'a>(value: &'a Json, name: &str) -> &'a Json { value.get(name).unwrap_or(&Json::Null) }

fn answer(status: &str, fields: Vec<(&str, Json)>) -> Json {
    let mut payload = json::obj(vec![("command", "import".into()), ("status", status.into())]);
    payload.update(json::obj(fields));
    payload
}

pub fn not_tier0(file: &str, detection: &Json) -> Json {
    let category = at(detection, "category").str().unwrap_or("");
    let format = at(detection, "format").clone();
    let name = versioning::py_str(&format);
    let extension = at(detection, "extension").clone();
    let size = at(detection, "size_bytes").clone();
    let measured = |status: &str, rest: Vec<(&str, Json)>| {
        let mut fields = vec![("format_detected", format.clone()), ("extension", extension.clone()), ("size_bytes", size.clone())];
        fields.extend(rest);
        answer(status, fields)
    };
    match category {
        "missing" => answer("error", vec![("format_detected", Json::Null), ("message", format!("File '{}' not found.", file).into()),
            ("suggestion", "Check the path \u{2014} the file does not exist at this location. If you expected it from a download, verify the source returned the file.".into())]),
        "not_a_file" => {
            let reason = at(detection, "reason").str().unwrap_or("not_a_regular_file");
            answer("error", vec![("format_detected", Json::Null), ("message", format!("Path '{}' is not a regular file ({}).", file, reason).into()),
                ("suggestion", "Pass a path to a real CAD file.".into())])
        }
        "empty" => answer("empty", vec![("format_detected", format.clone()), ("extension", extension.clone()), ("size_bytes", Json::Int(0)),
            ("message", format!("File '{}' is empty.", file).into()), ("suggestion", "Re-export from your CAD tool; the file may be a failed write.".into())]),
        "malformed" => {
            let expected = at(detection, "expected_format").clone();
            let wanted = versioning::py_str(&expected);
            let (message, suggestion) = if format.str() == Some("html") {
                (format!("Extension is .{} but content is HTML \u{2014} likely a failed download (error page saved instead of the file).", wanted),
                    "Re-download the file; verify the source URL returns the CAD file, not HTML.".to_string())
            } else {
                (format!("Extension claims '{}' but content looks like '{}'. File appears mislabeled or corrupted.", wanted, name),
                    format!("Re-export as {} from your CAD tool, or rename to match the real format.", wanted))
            };
            answer("malformed", vec![("format_detected", format.clone()), ("expected_format", expected), ("extension", extension.clone()),
                ("size_bytes", size.clone()), ("message", message.into()), ("suggestion", suggestion.into())])
        }
        "unknown_format" => measured("unknown_format", vec![
            ("message", format!("agentcad doesn't recognize extension '{}' for import.", versioning::py_str(&extension)).into()),
            ("suggestion", "agentcad imports STEP / STP / BREP files. If this is a CAD file, re-export as STEP.".into())]),
        "display_format" => measured("display_format", vec![
            ("message", format!("{} is an export/display format, not a CAD source file. agentcad's edit pipeline operates on B-rep (STEP/BREP).", name.to_uppercase()).into()),
            ("suggestion", "Ask the original tool to export STEP \u{2014} agentcad imports STEP losslessly.".into())]),
        "tier2_recognized" => measured("recognized_deferred", vec![
            ("message", format!("Format '{}' is recognized but not in agentcad's v0 import scope.", name).into()),
            ("suggestion", "Convert to STEP (lossless for B-rep formats) or run `agentcad feedback` if support would unblock you.".into())]),
        "tier1_mesh" => measured("limited", vec![("editable", false.into()),
            ("message", "Can't import an STL \u{2014} agentcad's edit pipeline is B-rep only. STL files describe shapes as triangle meshes, which can't be filleted, shelled, or have faces selected.".into()),
            ("suggestion", "Recreate the part parametrically (run `agentcad docs patterns` for examples), or ask the original tool to export STEP.".into())]),
        _ => answer("error", vec![("format_detected", format.clone()), ("message", format!("Unhandled file category '{}'.", category).into())]),
    }
}
