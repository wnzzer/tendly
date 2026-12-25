//! agy keeps each conversation in a database of its own encoding, and a summary
//! of every one in `antigravity-cli/cache/conversation_metadata.json`. That
//! summary is what is listed. A conversation reopens in agy itself, which still
//! holds it, so importing one carries no transcript.
use super::Row;
use serde_json::Value;
use std::path::Path;

const MAX_METADATA: u64 = 16 * 1024 * 1024;

fn row(summary: &Value) -> Option<Row> {
    let set =
        |key: &str| !matches!(summary[key], Value::Null | Value::Bool(false)) && summary[key] != "";
    if set("Internal") || set("Cloud") || summary["NumSteps"].as_f64().unwrap_or(0.0) <= 0.0 {
        return None;
    }
    let cwd = summary["WorkspaceURIs"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find(|uri| uri.starts_with("file://"))
        .and_then(|uri| url::Url::parse(uri).ok()?.to_file_path().ok())?;
    let text = |key: &str| summary[key].as_str().filter(|text| !text.is_empty());
    Some(Row {
        id: text("ID")?.to_owned(),
        title: text("Title")
            .or(text("Preview"))
            .unwrap_or_default()
            .to_owned(),
        cwd: Some(cwd.to_str()?.to_owned()),
        time_ms: chrono::DateTime::parse_from_rfc3339(text("UpdatedAt")?)
            .ok()?
            .timestamp_millis(),
        model: None,
        effort: None,
    })
}

pub fn list(config_dir: &Path, cwd: &Path, limit: usize) -> Result<(Vec<Row>, bool), &'static str> {
    let path = config_dir.join("antigravity-cli/cache/conversation_metadata.json");
    if path.metadata().is_ok_and(|meta| meta.len() > MAX_METADATA) {
        return Err("Native history exceeds limit");
    }
    let metadata: Value = std::fs::read(&path)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    let mut rows: Vec<Row> = metadata["conversations"]
        .as_object()
        .into_iter()
        .flat_map(|conversations| conversations.values())
        .filter_map(|conversation| row(&conversation["summary"]))
        .filter(|row| super::is_in(row, cwd))
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.time_ms));
    let truncated = rows.len() > limit;
    rows.truncate(limit);
    Ok((rows, truncated))
}
