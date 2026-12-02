//! The super agent's ledger: requirements and their tickets. Small lists
//! (conditions, dependencies, scope) are kept as JSON in their row.

use super::*;
use tendly_domain::{
    Deliverable, Requirement, RequirementId, RequirementStatus, Ticket, TicketId, TicketStage,
};

const REQUIREMENT_COLUMNS: &str =
    "id,brain_session_id,title,goal,priority,status,acceptance,created_at,updated_at";
const TICKET_COLUMNS: &str = "id,requirement_id,key,title,task,deliverable,stage,provider,endpoint_id,model,workspace_id,isolated,scope,depends_on,acceptance,session_id,created_by,created_at,updated_at";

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
        workspace_id: uuid(row.get(10)?)?,
        isolated: row.get::<_, i64>(11)? != 0,
        scope: from_json(row.get(12)?)?,
        depends_on: from_json(row.get(13)?)?,
        acceptance: from_json(row.get(14)?)?,
        session_id: row.get::<_, Option<String>>(15)?.map(uuid).transpose()?,
        created_by: row.get(16)?,
        created_at: time(row.get(17)?)?,
        updated_at: time(row.get(18)?)?,
    })
}

fn insert_ticket(connection: &Connection, ticket: &Ticket, position: i64) -> Result<()> {
    connection.execute(
        &format!("INSERT INTO tickets ({TICKET_COLUMNS},position) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)"),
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
            position,
        ],
    )?;
    Ok(())
}

impl Store {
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
        for (position, ticket) in tickets.iter().enumerate() {
            insert_ticket(&tx, ticket, position as i64)?;
        }
        tx.commit()
    }

    /// One more ticket, after the requirement's others.
    pub fn add_ticket(&self, ticket: &Ticket) -> Result<()> {
        let connection = self.connection.lock().expect("sqlite lock");
        let next: i64 = connection.query_row(
            "SELECT COALESCE(MAX(position),-1)+1 FROM tickets WHERE requirement_id=?1",
            [ticket.requirement_id.to_string()],
            |row| row.get(0),
        )?;
        insert_ticket(&connection, ticket, next)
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
        self.connection.lock().expect("sqlite lock").execute(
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
        Ok(())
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
    pub fn update_ticket(&self, ticket: &Ticket) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE tickets SET title=?2,task=?3,deliverable=?4,stage=?5,provider=?6,endpoint_id=?7,model=?8,workspace_id=?9,isolated=?10,scope=?11,depends_on=?12,acceptance=?13,session_id=?14,updated_at=?15 WHERE id=?1",
            params![
                ticket.id.to_string(),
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
                ticket.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }
}
