//! What Tendly remembers for the person and for a workspace: notes, one
//! line each, global or for one workspace.
//!
//! The brain keeps them with `tendly_note`; a worker may list them but not
//! write. The person sees and edits a workspace's notes on its page
//! (workspace_memory.rs). At launch each brain gets the notes of its
//! workspaces, and every worker the global ones and its workspace's, so what
//! the person said once does not have to be repeated in each ticket.

use crate::agent::{Caller, tool};
use crate::agent_roles::role_of;
use crate::{ApiError, AppState, db};
use serde::Deserialize;
use serde_json::{Value, json};
use tendly_domain::{AgentRole, SessionId, WorkspaceId, truncate_bytes};
use tendly_persistence::{Note, Store};
use uuid::Uuid;

/// How much of the brain's instructions its notes may take.
const BUDGET: usize = 4096;
/// How much of its notes a worker's first message carries.
pub(crate) const WORKER_BUDGET: usize = 900;
/// The longest a note may be, in characters.
const MAX_CHARS: usize = 500;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    List,
    Add { content: String },
    Update { id: Uuid, content: String },
    Remove { id: Uuid },
}

#[derive(Deserialize)]
struct Request {
    workspace_id: Option<WorkspaceId>,
    #[serde(flatten)]
    action: Action,
}

pub(crate) fn tool_definition() -> Value {
    tool(
        "tendly_note",
        "List, add, update or remove what Tendly remembers: one line each, such as a preference the person stated, a decision, a workspace fact or a pitfall. Omit workspace_id for a global note. Update and remove require id. Never record a secret.",
        json!({
            "type": "object",
            "properties": {
                "action": {"enum":["list","add","update","remove"]},
                "workspace_id": {"type":"string","format":"uuid"},
                "id": {"type":"string","format":"uuid"},
                "content": {"type":"string"}
            },
            "required": ["action"],
            "additionalProperties": false
        }),
    )
}

pub(crate) async fn call(
    state: &AppState,
    caller: Caller,
    arguments: &Value,
) -> Result<Value, ApiError> {
    let request: Request = serde_json::from_value(arguments.clone())
        .map_err(|error| ApiError::bad(error.to_string()))?;
    let workspace = request.workspace_id;
    if let Some(id) = workspace {
        crate::workspace(state, id).await?;
    }
    // A worker reads the notes that apply to its work; the brain decides what
    // is worth keeping.
    if role_of(state, caller).await? == Some(AgentRole::Worker) {
        let Caller::Session(session) = caller else {
            return Err(ApiError::bad("Only a session Tendly launched reads notes"));
        };
        if !matches!(request.action, Action::List) {
            return Err(ApiError::bad("Only the coordinating session writes notes"));
        }
        if let Some(id) = workspace
            && db(state, move |store| {
                Ok(store
                    .get_session(session)?
                    .is_some_and(|session| session.workspace_id != id))
            })
            .await?
        {
            return Err(ApiError::bad(
                "A worker reads only its own workspace's notes",
            ));
        }
    }
    match request.action {
        Action::List => Ok(json!(db(state, move |store| store.notes(workspace)).await?)),
        Action::Add { content } => save(state, workspace, None, content).await,
        Action::Update { id, content } => save(state, workspace, Some(id), content).await,
        Action::Remove { id } => {
            if !db(state, move |store| store.remove_note(workspace, id)).await? {
                return Err(ApiError::missing("Note"));
            }
            Ok(json!({"removed": id}))
        }
    }
}

/// Add a note, or change one: a single line, never a secret.
pub(crate) async fn save(
    state: &AppState,
    workspace: Option<WorkspaceId>,
    id: Option<Uuid>,
    content: String,
) -> Result<Value, ApiError> {
    let content = content.trim().to_owned();
    if content.is_empty() || content.chars().count() > MAX_CHARS || content.contains(['\r', '\n']) {
        return Err(ApiError::bad(format!(
            "A note is one line of 1–{MAX_CHARS} characters"
        )));
    }
    if tendly_domain::contains_secret(&content) {
        return Err(ApiError::bad(
            "A note never carries a secret; record where the credential lives instead",
        ));
    }
    let note = db(state, move |store| store.save_note(workspace, id, content))
        .await?
        .ok_or_else(|| ApiError::missing("Note"))?;
    Ok(json!(note))
}

/// The brain's notes, for its instructions: the global ones and those of
/// every workspace it works in, as JSON records, cut to the budget.
pub(crate) fn instructions(
    store: &Store,
    brain: SessionId,
) -> Result<String, tendly_persistence::DbError> {
    let mut notes = store.notes(None)?;
    for id in store.brain_note_workspaces(brain)? {
        notes.extend(store.notes(Some(id))?);
    }
    Ok(render(&notes))
}

fn render(notes: &[Note]) -> String {
    const HEADER: &str =
        "\n\nRemembered notes (JSON records, scoped by workspace_id; null is global):\n";
    const MORE: &str =
        "More with tendly_note action=list, passing workspace_id for workspace notes.\n";
    if notes.is_empty() {
        return String::new();
    }
    let mut prompt = HEADER.to_owned();
    for note in notes {
        let line = json!({
            "id": note.id, "workspace_id": note.workspace_id, "content": note.content,
        })
        .to_string();
        if prompt.len() + line.len() + 1 + MORE.len() > BUDGET {
            prompt.push_str(MORE);
            return prompt;
        }
        prompt.push_str(&line);
        prompt.push('\n');
    }
    prompt
}

/// The notes for one worker's first message: its workspace's and the global
/// ones, newest first, cut to the budget. Anything that looks like a secret
/// is left out even if an older row holds it.
pub(crate) fn worker_text(
    store: &Store,
    workspace: WorkspaceId,
) -> Result<Option<String>, tendly_persistence::DbError> {
    let mut notes = store.notes(Some(workspace))?;
    notes.extend(store.notes(None)?);
    let notes: Vec<Note> = notes
        .into_iter()
        .filter(|note| !tendly_domain::contains_secret(&note.content))
        .collect();
    if notes.is_empty() {
        return Ok(None);
    }
    const MORE: &str = "- more: tendly_note action=list\n";
    let mut text = "Remembered for this work (more with tendly_note action=list):\n".to_owned();
    for note in &notes {
        let line = format!("- {}\n", note.content);
        if text.len() + line.len() + MORE.len() > WORKER_BUDGET {
            text.push_str(MORE);
            break;
        }
        text.push_str(&line);
    }
    Ok(Some(truncate_bytes(&text, WORKER_BUDGET).to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tendly_domain::ProviderKind;

    #[test]
    fn a_worker_gets_its_workspace_s_and_the_global_notes_within_its_budget() {
        let path = std::env::temp_dir().join(format!("tendly-notes-{}.db", Uuid::new_v4()));
        let store = Store::open(&path).unwrap();
        let here = store.create_workspace("here", "/here").unwrap().id;
        let there = store.create_workspace("there", "/there").unwrap().id;
        store
            .save_note(Some(here), None, "Release from main".into())
            .unwrap();
        store
            .save_note(Some(there), None, "Not for this workspace".into())
            .unwrap();
        store
            .save_note(None, None, "Reply in Chinese".into())
            .unwrap();
        store
            .save_note(None, None, "token=ghp_abcdefghijklmnopqrstuv".into())
            .unwrap();
        let text = worker_text(&store, here).unwrap().unwrap();
        assert!(text.contains("- Release from main"), "{text}");
        assert!(text.contains("- Reply in Chinese"), "{text}");
        assert!(!text.contains("Not for this workspace"));
        assert!(!text.contains("ghp_"));

        for index in 0..60 {
            store
                .save_note(
                    Some(here),
                    None,
                    format!("Note number {index} {}", "x".repeat(40)),
                )
                .unwrap();
        }
        let text = worker_text(&store, here).unwrap().unwrap();
        assert!(text.len() <= WORKER_BUDGET);
        assert!(
            text.ends_with("- more: tendly_note action=list\n"),
            "{text}"
        );

        let brain = store
            .create_session(here, ProviderKind::ClaudeCode, "Brain")
            .unwrap();
        let prompt = instructions(&store, brain.id).unwrap();
        assert!(prompt.len() <= BUDGET);
        assert!(prompt.contains("tendly_note action=list"), "{prompt}");
        let _ = std::fs::remove_file(path);
    }
}
