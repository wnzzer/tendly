//! Codex's saved threads, asked of its own app-server: metadata and saved turns
//! only, never a turn or a resume.
use super::{MAX_TEXT, Message, Row, Transcript};
use crate::app_server::{AppServer, Error};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path};
use tendly_runtime::SpawnSpec;

const MAX_PAGES: usize = 10;

fn describe(error: Error) -> &'static str {
    match error {
        Error::NotStarted => "Codex could not start; check that it is installed.",
        Error::Refused(_) => "Native history API rejected the request; check client version.",
        Error::TimedOut => "Native history query timed out",
        Error::Closed => "Codex app-server exited before answering",
    }
}

async fn ask<T>(
    spec: &SpawnSpec,
    work: impl AsyncFnOnce(&mut AppServer) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    // A long thread is one long line, with its tool output.
    let mut server = AppServer::start(spec, "tendly_history", 16 * MAX_TEXT as u64)
        .await
        .map_err(describe)?;
    let result = work(&mut server).await;
    server.close().await;
    result
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// A thread without a directory is skipped: an old client's unscoped row must
/// not be shown as this workspace's.
fn row(thread: &Value) -> Option<Row> {
    Some(Row {
        id: text(&thread["id"])?,
        title: text(&thread["name"])
            .or_else(|| text(&thread["preview"]))
            .unwrap_or_default(),
        cwd: Some(text(&thread["cwd"])?),
        time_ms: (thread["updatedAt"].as_f64()? * 1000.0) as i64,
        model: text(&thread["model"]),
        effort: text(&thread["reasoningEffort"]),
    })
}

pub async fn list(spec: &SpawnSpec, limit: usize) -> Result<(Vec<Row>, bool), &'static str> {
    ask(spec, async |server| {
        let (mut rows, mut ids) = (Vec::new(), HashSet::new());
        let (mut cursors, mut cursor) = (HashSet::new(), Value::Null);
        for _ in 0..MAX_PAGES {
            let params = json!({
                "cwd": spec.cwd, "limit": 100, "cursor": cursor, "sortKey": "updated_at",
                "modelProviders": [],
                "sourceKinds": ["cli", "vscode", "exec", "appServer", "unknown"],
                "useStateDbOnly": true,
            });
            let page = server
                .request("thread/list", params)
                .await
                .map_err(describe)?;
            rows.extend(
                page["data"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(row)
                    .filter(|row| super::is_in(row, &spec.cwd) && ids.insert(row.id.clone())),
            );
            cursor = page["nextCursor"].clone();
            if cursor.is_null() || rows.len() >= limit {
                break;
            }
            if !cursors.insert(cursor.to_string()) {
                return Err("Native history pagination did not advance");
            }
        }
        let truncated = !cursor.is_null() || rows.len() > limit;
        rows.truncate(limit);
        Ok((rows, truncated))
    })
    .await
}

pub async fn transcript(spec: &SpawnSpec, id: &str) -> Result<Transcript, &'static str> {
    ask(spec, async |server| {
        let params = json!({"threadId": id, "includeTurns": true});
        let answer = server
            .request("thread/read", params)
            .await
            .map_err(describe)?;
        let thread = &answer["thread"];
        let cwd = thread["cwd"].as_str().unwrap_or_default();
        if !dunce::canonicalize(Path::new(cwd)).is_ok_and(|cwd| cwd == spec.cwd) {
            return Err("Native session belongs to another workspace");
        }
        let messages = thread["turns"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|turn| turn["items"].as_array().into_iter().flatten())
            .filter_map(|item| {
                let (role, content) = match item["type"].as_str()? {
                    "userMessage" => ("user", &item["content"]),
                    "agentMessage" => ("assistant", &item["text"]),
                    _ => return None,
                };
                Some(Message {
                    id: text(&item["id"])?,
                    role,
                    text: super::texts(content).join("\n"),
                })
            })
            .collect();
        Ok(Transcript {
            messages,
            model: text(&thread["model"]),
            effort: text(&thread["reasoningEffort"]),
        })
    })
    .await
}
