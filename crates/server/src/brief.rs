//! The workspace brief: the ground rules that hold for every ticket in a
//! repository, kept once instead of repeated in each ticket's task.
//!
//! Two writers, both controlled: the person in the Tendly window, and the
//! brain through `tendly_brief` (never a free file write). Every write is
//! recorded with who made it, so a brief that changed can be explained.

use crate::agent::tool;
use crate::{ApiError, AppState, db};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tendly_domain::{SessionId, WorkspaceBrief, WorkspaceId};
use tendly_persistence::{Brief, DbError, Store};

/// How much of the brief a worker's first message carries. A brief is
/// already capped; this keeps one workspace's memory from crowding out the
/// task when the whole brief is long.
pub(crate) const WORKER_BUDGET: usize = 1_200;
/// How much of all briefs the brain's instructions carry.
pub(crate) const BRAIN_BUDGET: usize = 1_500;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    Get,
    Update {
        #[serde(default)]
        directories: Option<String>,
        #[serde(default)]
        verify: Option<String>,
        #[serde(default)]
        constraints: Option<String>,
        #[serde(default)]
        pitfalls: Option<String>,
        #[serde(default)]
        sensitive_paths: Option<Vec<String>>,
    },
}

#[derive(Deserialize)]
struct Request {
    workspace_id: WorkspaceId,
    #[serde(flatten)]
    action: Action,
}

pub(crate) fn tool_definition() -> Value {
    tool(
        "tendly_brief",
        "Read or update a workspace's brief: the stable ground rules every ticket there should not have to repeat (where things are, the commands that verify a change, branch and deployment constraints, known network or credential pitfalls), and sensitive_paths: repository-relative directories, files or globs (`migrations/`, `*.proto`, `crates/**/auth.rs`) whose change makes a ticket R2 when its worker reports ready. The person keeps sensitive_paths; change them only when the person asks. Updating replaces the parts you give and keeps the rest. Never put a secret in it: say where the credential lives instead.",
        json!({
            "type": "object",
            "properties": {
                "action": {"enum":["get","update"]},
                "workspace_id": {"type":"string","format":"uuid"},
                "directories": {"type":"string"},
                "verify": {"type":"string"},
                "constraints": {"type":"string"},
                "pitfalls": {"type":"string"},
                "sensitive_paths": {"type":"array","items":{"type":"string"},"maxItems": WorkspaceBrief::MAX_SENSITIVE_PATHS}
            },
            "required": ["action", "workspace_id"],
            "additionalProperties": false
        }),
    )
}

pub(crate) async fn call(
    state: &AppState,
    caller: crate::agent::Caller,
    arguments: &Value,
) -> Result<Value, ApiError> {
    let request: Request = serde_json::from_value(arguments.clone())
        .map_err(|error| ApiError::bad(error.to_string()))?;
    let workspace = request.workspace_id;
    crate::workspace(state, workspace).await?;
    let actor = match caller {
        crate::agent::Caller::Session(id) => format!("brain:{id}"),
        crate::agent::Caller::Peer(_) | crate::agent::Caller::External => "brain".to_owned(),
    };
    match request.action {
        Action::Get => Ok(view(
            workspace,
            db(state, move |store| store.brief(workspace)).await?,
        )),
        Action::Update {
            directories,
            verify,
            constraints,
            pitfalls,
            sensitive_paths,
        } => {
            let current = db(state, move |store| store.brief(workspace))
                .await?
                .map(|brief| brief.body)
                .unwrap_or_default();
            let body = WorkspaceBrief {
                directories: directories.unwrap_or(current.directories),
                verify: verify.unwrap_or(current.verify),
                constraints: constraints.unwrap_or(current.constraints),
                pitfalls: pitfalls.unwrap_or(current.pitfalls),
                sensitive_paths: sensitive_paths.unwrap_or(current.sensitive_paths),
            }
            .checked()
            .map_err(ApiError::bad)?;
            let saved = db(state, move |store| {
                store.save_brief(workspace, &body, &actor)
            })
            .await?;
            Ok(view(workspace, Some(saved)))
        }
    }
}

fn view(workspace: WorkspaceId, brief: Option<Brief>) -> Value {
    let (body, updated_at, updated_by) = match brief {
        Some(brief) => (brief.body, Some(brief.updated_at), Some(brief.updated_by)),
        None => (WorkspaceBrief::default(), None, None),
    };
    json!({
        "workspace_id": workspace,
        "directories": body.directories,
        "verify": body.verify,
        "constraints": body.constraints,
        "pitfalls": body.pitfalls,
        "sensitive_paths": body.sensitive_paths,
        "updated_at": updated_at,
        "updated_by": updated_by,
        "max_bytes": WorkspaceBrief::MAX_BYTES,
        "max_section_bytes": WorkspaceBrief::MAX_SECTION_BYTES,
    })
}

/// The brief lines a worker's first message carries, already cut to its
/// budget. `None` when the workspace has none.
pub(crate) fn worker_text(
    store: &Store,
    workspace: WorkspaceId,
) -> Result<Option<String>, DbError> {
    Ok(store
        .brief(workspace)?
        .and_then(|brief| brief.body.render(WORKER_BUDGET)))
}

/// What the brain is told about its workspaces' briefs, at launch and after a
/// compaction. It is the same text a worker gets, so the brain can leave it
/// out of each ticket.
pub(crate) fn instructions(store: &Store, brain: SessionId) -> Result<String, DbError> {
    let mut seen = String::new();
    let mut omitted = 0;
    for workspace in store.brain_note_workspaces(brain)? {
        let Some(brief) = store.brief(workspace)? else {
            continue;
        };
        let Some(body) = brief.body.render(WORKER_BUDGET) else {
            continue;
        };
        let Some(record) = store.get_workspace(workspace)? else {
            continue;
        };
        let line = format!("- {} ({workspace}): {body}\n", record.name);
        if seen.len() + line.len() > BRAIN_BUDGET {
            omitted += 1;
            continue;
        }
        seen.push_str(&line);
    }
    if seen.is_empty() && omitted == 0 {
        return Ok(String::new());
    }
    let mut prompt = String::from(
        "\n\nWorkspace briefs (the person keeps these; do not repeat them in tickets, and add stable rules with tendly_brief):\n",
    );
    prompt.push_str(&seen);
    if omitted > 0 {
        prompt.push_str(&format!(
            "{omitted} more workspace brief(s) omitted; read one with tendly_brief action=get.\n"
        ));
    }
    Ok(prompt)
}

#[derive(Deserialize)]
pub(super) struct RevisionsQuery {
    #[serde(default)]
    limit: Option<usize>,
}

pub(super) async fn get_brief(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
) -> Result<Json<Value>, ApiError> {
    crate::workspace(&state, id).await?;
    Ok(Json(view(
        id,
        db(&state, move |store| store.brief(id)).await?,
    )))
}

/// What the person's form sends: the whole brief, so a section left out is
/// a section cleared rather than one silently kept.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BriefUpdate {
    directories: String,
    verify: String,
    constraints: String,
    pitfalls: String,
    /// Kept as it is when a form from before sensitive paths leaves it out.
    #[serde(default)]
    sensitive_paths: Option<Vec<String>>,
}

pub(super) async fn put_brief(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
    Json(input): Json<BriefUpdate>,
) -> Result<Json<Value>, ApiError> {
    crate::workspace(&state, id).await?;
    let sensitive_paths = match input.sensitive_paths {
        Some(paths) => paths,
        None => db(&state, move |store| store.brief(id))
            .await?
            .map(|brief| brief.body.sensitive_paths)
            .unwrap_or_default(),
    };
    let body = WorkspaceBrief {
        directories: input.directories,
        verify: input.verify,
        constraints: input.constraints,
        pitfalls: input.pitfalls,
        sensitive_paths,
    }
    .checked()
    .map_err(ApiError::bad)?;
    let saved = db(&state, move |store| store.save_brief(id, &body, "person")).await?;
    Ok(Json(view(id, Some(saved))))
}

pub(super) async fn brief_revisions(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
    Query(query): Query<RevisionsQuery>,
) -> Result<Json<Value>, ApiError> {
    crate::workspace(&state, id).await?;
    let limit = query
        .limit
        .unwrap_or(tendly_persistence::REVISIONS_KEPT)
        .min(100);
    Ok(Json(json!(
        db(&state, move |store| store.brief_revisions(id, limit)).await?
    )))
}

/// The routes this module serves: the person's side of the brief.
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/workspaces/{id}/brief", get(get_brief).put(put_brief))
        .route("/api/workspaces/{id}/brief/revisions", get(brief_revisions))
}

/// The sensitive paths a workspace's brief lists, none when it has no brief.
pub(crate) async fn sensitive_paths(
    state: &AppState,
    workspace: WorkspaceId,
) -> Result<Vec<String>, ApiError> {
    Ok(db(state, move |store| store.brief(workspace))
        .await?
        .map(|brief| brief.body.sensitive_paths)
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_gets_the_brief_cut_to_its_budget() {
        let store = Store::open(":memory:").unwrap();
        let workspace = store.create_workspace("one", "/one").unwrap();
        assert!(worker_text(&store, workspace.id).unwrap().is_none());

        let body = WorkspaceBrief {
            directories: "crates/, apps/web/".to_owned(),
            verify: "cargo test --workspace && pnpm check".to_owned(),
            constraints: "Never switch branches in the main checkout.".to_owned(),
            // The whole brief may be longer than what one worker's message
            // carries, so this part is the one that gets cut.
            pitfalls: "坑".repeat(WorkspaceBrief::MAX_SECTION_BYTES / 3),
            sensitive_paths: Vec::new(),
        };
        store.save_brief(workspace.id, &body, "person").unwrap();
        let text = worker_text(&store, workspace.id).unwrap().unwrap();
        assert!(text.len() <= WORKER_BUDGET, "{}", text.len());
        assert!(
            text.starts_with("directories: crates/, apps/web/"),
            "{text}"
        );
        assert!(text.contains("cargo test --workspace"), "{text}");
        assert!(text.is_char_boundary(text.len()));
    }
}
