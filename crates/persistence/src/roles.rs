//! Sessions' parts in supervised work (worker or brain) and the reports
//! workers make about how their work stands.

use super::*;
use tendly_domain::{AgentReport, AgentRole, ReportState, TicketId, WorkerTurn};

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

    /// Sessions with this role and archive state, oldest first.
    pub fn sessions_with_role(&self, role: AgentRole, archived: bool) -> Result<Vec<SessionId>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "SELECT r.session_id FROM session_roles r JOIN sessions s ON s.id=r.session_id WHERE r.role=?1 AND (s.archived_at IS NOT NULL)=?2 ORDER BY s.created_at",
        )?;
        statement
            .query_map(params![role.as_str(), archived], |row| {
                row.get::<_, String>(0)
            })?
            .map(|id| id.and_then(|id| Uuid::parse_str(&id).map_err(conversion_error)))
            .collect()
    }

    pub fn add_report(&self, session: SessionId, report: NewReport<'_>) -> Result<AgentReport> {
        self.add_report_caused_by(session, report, None)
    }

    pub fn add_report_caused_by(
        &self,
        session: SessionId,
        report: NewReport<'_>,
        cause: Option<&tendly_domain::Ref>,
    ) -> Result<AgentReport> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let result = insert_report(&tx, session, report, cause)?;
        tx.commit()?;
        Ok(result)
    }

    /// Save the stall and its optional notification in one transaction.
    pub fn save_worker_stall(
        &self,
        ticket: &tendly_domain::Ticket,
        report: Option<NewReport<'_>>,
    ) -> Result<()> {
        let Some(session) = ticket.session_id else {
            return Ok(());
        };
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let updated = tx.execute(
            "UPDATE tickets SET stall=?3, updated_at=?4 WHERE id=?1 AND session_id=?2 AND stage='running'",
            params![ticket.id.to_string(), session.to_string(),
                ticket.stall.as_ref().map(serde_json::to_string).transpose().map_err(conversion_error)?, ticket.updated_at.to_rfc3339()],
        )?;
        if updated > 0
            && let Some(report) = report
        {
            insert_report(&tx, session, report, None)?;
        }
        tx.commit()
    }

    /// A session's newest reports, at most `limit`, oldest first.
    pub fn reports(&self, session: SessionId, limit: usize) -> Result<Vec<AgentReport>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "SELECT id,state,summary,detail,question,created_at FROM agent_reports WHERE session_id=?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let mut reports = statement
            .query_map(params![session.to_string(), limit as i64], |row| {
                report_row(session, row)
            })?
            .collect::<Result<Vec<_>>>()?;
        reports.reverse();
        Ok(reports)
    }

    pub fn latest_worker_report(&self, session: SessionId) -> Result<Option<AgentReport>> {
        self.latest_report_besides(session, None)
    }

    /// The same, passing over what Tendly noted of a worker that was held up.
    pub fn latest_report_said(&self, session: SessionId) -> Result<Option<AgentReport>> {
        self.latest_report_besides(session, Some(crate::STALL_DETAIL_PREFIX))
    }

    fn latest_report_besides(
        &self,
        session: SessionId,
        noted: Option<&str>,
    ) -> Result<Option<AgentReport>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                "SELECT id,state,summary,detail,question,created_at FROM agent_reports
                 WHERE session_id=?1 AND instr(summary, ?2)!=1
                   AND coalesce(instr(detail, ?3), 0)!=1
                   AND (?4 IS NULL OR coalesce(instr(detail, ?4), 0)!=1) ORDER BY id DESC LIMIT 1",
                params![
                    session.to_string(),
                    crate::WATCHDOG_NOTICE_PREFIX,
                    crate::APPROVAL_DETAIL_PREFIX,
                    noted,
                ],
                |row| report_row(session, row),
            )
            .optional()
    }

    pub fn report(&self, id: i64) -> Result<Option<AgentReport>> {
        self.connection.lock().expect("sqlite lock").query_row(
            "SELECT id,state,summary,detail,question,created_at,session_id FROM agent_reports WHERE id=?1",
            [id],
            |row| report_row(parse_uuid(row.get(6)?)?, row),
        ).optional()
    }

    /// A session's newest report in `state`, if any: what a worker said when
    /// it handed its work over, even after later progress reports.
    pub fn last_report_in_state(
        &self,
        session: SessionId,
        state: ReportState,
    ) -> Result<Option<AgentReport>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                "SELECT id,state,summary,detail,question,created_at FROM agent_reports WHERE session_id=?1 AND state=?2 ORDER BY id DESC LIMIT 1",
                params![session.to_string(), state.as_str()],
                |row| report_row(session, row),
            )
            .optional()
    }

    /// The ready report pinned when this ticket was delivered, if known.
    pub fn delivery_report(&self, ticket: TicketId) -> Result<Option<AgentReport>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                "SELECT r.id,r.state,r.summary,r.detail,r.question,r.created_at,r.session_id
                 FROM tickets t JOIN agent_reports r ON r.id=t.delivery_report_id
                 WHERE t.id=?1 AND t.stage='delivered'",
                [ticket.to_string()],
                |row| report_row(parse_uuid(row.get(6)?)?, row),
            )
            .optional()
    }

    pub fn add_worker_turn(&self, session: SessionId, turn: &WorkerTurn) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "INSERT INTO worker_turns (session_id,started_at,ended_at,status,reported,reminded) VALUES (?1,?2,?3,?4,?5,?6)",
            params![
                session.to_string(),
                turn.started_at.to_rfc3339(),
                turn.ended_at.to_rfc3339(),
                turn.status,
                turn.reported as i64,
                turn.reminded as i64,
            ],
        )?;
        Ok(())
    }

    pub fn last_worker_turn(&self, session: SessionId) -> Result<Option<WorkerTurn>> {
        let time = |text: String| {
            DateTime::parse_from_rfc3339(&text)
                .map(|time| time.with_timezone(&Utc))
                .map_err(conversion_error)
        };
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                "SELECT started_at,ended_at,status,reported,reminded FROM worker_turns WHERE session_id=?1 ORDER BY id DESC LIMIT 1",
                [session.to_string()],
                |row| {
                    Ok(WorkerTurn {
                        started_at: time(row.get(0)?)?,
                        ended_at: time(row.get(1)?)?,
                        status: row.get(2)?,
                        reported: row.get::<_, i64>(3)? != 0,
                        reminded: row.get::<_, i64>(4)? != 0,
                    })
                },
            )
            .optional()
    }
}

pub(crate) fn report_row(
    session: SessionId,
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<AgentReport> {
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
}

pub(crate) fn insert_report(
    tx: &rusqlite::Transaction<'_>,
    session: SessionId,
    report: NewReport<'_>,
    cause: Option<&tendly_domain::Ref>,
) -> Result<AgentReport> {
    let created_at = Utc::now();
    tx.execute(
            "INSERT INTO agent_reports (session_id,state,summary,detail,question,created_at,review_repair)
             VALUES (?1,?2,?3,?4,?5,?6,CASE WHEN ?2 IN ('ready','waiting') THEN EXISTS (
                SELECT 1 FROM tickets t, json_each(t.acceptance) c
                JOIN routed_messages m ON m.ref='message:' || json_extract(c.value, '$.review_retry.repair_message')
                WHERE t.session_id=?1 AND t.stage='review' AND m.delivery IN ('dispatching','delivered')
             ) ELSE 0 END)",
            params![
                session.to_string(),
                report.state.as_str(),
                report.summary,
                report.detail,
                report.question,
                created_at.to_rfc3339(),
            ],
        )?;
    let id = tx.last_insert_rowid();
    if let Some(cause) = cause {
        tx.execute(
            "UPDATE orchestration_events SET caused_by=?2 WHERE object_ref=?1 AND kind='report'",
            params![
                tendly_domain::Ref::report(id).to_string(),
                cause.to_string()
            ],
        )?;
    }
    Ok(AgentReport {
        id,
        session_id: session,
        state: report.state,
        summary: report.summary.to_owned(),
        detail: report.detail.map(str::to_owned),
        question: report.question.map(str::to_owned),
        created_at,
    })
}
