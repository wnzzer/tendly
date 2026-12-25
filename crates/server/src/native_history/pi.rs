//! Pi's saved sessions: `sessions/--<cwd>--/<time>_<id>.jsonl`, whose first
//! line names the session, its directory and when it began. The first thing the
//! person typed titles it.
use super::{Message, Row, Transcript};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};

const HEAD: u64 = 64 * 1024;
const MAX_TRANSCRIPT: u64 = 64 * 1024 * 1024;

/// Every session file, last written first.
fn files(config_dir: &Path) -> Vec<(SystemTime, PathBuf)> {
    let children = |directory: &Path| {
        std::fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect::<Vec<_>>()
    };
    let mut files: Vec<_> = children(&config_dir.join("sessions"))
        .iter()
        .flat_map(|directory| children(directory))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .filter_map(|path| Some((path.metadata().ok()?.modified().ok()?, path)))
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    files
}

fn header(path: &Path, time: SystemTime) -> Option<Row> {
    let mut head = Vec::new();
    File::open(path)
        .ok()?
        .take(HEAD)
        .read_to_end(&mut head)
        .ok()?;
    let (mut session, mut prompt) = (None, None);
    for line in head.split(|byte| *byte == b'\n') {
        let Ok(entry) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if entry["type"] == "session" {
            session = Some(entry);
        } else if prompt.is_none()
            && entry["type"] == "message"
            && entry["message"]["role"] == "user"
        {
            prompt = Some(super::texts(&entry["message"]["content"]).join(" "));
        }
        if session.is_some() && prompt.is_some() {
            break;
        }
    }
    let session = session?;
    Some(Row {
        id: session["id"].as_str()?.to_owned(),
        title: session["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .or(prompt)
            .unwrap_or_default(),
        cwd: Some(
            session["cwd"]
                .as_str()
                .filter(|cwd| !cwd.is_empty())?
                .to_owned(),
        ),
        time_ms: time
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?
            .as_millis() as i64,
        model: None,
        effort: None,
    })
}

pub fn list(config_dir: &Path, cwd: &Path, limit: usize) -> (Vec<Row>, bool) {
    let files = files(config_dir);
    let mut rows: Vec<Row> = files
        .iter()
        .take(limit * 4)
        .filter_map(|(time, path)| header(path, *time))
        .filter(|row| super::is_in(row, cwd))
        .collect();
    let truncated = rows.len() > limit || files.len() > limit * 4;
    rows.truncate(limit);
    (rows, truncated)
}

pub fn transcript(config_dir: &Path, cwd: &Path, id: &str) -> Result<Transcript, &'static str> {
    let (_, path) = files(config_dir)
        .into_iter()
        .find(|(time, path)| {
            header(path, *time).is_some_and(|row| row.id == id && super::is_in(&row, cwd))
        })
        .ok_or("Native session not found")?;
    let unreadable = "Native transcript could not be read";
    if path.metadata().map_err(|_| unreadable)?.len() > MAX_TRANSCRIPT {
        return Err("Native transcript exceeds limit");
    }
    let entries: Vec<Value> = std::fs::read_to_string(&path)
        .map_err(|_| unreadable)?
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    // The active leaf's parents, so abandoned branches are not shown.
    let by_id: HashMap<&str, &Value> = entries
        .iter()
        .filter_map(|entry| Some((entry["id"].as_str()?, entry)))
        .collect();
    let mut seen = HashSet::new();
    let mut messages: Vec<Message> = std::iter::successors(entries.last(), |entry| {
        by_id.get(entry["parentId"].as_str()?).copied()
    })
    .take_while(|entry| seen.insert(entry["id"].as_str()))
    .filter(|entry| entry["type"] == "message")
    .filter_map(|entry| {
        Some(Message {
            id: entry["id"].as_str()?.to_owned(),
            role: match entry["message"]["role"].as_str()? {
                "user" => "user",
                "assistant" => "assistant",
                _ => return None,
            },
            text: super::texts(&entry["message"]["content"]).join("\n"),
        })
    })
    .collect();
    messages.reverse();
    Ok(Transcript {
        messages,
        model: None,
        effort: None,
    })
}
