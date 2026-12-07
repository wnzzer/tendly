use super::*;
use serde::Serialize;

/// One thing Tendly remembers: a line of content, global or for one
/// workspace.
#[derive(Debug, Clone, Serialize)]
pub struct Note {
    pub id: Uuid,
    pub workspace_id: Option<WorkspaceId>,
    pub content: String,
    pub updated_at: String,
}

impl Store {
    pub fn notes(&self, workspace: Option<WorkspaceId>) -> Result<Vec<Note>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut stmt = connection.prepare(
            "SELECT id, content, updated_at FROM notes
             WHERE workspace_id IS ?1 ORDER BY updated_at DESC, id",
        )?;
        stmt.query_map([workspace.map(|id| id.to_string())], |row| {
            Ok(Note {
                id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(conversion_error)?,
                workspace_id: workspace,
                content: row.get(1)?,
                updated_at: row.get(2)?,
            })
        })?
        .collect()
    }

    /// Add a note, or change the content of one in the same scope.
    pub fn save_note(
        &self,
        workspace: Option<WorkspaceId>,
        id: Option<Uuid>,
        content: String,
    ) -> Result<Option<Note>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let note = Note {
            id: id.unwrap_or_else(Uuid::new_v4),
            workspace_id: workspace,
            content,
            updated_at: Utc::now().to_rfc3339(),
        };
        let sql = if id.is_some() {
            "UPDATE notes SET content=?3, updated_at=?4 WHERE id=?1 AND workspace_id IS ?2"
        } else {
            "INSERT INTO notes (id, workspace_id, content, updated_at) VALUES (?1, ?2, ?3, ?4)"
        };
        let count = connection.execute(
            sql,
            params![
                note.id.to_string(),
                workspace.map(|workspace| workspace.to_string()),
                note.content,
                note.updated_at,
            ],
        )?;
        Ok((count > 0).then_some(note))
    }

    pub fn remove_note(&self, workspace: Option<WorkspaceId>, id: Uuid) -> Result<bool> {
        let connection = self.connection.lock().expect("sqlite lock");
        Ok(connection.execute(
            "DELETE FROM notes WHERE id=?1 AND workspace_id IS ?2",
            params![
                id.to_string(),
                workspace.map(|workspace| workspace.to_string())
            ],
        )? > 0)
    }

    pub fn brain_note_workspaces(&self, brain: SessionId) -> Result<Vec<WorkspaceId>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut stmt = connection.prepare(
            "SELECT w.id FROM workspaces w
             WHERE w.internal_brain = 0 AND w.id IN (
                SELECT workspace_id FROM sessions WHERE id=?1
                UNION SELECT t.workspace_id FROM tickets t
                   JOIN requirements r ON r.id=t.requirement_id WHERE r.brain_session_id=?1
                UNION SELECT json_extract(a.value, '$.workspace') FROM requirements r,
                   json_each(r.acceptance) a WHERE r.brain_session_id=?1
             ) ORDER BY w.name, w.id",
        )?;
        stmt.query_map([brain.to_string()], |row| {
            Uuid::parse_str(&row.get::<_, String>(0)?).map_err(conversion_error)
        })?
        .collect()
    }

    /// Paths whose change makes a ticket in this workspace sensitive (R2).
    pub fn sensitive_paths(&self, workspace: WorkspaceId) -> Result<Vec<String>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let text: Option<String> = connection
            .query_row(
                "SELECT sensitive_paths FROM workspaces WHERE id=?1",
                [workspace.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(text
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default())
    }

    pub fn set_sensitive_paths(&self, workspace: WorkspaceId, paths: &[String]) -> Result<bool> {
        let connection = self.connection.lock().expect("sqlite lock");
        let text = serde_json::to_string(paths).unwrap_or_else(|_| "[]".to_owned());
        Ok(connection.execute(
            "UPDATE workspaces SET sensitive_paths=?2 WHERE id=?1",
            params![workspace.to_string(), text],
        )? > 0)
    }
}
