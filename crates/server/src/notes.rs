//! The brain's durable preferences and workspace decisions.

use crate::{ApiError, AppState, db};
use axum::{
    Json, Router,
    extract::{Query, State},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tendly_domain::{SessionId, WorkspaceId};
use tendly_persistence::{Note, NoteInput, Store};
use uuid::Uuid;

const BUDGET: usize = 4096;

#[derive(Deserialize)]
struct Scope {
    workspace_id: Option<WorkspaceId>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    List,
    Add {
        #[serde(flatten)]
        input: NoteInput,
    },
    Update {
        id: Uuid,
        #[serde(flatten)]
        input: NoteInput,
    },
    Remove {
        id: Uuid,
    },
}

#[derive(Deserialize)]
struct Request {
    workspace_id: Option<WorkspaceId>,
    #[serde(flatten)]
    action: Action,
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/api/notes", get(list).post(mutate))
}

async fn list(
    State(state): State<AppState>,
    Query(scope): Query<Scope>,
) -> Result<Json<Value>, ApiError> {
    execute(
        &state,
        Request {
            workspace_id: scope.workspace_id,
            action: Action::List,
        },
    )
    .await
    .map(Json)
}

async fn mutate(
    State(state): State<AppState>,
    Json(request): Json<Request>,
) -> Result<Json<Value>, ApiError> {
    execute(&state, request).await.map(Json)
}

pub(crate) fn tool_definition() -> Value {
    crate::agent::tool(
        "tendly_note",
        "List, add, update or remove durable preferences and decisions. Omit workspace_id for global scope. Record only explicit decisions and preferences or inferences the person confirmed. Update and remove require id; add and update require content, reason and source.",
        json!({
            "type": "object",
            "properties": {
                "action": {"enum":["list","add","update","remove"]},
                "workspace_id": {"type":"string","format":"uuid"},
                "id": {"type":"string","format":"uuid"},
                "content": {"type":"string"},
                "reason": {"type":"string"},
                "source": {"enum":["person","confirmed_inference"]}
            },
            "required": ["action"],
            "additionalProperties": false
        }),
    )
}

pub(crate) async fn call(state: &AppState, arguments: Value) -> Result<Value, ApiError> {
    execute(
        state,
        serde_json::from_value(arguments).map_err(|error| ApiError::bad(error.to_string()))?,
    )
    .await
}

async fn execute(state: &AppState, request: Request) -> Result<Value, ApiError> {
    let workspace = request.workspace_id;
    if let Some(id) = workspace
        && !db(state, move |store| {
            Ok(store
                .list_workspaces()?
                .iter()
                .any(|workspace| workspace.id == id))
        })
        .await?
    {
        return Err(ApiError::missing("Workspace"));
    }
    match request.action {
        Action::List => Ok(json!(db(state, move |store| store.notes(workspace)).await?)),
        Action::Add { input } => save(state, workspace, None, input).await,
        Action::Update { id, input } => save(state, workspace, Some(id), input).await,
        Action::Remove { id } => {
            if !db(state, move |store| store.remove_note(workspace, id)).await? {
                return Err(ApiError::missing("Note"));
            }
            Ok(json!({"removed": id}))
        }
    }
}

async fn save(
    state: &AppState,
    workspace: Option<WorkspaceId>,
    id: Option<Uuid>,
    mut input: NoteInput,
) -> Result<Value, ApiError> {
    input.content = input.content.trim().to_owned();
    input.reason = input.reason.trim().to_owned();
    if input.content.is_empty()
        || input.content.chars().count() > 500
        || input.content.contains(['\r', '\n'])
    {
        return Err(ApiError::bad(
            "Content must be one line of 1–500 characters",
        ));
    }
    if input.reason.is_empty() || input.reason.chars().count() > 2000 {
        return Err(ApiError::bad("Reason must be 1–2000 characters"));
    }
    let note = db(state, move |store| store.save_note(workspace, id, input))
        .await?
        .ok_or_else(|| ApiError::missing("Note"))?;
    Ok(json!(note))
}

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
    const HEADER: &str = "\n\nRemembered preferences and decisions (JSON records, scoped by workspace_id; null is global):\n";
    const HINT: &str = "Use tendly_note with action=list for the full records, passing workspace_id for workspace notes.\n";
    if notes.is_empty() {
        return String::new();
    }
    let mut prompt = HEADER.to_owned();
    for note in notes {
        let line = json!(note).to_string();
        if prompt.len() + line.len() + 1 > BUDGET {
            prompt = HEADER.to_owned();
            prompt.push_str(HINT);
            for note in notes {
                let title = note.input.content.chars().take(80).collect::<String>();
                let line = json!({"title": title, "workspace_id": note.workspace_id}).to_string();
                if prompt.len() + line.len() + 1 > BUDGET {
                    break;
                }
                prompt.push_str(&line);
                prompt.push('\n');
            }
            return prompt;
        }
        prompt.push_str(&line);
        prompt.push('\n');
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;
    use tendly_persistence::NoteSource;

    #[test]
    fn instruction_budget_switches_to_titles_and_a_list_hint() {
        let make_note = |reason: String| Note {
            id: Uuid::new_v4(),
            workspace_id: None,
            input: NoteInput {
                content: "优先使用暖色".to_owned(),
                reason,
                source: NoteSource::Person,
            },
            updated_at: "2026-12-03T00:00:00Z".to_owned(),
        };
        let full = render(&[make_note("Confirmed by the owner".into())]);
        assert!(full.contains("Confirmed by the owner"));
        assert!(full.contains("\"source\":\"person\""));

        let many = (0..300)
            .map(|_| make_note("原因".repeat(1000)))
            .collect::<Vec<_>>();
        let compact = render(&many);
        assert!(compact.len() <= BUDGET);
        assert!(compact.contains("优先使用暖色"));
        assert!(compact.contains("action=list"));
        assert!(!compact.contains("\"reason\""));
    }
}
