use super::*;
use serde::{Deserialize, Serialize};
use tendly_domain::{NoteKind, RequirementId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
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

    fn parse(value: &str) -> Option<Self> {
        match value {
            "person" => Some(Self::Person),
            "confirmed_inference" => Some(Self::ConfirmedInference),
            _ => None,
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct NoteInput {
    pub content: String,
    pub reason: String,
    pub source: NoteSource,
    #[serde(default)]
    pub kind: NoteKind,
    /// The requirement this note belongs to, when it is a decision about one
    /// piece of work rather than about the workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirement_id: Option<RequirementId>,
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
            "SELECT id, content, reason, source, kind, requirement_id, updated_at FROM notes
             WHERE workspace_id IS ?1 ORDER BY updated_at DESC, id",
        )?;
        stmt.query_map([workspace.map(|id| id.to_string())], |row| {
            note_row(row, workspace)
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
            "UPDATE notes SET content=?3, reason=?4, source=?5, kind=?6,
                requirement_id=?7, updated_at=?8
             WHERE id=?1 AND workspace_id IS ?2"
        } else {
            "INSERT INTO notes
                (id, workspace_id, content, reason, source, kind, requirement_id, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
        };
        let count = connection.execute(
            sql,
            params![
                note.id.to_string(),
                workspace.map(|workspace| workspace.to_string()),
                note.input.content,
                note.input.reason,
                note.input.source.as_str(),
                note.input.kind.as_str(),
                note.input
                    .requirement_id
                    .map(|requirement| requirement.to_string()),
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

fn note_row(row: &rusqlite::Row<'_>, workspace: Option<WorkspaceId>) -> rusqlite::Result<Note> {
    let source = row.get::<_, String>(3)?;
    let kind = row.get::<_, String>(4)?;
    Ok(Note {
        id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(conversion_error)?,
        workspace_id: workspace,
        input: NoteInput {
            content: row.get(1)?,
            reason: row.get(2)?,
            source: NoteSource::parse(&source).ok_or(rusqlite::Error::InvalidQuery)?,
            kind: NoteKind::parse(&kind).ok_or(rusqlite::Error::InvalidQuery)?,
            requirement_id: row
                .get::<_, Option<String>>(5)?
                .map(|id| Uuid::parse_str(&id).map_err(conversion_error))
                .transpose()?,
        },
        updated_at: row.get(6)?,
    })
}
