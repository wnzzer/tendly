/// What a session's clients reported spending, summed over its turns.
/// `input` counts what the client counts as input, cache reads included;
/// `cached` is the part of it served from cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionTokens {
    /// How many usage reports were summed.
    pub reports: u64,
    pub input: u64,
    pub output: u64,
    pub cached: u64,
}

/// All measured turn usage and, when requested, its breakdown by time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionUsage {
    pub total: SessionTokens,
    pub since: SessionTokens,
    pub undated: u64,
}

use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tendly_domain::InteractionMode;

pub(super) fn content_hash(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

/// The lines of a message after the list of attached files the composer
/// writes above it, if there is one.
fn without_attachment_header(text: &str) -> impl Iterator<Item = &str> {
    let mut lines = text.lines().peekable();
    if lines.peek().is_some_and(|line| {
        line.starts_with("Attached file")
            && (line.ends_with("in this workspace:")
                || line.ends_with("in this working directory:"))
    }) {
        lines.next();
        while lines
            .peek()
            .is_some_and(|line| line.starts_with("- ") || line.trim().is_empty())
        {
            lines.next();
        }
    }
    lines
}

/// A session name taken from the message that opened it.
///
/// Both clients used to leave a summary in their transcripts and no longer do —
/// there is not one `"type":"summary"` line left across the local Claude
/// history — so the first thing the user asked for is the only description of a
/// session that exists anywhere. It is what `claude --resume` falls back to for
/// the same reason.
///
/// Attachment paths and a slash command are stripped: a session called
/// `/model` describes every session. Returns `None` when nothing legible is
/// left, which keeps the created-at name rather than inventing one.
///
/// A worker's first line ends in its ticket's reference, which is for the
/// agent: it is left out before the line is cut.
fn derived_title(text: &str) -> Option<String> {
    let body = without_attachment_header(text)
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("@") && !line.starts_with('/'))?;
    let body = without_ticket_ref(body);
    // Count characters, not bytes: the limit is about how wide the sidebar row
    // reads, and CJK is where a byte limit would cut a name to a third.
    let mut title: String = body.chars().take(60).collect();
    if body.chars().count() > 60 {
        title.push('…');
    }
    Some(title).filter(|value| !value.is_empty())
}

/// How a ticket's reference starts where a message writes it (`scheduler.rs`).
const TICKET_REF: &str = "[ticket:";
/// The length of the ID in it, written with hyphens.
const TICKET_ID: usize = 36;

/// `line` without the ticket reference that ends it. Only a whole one with a
/// real ID counts: any other brackets are the person's own words.
fn without_ticket_ref(line: &str) -> &str {
    let Some((name, reference)) = line.rsplit_once(TICKET_REF) else {
        return line;
    };
    let whole = reference
        .strip_suffix(']')
        .is_some_and(|id| id.len() == TICKET_ID && Uuid::parse_str(id).is_ok());
    let name = name.trim_end();
    if whole && !name.is_empty() {
        name
    } else {
        line
    }
}

/// A session's stored title as it is shown. Titles were once derived with the
/// ticket's reference still in them, whole or cut off by the length limit; the
/// database keeps those, and every read leaves the reference out. A name typed
/// by hand (`source`) is shown as typed.
pub(super) fn shown_title(title: String, source: &str) -> String {
    if source == "manual" {
        return title;
    }
    let name = without_ticket_ref(&title);
    if name.len() < title.len() {
        return name.to_owned();
    }
    // The cut can fall anywhere in the reference, even right after its
    // bracket. So little of it could be anyone's words, unless the line
    // starts as a worker's does and was cut.
    let cut = title
        .strip_suffix('…')
        .filter(|line| line.starts_with("Ticket ") && line.contains(": "))
        .and_then(|line| line.rsplit_once(" ["))
        .filter(|(_, rest)| {
            let reference = format!("[{rest}");
            match reference.strip_prefix(TICKET_REF) {
                Some(id) => {
                    id.len() <= TICKET_ID && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
                }
                None => TICKET_REF.starts_with(&reference),
            }
        });
    match cut {
        Some((name, _)) => name.trim_end().to_owned(),
        None => title,
    }
}

/// One line of what the user said, for a session list: the attachment header
/// Tendly writes above a message is dropped, whitespace is folded, and the
/// line is cut by characters so CJK keeps its share of the width.
pub fn preview_line(text: &str) -> Option<String> {
    let body = without_attachment_header(text)
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut line: String = body.chars().take(80).collect();
    if body.chars().count() > 80 {
        line.push('…');
    }
    Some(line).filter(|value| !value.is_empty())
}

pub struct StoredConversation {
    pub events: Vec<Value>,
    pub truncated: bool,
}
/// One page of a conversation, oldest first. `older` is the cursor for the
/// page before it: the first sequence this page holds, while any event is
/// older than that.
#[derive(Debug)]
pub struct ConversationPage {
    pub events: Vec<Value>,
    pub older: Option<u64>,
    /// Set for a conversation stored before history was kept in full, whose
    /// start was trimmed away.
    pub truncated: bool,
}
/// One message or call a search found, how often the words show in it, and
/// the words around the first of them.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub seq: u64,
    /// `message` or `tool`.
    pub kind: String,
    /// The message's or the call's id: the row it is shown in.
    pub id: String,
    /// How many times it shows the words, once its Markdown is laid out.
    pub count: usize,
    pub snippet: String,
}

/// A conversation where a search across all of them found the words: its
/// newest match, and how many messages match there.
#[derive(Debug, Clone)]
pub struct ConversationMatch {
    pub session_id: String,
    pub seq: u64,
    /// Who said it: `user` or `assistant`.
    pub role: String,
    pub snippet: String,
    pub matches: u64,
}

/// A query as a LIKE pattern that matches it as written, not as a pattern.
fn like_pattern(query: &str) -> String {
    let escaped: String = query
        .chars()
        .flat_map(|c| match c {
            '\\' | '%' | '_' => vec!['\\', c],
            c => vec![c],
        })
        .collect();
    format!("%{escaped}%")
}

/// A message as the page shows it (markdown-model.ts): without the marks around
/// code and emphasis, link targets, and what opens a line, so words are found
/// across `code` and **bold**, and an address nobody sees is not a match. Close
/// rather than exact: the page counts again what it shows when it gets there.
fn shown_text(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut fenced = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") && !trimmed[3..].contains('`') {
            fenced = !fenced;
        } else if fenced {
            shown.push_str(line);
        } else {
            let table = trimmed.starts_with('|');
            let body = trimmed
                .strip_prefix('>')
                .or_else(|| {
                    ["- ", "* ", "+ "]
                        .iter()
                        .find_map(|m| trimmed.strip_prefix(m))
                })
                .unwrap_or_else(|| match trimmed.trim_start_matches('#') {
                    rest if rest.starts_with(' ') => rest,
                    _ => trimmed,
                });
            push_inline(&mut shown, body, table);
        }
        shown.push('\n');
    }
    shown
}
/// One line's words without the marks around them.
fn push_inline(shown: &mut String, line: &str, table: bool) {
    /// What sits between `open` and the next `close`, if it is not empty, and what follows.
    fn between<'a>(rest: &'a str, open: &str, close: &str) -> Option<(&'a str, &'a str)> {
        let (inner, after) = rest.strip_prefix(open)?.split_once(close)?;
        (!inner.is_empty()).then_some((inner, after))
    }
    let mut rest = line;
    while let Some(next) = rest.chars().next() {
        let marked = match next {
            '`' => between(rest, "`", "`"),
            '*' => between(rest, "**", "**")
                .or_else(|| between(rest, "*", "*"))
                .filter(|(inner, _)| !inner.contains('*')),
            '[' | '!' => between(rest.strip_prefix('!').unwrap_or(rest), "[", "]").and_then(
                |(label, after)| {
                    let (target, after) = between(after, "(", ")")?;
                    (!target.contains(char::is_whitespace)).then_some((label, after))
                },
            ),
            _ => None,
        };
        if let Some((inner, after)) = marked {
            shown.push_str(inner);
            rest = after;
        } else {
            // Words do not run from one cell into the next.
            shown.push(if table && next == '|' { '\n' } else { next });
            rest = &rest[next.len_utf8()..];
        }
    }
}
/// What a call's card says it does, from its input, as the page words it
/// (toolLabel in chat-model.ts): it stays when the result replaces the input.
fn tool_label(input: &str) -> Option<String> {
    let input: Value = serde_json::from_str(input).ok()?;
    let text = |key: &str| {
        let text = input[key].as_str()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    let file = |path: String| {
        let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
        parts[parts.len().saturating_sub(2)..].join("/")
    };
    let path = text("file_path")
        .or_else(|| text("notebook_path"))
        .or_else(|| text("path"));
    let label = match (text("description").or_else(|| text("command")), path) {
        (Some(words), _) => words,
        (None, path) => match (text("pattern"), path) {
            (Some(pattern), Some(path)) => format!("{pattern} · {}", file(path)),
            (Some(pattern), None) => pattern,
            (None, Some(path)) => file(path),
            (None, None) => text("query").or_else(|| text("url"))?,
        },
    };
    Some(label.lines().next()?.chars().take(79).collect())
}

/// The match with a little on either side, on one line, cut on characters.
pub fn snippet_of(text: &str, query: &str) -> String {
    const AROUND: usize = 40;
    let chars: Vec<char> = text
        .chars()
        .map(|c| {
            if c == '\n' || c == '\r' || c == '\t' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let needle: Vec<char> = query.trim().chars().map(lower).collect();
    let at = (!needle.is_empty() && needle.len() <= chars.len())
        .then(|| {
            (0..=chars.len() - needle.len()).find(|&i| {
                needle
                    .iter()
                    .enumerate()
                    .all(|(k, n)| lower(chars[i + k]) == *n)
            })
        })
        .flatten()
        .unwrap_or(0);
    let start = at.saturating_sub(AROUND);
    let end = (at + needle.len() + AROUND).min(chars.len());
    let mut snippet: String = chars[start..end].iter().collect();
    snippet = snippet.trim().to_owned();
    if start > 0 {
        snippet.insert(0, '…');
    }
    if end < chars.len() {
        snippet.push('…');
    }
    snippet
}

/// How far back a finished message's deltas are looked for when where they
/// began is not known -- after a restart, mid-message.
const DELTA_REACH: u64 = 500;
pub enum MessageSubmission {
    New(Value),
    Duplicate,
    Conflict,
}

impl Store {
    /// Only the currently linked worker shares the ticket's setting. Old
    /// workers, reviewers and successor chats cannot write through to it.
    pub fn codex_fast(&self, id: SessionId) -> Result<bool> {
        self.connection.lock().expect("sqlite lock").query_row(
            "SELECT COALESCE((SELECT codex_fast FROM tickets WHERE session_id=?1 AND stage!='queued'),codex_fast)
             FROM sessions WHERE id=?1", [id.to_string()], |row| row.get(0))
    }

    /// Why the last turn ran as Standard though Fast was chosen for it, as its
    /// event says (`codex_speed`). Nothing once a later turn or another
    /// configuration has begun.
    pub fn codex_unsent(&self, id: SessionId) -> Result<Option<Value>> {
        let record: Option<Option<String>> = self
            .connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                "SELECT json_extract(anchors,'$.codex_speed.codex_speed') FROM conversation_meta WHERE session_id=?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        record
            .flatten()
            .map(|record| serde_json::from_str(&record).map_err(conversion_error))
            .transpose()
    }

    pub fn set_codex_fast(&self, id: SessionId, fast: bool) -> Result<()> {
        let mut conn = self.connection.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        if tx.execute(
            "UPDATE tickets SET codex_fast=?2 WHERE session_id=?1 AND stage!='queued'",
            params![id.to_string(), fast],
        )? == 0
        {
            tx.execute(
                "UPDATE sessions SET codex_fast=?2 WHERE id=?1",
                params![id.to_string(), fast],
            )?;
        }
        tx.commit()
    }

    pub fn set_interaction_mode(&self, id: SessionId, mode: InteractionMode) -> Result<bool> {
        Ok(self.connection.lock().expect("sqlite lock").execute(
            "UPDATE sessions SET interaction_mode=?1,updated_at=?2 WHERE id=?3 AND status IN ('stopped','failed') AND (provider!='terminal' OR ?1='pty')",
            params![if mode == InteractionMode::Structured {"structured"} else {"pty"}, Utc::now().to_rfc3339(), id.to_string()],
        )? == 1)
    }

    pub fn set_native_conversation_id(&self, id: SessionId, native_id: &str) -> Result<bool> {
        Ok(self.connection.lock().expect("sqlite lock").execute(
            "UPDATE sessions SET provider_session_id=?1 WHERE id=?2 AND interaction_mode='structured'",
            params![native_id,id.to_string()],
        )? == 1)
    }

    /// Change only the brain's native context. All ledger ownership, delivery
    /// cursors, references and message receipts stay on the same session.
    pub fn switch_brain_client(
        &self,
        id: SessionId,
        revision: u64,
        target: &EndpointProfile,
    ) -> Result<bool> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let session = tx.query_row(
            &format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE id=?1"),
            [id.to_string()],
            session_row,
        )?;
        let current = tx
            .query_row(
                &format!("SELECT {PROFILE_COLUMNS} FROM endpoint_profiles WHERE id=?1"),
                [target.id.to_string()],
                profile_row,
            )
            .optional()?;
        // The profile editor can run while the previous process shuts down.
        let encoded = serde_json::to_string(target).map_err(conversion_error)?;
        if !target.provider.is_agent()
            || !target.enabled_at(Utc::now())
            || session.endpoint_profile_id == Some(target.id)
            || current
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(conversion_error)?
                .as_ref()
                != Some(&encoded)
        {
            return Ok(false);
        }
        let changed = tx.execute(
            "UPDATE sessions SET codex_fast=0,provider=?1,endpoint_profile_id=?2,endpoint_snapshot=?3,
             environment=?4,provider_session_id=NULL,native_source_id=NULL,native_config_dir=NULL,
             resume_source_id=NULL,resume_configuration_revision=NULL,configuration_revision=configuration_revision+1,
             status='stopped',error=NULL,stop_reason=NULL,updated_at=?5
             WHERE id=?6 AND configuration_revision=?7 AND status IN ('stopped','failed')
             AND interaction_mode='structured' AND archived_at IS NULL
             AND EXISTS(SELECT 1 FROM session_roles WHERE session_id=?6 AND role='brain')
             AND NOT EXISTS(SELECT 1 FROM orchestration_objects WHERE ref='session:' || ?6 AND superseded_by IS NOT NULL)",
            params![target.provider.as_str(),target.id.to_string(),encoded,
                serde_json::to_string(&target.environment).map_err(conversion_error)?,
                Utc::now().to_rfc3339(),id.to_string(),revision],
        )?;
        if changed != 1 {
            return Ok(false);
        }
        // Older replies without a signature used the session's current provider.
        // Preserve existing signatures across repeated switches and handoffs.
        tx.execute(
            "UPDATE conversation_events SET event_json=json_set(event_json,'$.provider',?2),
             byte_count=length(CAST(json_set(event_json,'$.provider',?2) AS BLOB))
             WHERE session_id=?1 AND json_extract(event_json,'$.type')='message'
             AND json_extract(event_json,'$.role')='assistant' AND json_extract(event_json,'$.provider') IS NULL",
            params![id.to_string(),session.provider.as_str()],
        )?;
        // Only accepted, unsent rows cross this boundary. Never retry a
        // dispatching/uncertain message or rewrite its identity or payload.
        tx.execute(
            "UPDATE routed_messages SET revision=revision+1 WHERE requested_session_id=?1
             AND revision=?2 AND delivery IN ('queued','parked')",
            params![id.to_string(), revision],
        )?;
        append(
            &tx,
            id,
            json!({
                "type":"configuration","id":Uuid::new_v4(),"profile_name":format!("{} · {}",target.provider.label(),target.name),
                "from_provider":session.provider,"provider":target.provider,"configuration_revision":revision+1,
                "from_endpoint_profile_id":session.endpoint_profile_id,"endpoint_profile_id":target.id,
                "text":"The super agent switched in this chat. The new client receives recent messages and open work without earlier tool calls or permissions."
            }),
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// A confirmed provider-local switch starts a fresh native context. Never
    /// carry credentials/environment from the previous account to its successor.
    pub fn switch_session_configuration(
        &self,
        id: SessionId,
        profile_id: Option<Uuid>,
        model: Option<String>,
    ) -> Result<bool> {
        self.switch_session_configuration_with_effort(id, profile_id, model, None)
    }

    pub fn switch_session_configuration_with_effort(
        &self,
        id: SessionId,
        profile_id: Option<Uuid>,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<bool> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let session = tx.query_row(
            &format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE id=?1"),
            [id.to_string()],
            session_row,
        )?;
        if !matches!(
            session.status,
            SessionStatus::Stopped | SessionStatus::Failed
        ) || session.provider == ProviderKind::Terminal
        {
            return Ok(false);
        }
        let mut snapshot = profile_id
            .map(|pid| {
                tx.query_row(
                    &format!("SELECT {PROFILE_COLUMNS} FROM endpoint_profiles WHERE id=?1"),
                    [pid.to_string()],
                    profile_row,
                )
            })
            .transpose()?;
        if snapshot
            .as_ref()
            .is_some_and(|p| p.provider != session.provider)
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
        if model.is_some() || effort.is_some() {
            let p = snapshot.get_or_insert_with(|| EndpointProfile {
                id: Uuid::new_v4(),
                provider: session.provider,
                name: "Session configuration".into(),
                endpoint_url: None,
                model: None,
                permission_mode: "native".into(),
                secret_ref: None,
                proxy_url: None,
                effort: None,
                effort_default: false,
                model_aliases: Default::default(),
                models: Vec::new(),
                api: None,
                key_header: None,
                native_config: None,
                disabled: None,
                environment: Default::default(),
                created_at: Utc::now(),
            });
            if let Some(model) = model {
                p.model = Some(model);
            }
            if let Some(effort) = effort {
                p.effort = Some(effort);
            }
        }
        let environment = snapshot
            .as_ref()
            .map(|p| p.environment.clone())
            .unwrap_or_default();
        tendly_domain::validate_environment(&environment)
            .map_err(|_| rusqlite::Error::InvalidQuery)?;
        let encoded = snapshot
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(conversion_error)?;
        if profile_id != session.endpoint_profile_id {
            tx.execute(
                "UPDATE sessions SET codex_fast=0 WHERE id=?1",
                [id.to_string()],
            )?;
            tx.execute(
                "UPDATE tickets SET codex_fast=0 WHERE session_id=?1 AND stage!='queued'",
                [id.to_string()],
            )?;
        }
        tx.execute(&format!("UPDATE sessions SET endpoint_profile_id=?1,endpoint_snapshot=?2,environment=?3,provider_session_id=NULL,native_source_id=NULL,native_config_dir=NULL,resume_source_id=NULL,resume_configuration_revision=NULL,configuration_revision=configuration_revision+1,updated_at=?4,error=CASE WHEN {} THEN error ELSE NULL END WHERE id=?5", sessions::unbriefed()),
            params![profile_id.map(|v|v.to_string()),encoded,serde_json::to_string(&environment).map_err(conversion_error)?,Utc::now().to_rfc3339(),id.to_string()])?;
        append(
            &tx,
            id,
            json!({"type":"configuration","id":Uuid::new_v4().to_string(),"profile_name":snapshot.as_ref().map(|p|p.name.as_str()).unwrap_or("Isolated configuration"),"text":"A new native conversation will use this configuration. The conversation above goes to it with the next message."}),
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Point a stopped session at another checkout of its workspace's
    /// repository -- a worktree on another branch -- or back at the workspace
    /// itself with `None`. The next start is a different process in a different
    /// directory, so like an endpoint change it is a new native context: the
    /// revision is bumped, the native id cleared, and a boundary recorded.
    /// `base` is set only for an isolated task, whose worktree Tendly made for
    /// this session alone; any other move clears it.
    /// Returns false when the session is not stopped.
    pub fn set_session_checkout(
        &self,
        id: SessionId,
        path: Option<&str>,
        branch: Option<&str>,
        base: Option<&str>,
        label: &str,
    ) -> Result<bool> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let session = tx.query_row(
            &format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE id=?1"),
            [id.to_string()],
            session_row,
        )?;
        if !matches!(
            session.status,
            SessionStatus::Stopped | SessionStatus::Failed
        ) {
            return Ok(false);
        }
        tx.execute(
            &format!("UPDATE sessions SET checkout_path=?1,checkout_branch=?2,checkout_base=?3,provider_session_id=NULL,native_source_id=NULL,native_config_dir=NULL,resume_source_id=NULL,resume_configuration_revision=NULL,configuration_revision=configuration_revision+1,updated_at=?4,error=CASE WHEN {} THEN error ELSE NULL END WHERE id=?5", sessions::unbriefed()),
            params![path, branch, base, Utc::now().to_rfc3339(), id.to_string()],
        )?;
        append(
            &tx,
            id,
            json!({"type":"configuration","id":Uuid::new_v4().to_string(),"profile_name":label,"text":"The session now works in this checkout. A new native conversation starts there, and the conversation above goes to it with the next message."}),
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn conversation(&self, id: SessionId) -> Result<StoredConversation> {
        let conn = self.connection.lock().expect("sqlite lock");
        let (truncated, anchors) = conn
            .query_row(
                "SELECT truncated,anchors FROM conversation_meta WHERE session_id=?1",
                [id.to_string()],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .unwrap_or((false, "{}".into()));
        let mut statement = conn.prepare(
            "SELECT event_json FROM conversation_events WHERE session_id=?1 ORDER BY seq",
        )?;
        let mut events = statement
            .query_map([id.to_string()], |r| {
                serde_json::from_str::<Value>(&r.get::<_, String>(0)?).map_err(conversion_error)
            })?
            .collect::<Result<Vec<_>>>()?;
        let anchors: std::collections::BTreeMap<String, Value> =
            serde_json::from_str(&anchors).map_err(conversion_error)?;
        for (_, event) in anchors.into_iter().filter(|(key, _)| key != UNSENT) {
            if !events
                .iter()
                .any(|existing| existing["seq"] == event["seq"])
            {
                events.push(event);
            }
        }
        events.sort_by_key(|event| event["seq"].as_u64().unwrap_or(0));
        Ok(StoredConversation { events, truncated })
    }

    /// The latest `limit` events, or the `limit` before `before`, oldest first.
    /// The latest page also carries the events the current state is read
    /// from -- controls and pending approvals -- when they are older than it.
    pub fn conversation_page(
        &self,
        id: SessionId,
        before: Option<u64>,
        limit: usize,
    ) -> Result<ConversationPage> {
        let conn = self.connection.lock().expect("sqlite lock");
        let session = id.to_string();
        let (truncated, anchors) = conn
            .query_row(
                "SELECT truncated,anchors FROM conversation_meta WHERE session_id=?1",
                [&session],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .unwrap_or((false, "{}".into()));
        let mut events: Vec<Value> = {
            let mut stmt = conn.prepare(
                "SELECT event_json FROM conversation_events WHERE session_id=?1 AND seq<?2 ORDER BY seq DESC LIMIT ?3",
            )?;
            stmt.query_map(
                params![session, before.map_or(i64::MAX, |b| b as i64), limit as i64],
                |r| {
                    serde_json::from_str::<Value>(&r.get::<_, String>(0)?).map_err(conversion_error)
                },
            )?
            .collect::<Result<_>>()?
        };
        events.reverse();
        let first = events.first().and_then(|e| e["seq"].as_u64());
        let older = match first {
            Some(first) => conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM conversation_events WHERE session_id=?1 AND seq<?2)",
                    params![session, first as i64],
                    |r| r.get::<_, bool>(0),
                )?
                .then_some(first),
            None => None,
        };
        if before.is_none() {
            let anchors: std::collections::BTreeMap<String, Value> =
                serde_json::from_str(&anchors).map_err(conversion_error)?;
            let start = first.unwrap_or(u64::MAX);
            let mut carried: Vec<Value> = anchors
                .into_iter()
                .filter(|(key, _)| key != UNSENT)
                .map(|(_, event)| event)
                .filter(|event| event["seq"].as_u64().is_some_and(|seq| seq < start))
                .collect();
            carried.sort_by_key(|event| event["seq"].as_u64().unwrap_or(0));
            carried.dedup_by_key(|event| event["seq"].as_u64());
            carried.extend(events);
            events = carried;
        }
        Ok(ConversationPage {
            events,
            older,
            truncated,
        })
    }
    /// Where `query` appears in the whole history, newest first, one hit per
    /// message or call with how often it shows there, at most `limit`: what was
    /// said, and with `tools` the calls made and what they answered. The query
    /// is matched as written, not as a pattern, without regard to case, against
    /// what the page shows: a message without its Markdown marks, a call's
    /// latest text rather than the input that text replaced.
    ///
    /// The rows are read a batch at a time and matched between batches, so a
    /// long history never keeps the connection from everyone else.
    pub fn search_conversation(
        &self,
        id: SessionId,
        query: &str,
        tools: bool,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let mut hits = self.search_messages(id, query, &needle, limit)?;
        if tools {
            hits.extend(self.search_tools(id, query, &needle)?);
            hits.sort_by_key(|hit| std::cmp::Reverse(hit.seq));
            hits.truncate(limit);
        }
        Ok(hits)
    }
    fn search_messages(
        &self,
        id: SessionId,
        query: &str,
        needle: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        const BATCH: usize = 500;
        let mut hits = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut before = i64::MAX;
        loop {
            let rows: Vec<(i64, String, Option<String>)> = {
                let conn = self.connection.lock().expect("sqlite lock");
                let mut stmt = conn.prepare_cached(
                    "SELECT t.seq,t.text,json_extract(e.event_json,'$.id') FROM conversation_text t \
                     JOIN conversation_events e ON e.session_id=t.session_id AND e.seq=t.seq \
                     WHERE t.session_id=?1 AND t.seq<?2 ORDER BY t.seq DESC LIMIT ?3",
                )?;
                stmt.query_map(params![id.to_string(), before, BATCH as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<Result<_>>()?
            };
            let last = rows.len() < BATCH;
            for (seq, text, owner) in rows {
                before = seq;
                // A message said again under its id shows only what it said last.
                let Some(owner) = owner.filter(|owner| seen.insert(owner.clone())) else {
                    continue;
                };
                let shown = shown_text(&text);
                let count = shown.to_lowercase().matches(needle).count();
                if count == 0 {
                    continue;
                }
                hits.push(SearchHit {
                    seq: seq as u64,
                    kind: "message".into(),
                    id: owner,
                    count,
                    snippet: snippet_of(&shown, query),
                });
                if hits.len() >= limit {
                    return Ok(hits);
                }
            }
            if last {
                return Ok(hits);
            }
        }
    }
    /// The calls whose card shows the words. Each is placed at its first
    /// event, where its card is.
    fn search_tools(&self, id: SessionId, query: &str, needle: &str) -> Result<Vec<SearchHit>> {
        const BATCH: u64 = 1000;
        #[derive(Default)]
        struct Card {
            seq: u64,
            named: usize,
            labelled: Option<usize>,
            activity: usize,
            text: usize,
            snippet: Option<String>,
        }
        #[derive(serde::Deserialize)]
        struct Event<'a> {
            #[serde(borrow)]
            id: std::borrow::Cow<'a, str>,
            #[serde(borrow, default)]
            name: std::borrow::Cow<'a, str>,
            #[serde(borrow, default)]
            status: std::borrow::Cow<'a, str>,
            #[serde(borrow, default)]
            text: Option<std::borrow::Cow<'a, str>>,
            #[serde(borrow, default)]
            activity: Option<std::borrow::Cow<'a, str>>,
        }
        let count = |text: &str| text.to_lowercase().matches(needle).count();
        let mut cards: std::collections::HashMap<String, Card> = std::collections::HashMap::new();
        let mut after = 0;
        loop {
            // By place, not by row count: finding the calls reads every row between.
            let (rows, end): (Vec<(u64, String)>, Option<u64>) = {
                let conn = self.connection.lock().expect("sqlite lock");
                let mut stmt = conn.prepare_cached(
                    "SELECT seq,event_json FROM conversation_events \
                     WHERE session_id=?1 AND seq>?2 AND seq<=?3 \
                     AND instr(event_json,'\"type\":\"tool\"')>0 ORDER BY seq",
                )?;
                let rows = stmt
                    .query_map(
                        params![id.to_string(), after as i64, (after + BATCH) as i64],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?
                    .collect::<Result<_>>()?;
                let end = conn
                    .prepare_cached("SELECT max(seq) FROM conversation_events WHERE session_id=?1")?
                    .query_row([id.to_string()], |r| r.get(0))?;
                (rows, end)
            };
            for (seq, json) in rows {
                // A message quoting such JSON is not a call: it has no name.
                let Ok(event) = serde_json::from_str::<Event>(&json) else {
                    continue;
                };
                if event.name.is_empty() {
                    continue;
                }
                let card = match cards.get_mut(event.id.as_ref()) {
                    Some(card) => card,
                    None => cards.entry(event.id.to_string()).or_insert(Card {
                        seq,
                        ..Card::default()
                    }),
                };
                let mut found = |text: &str| {
                    let count = count(text);
                    if count > 0 {
                        card.snippet = Some(snippet_of(text, query));
                    }
                    count
                };
                card.named = found(&event.name);
                if let Some(activity) = &event.activity {
                    card.activity += found(activity);
                }
                if let Some(text) = &event.text {
                    card.text = found(text);
                    if card.labelled.is_none() && event.status == "running" {
                        card.labelled = tool_label(text).map(|label| found(&label));
                    }
                }
            }
            after += BATCH;
            if end.is_none_or(|end| after >= end) {
                break;
            }
        }
        Ok(cards
            .into_iter()
            .filter_map(|(id, card)| {
                let count =
                    card.named + card.labelled.unwrap_or_default() + card.activity + card.text;
                (count > 0).then(|| SearchHit {
                    seq: card.seq,
                    kind: "tool".into(),
                    id,
                    count,
                    snippet: card.snippet.unwrap_or_default(),
                })
            })
            .collect())
    }
    /// Every conversation that holds the words, in what the person and the
    /// agents said (not tool output), most recently active first, at most
    /// `limit`. Archived sessions are left out, as their lists leave them out.
    /// Matched as written, without regard to case for Latin letters.
    pub fn search_conversations(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<ConversationMatch>> {
        let query = query.trim();
        if query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.connection.lock().expect("sqlite lock");
        let mut stmt = conn.prepare(
            "SELECT t.session_id, max(t.seq), count(*) FROM conversation_text t \
             JOIN sessions s ON s.id = t.session_id \
             WHERE s.archived_at IS NULL AND t.text LIKE ?1 ESCAPE '\\' \
             GROUP BY t.session_id ORDER BY max(s.updated_at) DESC LIMIT ?2",
        )?;
        let found = stmt
            .query_map(params![like_pattern(query), limit as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, u64>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>>>()?;
        let mut matches = Vec::with_capacity(found.len());
        for (session_id, seq, count) in found {
            let (role, text): (String, String) = conn.query_row(
                "SELECT role, text FROM conversation_text WHERE session_id=?1 AND seq=?2",
                params![session_id, seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            matches.push(ConversationMatch {
                session_id,
                seq,
                role,
                snippet: snippet_of(&text, query),
                matches: count,
            });
        }
        Ok(matches)
    }
    /// The events after `after`, or `None` when there are more than `limit` --
    /// a view that far behind is better sent the latest page -- or when
    /// `after` is past the last event, which no view of this one can hold.
    pub fn conversation_after(
        &self,
        id: SessionId,
        after: u64,
        limit: usize,
    ) -> Result<Option<Vec<Value>>> {
        let conn = self.connection.lock().expect("sqlite lock");
        let next: u64 = conn
            .query_row(
                "SELECT next_seq FROM conversation_meta WHERE session_id=?1",
                [id.to_string()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(1);
        if after >= next {
            return Ok(None);
        }
        let mut stmt = conn.prepare(
            "SELECT event_json FROM conversation_events WHERE session_id=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
        )?;
        let events: Vec<Value> = stmt
            .query_map(
                params![id.to_string(), after as i64, limit as i64 + 1],
                |r| {
                    serde_json::from_str::<Value>(&r.get::<_, String>(0)?).map_err(conversion_error)
                },
            )?
            .collect::<Result<_>>()?;
        Ok((events.len() <= limit).then_some(events))
    }

    /// The tokens a session's turns cost, summed from the `usage` events the
    /// clients themselves reported (`{"type":"usage","turn":{input,output,cached}}`).
    /// A session that reported none has no entry, so a caller can tell "spent
    /// nothing yet" from "was never measured". Nothing is estimated.
    pub fn session_token_usage(
        &self,
        sessions: &[SessionId],
    ) -> Result<std::collections::HashMap<SessionId, SessionTokens>> {
        Ok(self
            .session_usage(sessions, None)?
            .into_iter()
            .map(|(id, usage)| (id, usage.total))
            .collect())
    }

    /// Sum all reports and the requested window in one pass per worker.
    /// A session with no turn report has no entry.
    pub fn session_usage(
        &self,
        sessions: &[SessionId],
        since: Option<DateTime<Utc>>,
    ) -> Result<std::collections::HashMap<SessionId, SessionUsage>> {
        let conn = self.connection.lock().expect("sqlite lock");
        let mut statement = conn.prepare(
            "SELECT COUNT(*), COALESCE(SUM(input),0), COALESCE(SUM(output),0), COALESCE(SUM(cached),0),
                    COUNT(*) FILTER (WHERE at >= cutoff),
                    COALESCE(SUM(input) FILTER (WHERE at >= cutoff),0),
                    COALESCE(SUM(output) FILTER (WHERE at >= cutoff),0),
                    COALESCE(SUM(cached) FILTER (WHERE at >= cutoff),0),
                    COUNT(*) FILTER (WHERE cutoff IS NOT NULL AND at IS NULL)
             FROM (SELECT json_extract(event_json,'$.turn.input') AS input,
                          json_extract(event_json,'$.turn.output') AS output,
                          json_extract(event_json,'$.turn.cached') AS cached,
                          CASE WHEN ?2 IS NOT NULL THEN julianday(json_extract(event_json,'$.at')) END AS at,
                          julianday(?2) AS cutoff
                   FROM conversation_events
                   WHERE session_id=?1
                     AND json_extract(event_json,'$.type')='usage'
                     AND json_type(event_json,'$.turn')='object')",
        )?;
        let since = since.map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        let mut totals = std::collections::HashMap::new();
        for session in sessions {
            let usage = statement.query_row(params![session.to_string(), since], |row| {
                let count = |col| Ok::<_, rusqlite::Error>(row.get::<_, i64>(col)?.max(0) as u64);
                let tokens = |col| {
                    Ok::<_, rusqlite::Error>(SessionTokens {
                        reports: count(col)?,
                        input: count(col + 1)?,
                        output: count(col + 2)?,
                        cached: count(col + 3)?,
                    })
                };
                Ok(SessionUsage {
                    total: tokens(0)?,
                    since: tokens(4)?,
                    undated: count(8)?,
                })
            })?;
            if usage.total.reports > 0 {
                totals.insert(*session, usage);
            }
        }
        Ok(totals)
    }

    /// What was said before the latest fresh native context, written out for
    /// the first message sent into it, or `None` once that context has been
    /// spoken to, when it never began, or when nothing was said before it.
    ///
    /// An endpoint or checkout change starts the client over with nothing, and
    /// the two clients' native histories cannot be moved between homes and
    /// endpoints. The words can: they go ahead of the next message, in front of
    /// the client only -- the stored message, and so the view, stays as typed.
    /// Tool calls are left out, and a `/clear` ends what is carried. The most
    /// recent messages within `budget` bytes are kept.
    /// Whether a session's conversation names `needle` anywhere: in a message,
    /// a tool call or its result. A file it names is one its agent pointed the
    /// person at, which is what lets the person read it from there.
    pub fn conversation_mentions(&self, id: SessionId, needle: &str) -> Result<bool> {
        if needle.is_empty() {
            return Ok(false);
        }
        // Stored as JSON: a Windows path's backslashes are doubled there.
        let escaped = serde_json::to_string(needle).map_err(conversion_error)?;
        let escaped = &escaped[1..escaped.len() - 1];
        let conn = self.connection.lock().expect("sqlite lock");
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversation_events WHERE session_id=?1 \
             AND (instr(event_json, ?2) > 0 OR instr(event_json, ?3) > 0))",
            params![id.to_string(), needle, escaped],
            |r| r.get(0),
        )
    }
    pub fn carried_transcript(&self, id: SessionId, budget: usize) -> Result<Option<String>> {
        let conn = self.connection.lock().expect("sqlite lock");
        let session = id.to_string();
        // Asked before every message. `append` keeps the latest configuration
        // event among the anchors, so its place is read from there: looking
        // for it among the events reads the whole history, which on a long
        // conversation held the store for hundreds of milliseconds a message.
        let Some(boundary) = conn
            .query_row(
                "SELECT json_extract(anchors,'$.configuration.seq') FROM conversation_meta WHERE session_id=?1",
                [&session],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten()
        else {
            return Ok(None);
        };
        let spoken: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversation_events WHERE session_id=?1 AND seq>?2 AND json_extract(event_json,'$.type') IN ('message','cleared') AND coalesce(json_extract(event_json,'$.role'),'user')='user')",
            params![session, boundary],
            |r| r.get(0),
        )?;
        if spoken {
            return Ok(None);
        }
        let mut stmt = conn.prepare(
            "SELECT event_json FROM conversation_events WHERE session_id=?1 AND seq<?2 \
             AND json_extract(event_json,'$.type') IN ('message','configuration','cleared') ORDER BY seq",
        )?;
        let events = stmt
            .query_map(params![session, boundary], |r| {
                serde_json::from_str::<Value>(&r.get::<_, String>(0)?).map_err(conversion_error)
            })?
            .collect::<Result<Vec<_>>>()?;
        // Streamed pieces add up to a message and the finished one replaces
        // them, as the view reads them. A fresh context may reuse message IDs.
        let mut said: Vec<(bool, String)> = Vec::new();
        let mut index = std::collections::HashMap::<String, usize>::new();
        for event in &events {
            match event["type"].as_str() {
                Some("cleared") => {
                    said.clear();
                    index.clear();
                }
                Some("configuration") => index.clear(),
                _ => {
                    let (Some(owner), Some(text)) = (event["id"].as_str(), event["text"].as_str())
                    else {
                        continue;
                    };
                    let user = event["role"].as_str() == Some("user");
                    let delta = event["delta"].as_bool() == Some(true);
                    match index.get(owner) {
                        Some(&at) if said[at].0 == user => {
                            if delta {
                                said[at].1.push_str(text);
                            } else {
                                said[at].1 = text.to_owned();
                            }
                        }
                        _ => {
                            index.insert(owner.to_owned(), said.len());
                            said.push((user, text.to_owned()));
                        }
                    }
                }
            }
        }
        let blocks: Vec<String> = said
            .iter()
            .filter(|(_, text)| !text.trim().is_empty())
            .map(|(user, text)| {
                format!(
                    "{}:\n{}",
                    if *user { "User" } else { "Assistant" },
                    text.trim()
                )
            })
            .collect();
        if blocks.is_empty() {
            return Ok(None);
        }
        let mut kept = Vec::new();
        let mut used = 0;
        for block in blocks.iter().rev() {
            if used + block.len() + 2 > budget {
                break;
            }
            used += block.len() + 2;
            kept.push(block.as_str());
        }
        kept.reverse();
        if kept.is_empty() {
            return Ok(None);
        }
        let omitted = if kept.len() < blocks.len() {
            "Earlier messages did not fit and are left out.\n\n"
        } else {
            ""
        };
        Ok(Some(format!(
            "[The conversation so far in this session, carried as text from before it moved to a new endpoint, checkout or client. Earlier tool calls, native sessions and permission decisions are not included. Take it as context; do not redo what is already done.]\n\n{omitted}{}\n\n[End of the earlier conversation. The new message follows.]\n\n",
            kept.join("\n\n")
        )))
    }

    /// Persist a cross-client handoff so reloads cannot lose the context.
    pub fn carry_conversation(&self, source: SessionId, target: SessionId) -> Result<()> {
        let mut conn = self.connection.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        let events = {
            let mut stmt = tx.prepare("SELECT event_json FROM conversation_events WHERE session_id=?1 AND json_extract(event_json,'$.type') IN ('message','configuration','cleared') ORDER BY seq")?;
            stmt.query_map([source.to_string()], |r| {
                serde_json::from_str::<Value>(&r.get::<_, String>(0)?).map_err(conversion_error)
            })?
            .collect::<Result<Vec<_>>>()?
        };
        // The boundary names where the conversation came from, as every other
        // boundary names its configuration; a view reads it as one of them.
        let (origin, provider): (String, Option<String>) = tx
            .query_row(
                "SELECT title,provider,title_source FROM sessions WHERE id=?1",
                [source.to_string()],
                |r| {
                    let title = shown_title(r.get(0)?, &r.get::<_, String>(2)?);
                    Ok((title, r.get(1)?))
                },
            )
            .optional()?
            .unwrap_or_else(|| ("Another client".to_owned(), None));
        for mut event in events {
            // A reply carried over is still the other client's, and says so.
            if event["type"] == "message"
                && event["role"] == "assistant"
                && event.get("provider").is_none()
                && let (Some(provider), Some(fields)) = (&provider, event.as_object_mut())
            {
                fields.insert("provider".to_owned(), Value::String(provider.clone()));
            }
            append(&tx, target, event)?;
        }
        append(
            &tx,
            target,
            json!({"type":"configuration","id":Uuid::new_v4().to_string(),"profile_name":origin,"text":"Conversation carried from another client. The next message includes the earlier conversation."}),
        )?;
        tx.commit()
    }

    pub fn append_conversation_event(&self, id: SessionId, event: Value) -> Result<Value> {
        let mut conn = self.connection.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        let event = append(&tx, id, event)?;
        // A finished message keeps its place but not its pieces (`compact_deltas`).
        if event["type"] == "message"
            && let (Some(message), Some(seq)) = (event["id"].as_str(), event["seq"].as_u64())
        {
            let key = (id.to_string(), message.to_owned());
            let mut streaming = self.streaming.lock().expect("streaming lock");
            if event.get("delta") == Some(&Value::Bool(true)) {
                if streaming.len() >= 4096 && !streaming.contains_key(&key) {
                    streaming.clear();
                }
                streaming.entry(key).or_insert(seq);
            } else {
                // Unknown after a restart: only the latest rows are searched.
                let from = streaming
                    .remove(&key)
                    .unwrap_or(seq.saturating_sub(DELTA_REACH));
                drop(streaming);
                compact_deltas(&tx, id, message, from, seq)?;
            }
        }
        tx.commit()?;
        Ok(event)
    }

    pub fn chat_submission(
        &self,
        id: SessionId,
        message_id: &str,
        content: &str,
    ) -> Result<Option<bool>> {
        let conn = self.connection.lock().expect("sqlite lock");
        let receipts = receipts(&conn, id, message_id)?;
        Ok(known_as(&receipts, content))
    }

    /// Whether the session has a message under this ID, whatever its text.
    pub fn chat_submitted(&self, id: SessionId, message_id: &str) -> Result<bool> {
        let conn = self.connection.lock().expect("sqlite lock");
        let receipts = receipts(&conn, id, message_id)?;
        Ok(receipts.iter().any(|hash| !hash.is_empty()))
    }

    /// Give up an ID the session has no message under: no text has an empty
    /// hash, so a request that comes with it later is refused as a conflict.
    pub fn void_chat_submission(&self, id: SessionId, message_id: &str) -> Result<()> {
        let conn = self.connection.lock().expect("sqlite lock");
        if receipts(&conn, id, message_id)?.is_empty() {
            conn.execute(
                "INSERT INTO conversation_submissions(session_id,message_id,content_hash) VALUES (?1,?2,'')",
                params![id.to_string(), receipt_key(message_id)],
            )?;
        }
        Ok(())
    }

    /// Persist the accepted message and idempotency receipt atomically, before
    /// dispatch. An unknown transport outcome is never automatically replayed.
    pub fn submit_chat_message(
        &self,
        id: SessionId,
        message_id: &str,
        content: &str,
    ) -> Result<MessageSubmission> {
        self.submit_chat_message_as(id, message_id, content, false)
    }
    /// `steered` marks a message written into a turn already running, so the
    /// transcript can say it was read mid-turn rather than as a turn of its own.
    pub fn submit_chat_message_as(
        &self,
        id: SessionId,
        message_id: &str,
        content: &str,
        steered: bool,
    ) -> Result<MessageSubmission> {
        self.submit_message(id, message_id, content, steered, None)
    }

    pub fn submit_routed_message(
        &self,
        id: SessionId,
        message_id: &str,
        content: &str,
        steered: bool,
        reference: &tendly_domain::Ref,
    ) -> Result<MessageSubmission> {
        self.submit_message(id, message_id, content, steered, Some(reference))
    }

    pub fn submit_chat_message_from(
        &self,
        id: SessionId,
        message_id: &str,
        content: &str,
        steered: bool,
        source: &tendly_domain::Ref,
    ) -> Result<MessageSubmission> {
        self.submit_message(id, message_id, content, steered, Some(source))
    }

    fn submit_message(
        &self,
        id: SessionId,
        message_id: &str,
        content: &str,
        steered: bool,
        reference: Option<&tendly_domain::Ref>,
    ) -> Result<MessageSubmission> {
        let mut conn = self.connection.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        if let Some(same) = known_as(&receipts(&tx, id, message_id)?, content) {
            return Ok(if same {
                MessageSubmission::Duplicate
            } else {
                MessageSubmission::Conflict
            });
        }
        tx.execute("INSERT INTO conversation_submissions(session_id,message_id,content_hash) VALUES (?1,?2,?3)",params![id.to_string(),receipt_key(message_id),content_hash(content)])?;
        let mut message = json!({
            "type":"message","id":message_id,"role":"user","text":content,"delta":false,
            "recorded_at": Utc::now(),
        });
        if steered {
            message["steered"] = json!(true);
        }
        if let Some(reference) =
            reference.filter(|reference| reference.kind == tendly_domain::RefKind::Message)
        {
            let event = crate::orchestration_refs::event_for(&tx, reference)?
                .ok_or(rusqlite::Error::InvalidQuery)?;
            let key = reference.to_string();
            if tx.execute(
                "UPDATE routed_messages SET delivery='dispatching',session_id=?2 WHERE ref=?1 AND delivery IN ('queued','parked')",
                params![key, id.to_string()],
            )? != 1 {
                return Ok(MessageSubmission::Duplicate);
            }
            message["ref"] = json!(reference);
            message["refs"] = json!(event.refs);
            if let Some(mentions) = event.payload.get("mentions") {
                message["mentions"] = mentions.clone();
            }
        } else if let Some(source) = reference {
            use tendly_domain::{Ref, RefEnvelope, RefKind};
            let session = Ref::uuid(RefKind::Session, id);
            let target = crate::orchestration_refs::origin(&tx, &session, RefKind::Ticket)?
                .unwrap_or_else(|| session.clone());
            let id = Uuid::parse_str(message_id).map_err(conversion_error)?;
            let reference = Ref::uuid(RefKind::Message, id);
            if crate::orchestration_refs::event_for(&tx, &reference)?.is_some() {
                return Ok(MessageSubmission::Conflict);
            }
            let refs = RefEnvelope {
                target_ref: target,
                source_ref: source.clone(),
                caused_by: None,
                supersedes: None,
            };
            crate::orchestration_refs::record_object(
                &tx,
                &reference,
                &session,
                "Message",
                "submitted",
            )?;
            crate::orchestration_refs::record_event(
                &tx,
                "message",
                &reference,
                refs.clone(),
                json!({
                    "session_ref": session, "mode": if steered { "steer" } else { "queue" },
                }),
            )?;
            message["ref"] = json!(reference);
            message["refs"] = json!(refs);
        }
        let event = append(&tx, id, message)?;
        tx.commit()?;
        Ok(MessageSubmission::New(event))
    }
}

/// What a message's receipt is kept under: a UUID is the same message however
/// the request spelled it.
fn receipt_key(message_id: &str) -> String {
    Uuid::parse_str(message_id).map_or_else(|_| message_id.to_owned(), |id| id.to_string())
}

/// The content hashes a session has under a message ID. Usually one; a row
/// from before `receipt_key` has its request's own spelling, and is found by
/// what is left of it without the punctuation. That reads the session's keys
/// from the primary key's index, and no other table.
fn receipts(conn: &Connection, id: SessionId, message_id: &str) -> Result<Vec<String>> {
    let bare = Uuid::parse_str(message_id).map(|id| id.simple().to_string());
    conn.prepare_cached(
        "SELECT content_hash FROM conversation_submissions WHERE session_id=?1 AND (message_id=?2 \
         OR replace(replace(replace(replace(lower(message_id),'urn:uuid:',''),'{',''),'}',''),'-','')=?3)",
    )?
    .query_map(
        params![id.to_string(), receipt_key(message_id), bare.ok()],
        |row| row.get(0),
    )?
    .collect()
}

/// Whether the message those receipts are of has this text; nothing without any.
fn known_as(receipts: &[String], content: &str) -> Option<bool> {
    let hash = content_hash(content);
    (!receipts.is_empty()).then(|| receipts.contains(&hash))
}

/// The anchor of a turn that was not sent as Fast, though that was chosen
/// ([`Store::codex_unsent`]). For that alone: a view shows the event itself.
const UNSENT: &str = "codex_speed";

pub(super) fn append(
    tx: &rusqlite::Transaction<'_>,
    id: SessionId,
    mut event: Value,
) -> Result<Value> {
    if !event.is_object() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    tx.execute(
        "INSERT OR IGNORE INTO conversation_meta(session_id) VALUES (?1)",
        [id.to_string()],
    )?;
    let seq: u64 = tx.query_row(
        "SELECT next_seq FROM conversation_meta WHERE session_id=?1",
        [id.to_string()],
        |r| r.get(0),
    )?;
    event["seq"] = json!(seq);
    // A turn's cost is dated when it is stored, so it can be summed by day.
    if event["type"] == "usage" && event["turn"].is_object() && event.get("at").is_none() {
        event["at"] = json!(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    }
    let encoded = serde_json::to_string(&event).map_err(conversion_error)?;
    if encoded.len() > 256 * 1024 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    tx.execute("INSERT INTO conversation_events(session_id,seq,event_json,byte_count) VALUES (?1,?2,?3,?4)",params![id.to_string(),seq,encoded,encoded.len()])?;
    tx.execute(
        "UPDATE conversation_meta SET next_seq=?1 WHERE session_id=?2",
        params![seq + 1, id.to_string()],
    )?;
    // A finished message is also kept as text, for searching conversations.
    if event["type"] == "message"
        && event["delta"].as_bool() != Some(true)
        && let Some(text) = event["text"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
    {
        tx.execute(
            "INSERT OR REPLACE INTO conversation_text(session_id,seq,role,text) VALUES (?1,?2,?3,?4)",
            params![
                id.to_string(),
                seq,
                event["role"].as_str().unwrap_or("user"),
                text
            ],
        )?;
    }
    // The display window may rotate while a tool waits for input. Keep a
    // separate bounded set of exact native approval cards and current controls.
    let kind = event["type"].as_str().unwrap_or("");
    // The first thing asked names the session. Only a title this code wrote
    // itself is replaced, so a rename stays put, and only the first message
    // counts, so the name does not follow the conversation around.
    // Every message the user sends is the session's latest word, for lists.
    if kind == "message"
        && event["role"].as_str() == Some("user")
        && let Some(text) = event["text"].as_str()
    {
        let raw: String = text.chars().take(400).collect();
        tx.execute(
            "UPDATE sessions SET preview=?1 WHERE id=?2",
            params![raw, id.to_string()],
        )?;
    }
    if kind == "message"
        && event["role"].as_str() == Some("user")
        && let Some(title) = event["text"].as_str().and_then(derived_title)
    {
        tx.execute(
            "UPDATE sessions SET title=?1,title_source='derived' WHERE id=?2 AND title_source='auto'
             AND NOT EXISTS (SELECT 1 FROM session_roles WHERE session_id=?2 AND role='brain')",
            params![title, id.to_string()],
        )?;
    }
    if matches!(
        kind,
        "ready"
            | "turn"
            | "exit"
            | "configuration"
            | "usage"
            | "settings"
            | "approval"
            | "approval_resolved"
    ) || event["codex_speed"].is_object()
    {
        let encoded_anchors: String = tx.query_row(
            "SELECT anchors FROM conversation_meta WHERE session_id=?1",
            [id.to_string()],
            |r| r.get(0),
        )?;
        let mut anchors: std::collections::BTreeMap<String, Value> =
            serde_json::from_str(&encoded_anchors).map_err(conversion_error)?;
        if kind == "configuration" {
            anchors.clear();
        }
        if kind == "turn" && event["status"] == "running" {
            anchors.remove(UNSENT);
        }
        if kind == "exit" {
            anchors.retain(|key, _| !key.starts_with("approval:"));
        }
        if kind == "approval_resolved" {
            if let Some(request_id) = event["id"].as_str() {
                anchors.remove(&format!("approval:{request_id}"));
            }
        } else if kind == "approval" {
            let request_id = event["id"].as_str().ok_or(rusqlite::Error::InvalidQuery)?;
            anchors.insert(format!("approval:{request_id}"), event.clone());
            if anchors
                .keys()
                .filter(|key| key.starts_with("approval:"))
                .count()
                > 32
            {
                return Err(rusqlite::Error::InvalidQuery);
            }
        } else if kind == "settings" {
            // The model and permission chips are built from these, and a
            // long session trims them away like any other event. The list of
            // models and the current choice can arrive separately, so the
            // last of each is kept, as pruneChatEvents does in the browser.
            let lists_models = event["models"]
                .as_array()
                .is_some_and(|models| !models.is_empty());
            let key = if lists_models {
                "settings:models"
            } else {
                "settings"
            };
            anchors.insert(key.into(), event.clone());
        } else if kind == "error" {
            anchors.insert(UNSENT.into(), event.clone());
        } else {
            anchors.insert(kind.into(), event.clone());
        }
        tx.execute(
            "UPDATE conversation_meta SET anchors=?1 WHERE session_id=?2",
            params![
                serde_json::to_string(&anchors).map_err(conversion_error)?,
                id.to_string()
            ],
        )?;
    }
    Ok(event)
}

/// The deltas a message streamed, once the message is whole: the first stays,
/// emptied, so the message keeps the place it began in among the tool calls
/// made while it streamed; the rest are deleted, since the final message
/// carries the text. Nine in ten stored events were deltas.
fn compact_deltas(
    tx: &rusqlite::Transaction<'_>,
    id: SessionId,
    message: &str,
    from: u64,
    before: u64,
) -> Result<()> {
    let session = id.to_string();
    let rows: Vec<(u64, String)> = {
        let mut stmt = tx.prepare(
            "SELECT seq,event_json FROM conversation_events WHERE session_id=?1 AND seq>=?2 AND seq<?3 \
             AND json_extract(event_json,'$.type')='message' AND json_extract(event_json,'$.delta')=1 \
             AND json_extract(event_json,'$.id')=?4 ORDER BY seq",
        )?;
        stmt.query_map(params![session, from, before, message], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<Result<_>>()?
    };
    let Some(((first, json), rest)) = rows.split_first() else {
        return Ok(());
    };
    let mut place: Value = serde_json::from_str(json).map_err(conversion_error)?;
    place["text"] = json!("");
    let encoded = serde_json::to_string(&place).map_err(conversion_error)?;
    tx.execute(
        "UPDATE conversation_events SET event_json=?1,byte_count=?2 WHERE session_id=?3 AND seq=?4",
        params![encoded, encoded.len(), session, first],
    )?;
    if let Some((last, _)) = rest.last() {
        let mut stmt = tx.prepare(
            "DELETE FROM conversation_events WHERE session_id=?1 AND seq>?2 AND seq<=?3 \
             AND json_extract(event_json,'$.type')='message' AND json_extract(event_json,'$.delta')=1 \
             AND json_extract(event_json,'$.id')=?4",
        )?;
        stmt.execute(params![session, first, last, message])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_preview_is_what_was_said_without_the_attachment_header() {
        assert_eq!(
            preview_line(
                "Attached files in this workspace:\n- a.png\n- b.png\n\n  look at\n these "
            )
            .as_deref(),
            Some("look at these")
        );
        assert_eq!(
            preview_line("Attached file in this workspace:\n- a.png"),
            None
        );
        assert_eq!(
            preview_line(
                "Attached file in this working directory:\n- .tendly-files/shot.png\n\nLook here"
            ),
            Some("Look here".into())
        );
        assert_eq!(preview_line(&"字".repeat(90)).unwrap().chars().count(), 81);
    }

    #[test]
    fn a_title_is_what_was_said_without_the_attachment_header() {
        assert_eq!(
            derived_title(
                "Attached file in this workspace:\n- .tendly-files/shot.png\n\n这里ui也有问题"
            )
            .as_deref(),
            Some("这里ui也有问题")
        );
        assert_eq!(
            derived_title("Attached files in this workspace:\n- a.png\n- b.png"),
            None
        );
    }

    const REFERENCE: &str = "[ticket:f629fa8a-33aa-4956-9ad2-311b10d80217]";

    #[test]
    fn a_title_leaves_out_the_ticket_reference_that_ends_it() {
        let message = format!("Ticket ORD1: 订单列表分页 {REFERENCE}\nPart of: 订单");
        assert_eq!(
            derived_title(&message).as_deref(),
            Some("Ticket ORD1: 订单列表分页")
        );
        let stored = format!("Ticket ORD1: 订单列表分页 {REFERENCE}");
        assert_eq!(shown_title(stored, "derived"), "Ticket ORD1: 订单列表分页");
        // The reference no longer takes room from a name that nearly fills it.
        let name = format!("Ticket ORD1: {}", "字".repeat(47));
        assert_eq!(name.chars().count(), 60);
        assert_eq!(derived_title(&format!("{name} {REFERENCE}")), Some(name));
    }

    #[test]
    fn a_stored_title_cut_anywhere_in_the_ticket_reference_loses_what_is_left_of_it() {
        // Every place the 60-character cut could fall, from the bracket on.
        for kept in 1..REFERENCE.len() {
            let stored = format!("Ticket ORD1: 订单 {}…", &REFERENCE[..kept]);
            assert_eq!(
                shown_title(stored, "derived"),
                "Ticket ORD1: 订单",
                "{kept}"
            );
        }
        // Cut before the reference began: the name itself was cut, and says so.
        assert_eq!(
            shown_title("Ticket ORD1: 订单…".into(), "derived"),
            "Ticket ORD1: 订单…"
        );
    }

    #[test]
    fn a_title_keeps_the_brackets_a_person_wrote() {
        for own in [
            "修复 [WIP] 列表",
            "修复列表 [WIP]",
            "支持 [ticket:编号] 写法",
            "支持写法 [ticket:编号]",
            "Ticket ORD1: 支持写法 [ticket:编号…",
            "Ticket ORD1: 列表 [后台…",
            "看看这个 [t…",
            REFERENCE,
        ] {
            assert_eq!(shown_title(own.into(), "derived"), own);
            assert_eq!(derived_title(own).as_deref(), Some(own));
        }
        // Mid-line, a reference is part of the sentence.
        let own = format!("{REFERENCE} 为什么失败");
        assert_eq!(shown_title(own.clone(), "derived"), own);
        // A name typed by hand is shown as typed, whatever it ends in.
        let typed = format!("对照 {REFERENCE}");
        assert_eq!(shown_title(typed.clone(), "manual"), typed);
    }

    #[test]
    fn a_stored_ticket_title_reads_clean_and_neither_it_nor_the_message_is_rewritten() {
        let path = std::env::temp_dir().join(format!("tendly-title-ref-{}.db", Uuid::new_v4()));
        let store = Store::open(&path).unwrap();
        let workspace = store.create_workspace("Fixture", "/fixture").unwrap();
        let make = || {
            store
                .create_session(workspace.id, ProviderKind::Codex, "Codex session")
                .unwrap()
                .id
        };
        let text = format!("Ticket ORD1: 订单列表分页 {REFERENCE}\nPart of: 订单");
        let (new, old) = (make(), make());
        let event = store
            .append_conversation_event(new, json!({"type":"message","role":"user","text":text}))
            .unwrap();
        assert_eq!(event["text"], text.as_str(), "the agent's message is whole");

        let raw = "Ticket ORD1: 订单列表分页 [ticket:f629fa8a-33aa-4956-9ad2-311b…";
        let sql = Connection::open(&path).unwrap();
        sql.execute(
            "UPDATE sessions SET title=?1,title_source='derived' WHERE id=?2",
            params![raw, old.to_string()],
        )
        .unwrap();
        for id in [new, old] {
            let one = store.get_session(id).unwrap().unwrap();
            assert_eq!(one.title, "Ticket ORD1: 订单列表分页");
        }
        for listed in store.list_sessions(None).unwrap() {
            assert_eq!(listed.title, "Ticket ORD1: 订单列表分页");
        }
        let kept: String = sql
            .query_row(
                "SELECT title FROM sessions WHERE id=?1",
                [old.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kept, raw);
        drop((sql, store));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cross_client_handoff_survives_reopen_and_is_sent_once() {
        let path = std::env::temp_dir().join(format!("tendly-handoff-{}.db", Uuid::new_v4()));
        let store = Store::open(&path).unwrap();
        let workspace = store.create_workspace("Fixture", "/fixture").unwrap();
        let source = store
            .create_session(workspace.id, ProviderKind::ClaudeCode, "CC")
            .unwrap()
            .id;
        let target = store
            .create_session(workspace.id, ProviderKind::Codex, "Codex")
            .unwrap()
            .id;
        store
            .append_conversation_event(
                source,
                json!({"type":"message","id":"old","role":"user","text":"forgotten"}),
            )
            .unwrap();
        store
            .append_conversation_event(source, json!({"type":"cleared"}))
            .unwrap();
        store
            .append_conversation_event(
                source,
                json!({"type":"message","id":"u","role":"user","text":"repair the connection"}),
            )
            .unwrap();
        store.append_conversation_event(source, json!({"type":"message","id":"a","role":"assistant","text":"Found the timeout in client.rs"})).unwrap();
        store.carry_conversation(source, target).unwrap();
        let boundary = store
            .conversation(target)
            .unwrap()
            .events
            .into_iter()
            .rfind(|event| event["type"] == "configuration")
            .unwrap();
        assert!(
            boundary["profile_name"]
                .as_str()
                .is_some_and(|name| !name.is_empty()),
            "a view only accepts a boundary that names its origin: {boundary}"
        );
        let reply = store
            .conversation(target)
            .unwrap()
            .events
            .into_iter()
            .find(|event| event["role"] == "assistant")
            .unwrap();
        assert_eq!(
            reply["provider"], "claude_code",
            "a carried reply names the client that wrote it"
        );
        drop(store);
        let store = Store::open(&path).unwrap();
        let carried = store.carried_transcript(target, 65536).unwrap().unwrap();
        assert!(carried.contains("repair the connection"));
        assert!(carried.contains("Found the timeout in client.rs"));
        assert!(!carried.contains("forgotten"));
        store
            .submit_chat_message(target, "next", "continue")
            .unwrap();
        assert_eq!(store.carried_transcript(target, 65536).unwrap(), None);
    }

    #[test]
    fn the_first_message_after_an_endpoint_change_carries_what_was_said_before_it() {
        let path = std::env::temp_dir().join(format!("tendly-carried-{}.db", Uuid::new_v4()));
        let store = Store::open(&path).unwrap();
        let workspace = store.create_workspace("Fixture", "/fixture").unwrap();
        let id = store
            .create_session(workspace.id, ProviderKind::ClaudeCode, "Claude session")
            .unwrap()
            .id;
        let append = |event: Value| store.append_conversation_event(id, event).unwrap();
        append(json!({"type":"message","id":"old","role":"user","text":"cleared away"}));
        append(json!({"type":"cleared"}));
        // No boundary yet: the native context is the one that heard all this.
        assert_eq!(store.carried_transcript(id, 4096).unwrap(), None);
        append(json!({"type":"message","id":"u","role":"user","text":"fix the retry backoff"}));
        append(json!({"type":"message","id":"a","role":"assistant","text":"Look","delta":true}));
        append(json!({"type":"message","id":"a","role":"assistant","text":"ing","delta":true}));
        append(json!({"type":"tool","id":"t","name":"Bash","status":"completed","text":"ls"}));
        append(
            json!({"type":"message","id":"a","role":"assistant","text":"It is 50 ms in src/net.rs."}),
        );
        assert!(store.switch_session_configuration(id, None, None).unwrap());

        let carried = store.carried_transcript(id, 4096).unwrap().unwrap();
        assert!(
            carried
                .contains("User:\nfix the retry backoff\n\nAssistant:\nIt is 50 ms in src/net.rs.")
        );
        assert!(
            !carried.contains("cleared away"),
            "a /clear ends what is carried"
        );
        assert!(!carried.contains("Bash") && !carried.contains("Looking"));
        // Only the latest turns that fit, and saying so.
        let short = store.carried_transcript(id, 40).unwrap().unwrap();
        assert!(short.contains("left out") && !short.contains("fix the retry"));

        // A second change carries both contexts, even where IDs repeat.
        append(json!({"type":"message","id":"u","role":"user","text":"now add a test"}));
        assert_eq!(
            store.carried_transcript(id, 4096).unwrap(),
            None,
            "the new context has been spoken to"
        );
        append(json!({"type":"message","id":"a","role":"assistant","text":"Added."}));
        assert!(store.switch_session_configuration(id, None, None).unwrap());
        let both = store.carried_transcript(id, 4096).unwrap().unwrap();
        assert!(
            both.contains("It is 50 ms") && both.contains("now add a test\n\nAssistant:\nAdded.")
        );
        let _ = std::fs::remove_file(path);
    }

    /// Asked before every message, so its cost must not grow with the history.
    /// A row no JSON function can read stands in for the history: a query
    /// that goes through it fails.
    #[test]
    fn what_a_message_carries_is_decided_without_reading_the_history() {
        let path = std::env::temp_dir().join(format!("tendly-carried-{}.db", Uuid::new_v4()));
        let store = Store::open(&path).unwrap();
        let workspace = store.create_workspace("Fixture", "/fixture").unwrap();
        let id = store
            .create_session(workspace.id, ProviderKind::ClaudeCode, "Claude session")
            .unwrap()
            .id;
        let append = |event: Value| store.append_conversation_event(id, event).unwrap();
        assert_eq!(store.carried_transcript(id, 4096).unwrap(), None);
        let old = append(json!({"type":"message","id":"u","role":"user","text":"an old one"}));
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE conversation_events SET event_json='not JSON' WHERE session_id=?1 AND seq=?2",
                params![id.to_string(), old["seq"].as_u64()],
            )
            .unwrap();
        // Beyond what storing a finished message looks back over.
        for call in 0..=DELTA_REACH {
            append(json!({"type":"tool","id":call.to_string(),"name":"Bash","status":"completed"}));
        }
        assert_eq!(store.carried_transcript(id, 4096).unwrap(), None);

        assert!(store.switch_session_configuration(id, None, None).unwrap());
        // What follows the boundary keeps its place, a client's exit included.
        append(json!({"type":"ready"}));
        append(json!({"type":"exit"}));
        assert!(
            store.carried_transcript(id, 4096).is_err(),
            "the first message after a change does read what came before it"
        );
        append(json!({"type":"message","id":"n","role":"user","text":"next"}));
        assert_eq!(store.carried_transcript(id, 4096).unwrap(), None);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn every_message_the_user_sends_becomes_the_sessions_preview() {
        let path = std::env::temp_dir().join(format!("tendly-preview-{}.db", Uuid::new_v4()));
        let store = Store::open(&path).unwrap();
        let workspace = store.create_workspace("Fixture", "/fixture").unwrap();
        let session = store
            .create_session(workspace.id, ProviderKind::ClaudeCode, "Claude Code")
            .unwrap();
        assert_eq!(
            store.get_session(session.id).unwrap().unwrap().preview,
            None
        );
        for text in [
            "first question",
            "Attached file in this workspace:\n- shot.png\n\nwhy is this red",
        ] {
            store
                .append_conversation_event(
                    session.id,
                    json!({"type":"message","id":text,"role":"user","text":text}),
                )
                .unwrap();
        }
        // The agent's reply does not move it.
        store
            .append_conversation_event(
                session.id,
                json!({"type":"message","id":"a","role":"assistant","text":"because"}),
            )
            .unwrap();
        assert_eq!(
            store
                .get_session(session.id)
                .unwrap()
                .unwrap()
                .preview
                .as_deref(),
            Some("why is this red")
        );
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn transcript_receipts_and_sequence_survive_reopen_and_restart_does_not_replay_messages() {
        let path = std::env::temp_dir().join(format!("tendly-conversation-{}.db", Uuid::new_v4()));
        let id;
        {
            let store = Store::open(&path).unwrap();
            let workspace = store.create_workspace("Fixture", "/fixture").unwrap();
            let session = store
                .create_session(workspace.id, ProviderKind::Codex, "Chat")
                .unwrap();
            id = session.id;
            assert_eq!(session.interaction_mode, InteractionMode::Pty);
            assert!(
                store
                    .set_interaction_mode(id, InteractionMode::Structured)
                    .unwrap()
            );
            assert!(matches!(
                store
                    .submit_chat_message(id, "message-1", "literal $PATH")
                    .unwrap(),
                MessageSubmission::New(_)
            ));
            store
                .append_conversation_event(id, json!({"type":"turn","status":"running"}))
                .unwrap();
            store.append_conversation_event(id,json!({"type":"approval","id":"pending","title":"Fixture","text":"Fixture","choices":["accept","decline"]})).unwrap();
            store
                .set_session_status(id, SessionStatus::Running)
                .unwrap();
        }
        {
            let store = Store::open(&path).unwrap();
            assert!(matches!(
                store
                    .submit_chat_message(id, "message-1", "literal $PATH")
                    .unwrap(),
                MessageSubmission::Duplicate
            ));
            assert!(matches!(
                store
                    .submit_chat_message(id, "message-1", "changed")
                    .unwrap(),
                MessageSubmission::Conflict
            ));
            store.reconcile_after_restart().unwrap();
            let events = store.conversation(id).unwrap().events;
            assert_eq!(events.len(), 4);
            assert_eq!(events[3]["type"], "exit");
            assert_eq!(events[3]["seq"], 4);
            store.reconcile_after_restart().unwrap();
            assert_eq!(store.conversation(id).unwrap().events.len(), 4);
            assert!(matches!(
                store.get_session(id).unwrap().unwrap().status,
                SessionStatus::Stopped
            ));
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn model_and_permission_settings_ride_on_the_latest_page() {
        let store = Store::open(":memory:").unwrap();
        let workspace = store.create_workspace("Fixture", "/fixture").unwrap();
        let id = store
            .create_session(workspace.id, ProviderKind::Codex, "Chat")
            .unwrap()
            .id;
        store
            .append_conversation_event(
                id,
                json!({"type":"settings","model":"a","models":[{"id":"a"},{"id":"b"}],"permission_modes":["ask","danger"]}),
            )
            .unwrap();
        store
            .append_conversation_event(id, json!({"type":"settings","model":"b"}))
            .unwrap();
        for _ in 0..2001 {
            store
                .append_conversation_event(id, json!({"type":"delta","text":"x"}))
                .unwrap();
        }
        let conversation = store.conversation_page(id, None, 100).unwrap();
        assert_eq!(conversation.older, Some(1904));
        let settings: Vec<_> = conversation
            .events
            .iter()
            .filter(|event| event["type"] == "settings")
            .collect();
        assert_eq!(settings.len(), 2, "both the list and the choice are kept");
        assert_eq!(settings[0]["models"].as_array().unwrap().len(), 2);
        assert_eq!(settings[1]["model"], "b", "in their original order");
    }
    fn chat(store: &Store) -> SessionId {
        let workspace = store.create_workspace("Fixture", "/fixture").unwrap();
        store
            .create_session(workspace.id, ProviderKind::Codex, "Chat")
            .unwrap()
            .id
    }
    fn seqs(events: &[Value]) -> Vec<u64> {
        events.iter().map(|e| e["seq"].as_u64().unwrap()).collect()
    }

    /// History is kept in full; sequences never reset, and an event too large
    /// to keep is refused without taking a sequence.
    #[test]
    fn history_is_kept_in_full_and_sequences_never_reset() {
        let store = Store::open(":memory:").unwrap();
        let id = chat(&store);
        for _ in 0..5000 {
            store
                .append_conversation_event(id, json!({"type":"ready"}))
                .unwrap();
        }
        let transcript = store.conversation(id).unwrap();
        assert!(!transcript.truncated);
        assert_eq!(transcript.events.len(), 5000);
        assert_eq!(transcript.events[0]["seq"], 1);
        assert!(
            store
                .append_conversation_event(
                    id,
                    json!({"type":"error","message":"x".repeat(256*1024)})
                )
                .is_err()
        );
        let next = store
            .append_conversation_event(id, json!({"type":"ready"}))
            .unwrap();
        assert_eq!(next["seq"], 5001);
    }

    /// A finished message keeps its place but not its pieces: the first delta
    /// stays, emptied, where the message began, the rest go, and the final
    /// message carries the text. Everything else is kept as it was.
    #[test]
    fn a_finished_messages_deltas_shrink_to_its_place() {
        let store = Store::open(":memory:").unwrap();
        let id = chat(&store);
        let append = |event: Value| store.append_conversation_event(id, event).unwrap();
        append(json!({"type":"message","id":"u","role":"user","text":"hi"}));
        for piece in ["Hel", "lo ", "the"] {
            append(json!({"type":"message","id":"a","role":"assistant","text":piece,"delta":true}));
        }
        // A tool card emitted while the text was still streaming.
        append(json!({"type":"tool","id":"t","name":"Bash","status":"running","text":"ls"}));
        append(json!({"type":"message","id":"a","role":"assistant","text":"re","delta":true}));
        // Another message's delta is left alone.
        append(json!({"type":"message","id":"b","role":"assistant","text":"other","delta":true}));
        append(
            json!({"type":"message","id":"a","role":"assistant","text":"Hello there","delta":false}),
        );
        let events = store.conversation(id).unwrap().events;
        assert_eq!(seqs(&events), [1, 2, 5, 7, 8]);
        assert_eq!(
            events[1],
            json!({"type":"message","id":"a","role":"assistant","text":"","delta":true,"seq":2})
        );
        assert_eq!(events[2]["type"], "tool");
        assert_eq!(events[3]["text"], "other");
        assert_eq!(events[4]["text"], "Hello there");
        // A message that never streamed is stored as it came.
        append(json!({"type":"message","id":"c","role":"assistant","text":"whole"}));
        assert_eq!(store.conversation(id).unwrap().events.len(), 6);
    }

    /// Search reads the whole history: what was said, and what tools were
    /// called and answered, newest first, once per message or call; never a
    /// streamed piece, and the query is text, not a pattern.
    #[test]
    fn search_finds_messages_and_calls_across_the_whole_history() {
        let store = Store::open(":memory:").unwrap();
        let id = chat(&store);
        let append = |event: Value| store.append_conversation_event(id, event).unwrap();
        append(
            json!({"type":"message","id":"u1","role":"user","text":"Where is the Retry backoff set?"}),
        );
        for _ in 0..1500 {
            append(
                json!({"type":"tool","id":"noise","name":"Bash","status":"completed","text":"nothing here"}),
            );
        }
        append(
            json!({"type":"tool","id":"t1","name":"Grep","status":"running","text":"{\"pattern\":\"retry\"}"}),
        );
        append(
            json!({"type":"tool","id":"t1","name":"Grep","status":"completed","text":"src/net.rs:12: // Retry backoff, in ms"}),
        );
        append(
            json!({"type":"message","id":"a1","role":"assistant","text":"The retr","delta":true}),
        );
        append(
            json!({"type":"message","id":"a1","role":"assistant","text":"The retry backoff is 50 ms, in src/net.rs."}),
        );
        append(
            json!({"type":"message","id":"zh","role":"assistant","text":"重试间隔在网络模块里设置。"}),
        );
        append(json!({"type":"message","id":"pct","role":"user","text":"100% done_now"}));
        let hits = store
            .search_conversation(id, "retry backoff", true, 50)
            .unwrap();
        // Newest first; the call once, though two of its events match.
        let found: Vec<(&str, &str)> = hits
            .iter()
            .map(|h| (h.kind.as_str(), h.id.as_str()))
            .collect();
        assert_eq!(
            found,
            [("message", "a1"), ("tool", "t1"), ("message", "u1")]
        );
        assert!(hits[0].snippet.contains("retry backoff is 50 ms"));
        assert!(hits.iter().all(|h| h.seq > 0));
        // Chinese, and text that looks like a pattern, are matched as written.
        assert_eq!(
            store.search_conversation(id, "重试间隔", true, 50).unwrap()[0].id,
            "zh"
        );
        assert_eq!(
            store
                .search_conversation(id, "100%", true, 50)
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .search_conversation(id, "done_", true, 50)
                .unwrap()
                .len()
                == 1
        );
        assert!(
            store
                .search_conversation(id, "0%d", true, 50)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .search_conversation(id, "   ", true, 50)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store.search_conversation(id, "e", true, 2).unwrap().len(),
            2
        );
    }

    /// Without `tools` only what was said is searched. A hit counts how often
    /// its words show: across Markdown marks, not in a link's address, and not
    /// in what a later word under the same id replaced.
    #[test]
    fn search_counts_what_the_page_shows() {
        let store = Store::open(":memory:").unwrap();
        let id = chat(&store);
        let append = |event: Value| store.append_conversation_event(id, event).unwrap();
        append(
            json!({"type":"message","id":"m","role":"assistant","text":"needle, **needle**\n\n```sh\nneedle\n```"}),
        );
        append(
            json!({"type":"tool","id":"t","name":"Bash","status":"running","text":"{\"command\":\"grep needle\",\"content\":\"gone\"}"}),
        );
        append(json!({"type":"message","id":"later","role":"assistant","text":"no match here"}));
        append(
            json!({"type":"tool","id":"t","name":"Bash","status":"completed","text":"needle needle"}),
        );
        append(
            json!({"type":"message","id":"md","role":"assistant","text":"a cross `node` word, 重试**间隔**设置, [docs](https://example.com/hidden) 2 * 3\n--flag"}),
        );
        append(json!({"type":"message","id":"twice","role":"user","text":"before"}));
        append(json!({"type":"message","id":"twice","role":"user","text":"after"}));
        let search = |query: &str, tools: bool| {
            store
                .search_conversation(id, query, tools, 50)
                .unwrap()
                .into_iter()
                .map(|hit| (hit.id, hit.seq, hit.count))
                .collect::<Vec<_>>()
        };
        assert_eq!(search("needle", false), [("m".into(), 1, 3)]);
        // The call's label and its result, at the place its card first took.
        assert_eq!(
            search("NEEDLE", true),
            [("t".into(), 2, 3), ("m".into(), 1, 3)]
        );
        assert!(search("gone", true).is_empty(), "input the result replaced");
        assert_eq!(search("cross node word", false).len(), 1);
        assert_eq!(search("重试间隔设置", false).len(), 1);
        assert_eq!(search("docs 2 * 3", false).len(), 1);
        assert_eq!(search("--flag", false).len(), 1);
        assert!(search("hidden", false).is_empty(), "a link's address");
        assert!(search("before", false).is_empty());
        assert_eq!(search("after", false), [("twice".into(), 7, 1)]);
    }

    /// History longer than one batch is searched to its beginning.
    #[test]
    fn search_reads_every_batch() {
        let store = Store::open(":memory:").unwrap();
        let id = chat(&store);
        for n in 0..1100 {
            store
                .append_conversation_event(
                    id,
                    json!({"type":"message","id":format!("m{n}"),"role":"user","text":"word"}),
                )
                .unwrap();
        }
        store
            .append_conversation_event(
                id,
                json!({"type":"tool","id":"t","name":"Bash","status":"completed","text":"word"}),
            )
            .unwrap();
        let count = |tools, limit| {
            store
                .search_conversation(id, "word", tools, limit)
                .unwrap()
                .len()
        };
        assert_eq!(count(false, 5000), 1100);
        assert_eq!(count(true, 5000), 1101);
        assert_eq!(count(false, 7), 7);
    }

    /// A snippet is the match with a little on either side, cut on characters.
    #[test]
    fn a_snippet_shows_the_match_in_its_context() {
        let text = format!("{}needle{}", "前".repeat(100), "后".repeat(100));
        let snippet = snippet_of(&text, "needle");
        assert!(snippet.starts_with('…') && snippet.ends_with('…'));
        assert!(snippet.contains("needle"));
        assert!(snippet.chars().count() <= 100);
        assert_eq!(
            snippet_of("short needle text", "NEEDLE"),
            "short needle text"
        );
    }

    /// A message that was streaming when the server restarted is compacted
    /// all the same once it finishes: its deltas are found among the latest rows.
    #[test]
    fn a_message_finished_after_a_restart_is_compacted_too() {
        let path =
            std::env::temp_dir().join(format!("tendly-restart-deltas-{}.db", Uuid::new_v4()));
        let id = {
            let store = Store::open(&path).unwrap();
            let id = chat(&store);
            for piece in ["a", "b", "c"] {
                store
                    .append_conversation_event(id, json!({"type":"message","id":"m","role":"assistant","text":piece,"delta":true}))
                    .unwrap();
            }
            id
        };
        let store = Store::open(&path).unwrap();
        store
            .append_conversation_event(
                id,
                json!({"type":"message","id":"m","role":"assistant","text":"abc"}),
            )
            .unwrap();
        let events = store.conversation(id).unwrap().events;
        assert_eq!(seqs(&events), [1, 4]);
        assert_eq!(events[0]["text"], "");
        drop(store);
        let _ = std::fs::remove_file(path);
    }

    /// The latest page, then older pages by cursor, cover the history once;
    /// the latest page carries the state its window would otherwise miss.
    #[test]
    fn history_reads_in_pages_with_the_current_state_on_the_latest() {
        let store = Store::open(":memory:").unwrap();
        let id = chat(&store);
        store
            .append_conversation_event(id, json!({"type":"ready"}))
            .unwrap();
        store.append_conversation_event(id,json!({"type":"approval","id":"pending","title":"Native approval","text":"Exact fixture request","choices":["accept","decline"]})).unwrap();
        for n in 0..250 {
            store
                .append_conversation_event(
                    id,
                    json!({"type":"tool","id":format!("t{n}"),"name":"Bash","status":"completed"}),
                )
                .unwrap();
        }
        let latest = store.conversation_page(id, None, 100).unwrap();
        // The last 100, with the ready and the pending approval ahead of them.
        assert_eq!(latest.events.len(), 102);
        assert_eq!(latest.events[0]["type"], "ready");
        assert_eq!(latest.events[1]["id"], "pending");
        assert_eq!(seqs(&latest.events[2..]), (153..=252).collect::<Vec<_>>());
        assert_eq!(latest.older, Some(153));
        let middle = store.conversation_page(id, latest.older, 100).unwrap();
        assert_eq!(seqs(&middle.events), (53..=152).collect::<Vec<_>>());
        assert_eq!(middle.older, Some(53));
        let first = store.conversation_page(id, middle.older, 100).unwrap();
        assert_eq!(seqs(&first.events), (1..=52).collect::<Vec<_>>());
        assert_eq!(first.older, None);
        // A resolved approval is no longer carried.
        store
            .append_conversation_event(id, json!({"type":"approval_resolved","id":"pending"}))
            .unwrap();
        let latest = store.conversation_page(id, None, 100).unwrap();
        assert!(!latest.events.iter().any(|e| e["type"] == "approval"));
        // What follows a view's last event, unless there is more than it can take.
        let after = store.conversation_after(id, 250, 10).unwrap().unwrap();
        assert_eq!(seqs(&after), [251, 252, 253]);
        assert_eq!(store.conversation_after(id, 100, 10).unwrap(), None);
        assert_eq!(store.conversation_after(id, 253, 10).unwrap(), Some(vec![]));
        assert_eq!(store.conversation_after(id, 254, 10).unwrap(), None);
    }

    #[test]
    fn pending_approvals_and_receipts() {
        let store = Store::open(":memory:").unwrap();
        let id = chat(&store);
        let prompt = "prompt never duplicated into a receipt";
        store.submit_chat_message(id, "receipt", prompt).unwrap();
        let hash: String = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT content_hash FROM conversation_submissions WHERE message_id='receipt'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hash.len(), 64);
        assert!(!hash.contains(prompt));
        assert_eq!(
            store.chat_submission(id, "receipt", prompt).unwrap(),
            Some(true)
        );
    }

    /// A UUID is one message however it is written, whichever comes first: the
    /// message or its being given up. Rows from before that rule keep the
    /// spelling their request had, and are found all the same.
    #[test]
    fn a_message_id_is_the_same_in_every_spelling() {
        let store = Store::open(":memory:").unwrap();
        let spellings = |id: Uuid| {
            [
                id.to_string(),
                id.to_string().to_uppercase(),
                id.simple().to_string(),
                id.simple().to_string().to_uppercase(),
                id.braced().to_string(),
                id.urn().to_string(),
            ]
        };
        for written in 0..6 {
            let id = chat(&store);
            let [sent, given_up, old] = std::array::from_fn(|_| spellings(Uuid::new_v4()));
            assert!(matches!(
                store.submit_chat_message(id, &sent[written], "one").unwrap(),
                MessageSubmission::New(event) if event["id"] == sent[written].as_str()
            ));
            store.void_chat_submission(id, &given_up[written]).unwrap();
            // As an older version stored it.
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO conversation_submissions(session_id,message_id,content_hash) VALUES (?1,?2,?3)",
                    params![id.to_string(), old[written], content_hash("one")],
                )
                .unwrap();
            for asked in 0..6 {
                let at = format!("{} asked as {}", sent[written], sent[asked]);
                for known in [&sent[asked], &old[asked]] {
                    assert!(store.chat_submitted(id, known).unwrap(), "{at}");
                    assert_eq!(
                        store.chat_submission(id, known, "one").unwrap(),
                        Some(true),
                        "{at}"
                    );
                    assert_eq!(
                        store.chat_submission(id, known, "two").unwrap(),
                        Some(false),
                        "{at}"
                    );
                    // Given up after it arrived: it stays arrived.
                    store.void_chat_submission(id, known).unwrap();
                    assert!(matches!(
                        store.submit_chat_message(id, known, "one").unwrap(),
                        MessageSubmission::Duplicate
                    ));
                }
                assert!(!store.chat_submitted(id, &given_up[asked]).unwrap(), "{at}");
                assert!(matches!(
                    store
                        .submit_chat_message_as(id, &given_up[asked], "one", true)
                        .unwrap(),
                    MessageSubmission::Conflict
                ));
            }
            let events = store.conversation(id).unwrap().events;
            assert_eq!(events.len(), 1, "{events:?}");
        }
    }

    /// An older version could give an ID up in one spelling and then take the
    /// message in another: it did arrive.
    #[test]
    fn a_message_taken_after_its_id_was_given_up_in_another_spelling_has_arrived() {
        let store = Store::open(":memory:").unwrap();
        let (id, message) = (chat(&store), Uuid::new_v4());
        for (spelling, hash) in [
            (message.to_string(), String::new()),
            (message.to_string().to_uppercase(), content_hash("one")),
        ] {
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO conversation_submissions(session_id,message_id,content_hash) VALUES (?1,?2,?3)",
                    params![id.to_string(), spelling, hash],
                )
                .unwrap();
        }
        let message = message.to_string();
        assert!(store.chat_submitted(id, &message).unwrap());
        assert_eq!(
            store.chat_submission(id, &message, "one").unwrap(),
            Some(true)
        );
        assert_eq!(
            store.chat_submission(id, &message, "two").unwrap(),
            Some(false)
        );
    }

    #[test]
    fn the_first_message_names_the_session_and_a_rename_is_never_overwritten() {
        let path = std::env::temp_dir().join(format!("tendly-title-{}.db", Uuid::new_v4()));
        let store = Store::open(&path).unwrap();
        let workspace = store.create_workspace("Fixture", "/fixture").unwrap();
        let user = |text: &str| json!({"type":"message","role":"user","text":text});
        let named = |store: &Store, id| store.get_session(id).unwrap().unwrap().title;

        let first = store
            .create_session(workspace.id, ProviderKind::Codex, "Codex session")
            .unwrap()
            .id;
        // A leading slash command or file mention describes no session, so the
        // first legible line is what names it.
        store
            .append_conversation_event(first, user("/model"))
            .unwrap();
        assert_eq!(named(&store, first), "Codex session");
        store
            .append_conversation_event(first, user("@notes.md\nfix the retry backoff"))
            .unwrap();
        assert_eq!(named(&store, first), "fix the retry backoff");
        // Later messages are the conversation moving on, not a new name.
        store
            .append_conversation_event(first, user("and add a test"))
            .unwrap();
        assert_eq!(named(&store, first), "fix the retry backoff");

        // A name typed by hand outranks anything derived, before or after.
        let second = store
            .create_session(workspace.id, ProviderKind::ClaudeCode, "Claude session")
            .unwrap()
            .id;
        store
            .update_session_title(second, "Release checklist")
            .unwrap();
        store
            .append_conversation_event(second, user("look at the logs"))
            .unwrap();
        assert_eq!(named(&store, second), "Release checklist");

        // Long titles are cut by characters; a byte limit would cut CJK to a third.
        let third = store
            .create_session(workspace.id, ProviderKind::Codex, "Codex session")
            .unwrap()
            .id;
        store
            .append_conversation_event(third, user(&"\u{6d4b}".repeat(80)))
            .unwrap();
        let title = named(&store, third);
        assert_eq!(title.chars().count(), 61);
        assert!(title.ends_with('\u{2026}'));

        // Whitespace alone leaves the created-at name rather than a blank row.
        let fourth = store
            .create_session(workspace.id, ProviderKind::Codex, "Codex session")
            .unwrap()
            .id;
        store
            .append_conversation_event(fourth, user("   \n  "))
            .unwrap();
        assert_eq!(named(&store, fourth), "Codex session");
        let _ = std::fs::remove_file(&path);
    }
}
