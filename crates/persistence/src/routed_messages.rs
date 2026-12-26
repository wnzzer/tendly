use super::*;
use orchestration_refs::{event_for, optional_ref, record_event, record_object};
use serde_json::{Value, json};
use tendly_domain::{Ref, RefEnvelope, RefKind, TicketId};

#[derive(Debug, Clone)]
pub struct MessageRoute {
    pub id: Uuid,
    pub refs: RefEnvelope,
    pub requested_session: Option<SessionId>,
    /// The chat the person wrote it in, whoever it is for.
    pub written_in: Option<SessionId>,
    pub allow_delivered_worker: bool,
    pub steer: bool,
    pub text: String,
    pub revision: Option<u64>,
    /// The tickets and requirements the person referenced, as the ledger
    /// named them when the message was sent.
    pub mentions: Vec<Mention>,
}

/// A ticket or requirement a person's message refers to, without making it
/// the recipient. The snapshot rides in the message's event payload and in
/// its conversation event, so a later rename does not rewrite what was said.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Mention {
    #[serde(rename = "ref")]
    pub reference: Ref,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub title: String,
    /// The ticket's stage or the requirement's status.
    pub state: String,
    /// The requirement a referenced ticket belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirement_ref: Option<Ref>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirement_title: Option<String>,
}

/// The mentions stored in a message event's payload; none for older events.
pub(crate) fn payload_mentions(payload: &Value) -> Vec<Mention> {
    payload
        .get("mentions")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

/// The chat a message event says it was written in; none for older events.
fn payload_written_in(payload: &Value) -> Option<Ref> {
    payload
        .get("written_in_ref")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

impl MessageRoute {
    pub fn reference(&self) -> Ref {
        Ref::uuid(RefKind::Message, self.id)
    }
}

/// Why a message the person took back is closed.
const WITHDRAWN: &str = "Withdrawn by the person";

pub enum RouteSubmission {
    New,
    Duplicate(Value),
    Conflict,
}

impl Store {
    pub fn person_message_target(&self, id: Uuid, session: SessionId) -> Result<Option<Ref>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let reference = Ref::uuid(RefKind::Message, id);
        let found = connection
            .prepare("SELECT 1 FROM routed_messages WHERE ref=?1 AND requested_session_id=?2")?
            .exists(params![reference.to_string(), session.to_string()])?;
        if !found {
            return Ok(None);
        }
        Ok(event_for(&connection, &reference)?
            .filter(|event| event.refs.source_ref == Ref::person())
            .map(|event| event.refs.target_ref))
    }

    /// The message and its event are durable before attempting any transport.
    /// A brain inbox batch can hand off the report cursor in the same commit.
    pub fn enqueue_message(
        &self,
        message: &MessageRoute,
        ack: &Value,
        causes: &[Ref],
        report_cursor: Option<(SessionId, i64)>,
    ) -> Result<RouteSubmission> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let reference = message.reference();
        let key = reference.to_string();
        let hash = conversations::content_hash(&message.text);
        let mode = if message.steer { "steer" } else { "queue" };
        let previous: Option<(String, String, String)> = tx
            .query_row(
                "SELECT text_hash,mode,ack FROM routed_messages WHERE ref=?1",
                [&key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((previous_hash, previous_mode, previous_ack)) = previous {
            let event = event_for(&tx, &reference)?.ok_or(rusqlite::Error::InvalidQuery)?;
            let same_policy = event.payload["allow_delivered_worker"]
                .as_bool()
                .is_none_or(|allowed| allowed == message.allow_delivered_worker);
            return Ok(
                if previous_hash == hash
                    && previous_mode == mode
                    && event.refs == message.refs
                    && same_policy
                {
                    RouteSubmission::Duplicate(
                        serde_json::from_str(&previous_ack).map_err(conversion_error)?,
                    )
                } else {
                    RouteSubmission::Conflict
                },
            );
        }
        if tx
            .prepare("SELECT 1 FROM orchestration_objects WHERE ref=?1")?
            .exists([&key])?
        {
            return Ok(RouteSubmission::Conflict);
        }
        let delivery = ack["delivery"]
            .as_str()
            .ok_or(rusqlite::Error::InvalidQuery)?;
        record_object(
            &tx,
            &reference,
            &message.refs.target_ref,
            "Message",
            delivery,
        )?;
        let mut payload = json!({
            "mode": mode,
            "causes": causes,
            "requested_session_ref": message.requested_session.map(|id| Ref::uuid(RefKind::Session, id)),
            "allow_delivered_worker": message.allow_delivered_worker,
        });
        if let Some(chat) = message.written_in {
            payload["written_in_ref"] = json!(Ref::uuid(RefKind::Session, chat));
        }
        if !message.mentions.is_empty() {
            payload["mentions"] = json!(message.mentions);
        }
        record_event(&tx, "message", &reference, message.refs.clone(), payload)?;
        tx.execute(
            "INSERT INTO routed_messages(ref,requested_session_id,mode,text,text_hash,delivery,revision,ack)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![key, message.requested_session.map(|id| id.to_string()), mode,
                    if delivery == "closed" { "" } else { &message.text }, hash, delivery, message.revision, ack.to_string()],
        )?;
        if let Some((brain, report)) = report_cursor.filter(|_| delivery != "closed") {
            ledger::advance_reports(&tx, brain, report)?;
        }
        tx.commit()?;
        Ok(RouteSubmission::New)
    }

    /// Whether a queued or parked message still needs this helper or its ticket.
    pub fn has_pending_helper_message(&self, session: SessionId, ticket: TicketId) -> Result<bool> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .prepare(
                "SELECT 1 FROM routed_messages m JOIN orchestration_objects o ON o.ref=m.ref
                 WHERE m.delivery IN ('queued','parked')
                   AND (m.requested_session_id=?1 OR o.parent_ref IN (?2, ?3))",
            )?
            .exists([
                session.to_string(),
                Ref::uuid(RefKind::Session, session).to_string(),
                Ref::uuid(RefKind::Ticket, ticket).to_string(),
            ])
    }

    /// Session and requirement references can both address the same brain.
    /// A fresh arrival must not jump over older rows just because its target
    /// is spelled differently.
    pub fn has_earlier_message(&self, message: &MessageRoute) -> Result<bool> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .prepare(
                "SELECT 1 FROM routed_messages m JOIN orchestration_objects o ON o.ref=m.ref
             WHERE m.delivery IN ('queued','parked')
             AND m.rowid < (SELECT rowid FROM routed_messages WHERE ref=?1)
             AND (o.parent_ref=?2 OR (m.requested_session_id=?3 AND
                 EXISTS(SELECT 1 FROM session_roles WHERE session_id=?3 AND role='brain')))",
            )?
            .exists(params![
                message.reference().to_string(),
                message.refs.target_ref.to_string(),
                message.requested_session.map(|id| id.to_string())
            ])
    }

    pub fn pending_messages(
        &self,
        target: Option<&Ref>,
        limit: usize,
    ) -> Result<Vec<MessageRoute>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "SELECT m.ref,m.requested_session_id,m.mode,m.text,m.revision
             FROM routed_messages m JOIN orchestration_objects o ON o.ref=m.ref
             WHERE m.delivery IN ('queued','parked') AND (?1 IS NULL OR o.parent_ref=?1)
             ORDER BY m.rowid LIMIT ?2",
        )?;
        let rows = statement
            .query_map(
                params![target.map(ToString::to_string), limit as i64],
                |row| {
                    let reference: String = row.get(0)?;
                    let requested: Option<String> = row.get(1)?;
                    Ok((
                        reference,
                        requested,
                        row.get::<_, String>(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )?
            .collect::<Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(reference, requested, mode, text, revision)| {
                let reference: Ref = reference
                    .parse::<Ref>()
                    .map_err(|error| conversion_error(std::io::Error::other(error)))?;
                let event =
                    event_for(&connection, &reference)?.ok_or(rusqlite::Error::InvalidQuery)?;
                Ok(MessageRoute {
                    id: reference.uuid_id().ok_or(rusqlite::Error::InvalidQuery)?,
                    refs: event.refs,
                    requested_session: requested.map(parse_uuid).transpose()?,
                    written_in: payload_written_in(&event.payload).and_then(|chat| chat.uuid_id()),
                    allow_delivered_worker: event.payload["allow_delivered_worker"] == true,
                    steer: mode == "steer",
                    text,
                    revision,
                    mentions: payload_mentions(&event.payload),
                })
            })
            .collect()
    }

    pub fn finish_message(
        &self,
        reference: &Ref,
        delivery: &str,
        reason: Option<&str>,
        ack: Option<&Value>,
    ) -> Result<()> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let key = reference.to_string();
        tx.execute(
            "UPDATE routed_messages SET delivery=?2,status_reason=?3,ack=COALESCE(?4,ack),
                text=CASE WHEN ?2 IN ('queued','parked') THEN text ELSE '' END WHERE ref=?1",
            params![key, delivery, reason, ack.map(Value::to_string)],
        )?;
        tx.execute(
            "UPDATE orchestration_objects SET state=?2 WHERE ref=?1",
            params![key, delivery],
        )?;
        tx.commit()
    }

    /// Takes back a message the person sent while Tendly still holds it
    /// (`queued` or `parked`): it is closed with [`WITHDRAWN`] as the reason
    /// and never delivered. Returns the delivery it ends in (`withdrawn` for
    /// one taken back, now or before), or `None` for an unknown message or one
    /// someone other than the person sent. The caller holds the routing lock,
    /// so a drain cannot hand it to a worker in between.
    pub fn withdraw_message(&self, reference: &Ref) -> Result<Option<String>> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let key = reference.to_string();
        let Some((delivery, reason)) = tx
            .query_row(
                "SELECT delivery,status_reason FROM routed_messages WHERE ref=?1",
                [&key],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        if event_for(&tx, reference)?.is_none_or(|event| event.refs.source_ref != Ref::person()) {
            return Ok(None);
        }
        if delivery == "closed" && reason.as_deref() == Some(WITHDRAWN) {
            return Ok(Some("withdrawn".to_owned()));
        }
        if !matches!(delivery.as_str(), "queued" | "parked") {
            return Ok(Some(delivery));
        }
        if let Some(id) = reference.uuid_id() {
            // Another machine's worker may have it already.
            if remote_dispatch::sent_elsewhere(&tx, id)? {
                return Ok(Some(delivery));
            }
            tx.execute(
                "UPDATE remote_dispatch_messages SET delivery='closed',error=?2,text='' WHERE message_id=?1",
                params![id.to_string(), WITHDRAWN],
            )?;
        }
        // The table's CHECK knows no `withdrawn`; the reason tells it from a refusal.
        tx.execute(
            "UPDATE routed_messages SET delivery='closed',status_reason=?2,text='' WHERE ref=?1",
            params![key, WITHDRAWN],
        )?;
        tx.execute(
            "UPDATE orchestration_objects SET state='withdrawn' WHERE ref=?1",
            [&key],
        )?;
        tx.commit()?;
        Ok(Some("withdrawn".to_owned()))
    }

    /// The requirements and tickets the person most recently addressed from
    /// this brain’s ledger, newest first, each named once. Brain-global messages
    /// and closed deliveries (withdrawn ones included) do not count.
    pub fn recent_person_targets(
        &self,
        brain: SessionId,
        limit: usize,
    ) -> Result<Vec<(Ref, DateTime<Utc>)>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "WITH requirements AS (
                 SELECT ref FROM orchestration_objects
                 WHERE parent_ref=?1 AND ref LIKE 'requirement:%'
             ), targets AS (
                 SELECT ref FROM requirements
                 UNION ALL
                 SELECT ref FROM orchestration_objects
                 WHERE parent_ref IN (SELECT ref FROM requirements) AND ref LIKE 'ticket:%'
             ), latest AS (
                 SELECT MAX(e.seq) AS seq FROM targets t
                 JOIN orchestration_events e ON e.target_ref=t.ref
                 JOIN routed_messages m ON m.ref=e.object_ref
                 WHERE e.kind='message' AND e.source_ref=?2 AND m.delivery!='closed'
                 GROUP BY t.ref ORDER BY seq DESC LIMIT ?3
             )
             SELECT e.target_ref,e.at FROM latest JOIN orchestration_events e USING(seq)
             ORDER BY e.seq DESC",
        )?;
        statement
            .query_map(
                params![
                    Ref::uuid(RefKind::Session, brain).to_string(),
                    Ref::person().to_string(),
                    limit as i64
                ],
                |row| {
                    let target = row
                        .get::<_, String>(0)?
                        .parse::<Ref>()
                        .map_err(|error| conversion_error(std::io::Error::other(error)))?;
                    let at = DateTime::parse_from_rfc3339(&row.get::<_, String>(1)?)
                        .map(|time| time.with_timezone(&Utc))
                        .map_err(conversion_error)?;
                    Ok((target, at))
                },
            )?
            .collect()
    }

    /// What a person's reference to a ticket or requirement names now, for
    /// the snapshot a message carries. `None` for any other kind of object
    /// or one the ledger does not have.
    pub fn mention(&self, reference: &Ref) -> Result<Option<Mention>> {
        let Some(id) = reference.uuid_id() else {
            return Ok(None);
        };
        match reference.kind {
            RefKind::Ticket => {
                let Some(ticket) = self.ticket(id)? else {
                    return Ok(None);
                };
                let requirement = self.requirement(ticket.requirement_id)?;
                Ok(Some(Mention {
                    reference: reference.clone(),
                    key: Some(ticket.key),
                    title: ticket.title,
                    state: stage_name(&ticket.stage),
                    requirement_ref: Some(Ref::uuid(RefKind::Requirement, ticket.requirement_id)),
                    requirement_title: requirement.map(|requirement| requirement.title),
                }))
            }
            RefKind::Requirement => Ok(self.requirement(id)?.map(|requirement| Mention {
                reference: reference.clone(),
                key: None,
                title: requirement.title,
                state: stage_name(&requirement.status),
                requirement_ref: None,
                requirement_title: None,
            })),
            _ => Ok(None),
        }
    }

    /// `message_status`, for a message `session` has to do with: it sent it, it
    /// is (or was) who it is for, or it is the super agent's chat the person
    /// wrote it in. To any other session there is no such message.
    pub fn message_status_in(&self, session: SessionId, reference: &Ref) -> Result<Option<Value>> {
        let concerned = {
            let connection = self.connection.lock().expect("sqlite lock");
            concerns(&connection, session, reference)?
        };
        if concerned {
            self.message_status(reference)
        } else {
            Ok(None)
        }
    }

    pub fn message_status(&self, reference: &Ref) -> Result<Option<Value>> {
        self.connection.lock().expect("sqlite lock").query_row(
            "SELECT m.delivery,m.session_id,m.status_reason,o.replaces
             FROM routed_messages m LEFT JOIN orchestration_objects o ON o.ref='session:' || m.session_id
             WHERE m.ref=?1",
            [reference.to_string()],
            |row| {
                let session: Option<String> = row.get(1)?;
                Ok(json!({
                    "delivery": row.get::<_, String>(0)?,
                    "session_ref": session.map(parse_uuid).transpose()?.map(|id| Ref::uuid(RefKind::Session, id)),
                    "reason": row.get::<_, Option<String>>(2)?,
                    "replaces_session": optional_ref(row, 3)?,
                }))
            },
        ).optional()
    }
}

fn concerns(connection: &Connection, session: SessionId, reference: &Ref) -> Result<bool> {
    let me = Ref::uuid(RefKind::Session, session);
    let row = connection
        .query_row(
            "SELECT requested_session_id,session_id FROM routed_messages WHERE ref=?1",
            [reference.to_string()],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                ))
            },
        )
        .optional()?;
    let (Some((requested, delivered)), Some(event)) = (row, event_for(connection, reference)?)
    else {
        return Ok(false);
    };
    let written_in = payload_written_in(&event.payload);
    let RefEnvelope {
        target_ref: target,
        source_ref: source,
        ..
    } = event.refs;
    let id = session.to_string();
    if source == me
        || target == me
        || requested.as_ref() == Some(&id)
        || delivered.as_ref() == Some(&id)
    {
        return Ok(true);
    }
    // For a ticket, held until it has a worker or its worker can take it.
    if target.kind == RefKind::Ticket
        && connection
            .prepare(
                "SELECT 1 FROM orchestration_worker_sessions WHERE session_id=?1 AND ticket_id=?2",
            )?
            .exists(params![id, target.id])?
    {
        return Ok(true);
    }
    // A requirement stands for its super agent, and what the person writes to a
    // ticket names no session.
    let written_there =
        target.kind == RefKind::Ticket && source == Ref::person() && requested.is_none();
    if target.kind != RefKind::Requirement && !written_there {
        return Ok(false);
    }
    // It belongs to the chat it came from and to those that took over from it,
    // never to one that had already handed over when it was sent.
    let from = written_in
        .or_else(|| (source.kind == RefKind::Session).then(|| source.clone()))
        .or_else(|| requested.and_then(|id| format!("session:{id}").parse().ok()));
    if let Some(from) = from {
        return handed_on(connection, &from, &me);
    }
    // An older message to a ticket does not say. Whoever has or had the ticket
    // knows it: a chat told "absent" would let the same words be sent twice.
    let Some(brain) = orchestration_refs::origin(connection, &target, RefKind::Session)? else {
        return Ok(false);
    };
    handed_on(connection, &me, &brain)
}

/// Whether `to` is `from` or took over from it, through any number of handoffs.
fn handed_on(connection: &Connection, from: &Ref, to: &Ref) -> Result<bool> {
    connection
        .prepare(
            "WITH RECURSIVE later(ref, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT o.superseded_by, later.depth+1
                 FROM later JOIN orchestration_objects o ON o.ref=later.ref
                 WHERE o.superseded_by IS NOT NULL AND later.depth<64
             ) SELECT 1 FROM later WHERE ref=?2",
        )?
        .exists(params![from.to_string(), to.to_string()])
}

fn stage_name(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}
