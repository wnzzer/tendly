//! The super agent's ledger: requirements and their tickets. Small lists
//! (conditions, dependencies, scope) are kept as JSON in their row.

use super::*;
use tendly_domain::{
    Acceptance, Deliverable, IntegrationTarget, Ref, RefKind, Requirement, RequirementId,
    RequirementStatus, Ticket, TicketId, TicketStage,
};

const REQUIREMENT_COLUMNS: &str =
    "id,brain_session_id,title,goal,priority,status,acceptance,created_at,updated_at";
const TICKET_COLUMNS: &str = "id,requirement_id,key,title,task,deliverable,stage,provider,endpoint_id,model,workspace_id,isolated,scope,depends_on,acceptance,session_id,created_by,created_at,updated_at,stall,restarts,base,push_to,effort,review_base,review,kind,follow_up_to,risk,forced,stall_recoveries,routing,integration,codex_fast,machine";

/// A value stored as its serde name: `"draft"`, not `"\"draft\""`.
fn name<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}
fn from_name<T: serde::de::DeserializeOwned>(text: String) -> rusqlite::Result<T> {
    serde_json::from_value(serde_json::Value::String(text)).map_err(conversion_error)
}
fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "[]".to_owned())
}
fn from_json<T: serde::de::DeserializeOwned>(text: String) -> rusqlite::Result<T> {
    serde_json::from_str(&text).map_err(conversion_error)
}
fn uuid(text: String) -> rusqlite::Result<Uuid> {
    Uuid::parse_str(&text).map_err(conversion_error)
}
fn time(text: String) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&text)
        .map(|time| time.with_timezone(&Utc))
        .map_err(conversion_error)
}

fn requirement_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Requirement> {
    Ok(Requirement {
        id: uuid(row.get(0)?)?,
        brain_session_id: uuid(row.get(1)?)?,
        title: row.get(2)?,
        goal: row.get(3)?,
        priority: row.get(4)?,
        status: from_name::<RequirementStatus>(row.get(5)?)?,
        acceptance: from_json(row.get(6)?)?,
        created_at: time(row.get(7)?)?,
        updated_at: time(row.get(8)?)?,
    })
}

fn ticket_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Ticket> {
    Ok(Ticket {
        id: uuid(row.get(0)?)?,
        requirement_id: uuid(row.get(1)?)?,
        key: row.get(2)?,
        title: row.get(3)?,
        task: row.get(4)?,
        deliverable: from_name::<Deliverable>(row.get(5)?)?,
        stage: from_name::<TicketStage>(row.get(6)?)?,
        provider: from_name::<ProviderKind>(row.get(7)?)?,
        endpoint_id: row.get::<_, Option<String>>(8)?.map(uuid).transpose()?,
        model: row.get(9)?,
        machine: row.get::<_, Option<String>>(34)?.map(uuid).transpose()?,
        effort: row.get(23)?,
        codex_fast: row.get(33)?,
        review_base: row.get(24)?,
        review: row.get(25)?,
        integration: row.get::<_, i64>(32)? != 0,
        kind: row.get(26)?,
        follow_up_to: row.get::<_, Option<String>>(27)?.map(uuid).transpose()?,
        stall_recoveries: from_json(row.get(30)?)?,
        workspace_id: uuid(row.get(10)?)?,
        isolated: row.get::<_, i64>(11)? != 0,
        scope: from_json(row.get(12)?)?,
        depends_on: from_json(row.get(13)?)?,
        acceptance: from_json(row.get(14)?)?,
        session_id: row.get::<_, Option<String>>(15)?.map(uuid).transpose()?,
        created_by: row.get(16)?,
        created_at: time(row.get(17)?)?,
        updated_at: time(row.get(18)?)?,
        stall: row
            .get::<_, Option<String>>(19)?
            .map(from_json)
            .transpose()?,
        restarts: from_json(row.get(20)?)?,
        base: row.get(21)?,
        push_to: from_json(row.get(22)?)?,
        risk_record: row
            .get::<_, Option<String>>(28)?
            .map(from_json)
            .transpose()?,
        forced: row
            .get::<_, Option<String>>(29)?
            .map(from_json)
            .transpose()?,
        routing: from_json(row.get(31)?)?,
    })
}

fn conditions_before(connection: &Connection, target: &Ref) -> Result<Vec<Acceptance>> {
    let table = if target.kind == RefKind::Ticket {
        "tickets"
    } else {
        "requirements"
    };
    let value: Option<String> = connection
        .query_row(
            &format!("SELECT acceptance FROM {table} WHERE id=?1"),
            [&target.id],
            |row| row.get(0),
        )
        .optional()?;
    value
        .map(from_json)
        .transpose()
        .map(Option::unwrap_or_default)
}

fn insert_ticket(connection: &Connection, ticket: &Ticket, position: i64) -> Result<()> {
    connection.execute(
        &format!("INSERT INTO tickets ({TICKET_COLUMNS},position) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36)"),
        params![
            ticket.id.to_string(),
            ticket.requirement_id.to_string(),
            ticket.key,
            ticket.title,
            ticket.task,
            name(&ticket.deliverable),
            name(&ticket.stage),
            name(&ticket.provider),
            ticket.endpoint_id.map(|id| id.to_string()),
            ticket.model,
            ticket.workspace_id.to_string(),
            ticket.isolated as i64,
            json(&ticket.scope),
            json(&ticket.depends_on),
            json(&ticket.acceptance),
            ticket.session_id.map(|id| id.to_string()),
            ticket.created_by,
            ticket.created_at.to_rfc3339(),
            ticket.updated_at.to_rfc3339(),
            ticket.stall.as_ref().map(json),
            json(&ticket.restarts),
            ticket.base,
            json(&ticket.push_to),
            ticket.effort,
            ticket.review_base,
            ticket.review,
            ticket.kind,
            ticket.follow_up_to.map(|id| id.to_string()),
            ticket.risk_record.as_ref().map(json),
            ticket.forced.as_ref().map(json),
            json(&ticket.stall_recoveries),
            json(&ticket.routing),
            ticket.integration as i64,
            ticket.codex_fast,
            ticket.machine.map(|id| id.to_string()),
            position,
        ],
    )?;
    orchestration_refs::sync_conditions(
        connection,
        &Ref::uuid(RefKind::Ticket, ticket.id),
        &ticket.acceptance,
        &[],
    )
}

impl Store {
    /// Claim an attempt before touching the native process. The budget belongs
    /// to the ticket and survives replacing its worker or restarting Tendly.
    pub fn claim_stall_recovery(
        &self,
        ticket: TicketId,
        attempt: &tendly_domain::StallRecovery,
    ) -> Result<bool> {
        let conn = self.connection.lock().expect("sqlite lock");
        Ok(conn.execute(
            "UPDATE tickets SET stall_recoveries=json_insert(stall_recoveries, '$[#]', json(?3))
             WHERE id=?1 AND session_id=?2 AND stage='running' AND stall IS NULL
               AND json_array_length(stall_recoveries)<2",
            params![
                ticket.to_string(),
                attempt.session_id.to_string(),
                json(attempt)
            ],
        )? == 1)
    }

    /// A final watchdog stall and its one decision report must survive together.
    pub fn block_stalled_worker(
        &self,
        ticket: TicketId,
        stall: &tendly_domain::Stall,
    ) -> Result<bool> {
        let mut conn = self.connection.lock().expect("sqlite lock");
        let tx = conn.transaction()?;
        let session = stall.session_id.to_string();
        let at = stall.since.to_rfc3339();
        if tx.execute(
            "UPDATE tickets SET stall=?3, updated_at=?4
             WHERE id=?1 AND session_id=?2 AND stage='running' AND stall IS NULL",
            params![ticket.to_string(), session, json(stall), at],
        )? != 1
        {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO agent_reports (session_id,state,summary,detail,created_at)
             VALUES (?1,'blocked',?2,?3,?4)",
            params![
                session,
                format!("{WATCHDOG_NOTICE_PREFIX}{}", stall.reason),
                stall.detail,
                at,
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// A requirement and its tickets, together or not at all.
    pub fn create_plan(&self, requirement: &Requirement, tickets: &[Ticket]) -> Result<()> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            &format!("INSERT INTO requirements ({REQUIREMENT_COLUMNS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)"),
            params![
                requirement.id.to_string(),
                requirement.brain_session_id.to_string(),
                requirement.title,
                requirement.goal,
                requirement.priority,
                name(&requirement.status),
                json(&requirement.acceptance),
                requirement.created_at.to_rfc3339(),
                requirement.updated_at.to_rfc3339(),
            ],
        )?;
        orchestration_refs::sync_conditions(
            &tx,
            &Ref::uuid(RefKind::Requirement, requirement.id),
            &requirement.acceptance,
            &[],
        )?;
        for (position, ticket) in tickets.iter().enumerate() {
            insert_ticket(&tx, ticket, position as i64)?;
        }
        tx.commit()
    }

    /// One more ticket, after the requirement's others.
    pub fn add_ticket(&self, ticket: &Ticket) -> Result<()> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let next: i64 = tx.query_row(
            "SELECT COALESCE(MAX(position),-1)+1 FROM tickets WHERE requirement_id=?1",
            [ticket.requirement_id.to_string()],
            |row| row.get(0),
        )?;
        insert_ticket(&tx, ticket, next)?;
        tx.commit()
    }

    pub fn requirement(&self, id: RequirementId) -> Result<Option<Requirement>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                &format!("SELECT {REQUIREMENT_COLUMNS} FROM requirements WHERE id=?1"),
                [id.to_string()],
                requirement_row,
            )
            .optional()
    }

    /// A brain's requirements, highest priority first, then oldest.
    pub fn requirements_of(&self, brain: SessionId) -> Result<Vec<Requirement>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {REQUIREMENT_COLUMNS} FROM requirements WHERE brain_session_id=?1 ORDER BY priority DESC, created_at"
        ))?;
        statement
            .query_map([brain.to_string()], requirement_row)?
            .collect()
    }

    pub fn update_requirement(&self, requirement: &Requirement) -> Result<()> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let target = Ref::uuid(RefKind::Requirement, requirement.id);
        let prior = conditions_before(&tx, &target)?;
        let updated = tx.execute(
            "UPDATE requirements SET title=?2,goal=?3,priority=?4,status=?5,acceptance=?6,updated_at=?7 WHERE id=?1",
            params![
                requirement.id.to_string(),
                requirement.title,
                requirement.goal,
                requirement.priority,
                name(&requirement.status),
                json(&requirement.acceptance),
                requirement.updated_at.to_rfc3339(),
            ],
        )?;
        if updated != 0 {
            orchestration_refs::sync_conditions(&tx, &target, &requirement.acceptance, &prior)?;
        }
        tx.commit()
    }

    pub fn ticket(&self, id: TicketId) -> Result<Option<Ticket>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                &format!("SELECT {TICKET_COLUMNS} FROM tickets WHERE id=?1"),
                [id.to_string()],
                ticket_row,
            )
            .optional()
    }

    /// A requirement's tickets, in plan order.
    pub fn tickets_of(&self, requirement: RequirementId) -> Result<Vec<Ticket>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {TICKET_COLUMNS} FROM tickets WHERE requirement_id=?1 ORDER BY position"
        ))?;
        statement
            .query_map([requirement.to_string()], ticket_row)?
            .collect()
    }

    /// The ticket a worker session has, if any.
    pub fn ticket_of_session(&self, session: SessionId) -> Result<Option<Ticket>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                &format!("SELECT {TICKET_COLUMNS} FROM tickets WHERE session_id=?1"),
                [session.to_string()],
                ticket_row,
            )
            .optional()
    }

    /// Everything about a ticket but which requirement it belongs to, its
    /// key and when it was made.
    pub fn dependencies_delivered(&self, dependencies: &[TicketId]) -> Result<bool> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut delivered =
            connection.prepare("SELECT 1 FROM tickets WHERE id=?1 AND stage='delivered'")?;
        for id in dependencies {
            if !delivered.exists([id.to_string()])? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn update_ticket(&self, ticket: &Ticket) -> Result<()> {
        self.update_ticket_with_report(ticket, None).map(|_| ())
    }

    /// A supplied confirmation is the ready report the caller saw (which may
    /// be absent on a legacy ticket). A later automatic delivery must still
    /// agree with that confirmation. False means the review must be refreshed.
    pub fn update_ticket_with_report(
        &self,
        ticket: &Ticket,
        confirmation: Option<Option<i64>>,
    ) -> Result<bool> {
        self.write_ticket(ticket, confirmation, None)
            .map(|result| result.is_some())
    }

    /// Commit a check result only for the worker and ready report it checked.
    /// None means the round is stale; Some says whether it delivered.
    pub fn update_ticket_for_check(
        &self,
        ticket: &Ticket,
        ready: Option<i64>,
    ) -> Result<Option<bool>> {
        self.write_ticket(ticket, None, Some(ready))
    }

    fn write_ticket(
        &self,
        ticket: &Ticket,
        confirmation: Option<Option<i64>>,
        checked_report: Option<Option<i64>>,
    ) -> Result<Option<bool>> {
        // Preserve the acceptance timestamp for an already delivered ticket.
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let target = Ref::uuid(RefKind::Ticket, ticket.id);
        let session = ticket.session_id.map(|id| id.to_string());
        let mut stage = ticket.stage;
        let mut report_to_pin = None;
        if checked_report.is_some() || confirmation.is_some() || stage == TicketStage::Delivered {
            let review = tx.query_row(
                "SELECT t.stage, t.delivery_report_id, t.review_report_confirmed,
                        (SELECT id FROM agent_reports WHERE session_id=t.session_id AND state='ready' ORDER BY id DESC LIMIT 1)
                 FROM tickets t WHERE t.id=?1 AND t.session_id IS ?2",
                params![ticket.id.to_string(), session],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?, row.get::<_, bool>(2)?, row.get::<_, Option<i64>>(3)?)),
            ).optional()?;
            if let Some((current, pinned, confirmed, latest)) = review {
                if checked_report.is_some_and(|id| id != latest)
                    || (checked_report.is_some()
                        && matches!(current.as_str(), "draft" | "cancelled" | "delivered"))
                {
                    return Ok(None);
                }
                if current == "review" {
                    let expected = confirmation.or(confirmed.then_some(pinned));
                    if expected.is_some_and(|id| id != latest) {
                        if checked_report.is_none() {
                            return Ok(None);
                        }
                        // Fresh automated results may be recorded pending a
                        // new confirmation of the ready report by the person.
                        stage = TicketStage::Review;
                    }
                    report_to_pin = latest;
                } else if confirmation.is_some()
                    || (checked_report.is_some() && stage == TicketStage::Delivered)
                {
                    return Ok(None);
                }
            } else if confirmation.is_some() || checked_report.is_some() {
                return Ok(None);
            }
        }
        let prior = conditions_before(&tx, &target)?;
        // The delivery trigger links to the last acceptance event.
        orchestration_refs::sync_conditions(&tx, &target, &ticket.acceptance, &prior)?;
        let updated = tx.execute(
            "UPDATE tickets SET title=?2,task=?3,deliverable=?4,stage=?5,provider=?6,endpoint_id=?7,model=?8,workspace_id=?9,isolated=?10,scope=?11,depends_on=?12,acceptance=?13,session_id=?14,updated_at=CASE WHEN stage='delivered' AND ?5='delivered' THEN updated_at ELSE ?15 END,stall=?16,restarts=?17,base=?18,push_to=?19,effort=?20,review_base=?21,review=?22,risk=?25,forced=?26,
                delivery_report_id=CASE
                    WHEN stage='review' AND (?23 OR ?5='delivered') THEN ?24
                    WHEN stage='review' AND ?5!='review' THEN NULL
                    ELSE delivery_report_id END,
                review_report_confirmed=CASE
                    WHEN stage='review' AND ?5='review' THEN review_report_confirmed OR ?23
                    ELSE 0 END, routing=?27, integration=?28, codex_fast=?29, machine=?30
             WHERE id=?1",
            params![
                ticket.id.to_string(),
                ticket.title,
                ticket.task,
                name(&ticket.deliverable),
                name(&stage),
                name(&ticket.provider),
                ticket.endpoint_id.map(|id| id.to_string()),
                ticket.model,
                ticket.workspace_id.to_string(),
                ticket.isolated as i64,
                json(&ticket.scope),
                json(&ticket.depends_on),
                json(&ticket.acceptance),
                session,
                ticket.updated_at.to_rfc3339(),
                ticket.stall.as_ref().map(json),
                json(&ticket.restarts),
                ticket.base,
                json(&ticket.push_to),
                ticket.effort,
                ticket.review_base,
                ticket.review,
                confirmation.is_some(),
                report_to_pin,
                ticket.risk_record.as_ref().map(json),
                ticket.forced.as_ref().map(json),
                json(&ticket.routing),
                ticket.integration as i64,
            ticket.codex_fast,
            ticket.machine.map(|id| id.to_string()),
            ],
        )?;
        if updated == 0 {
            return Ok(None);
        }
        tx.commit()?;
        Ok(Some(stage == TicketStage::Delivered))
    }
}

/// A report a brain has not been told yet, with the ticket it is about.
#[derive(Debug, Clone)]
pub struct PendingReport {
    pub report: tendly_domain::AgentReport,
    pub ticket_id: TicketId,
    pub requirement_id: RequirementId,
    pub key: String,
    pub title: String,
    /// The client of the worker that reported, which is not the ticket's
    /// current one when a restart has replaced it since.
    pub provider: ProviderKind,
    /// The worktree the reporting worker runs in, if any.
    pub checkout_path: Option<String>,
    /// The ticket has moved on to a worker started by a restart since this
    /// report was made. It is still delivered, so nothing is lost, and the
    /// brain is told not to treat it as the current worker's word.
    pub superseded: bool,
}

// Native approvals historically use a progress row with this server-owned
// detail prefix. Keep those rows actionable across upgrades and restarts.
pub const APPROVAL_DETAIL_PREFIX: &str = "Native request data (for reference only): ";
const APPROVAL_REPORT: &str = "(w.superseded_by IS NULL AND r.state='progress' AND substr(r.detail, 1, length(:approval))=:approval)";
pub const WATCHDOG_NOTICE_PREFIX: &str = "Tendly watchdog: ";
pub const STALL_DETAIL_PREFIX: &str = "Noted by Tendly. ";

const DECISION_REPORT: &str = "(r.review_repair=0 AND (r.state IN ('ready','blocked','failed') OR (r.state='waiting' AND r.question IS NOT NULL)))";

impl Store {
    /// Requirements under way, the ones to start tickets for first first.
    pub fn active_requirements(&self) -> Result<Vec<Requirement>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {REQUIREMENT_COLUMNS} FROM requirements WHERE status='active' ORDER BY priority DESC, created_at"
        ))?;
        statement.query_map([], requirement_row)?.collect()
    }

    /// Tickets in one stage, across every requirement.
    pub fn tickets_in_stage(&self, stage: TicketStage) -> Result<Vec<Ticket>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {TICKET_COLUMNS} FROM tickets WHERE stage=?1 ORDER BY created_at, position"
        ))?;
        statement.query_map([name(&stage)], ticket_row)?.collect()
    }

    pub fn review_report_confirmed(&self, ticket: TicketId, ready: Option<i64>) -> Result<bool> {
        self.connection.lock().expect("sqlite lock").query_row(
            "SELECT review_report_confirmed AND delivery_report_id IS ?2 FROM tickets WHERE id=?1",
            params![ticket.to_string(), ready],
            |row| row.get(0),
        )
    }

    pub fn delivered_reviews(&self) -> Result<Vec<Ticket>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {TICKET_COLUMNS} FROM tickets
             WHERE stage='delivered' AND EXISTS (
               SELECT 1 FROM json_each(tickets.acceptance) c
               WHERE json_extract(c.value, '$.review_retry.post_delivery') = 1
             )"
        ))?;
        statement.query_map([], ticket_row)?.collect()
    }

    pub fn follow_up_ticket(&self, source: TicketId) -> Result<Option<TicketId>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                "SELECT id FROM tickets WHERE follow_up_to=?1",
                [source.to_string()],
                |row| uuid(row.get(0)?),
            )
            .optional()
    }

    /// Map constituent ticket IDs to the live integration ticket that covers
    /// their review within the same brain (preferring open integration tickets).
    pub fn integration_review_targets(
        &self,
        brain: SessionId,
    ) -> Result<std::collections::HashMap<TicketId, IntegrationTarget>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "SELECT t.id, t.key, t.title, t.stage, t.depends_on
             FROM tickets t
             JOIN requirements q ON q.id = t.requirement_id
             WHERE q.brain_session_id = ?1
               AND t.integration = 1
               AND t.stage <> 'cancelled'
               AND q.status <> 'cancelled'
             ORDER BY CASE t.stage WHEN 'delivered' THEN 1 ELSE 0 END, t.created_at, t.position",
        )?;
        let rows = statement.query_map([brain.to_string()], |row| {
            Ok((
                uuid(row.get(0)?)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                from_name::<TicketStage>(row.get(3)?)?,
                from_json::<Vec<TicketId>>(row.get(4)?)?,
            ))
        })?;
        let mut targets = std::collections::HashMap::new();
        for row in rows {
            let (id, key, title, stage, depends_on) = row?;
            let target = IntegrationTarget {
                id,
                key,
                title,
                stage,
            };
            for dep in depends_on {
                targets.entry(dep).or_insert_with(|| target.clone());
            }
        }
        Ok(targets)
    }

    /// Brains with actionable reports beyond their delivery cursor.
    pub fn brains_with_pending_decisions(&self) -> Result<Vec<SessionId>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT DISTINCT q.brain_session_id FROM agent_reports r
             JOIN orchestration_worker_sessions w ON w.session_id=r.session_id
             JOIN tickets t ON t.id=w.ticket_id
             JOIN requirements q ON q.id=t.requirement_id
             LEFT JOIN brain_deliveries d ON d.brain_session_id=q.brain_session_id
             WHERE r.id > COALESCE(d.delivered_report_id, 0)
               AND ({DECISION_REPORT} OR {APPROVAL_REPORT})",
        ))?;
        statement
            .query_map(
                rusqlite::named_params! {":approval": APPROVAL_DETAIL_PREFIX},
                |row| uuid(row.get(0)?),
            )?
            .collect()
    }

    /// What a brain's workers reported since it was last told, oldest first,
    /// at most `limit`.
    pub fn pending_reports(&self, brain: SessionId, limit: usize) -> Result<Vec<PendingReport>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "SELECT r.id, r.session_id, r.state, r.summary, r.detail, r.question, r.created_at, t.id, t.key, t.title, COALESCE(s.provider, t.provider), s.checkout_path, q.id, w.superseded_by IS NOT NULL
             FROM agent_reports r
             JOIN orchestration_worker_sessions w ON w.session_id=r.session_id
             JOIN tickets t ON t.id=w.ticket_id
             JOIN requirements q ON q.id=t.requirement_id
             LEFT JOIN sessions s ON s.id=r.session_id
             WHERE q.brain_session_id=?1
               AND r.id > COALESCE((SELECT delivered_report_id FROM brain_deliveries WHERE brain_session_id=?1), 0)
             ORDER BY r.id LIMIT ?2",
        )?;
        statement
            .query_map(params![brain.to_string(), limit as i64], pending_report_row)?
            .collect()
    }

    /// Actionable rows and the latest ordinary progress per ticket, in ledger
    /// order. Ordinary report details stay in the ledger.
    pub fn brain_inbox(&self, brain: SessionId) -> Result<Vec<PendingReport>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "WITH pending AS (
               SELECT r.id, r.session_id, r.state, r.summary,
                      CASE WHEN {APPROVAL_REPORT} THEN :approval
                           WHEN r.state IN ('waiting', 'blocked')
                             AND instr(r.summary, :watchdog) = 1 THEN r.detail
                      END AS detail,
                      r.question, r.created_at, t.id AS ticket_id, t.key, t.title, COALESCE(s.provider, t.provider) AS provider,
                      s.checkout_path, q.id AS requirement_id, w.superseded_by IS NOT NULL AS superseded,
                      ({DECISION_REPORT} OR COALESCE({APPROVAL_REPORT}, 0)) AS decision
               FROM requirements q
               JOIN tickets t ON t.requirement_id=q.id
               JOIN orchestration_worker_sessions w ON w.ticket_id=t.id
               JOIN agent_reports r ON r.session_id=w.session_id
               LEFT JOIN sessions s ON s.id=r.session_id
               WHERE q.brain_session_id=:brain
                 AND r.id > COALESCE((SELECT delivered_report_id FROM brain_deliveries WHERE brain_session_id=:brain), 0)
                 AND ({DECISION_REPORT} OR r.state='progress')
             )
             SELECT id, session_id, state, summary, detail, question, created_at, ticket_id, key, title, provider, checkout_path, requirement_id, superseded
             FROM pending
             WHERE decision OR id IN (
                 SELECT MAX(id) FROM pending WHERE NOT decision GROUP BY ticket_id
             )
             ORDER BY id"
        ))?;
        statement.query_map(
            rusqlite::named_params! {":brain": brain.to_string(), ":approval": APPROVAL_DETAIL_PREFIX, ":watchdog": WATCHDOG_NOTICE_PREFIX},
            pending_report_row,
        )?.collect()
    }

    /// The brain has been told every report up to `report`.
    pub fn mark_reports_delivered(&self, brain: SessionId, report: i64) -> Result<()> {
        advance_reports(&self.connection.lock().expect("sqlite lock"), brain, report)
    }

    /// Move what `from` still owns to the brain `to`, in one transaction:
    /// every requirement not done or cancelled (and so its tickets, their
    /// workers and reports), the sessions it started, and its delivery
    /// cursor, so `to` is told only what `from` was not. `from` is marked
    /// superseded by `to`. Finished requirements stay with `from` as its
    /// history. Returns the requirements moved.
    pub fn hand_off_brain(&self, from: SessionId, to: SessionId) -> Result<Vec<RequirementId>> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let (from_text, to_text) = (from.to_string(), to.to_string());
        let moved: Vec<RequirementId> = {
            let mut statement = tx.prepare(
                "UPDATE requirements SET brain_session_id=?2, updated_at=?3
                 WHERE brain_session_id=?1 AND status NOT IN ('done','cancelled')
                 RETURNING id",
            )?;
            statement
                .query_map(
                    params![from_text, to_text, Utc::now().to_rfc3339()],
                    |row| uuid(row.get(0)?),
                )?
                .collect::<Result<_>>()?
        };
        for id in &moved {
            tx.execute(
                "UPDATE orchestration_objects SET parent_ref=?2 WHERE ref=?1",
                params![format!("requirement:{id}"), format!("session:{to_text}")],
            )?;
        }
        tx.execute(
            "UPDATE agent_children SET parent_session_id=?2 WHERE parent_session_id=?1",
            params![from_text, to_text],
        )?;
        let cursor: Option<i64> = tx
            .query_row(
                "SELECT delivered_report_id FROM brain_deliveries WHERE brain_session_id=?1",
                [&from_text],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(cursor) = cursor {
            advance_reports(&tx, to, cursor)?;
        }
        tx.execute(
            "UPDATE orchestration_objects SET superseded_by=?2 WHERE ref=?1",
            params![format!("session:{from_text}"), format!("session:{to_text}")],
        )?;
        tx.execute(
            "UPDATE orchestration_objects SET replaces=?2 WHERE ref=?1",
            params![format!("session:{to_text}"), format!("session:{from_text}")],
        )?;
        tx.commit()?;
        Ok(moved)
    }

    /// The brain `brain` was handed off to, and the one it took over from.
    pub fn brain_handoff_links(
        &self,
        brain: SessionId,
    ) -> Result<(Option<SessionId>, Option<SessionId>)> {
        let connection = self.connection.lock().expect("sqlite lock");
        let row: Option<(Option<String>, Option<String>)> = connection
            .query_row(
                "SELECT superseded_by, replaces FROM orchestration_objects WHERE ref=?1",
                [format!("session:{brain}")],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let session = |value: Option<String>| {
            value
                .and_then(|value| value.strip_prefix("session:").map(str::to_owned))
                .and_then(|id| id.parse().ok())
        };
        Ok(row.map_or((None, None), |(to, from)| (session(to), session(from))))
    }
}

pub(super) fn advance_reports(
    connection: &Connection,
    brain: SessionId,
    report: i64,
) -> Result<()> {
    connection.execute(
        "INSERT INTO brain_deliveries (brain_session_id,delivered_report_id) VALUES (?1,?2)
         ON CONFLICT(brain_session_id) DO UPDATE SET delivered_report_id=MAX(delivered_report_id, excluded.delivered_report_id)",
        params![brain.to_string(), report],
    )?;
    Ok(())
}

fn pending_report_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PendingReport> {
    let state: String = row.get(2)?;
    Ok(PendingReport {
        report: tendly_domain::AgentReport {
            id: row.get(0)?,
            session_id: uuid(row.get(1)?)?,
            state: tendly_domain::ReportState::parse(&state).ok_or_else(|| {
                conversion_error(std::io::Error::other(format!(
                    "unknown report state {state:?}"
                )))
            })?,
            summary: row.get(3)?,
            detail: row.get(4)?,
            question: row.get(5)?,
            created_at: time(row.get(6)?)?,
        },
        ticket_id: uuid(row.get(7)?)?,
        key: row.get(8)?,
        title: row.get(9)?,
        provider: from_name(row.get(10)?)?,
        checkout_path: row.get(11)?,
        requirement_id: uuid(row.get(12)?)?,
        superseded: row.get(13)?,
    })
}
