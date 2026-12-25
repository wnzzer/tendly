//! Claude Code's saved sessions, read from the transcripts it keeps under
//! `projects/<directory>/<session>.jsonl`.
//!
//! Claude Code has no command that lists or prints them; Anthropic's Agent SDKs
//! read the files, and this follows the Python SDK's `_internal/sessions.py`
//! (MIT, Copyright Anthropic) for where a session is, what titles it and which
//! messages are its conversation. Nothing here writes to a transcript, and an
//! entry of a type not named here is ignored, so a newer client's additions
//! are harmless.
use super::{Row, Transcript};
use serde::Deserialize;
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// How much of each end of a transcript a listing reads.
const ENDS: u64 = 64 * 1024;
/// How much of a session's end is read for its model: the last reply is near it.
const MODEL_TAIL: u64 = 256 * 1024;
/// A project directory's name is cut here and given a hash of the whole path.
const MAX_NAME: usize = 200;

/// The saved sessions of `cwd`, newest first, at most `limit`, and whether
/// there were more.
pub fn list(config_dir: &Path, cwd: &Path, limit: usize) -> (Vec<Row>, bool) {
    let Some(directory) = project_dir(config_dir, cwd) else {
        return (Vec::new(), false);
    };
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return (Vec::new(), false);
    };
    let mut rows: Vec<Row> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = name.strip_suffix(".jsonl").filter(|id| is_uuid(id))?;
            summary(&entry.path(), id)
        })
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.time_ms));
    let truncated = rows.len() > limit;
    rows.truncate(limit);
    for row in &mut rows {
        row.model = last_model(&directory.join(format!("{}.jsonl", row.id)));
    }
    (rows, truncated)
}

/// The conversation of one saved session of `cwd`.
pub fn transcript(config_dir: &Path, cwd: &Path, id: &str) -> std::io::Result<Transcript> {
    let path = is_uuid(id)
        .then(|| project_dir(config_dir, cwd))
        .flatten()
        .map(|directory| directory.join(format!("{id}.jsonl")))
        .filter(|path| path.is_file())
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    Ok(Transcript {
        messages: conversation(&path)?,
        model: last_model(&path),
        effort: None,
    })
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36 && uuid::Uuid::try_parse(id).is_ok()
}

// ---- Where a project's transcripts are ----

fn sanitize(path: &str) -> String {
    // Claude Code replaces per UTF-16 unit, so a character outside the BMP
    // becomes two hyphens.
    path.encode_utf16()
        .map(|unit| match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() => byte as char,
            _ => '-',
        })
        .collect()
}

/// JavaScript's `hash = (hash << 5) - hash + unit | 0`, in base 36.
fn hash(path: &str) -> String {
    let hash = path.encode_utf16().fold(0i32, |hash, unit| {
        hash.wrapping_shl(5)
            .wrapping_sub(hash)
            .wrapping_add(i32::from(unit))
    });
    let mut rest = hash.unsigned_abs();
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit(rest % 36, 36).expect("a base-36 digit"));
        rest /= 36;
        if rest == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

fn project_dir(config_dir: &Path, cwd: &Path) -> Option<PathBuf> {
    let projects = config_dir.join("projects");
    let cwd = cwd.to_string_lossy();
    let name = sanitize(&cwd);
    if name.len() <= MAX_NAME {
        return Some(projects.join(name)).filter(|path| path.is_dir());
    }
    let prefix = format!("{}-", &name[..MAX_NAME]);
    let exact = projects.join(format!("{prefix}{}", hash(&cwd)));
    if exact.is_dir() {
        return Some(exact);
    }
    // Some builds hashed differently. Two long paths can share the prefix, so
    // the directory must also hold a session that names this one.
    let mut candidates: Vec<_> = std::fs::read_dir(&projects)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .map(|entry| entry.path())
        .collect();
    candidates.sort();
    candidates
        .into_iter()
        .find(|directory| records_path(directory, &name))
}

fn records_path(directory: &Path, name: &str) -> bool {
    #[derive(Deserialize)]
    struct Located {
        cwd: Option<String>,
    }
    std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
        .any(|entry| {
            File::open(entry.path()).is_ok_and(|file| {
                BufReader::new(file)
                    .split(b'\n')
                    .map_while(Result::ok)
                    .find_map(|line| serde_json::from_slice::<Located>(&line).ok()?.cwd)
                    .is_some_and(|cwd| sanitize(&cwd) == name)
            })
        })
}

// ---- What a listing says about a session ----

fn read_at(file: &mut File, start: u64, length: u64) -> std::io::Result<String> {
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(length).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn summary(path: &Path, id: &str) -> Option<Row> {
    let mut file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let head = read_at(&mut file, 0, ENDS).ok()?;
    if head.is_empty() {
        return None;
    }
    let tail = if meta.len() <= ENDS {
        Cow::Borrowed(head.as_str())
    } else {
        Cow::Owned(read_at(&mut file, meta.len() - ENDS, ENDS).ok()?)
    };
    let first = head.lines().next().unwrap_or_default();
    if has_flag(first, "isSidechain") {
        return None;
    }
    // A title the person gave wins over a generated one, and either over what
    // was last typed. A session with none of them holds no conversation.
    let title = last_field(&tail, "customTitle")
        .or_else(|| last_field(&head, "customTitle"))
        .or_else(|| last_field(&tail, "aiTitle"))
        .or_else(|| last_field(&head, "aiTitle"))
        .or_else(|| last_field(&tail, "lastPrompt"))
        .or_else(|| last_field(&tail, "summary"))
        .or_else(|| first_prompt(&head))?;
    let time_ms = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    Some(Row {
        id: id.to_owned(),
        title,
        cwd: fields(&head, "cwd").next().filter(|cwd| !cwd.is_empty()),
        time_ms,
        model: None,
        effort: None,
    })
}

fn has_flag(line: &str, key: &str) -> bool {
    line.contains(&format!("\"{key}\":true")) || line.contains(&format!("\"{key}\": true"))
}

/// Every string value `key` has in `text`, in order. The ends of a transcript
/// are cut mid-line, so they are searched rather than parsed.
fn fields<'a>(text: &'a str, key: &str) -> impl Iterator<Item = String> + 'a {
    let name = format!("\"{key}\":");
    let mut rest = text;
    std::iter::from_fn(move || {
        loop {
            rest = &rest[rest.find(&name)? + name.len()..];
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            let Some(value) = value.strip_prefix('"') else {
                continue;
            };
            let mut escaped = false;
            let end = value.bytes().position(|byte| {
                let ends = byte == b'"' && !escaped;
                escaped = byte == b'\\' && !escaped;
                ends
            })?;
            rest = &value[end + 1..];
            let raw = &value[..end];
            return Some(
                serde_json::from_str(&format!("\"{raw}\"")).unwrap_or_else(|_| raw.to_owned()),
            );
        }
    })
}

fn last_field(text: &str, key: &str) -> Option<String> {
    fields(text, key).last().filter(|value| !value.is_empty())
}

/// The first thing the person typed, passing over what the client wrote in
/// their name. A slash command titles a session that has nothing else.
fn first_prompt(head: &str) -> Option<String> {
    let mut command = None;
    for line in head.lines() {
        if line.contains("\"tool_result\"")
            || has_flag(line, "isMeta")
            || has_flag(line, "isCompactSummary")
        {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["type"] != "user" {
            continue;
        }
        for text in super::texts(&entry["message"]["content"]) {
            let text = text.replace('\n', " ");
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            if let Some((_, rest)) = text.split_once("<command-name>")
                && let Some((name, _)) = rest.split_once("</command-name>")
            {
                command.get_or_insert_with(|| name.to_owned());
                continue;
            }
            if !is_generated(text) {
                return Some(text.to_owned());
            }
        }
    }
    command.filter(|name| !name.is_empty())
}

fn is_generated(text: &str) -> bool {
    [
        "<local-command-stdout>",
        "<session-start-hook>",
        "<tick>",
        "<goal>",
    ]
    .iter()
    .any(|start| text.starts_with(start))
        || text
            .strip_prefix("[Request interrupted by user")
            .is_some_and(|rest| rest.contains(']'))
        || ["ide_opened_file", "ide_selection"].iter().any(|tag| {
            text.starts_with(&format!("<{tag}>")) && text.ends_with(&format!("</{tag}>"))
        })
}

/// The model a session last replied with, which is the one a resume continues
/// with. "<synthetic>" marks a message the client wrote itself.
fn last_model(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let tail = read_at(&mut file, size.saturating_sub(MODEL_TAIL), MODEL_TAIL).ok()?;
    tail.rmatch_indices("\"model\":\"")
        .find_map(|(start, key)| {
            let value = &tail[start + key.len()..];
            let value = &value[..value.find(['"', '<', '\\'])?];
            (value.len() <= 128
                && !value.is_empty()
                && tail[start + key.len() + value.len()..].starts_with('"'))
            .then(|| value.to_owned())
        })
}

// ---- One session's conversation ----

/// What places an entry in the conversation. The message itself is read again
/// from the file once it is known to be part of it: a transcript can be tens
/// of megabytes of tool output that is never shown.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(rename = "type")]
    kind: Option<String>,
    uuid: Option<String>,
    parent_uuid: Option<String>,
    #[serde(default)]
    is_sidechain: Option<bool>,
    #[serde(default)]
    is_meta: Option<bool>,
    team_name: Option<String>,
    timestamp: Option<String>,
    message: Option<MessageId>,
    compact_metadata: Option<Compaction>,
    #[serde(skip)]
    span: (u64, usize),
}

#[derive(Deserialize)]
struct MessageId {
    id: Option<String>,
}

/// What a compaction kept word for word beside its summary, `anchor_uuid`.
/// Newer clients name every message, older ones the first and last.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Compaction {
    preserved_messages: Option<Messages>,
    preserved_segment: Option<Segment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Messages {
    anchor_uuid: String,
    uuids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Segment {
    anchor_uuid: String,
    head_uuid: String,
    tail_uuid: String,
}

impl Entry {
    fn is(&self, kind: &str) -> bool {
        self.kind.as_deref() == Some(kind)
    }
    fn speaks(&self) -> bool {
        self.is("user") || self.is("assistant")
    }
    fn is_main(&self) -> bool {
        self.is_sidechain != Some(true)
            && self.is_meta != Some(true)
            && self.team_name.as_deref().unwrap_or_default().is_empty()
    }
    fn uuid(&self) -> &str {
        self.uuid.as_deref().unwrap_or_default()
    }
    fn response(&self) -> Option<&str> {
        self.is("assistant")
            .then(|| self.message.as_ref()?.id.as_deref())
            .flatten()
            .filter(|id| !id.is_empty())
    }
}

fn conversation(path: &Path) -> std::io::Result<Vec<super::Message>> {
    let mut reader = BufReader::with_capacity(256 * 1024, File::open(path)?);
    let mut entries: Vec<Entry> = Vec::new();
    let (mut line, mut offset) = (Vec::new(), 0u64);
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        if let Ok(mut entry) = serde_json::from_slice::<Entry>(&line)
            && entry.uuid.is_some()
            && matches!(
                entry.kind.as_deref(),
                Some("user" | "assistant" | "progress" | "system" | "attachment")
            )
        {
            entry.span = (offset, read);
            entries.push(entry);
        }
        offset += read as u64;
    }
    relink_preserved(&mut entries);
    let mut file = reader.into_inner();
    let mut messages = Vec::new();
    for index in chain(&entries) {
        let entry = &entries[index];
        if !entry.speaks() || !entry.is_main() {
            continue;
        }
        let (start, length) = entry.span;
        file.seek(SeekFrom::Start(start))?;
        line.resize(length, 0);
        file.read_exact(&mut line)?;
        let Ok(value) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        messages.push(super::Message {
            id: entry.uuid().to_owned(),
            role: if entry.is("user") {
                "user"
            } else {
                "assistant"
            },
            text: super::texts(&value["message"]["content"]).join("\n"),
        });
    }
    Ok(messages)
}

/// The messages a compaction kept still point into the conversation it
/// replaced. They belong between its summary and what followed that.
fn relink_preserved(entries: &mut [Entry]) {
    let by_uuid: HashMap<String, usize> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.uuid().to_owned(), index))
        .collect();
    for index in 0..entries.len() {
        let Some(kept) = entries[index].compact_metadata.take() else {
            continue;
        };
        let (anchor, head, tail) = if let Some(kept) = kept.preserved_messages {
            let (Some(head), Some(tail)) = (kept.uuids.first(), kept.uuids.last()) else {
                continue;
            };
            if !kept.uuids.iter().all(|uuid| by_uuid.contains_key(uuid)) {
                continue;
            }
            let mut previous = &kept.anchor_uuid;
            for uuid in &kept.uuids {
                entries[by_uuid[uuid]].parent_uuid = Some(previous.clone());
                previous = uuid;
            }
            (kept.anchor_uuid.clone(), head.clone(), tail.clone())
        } else if let Some(kept) = kept.preserved_segment {
            if let Some(head) = by_uuid.get(&kept.head_uuid) {
                entries[*head].parent_uuid = Some(kept.anchor_uuid.clone());
            }
            (kept.anchor_uuid, kept.head_uuid, kept.tail_uuid)
        } else {
            continue;
        };
        for entry in entries.iter_mut() {
            if entry.parent_uuid.as_ref() == Some(&anchor) && entry.uuid() != head {
                entry.parent_uuid = Some(tail.clone());
            }
        }
    }
}

/// The entries of the conversation as it stands, oldest first.
///
/// Entries point at the one before them, and going back or running tools in
/// parallel forks that chain, so it is walked back from the last message in
/// the file. A compaction starts a new chain on purpose: its summary stands
/// for what came before.
fn chain(entries: &[Entry]) -> Vec<usize> {
    let by_uuid: HashMap<&str, usize> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| (entry.uuid(), index))
        .collect();
    let parent = |index: usize| {
        let parent = entries[index].parent_uuid.as_deref()?;
        by_uuid.get(parent).copied()
    };
    let walk = |start: usize| {
        let mut seen = HashSet::new();
        std::iter::successors(Some(start), move |index| parent(*index))
            .take_while(move |index| seen.insert(*index))
    };
    let parents: HashSet<&str> = entries
        .iter()
        .filter_map(|entry| entry.parent_uuid.as_deref())
        .collect();
    let leaves: Vec<usize> = (0..entries.len())
        .filter(|index| !parents.contains(entries[*index].uuid()))
        .filter_map(|index| walk(index).find(|index| entries[*index].speaks()))
        .collect();
    let Some(leaf) = leaves
        .iter()
        .filter(|index| entries[**index].is_main())
        .max()
        .or_else(|| leaves.iter().max())
    else {
        return Vec::new();
    };
    let mut chain: Vec<usize> = walk(*leaf).collect();
    chain.reverse();
    with_parallel_blocks(entries, chain)
}

/// Puts back the blocks of a reply that the walk passed by. A reply is written
/// as one entry per block, sharing the reply's id, and the next turn continues
/// from only one of them when it called tools in parallel. Tool results are
/// left out: they carry nothing a history shows.
fn with_parallel_blocks(entries: &[Entry], chain: Vec<usize>) -> Vec<usize> {
    let on_chain: HashSet<usize> = chain.iter().copied().collect();
    let last: HashMap<&str, usize> = chain
        .iter()
        .filter_map(|index| Some((entries[*index].response()?, *index)))
        .collect();
    let mut missing: HashMap<usize, Vec<usize>> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        if !on_chain.contains(&index)
            && let Some(anchor) = entry.response().and_then(|id| last.get(id))
        {
            missing.entry(*anchor).or_default().push(index);
        }
    }
    if missing.is_empty() {
        return chain;
    }
    let mut whole = Vec::with_capacity(entries.len());
    for index in chain {
        whole.push(index);
        if let Some(mut blocks) = missing.remove(&index) {
            blocks.sort_by_key(|index| entries[*index].timestamp.as_deref().unwrap_or_default());
            whole.extend(blocks);
        }
    }
    whole
}
