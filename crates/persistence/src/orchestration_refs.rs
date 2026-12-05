use super::*;
use serde_json::{Value, json};
use tendly_domain::{Acceptance, Judge, ObjectView, Ref, RefEnvelope, RefKind, RoutedEvent};

fn read_ref(value: String) -> Result<Ref> {
    value
        .parse::<Ref>()
        .map_err(|err| conversion_error(std::io::Error::other(err)))
}

pub(super) fn optional_ref(row: &rusqlite::Row<'_>, index: usize) -> Result<Option<Ref>> {
    row.get::<_, Option<String>>(index)?
        .map(read_ref)
        .transpose()
}

fn read_time(value: String) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&value)
        .map(|time| time.with_timezone(&Utc))
        .map_err(conversion_error)
}

const ANCESTORS: &str = "WITH RECURSIVE scope(ref, parent_ref, workspace_id, depth) AS (
    SELECT ref, parent_ref, workspace_id, 0 FROM orchestration_objects WHERE ref=?1
    UNION ALL
    SELECT o.ref, o.parent_ref, o.workspace_id, scope.depth+1
    FROM orchestration_objects o JOIN scope ON o.ref=scope.parent_ref WHERE scope.depth<16
)";

pub(super) fn origin(
    connection: &Connection,
    reference: &Ref,
    kind: RefKind,
) -> Result<Option<Ref>> {
    connection
        .query_row(
            &format!("{ANCESTORS} SELECT ref FROM scope WHERE ref LIKE ?2 ORDER BY depth LIMIT 1"),
            params![reference.to_string(), format!("{}:%", kind.as_str())],
            |row| read_ref(row.get(0)?),
        )
        .optional()
}

fn view(connection: &Connection, reference: &Ref) -> Result<Option<ObjectView>> {
    let mut result = connection
        .query_row(
            "SELECT name,state,parent_ref,tombstone,replaces,superseded_by
         FROM orchestration_objects WHERE ref=?1",
            [reference.to_string()],
            |row| {
                let tombstone: bool = row.get(3)?;
                let superseded_by = optional_ref(row, 5)?;
                let state = if !tombstone && superseded_by.is_some() {
                    "superseded".into()
                } else {
                    row.get(1)?
                };
                Ok(ObjectView {
                    reference: reference.clone(),
                    name: row.get(0)?,
                    state,
                    parent_ref: optional_ref(row, 2)?,
                    requirement_ref: None,
                    ticket_ref: None,
                    workspace_id: None,
                    tombstone,
                    replaces: optional_ref(row, 4)?,
                    superseded_by,
                    depends_on: Vec::new(),
                })
            },
        )
        .optional()?;
    if let Some(result) = &mut result {
        result.requirement_ref = origin(connection, reference, RefKind::Requirement)?;
        result.ticket_ref = origin(connection, reference, RefKind::Ticket)?;
        result.workspace_id = connection.query_row(
            &format!("{ANCESTORS} SELECT workspace_id FROM scope WHERE workspace_id IS NOT NULL ORDER BY depth LIMIT 1"),
            [reference.to_string()],
            |row| parse_uuid(row.get(0)?),
        ).optional()?;
        if reference.kind == RefKind::Ticket {
            let dependencies: Option<String> = connection
                .query_row(
                    "SELECT depends_on FROM tickets WHERE id=?1",
                    [&reference.id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(dependencies) = dependencies {
                let ids: Vec<Uuid> =
                    serde_json::from_str(&dependencies).map_err(conversion_error)?;
                result.depends_on = ids
                    .into_iter()
                    .map(|id| Ref::uuid(RefKind::Ticket, id))
                    .collect();
            }
        }
        if reference.kind == RefKind::Report
            && let Some(parent) = &result.parent_ref
        {
            result.superseded_by = connection
                .query_row(
                    "SELECT superseded_by FROM orchestration_objects WHERE ref=?1",
                    [parent.to_string()],
                    |row| optional_ref(row, 0),
                )
                .optional()?
                .flatten();
            if !result.tombstone && result.superseded_by.is_some() {
                result.state = "superseded".into();
            }
        }
    }
    Ok(result)
}

fn stored_event(row: &rusqlite::Row<'_>) -> Result<RoutedEvent> {
    Ok(RoutedEvent {
        event_id: read_ref(row.get(0)?)?,
        kind: row.get(1)?,
        at: read_time(row.get(2)?)?,
        refs: RefEnvelope {
            target_ref: read_ref(row.get(3)?)?,
            source_ref: read_ref(row.get(4)?)?,
            caused_by: optional_ref(row, 5)?,
            supersedes: optional_ref(row, 6)?,
        },
        correlation_id: None,
        object_ref: read_ref(row.get(7)?)?,
        replaces: optional_ref(row, 8)?,
        refs_derived: row.get(9)?,
        payload: serde_json::from_str(&row.get::<_, String>(10)?).map_err(conversion_error)?,
    })
}

const EVENT_COLUMNS: &str = "ref,kind,at,target_ref,source_ref,caused_by,supersedes,object_ref,replaces,refs_derived,payload";

pub(super) fn event_for(connection: &Connection, reference: &Ref) -> Result<Option<RoutedEvent>> {
    let mut result = connection.query_row(
        &format!(
            "SELECT {EVENT_COLUMNS} FROM orchestration_events WHERE {}=?1 ORDER BY seq DESC LIMIT 1",
            if reference.kind == RefKind::Event { "ref" } else { "object_ref" },
        ),
        [reference.to_string()],
        stored_event,
    ).optional()?;
    if let Some(event) = &mut result {
        event.correlation_id = origin(connection, &event.refs.target_ref, RefKind::Requirement)?;
    }
    Ok(result)
}

pub(super) fn record_object(
    connection: &Connection,
    reference: &Ref,
    parent: &Ref,
    name: &str,
    state: &str,
) -> Result<()> {
    connection.execute(
        "INSERT INTO orchestration_objects(ref,name,state,parent_ref) VALUES (?1,?2,?3,?4)",
        params![reference.to_string(), name, state, parent.to_string()],
    )?;
    Ok(())
}

pub(super) fn record_event(
    connection: &Connection,
    kind: &str,
    object: &Ref,
    refs: RefEnvelope,
    payload: Value,
) -> Result<Ref> {
    let event = Ref::uuid(RefKind::Event, Uuid::new_v4());
    connection.execute(
        "INSERT INTO orchestration_events(ref,kind,at,target_ref,source_ref,caused_by,supersedes,object_ref,payload)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![event.to_string(), kind, Utc::now().to_rfc3339(), refs.target_ref.to_string(),
                refs.source_ref.to_string(), refs.caused_by.map(|r| r.to_string()),
                refs.supersedes.map(|r| r.to_string()), object.to_string(), payload.to_string()],
    )?;
    Ok(event)
}

impl Store {
    pub fn object(&self, reference: &Ref) -> Result<Option<ObjectView>> {
        let connection = self.connection.lock().expect("sqlite lock");
        if reference.kind == RefKind::Event {
            let Some(event) = event_for(&connection, reference)? else {
                return Ok(None);
            };
            let Some(mut object) = view(&connection, &event.refs.target_ref)? else {
                return Ok(None);
            };
            object.parent_ref = Some(event.refs.target_ref);
            object.reference = reference.clone();
            object.name = event.kind;
            object.depends_on.clear();
            object.replaces = event.replaces;
            object.superseded_by = None;
            return Ok(Some(object));
        }
        view(&connection, reference)
    }

    pub fn object_event(&self, reference: &Ref) -> Result<Option<RoutedEvent>> {
        event_for(&self.connection.lock().expect("sqlite lock"), reference)
    }

    /// Recent envelopes for an exact resolved object. The caller authorizes
    /// access to this object before requesting events.
    pub fn object_events(&self, reference: &Ref, limit: usize) -> Result<Vec<RoutedEvent>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let correlation_id = origin(&connection, reference, RefKind::Requirement)?;
        let mut statement = connection.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM orchestration_events WHERE target_ref=?1 ORDER BY seq DESC LIMIT ?2"
        ))?;
        statement
            .query_map(
                params![reference.to_string(), limit.min(50) as i64],
                |row| {
                    let mut event = stored_event(row)?;
                    event.correlation_id.clone_from(&correlation_id);
                    Ok(event)
                },
            )?
            .collect()
    }

    pub fn historical_ticket_id(&self, session: SessionId) -> Result<Option<Uuid>> {
        let connection = self.connection.lock().expect("sqlite lock");
        connection
            .query_row(
                "SELECT ticket_id FROM orchestration_worker_sessions WHERE session_id=?1",
                [session.to_string()],
                |row| parse_uuid(row.get(0)?),
            )
            .optional()
    }

    pub fn object_owned_by(&self, reference: &Ref, brain: SessionId) -> Result<bool> {
        let connection = self.connection.lock().expect("sqlite lock");
        let target = if reference.kind == RefKind::Event {
            let Some(event) = event_for(&connection, reference)? else {
                return Ok(false);
            };
            event.refs.target_ref
        } else {
            reference.clone()
        };
        connection
            .prepare(&format!("{ANCESTORS} SELECT 1 FROM scope WHERE ref=?2"))?
            .exists(params![
                target.to_string(),
                Ref::uuid(RefKind::Session, brain).to_string()
            ])
    }
}

pub(super) fn sync_conditions(
    connection: &Connection,
    parent: &Ref,
    current: &[Acceptance],
    prior: &[Acceptance],
) -> Result<()> {
    for old in prior
        .iter()
        .filter(|old| !current.iter().any(|new| old.id == new.id))
    {
        connection.execute(
            "UPDATE orchestration_objects SET state='archived',tombstone=1 WHERE ref=?1",
            [Ref::uuid(RefKind::Condition, old.id).to_string()],
        )?;
    }
    for condition in current {
        let reference = Ref::uuid(RefKind::Condition, condition.id);
        let old = prior.iter().find(|old| old.id == condition.id);
        if old == Some(condition) {
            continue;
        }
        let status =
            serde_json::to_value(condition.effective_status()).map_err(conversion_error)?;
        let status = status.as_str().ok_or(rusqlite::Error::InvalidQuery)?;
        if old.is_none() {
            record_object(connection, &reference, parent, &condition.label, status)?;
        } else {
            connection.execute(
                "UPDATE orchestration_objects SET name=?2,state=?3 WHERE ref=?1",
                params![reference.to_string(), condition.label, status],
            )?;
        }
        if condition.checked_at.is_none()
            && condition.met_at.is_none()
            && condition.verifier.is_none()
        {
            continue;
        }
        let source = match condition.judged_by {
            Some(Judge::Person) => Ref::person(),
            Some(Judge::Verifier) if condition.verifier.is_some() => Ref::uuid(
                RefKind::Session,
                condition.verifier.as_ref().unwrap().session_id,
            ),
            _ => Ref::system(),
        };
        let prior_evidence: Option<Ref> = connection.query_row(
            "SELECT object_ref FROM orchestration_events WHERE target_ref=?1 AND kind='evidence' ORDER BY seq DESC LIMIT 1",
            [reference.to_string()],
            |row| read_ref(row.get(0)?),
        ).optional()?;
        let evidence = Ref::uuid(RefKind::Evidence, Uuid::new_v4());
        record_object(connection, &evidence, &reference, &condition.label, status)?;
        record_event(
            connection,
            "evidence",
            &evidence,
            RefEnvelope {
                target_ref: reference.clone(),
                source_ref: source.clone(),
                caused_by: Some(reference.clone()),
                supersedes: prior_evidence,
            },
            json!({"status": status, "output": condition.output, "verifier": condition.verifier}),
        )?;
        record_event(
            connection,
            "acceptance",
            &reference,
            RefEnvelope {
                target_ref: reference.clone(),
                source_ref: source,
                caused_by: Some(evidence),
                supersedes: None,
            },
            json!({"status": status}),
        )?;
    }
    Ok(())
}

impl Store {
    pub fn native_approval(&self, session: SessionId, request: &str, title: &str) -> Result<Ref> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        if let Some(reference) = tx.query_row(
            "SELECT n.approval_ref FROM native_approval_refs n JOIN orchestration_objects o ON o.ref=n.approval_ref
             WHERE n.session_id=?1 AND n.request_id=?2 AND o.state='waiting'",
            params![session.to_string(), request],
            |row| read_ref(row.get(0)?),
        ).optional()? {
            return Ok(reference);
        }
        let source = Ref::uuid(RefKind::Session, session);
        let target = origin(&tx, &source, RefKind::Ticket)?.unwrap_or_else(|| source.clone());
        let native_event = Ref::uuid(RefKind::Event, Uuid::new_v4());
        // The provider's raw identifier is only meaningful inside this session.
        tx.execute(
            "INSERT INTO orchestration_events(ref,kind,at,target_ref,source_ref,object_ref,payload)
             VALUES (?1,'native_request',?2,?3,?4,?1,?5)",
            params![
                native_event.to_string(),
                Utc::now().to_rfc3339(),
                target.to_string(),
                source.to_string(),
                json!({"request_id": request}).to_string()
            ],
        )?;
        let approval = Ref::uuid(RefKind::Approval, Uuid::new_v4());
        record_object(&tx, &approval, &source, title, "waiting")?;
        record_event(
            &tx,
            "approval",
            &approval,
            RefEnvelope {
                target_ref: target,
                source_ref: source,
                caused_by: Some(native_event.clone()),
                supersedes: None,
            },
            json!({}),
        )?;
        tx.execute(
            "INSERT INTO native_approval_refs(session_id,request_id,request_event_ref,approval_ref) VALUES (?1,?2,?3,?4)
             ON CONFLICT(session_id, request_id) DO UPDATE SET
                 request_event_ref=excluded.request_event_ref,approval_ref=excluded.approval_ref",
            params![session.to_string(), request, native_event.to_string(), approval.to_string()],
        )?;
        tx.commit()?;
        Ok(approval)
    }

    pub fn finish_native_approval(
        &self,
        session: SessionId,
        request: &str,
        decision: Option<&str>,
    ) -> Result<()> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let approval = tx.query_row(
            "SELECT n.approval_ref, n.request_event_ref FROM native_approval_refs n
             JOIN orchestration_objects o ON o.ref=n.approval_ref
             WHERE n.session_id=?1 AND n.request_id=?2 AND (o.state='waiting' OR (?3 AND o.state='resolved'))",
            params![session.to_string(), request, decision.is_some()],
            |row| Ok((read_ref(row.get(0)?)?, read_ref(row.get(1)?)?)),
        ).optional()?;
        if let Some((approval, request_event)) = approval {
            let (kind, state, source) = if decision.is_some() {
                ("approval_decision", "answered", Ref::person())
            } else {
                (
                    "approval_resolved",
                    "resolved",
                    Ref::uuid(RefKind::Session, session),
                )
            };
            tx.execute(
                "UPDATE orchestration_objects SET state=?2 WHERE ref=?1",
                params![approval.to_string(), state],
            )?;
            record_event(
                &tx,
                kind,
                &approval,
                RefEnvelope {
                    target_ref: approval.clone(),
                    source_ref: source,
                    caused_by: Some(request_event),
                    supersedes: None,
                },
                json!({"decision": decision}),
            )?;
        }
        tx.commit()
    }

    /// Record the receipt of an already-performed operation. It never runs an
    /// operation or confers approval to do so.
    pub fn record_external_operation(
        &self,
        session: SessionId,
        id: Uuid,
        name: &str,
        receipt: &str,
        previous: Option<Uuid>,
    ) -> Result<Option<Ref>> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let source = Ref::uuid(RefKind::Session, session);
        let Some(ticket) = origin(&tx, &source, RefKind::Ticket)? else {
            return Ok(None);
        };
        let current_worker = tx.prepare("SELECT 1 FROM tickets WHERE id=?1 AND session_id=?2 AND stage IN ('running','review')")?
            .exists(params![ticket.id, session.to_string()])?;
        if !current_worker {
            return Ok(None);
        }
        let operation = Ref::uuid(RefKind::Operation, id);
        let previous = previous.map(|id| Ref::uuid(RefKind::Operation, id));
        if let Some(previous) = &previous
            && (previous == &operation
                || origin(&tx, previous, RefKind::Ticket)?.as_ref() != Some(&ticket))
        {
            return Ok(None);
        }
        let refs = RefEnvelope {
            target_ref: operation.clone(),
            source_ref: source,
            caused_by: Some(previous.unwrap_or_else(|| ticket.clone())),
            supersedes: None,
        };
        let payload = json!({"name": name, "receipt": receipt});
        if let Some(event) = event_for(&tx, &operation)? {
            return Ok((event.refs == refs && event.payload == payload).then_some(operation));
        }
        record_object(&tx, &operation, &ticket, name, "recorded")?;
        record_event(&tx, "external_operation", &operation, refs, payload)?;
        tx.commit()?;
        Ok(Some(operation))
    }
}
