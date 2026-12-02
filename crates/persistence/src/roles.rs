//! Sessions' parts in supervised work (worker or brain) and the reports
//! workers make about how their work stands.

use super::*;
use tendly_domain::{AgentReport, AgentRole, ReportState};

/// What a worker reports, before it is stored.
pub struct NewReport<'a> {
    pub state: ReportState,
    pub summary: &'a str,
    pub detail: Option<&'a str>,
    pub question: Option<&'a str>,
}

impl Store {
    pub fn session_role(&self, id: SessionId) -> Result<Option<AgentRole>> {
        let role: Option<String> = self
            .connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                "SELECT role FROM session_roles WHERE session_id=?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(role.as_deref().and_then(AgentRole::parse))
    }

    /// Give a session a role, or `None` to make it an ordinary session again.
    /// False when there is no such session.
    pub fn set_session_role(&self, id: SessionId, role: Option<AgentRole>) -> Result<bool> {
        let connection = self.connection.lock().expect("sqlite lock");
        let exists = connection
            .query_row(
                "SELECT 1 FROM sessions WHERE id=?1",
                [id.to_string()],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !exists {
            return Ok(false);
        }
        match role {
            None => connection.execute(
                "DELETE FROM session_roles WHERE session_id=?1",
                [id.to_string()],
            )?,
            Some(role) => connection.execute(
                "INSERT INTO session_roles (session_id,role) VALUES (?1,?2) ON CONFLICT(session_id) DO UPDATE SET role=excluded.role",
                params![id.to_string(), role.as_str()],
            )?,
        };
        Ok(true)
    }

    pub fn add_report(&self, session: SessionId, report: NewReport<'_>) -> Result<AgentReport> {
        let created_at = Utc::now();
        let connection = self.connection.lock().expect("sqlite lock");
        connection.execute(
            "INSERT INTO agent_reports (session_id,state,summary,detail,question,created_at) VALUES (?1,?2,?3,?4,?5,?6)",
            params![
                session.to_string(),
                report.state.as_str(),
                report.summary,
                report.detail,
                report.question,
                created_at.to_rfc3339(),
            ],
        )?;
        Ok(AgentReport {
            id: connection.last_insert_rowid(),
            session_id: session,
            state: report.state,
            summary: report.summary.to_owned(),
            detail: report.detail.map(str::to_owned),
            question: report.question.map(str::to_owned),
            created_at,
        })
    }

    /// A session's newest reports, at most `limit`, oldest first.
    pub fn reports(&self, session: SessionId, limit: usize) -> Result<Vec<AgentReport>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "SELECT id,state,summary,detail,question,created_at FROM agent_reports WHERE session_id=?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let mut reports = statement
            .query_map(params![session.to_string(), limit as i64], |row| {
                let state: String = row.get(1)?;
                let created: String = row.get(5)?;
                Ok(AgentReport {
                    id: row.get(0)?,
                    session_id: session,
                    state: ReportState::parse(&state).ok_or_else(|| {
                        conversion_error(std::io::Error::other(format!(
                            "unknown report state {state:?}"
                        )))
                    })?,
                    summary: row.get(2)?,
                    detail: row.get(3)?,
                    question: row.get(4)?,
                    created_at: DateTime::parse_from_rfc3339(&created)
                        .map_err(conversion_error)?
                        .with_timezone(&Utc),
                })
            })?
            .collect::<Result<Vec<_>>>()?;
        reports.reverse();
        Ok(reports)
    }
}
