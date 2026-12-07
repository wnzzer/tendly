//! The person's side of what Tendly remembers for a workspace: its notes,
//! which the brain also keeps with `tendly_note` (notes.rs), and the paths
//! whose change makes a ticket sensitive (R2), which only the person sets.

use crate::{ApiError, AppState, db};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{delete, get},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tendly_domain::WorkspaceId;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteBody {
    content: String,
}

async fn list_notes(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
) -> Result<Json<Value>, ApiError> {
    crate::workspace(&state, id).await?;
    Ok(Json(json!({
        "notes": db(&state, move |store| store.notes(Some(id))).await?,
    })))
}

async fn add_note(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
    Json(body): Json<NoteBody>,
) -> Result<Json<Value>, ApiError> {
    crate::workspace(&state, id).await?;
    crate::notes::save(&state, Some(id), None, body.content)
        .await
        .map(Json)
}

async fn remove_note(
    State(state): State<AppState>,
    Path((id, note)): Path<(WorkspaceId, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    crate::workspace(&state, id).await?;
    if !db(&state, move |store| store.remove_note(Some(id), note)).await? {
        return Err(ApiError::missing("Note"));
    }
    Ok(Json(json!({ "removed": note })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SensitivePaths {
    sensitive_paths: Vec<String>,
}

async fn get_sensitive_paths(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
) -> Result<Json<Value>, ApiError> {
    crate::workspace(&state, id).await?;
    Ok(Json(
        json!({ "sensitive_paths": sensitive_paths(&state, id).await? }),
    ))
}

async fn put_sensitive_paths(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
    Json(body): Json<SensitivePaths>,
) -> Result<Json<Value>, ApiError> {
    crate::workspace(&state, id).await?;
    let paths =
        tendly_domain::checked_sensitive_paths(body.sensitive_paths).map_err(ApiError::bad)?;
    let saved = paths.clone();
    db(&state, move |store| store.set_sensitive_paths(id, &saved)).await?;
    Ok(Json(json!({ "sensitive_paths": paths })))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/workspaces/{id}/notes", get(list_notes).post(add_note))
        .route("/api/workspaces/{id}/notes/{note}", delete(remove_note))
        .route(
            "/api/workspaces/{id}/sensitive-paths",
            get(get_sensitive_paths).put(put_sensitive_paths),
        )
}

/// The sensitive paths of a workspace; none until the person sets some.
pub(crate) async fn sensitive_paths(
    state: &AppState,
    workspace: WorkspaceId,
) -> Result<Vec<String>, ApiError> {
    db(state, move |store| store.sensitive_paths(workspace)).await
}
