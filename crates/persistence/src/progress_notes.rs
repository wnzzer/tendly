//! A ticket's progress note, kept by Tendly for the next worker.

use super::*;
use serde::Serialize;
use tendly_domain::TicketId;

/// The note's fields, in the order they are shown and handed over.
pub const PROGRESS_FIELDS: [&str; 5] = ["done", "current", "next", "findings", "uncommitted"];

/// What a worker sends: a field it leaves out keeps its text, an empty one
/// clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgressUpdate {
    pub done: Option<String>,
    pub current: Option<String>,
    pub next: Option<String>,
    pub findings: Option<String>,
    pub uncommitted: Option<String>,
}

impl ProgressUpdate {
    pub fn is_empty(&self) -> bool {
        self.done.is_none()
            && self.current.is_none()
            && self.next.is_none()
            && self.findings.is_none()
            && self.uncommitted.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProgressNote {
    pub ticket_id: TicketId,
    pub done: String,
    pub current: String,
    pub next: String,
    pub findings: String,
    pub uncommitted: String,
    /// The worker session that wrote it last.
    pub session_id: Option<SessionId>,
    /// How many updates it has had.
    pub revision: i64,
    pub updated_at: DateTime<Utc>,
}

impl ProgressNote {
    /// Whether no field has any text.
    pub fn is_blank(&self) -> bool {
        PROGRESS_FIELDS
            .iter()
            .all(|field| self.field(field).trim().is_empty())
    }

    pub fn field(&self, name: &str) -> &str {
        match name {
            "done" => &self.done,
            "current" => &self.current,
            "next" => &self.next,
            "findings" => &self.findings,
            _ => &self.uncommitted,
        }
    }
}

const COLUMNS: &str =
    "ticket_id,done,current_step,next_step,findings,uncommitted,session_id,revision,updated_at";

fn note_row(row: &rusqlite::Row<'_>) -> Result<ProgressNote> {
    Ok(ProgressNote {
        ticket_id: parse_uuid(row.get(0)?)?,
        done: row.get(1)?,
        current: row.get(2)?,
        next: row.get(3)?,
        findings: row.get(4)?,
        uncommitted: row.get(5)?,
        session_id: row
            .get::<_, Option<String>>(6)?
            .map(parse_uuid)
            .transpose()?,
        revision: row.get(7)?,
        updated_at: parse_time(row.get(8)?)?,
    })
}

impl Store {
    pub fn progress_note(&self, ticket: TicketId) -> Result<Option<ProgressNote>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                &format!("SELECT {COLUMNS} FROM ticket_progress_notes WHERE ticket_id=?1"),
                [ticket.to_string()],
                note_row,
            )
            .optional()
    }

    /// Apply a worker's update to its ticket's note. The ticket is the one
    /// `session` currently works on; none when it works on no ticket (a
    /// worker that was replaced writes nothing).
    pub fn update_progress_note(
        &self,
        session: SessionId,
        update: &ProgressUpdate,
    ) -> Result<Option<ProgressNote>> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(ticket) = tx
            .query_row(
                "SELECT id FROM tickets WHERE session_id=?1",
                [session.to_string()],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let now = Utc::now().to_rfc3339();
        tx.execute(
            "INSERT OR IGNORE INTO ticket_progress_notes (ticket_id, revision, updated_at) VALUES (?1, 0, ?2)",
            params![ticket, now],
        )?;
        tx.execute(
            "UPDATE ticket_progress_notes SET
                done=COALESCE(?2, done), current_step=COALESCE(?3, current_step),
                next_step=COALESCE(?4, next_step), findings=COALESCE(?5, findings),
                uncommitted=COALESCE(?6, uncommitted),
                session_id=?7, revision=revision+1, updated_at=?8
             WHERE ticket_id=?1",
            params![
                ticket,
                update.done,
                update.current,
                update.next,
                update.findings,
                update.uncommitted,
                session.to_string(),
                now,
            ],
        )?;
        let note = tx.query_row(
            &format!("SELECT {COLUMNS} FROM ticket_progress_notes WHERE ticket_id=?1"),
            [ticket],
            note_row,
        )?;
        tx.commit()?;
        Ok(Some(note))
    }
}
