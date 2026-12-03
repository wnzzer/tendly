use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteSource {
    Person,
    ConfirmedInference,
}

impl NoteSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::ConfirmedInference => "confirmed_inference",
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct NoteInput {
    pub content: String,
    pub reason: String,
    pub source: NoteSource,
}

#[derive(Serialize)]
pub struct Note {
    pub id: Uuid,
    pub workspace_id: Option<WorkspaceId>,
    #[serde(flatten)]
    pub input: NoteInput,
    pub updated_at: String,
}

impl Store {
    pub fn notes(&self, workspace: Option<WorkspaceId>) -> Result<Vec<Note>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut stmt = connection.prepare(
            "SELECT id, content, reason, source, updated_at FROM notes
             WHERE workspace_id IS ?1 ORDER BY updated_at DESC, id",
        )?;
        stmt.query_map([workspace.map(|id| id.to_string())], |row| {
            Ok(Note {
                id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(conversion_error)?,
                workspace_id: workspace,
                input: NoteInput {
                    content: row.get(1)?,
                    reason: row.get(2)?,
                    source: match row.get::<_, String>(3)?.as_str() {
                        "person" => NoteSource::Person,
                        "confirmed_inference" => NoteSource::ConfirmedInference,
                        _ => return Err(rusqlite::Error::InvalidQuery),
                    },
                },
                updated_at: row.get(4)?,
            })
        })?
        .collect()
    }

    pub fn save_note(
        &self,
        workspace: Option<WorkspaceId>,
        id: Option<Uuid>,
        input: NoteInput,
    ) -> Result<Option<Note>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let note = Note {
            id: id.unwrap_or_else(Uuid::new_v4),
            workspace_id: workspace,
            input,
            updated_at: Utc::now().to_rfc3339(),
        };
        let sql = if id.is_some() {
            "UPDATE notes SET content=?3, reason=?4, source=?5, updated_at=?6
             WHERE id=?1 AND workspace_id IS ?2"
        } else {
            "INSERT INTO notes(id, workspace_id, content, reason, source, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
        };
        let count = connection.execute(
            sql,
            params![
                note.id.to_string(),
                workspace.map(|workspace| workspace.to_string()),
                note.input.content,
                note.input.reason,
                note.input.source.as_str(),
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
}
