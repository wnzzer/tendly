//! Messages addressed to the ledger survive a worker handoff. The queue holds
//! one record per sender ID and resolves its current recipient at delivery.
use super::*;
use commands::{MessageInput, send_locked, steer_locked, validate_message};
use tendly_domain::{AgentRole, Ref, RefEnvelope, RefKind, TicketStage};
use tendly_persistence::{Mention, MessageRoute, RouteSubmission};
use uuid::Uuid;

#[derive(Clone)]
struct Recipient {
    id: Option<SessionId>,
    closed: bool,
    replaces: Option<SessionId>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartRecipient {
    Never,
    BestEffort,
    /// Surface startup errors and allow follow-up with a delivered ticket's bound worker.
    LegacySessionId,
}

/// The chat a person's message was written in, and the configuration its
/// brain ran under then.
#[derive(Clone, Copy)]
struct Origin {
    chat: SessionId,
    brain_revision: Option<u64>,
}

fn terminal_ticket(stage: TicketStage) -> bool {
    matches!(stage, TicketStage::Delivered | TicketStage::Cancelled)
}

async fn recipient(state: &AppState, route: &MessageRoute) -> Result<Recipient> {
    let target = route.refs.target_ref.clone();
    let requested = route.requested_session;
    let route_id = route.id;
    let allow_delivered_worker = route.allow_delivered_worker;
    let person = route.refs.source_ref.kind == RefKind::Person;
    let repair_ticket = (route.refs.source_ref == Ref::system() && target.kind == RefKind::Session)
        .then(|| {
            route
                .refs
                .caused_by
                .as_ref()
                .filter(|cause| cause.kind == RefKind::Ticket)
        })
        .flatten()
        .and_then(Ref::uuid_id);
    db(state, move |store| {
        let Some(object) = store.object(&target)? else {
            return Ok(Recipient {
                id: None,
                closed: true,
                replaces: None,
            });
        };
        let mut closed = object.tombstone
            || matches!(
                object.state.as_str(),
                "delivered" | "cancelled" | "done" | "superseded"
            );
        let mut replaces = None;
        // One that ended before it got its task: the ticket's next worker
        // stands for it.
        let unbriefed = match target.uuid_id() {
            Some(id) if target.kind == RefKind::Session => store
                .get_session(id)?
                .is_some_and(|session| crate::agent_sessions::never_briefed(&session)),
            _ => false,
        };
        let id = match target.kind {
            RefKind::Ticket => {
                let ticket = store.ticket(target.uuid_id().unwrap())?;
                if let Some(ticket) = ticket {
                    // Check the original binding again whenever the queue drains.
                    if allow_delivered_worker
                        && object.state == "delivered"
                        && ticket.stage == TicketStage::Delivered
                        && requested.is_some()
                        && requested == ticket.session_id
                    {
                        closed = object.tombstone;
                    }
                    if ticket.stage == TicketStage::Queued {
                        None
                    } else {
                        replaces = requested
                            .filter(|id| Some(*id) != ticket.session_id)
                            .or_else(|| {
                                ticket
                                    .restarts
                                    .last()
                                    .and_then(|restart| restart.from_session_id)
                            });
                        ticket.session_id
                    }
                } else {
                    None
                }
            }
            RefKind::Requirement => store
                .requirement(target.uuid_id().unwrap())?
                .map(|r| r.brain_session_id),
            RefKind::Session => {
                if let Some(ticket) = object
                    .parent_ref
                    .filter(|parent| parent.kind == RefKind::Ticket)
                {
                    let ticket = store.ticket(ticket.uuid_id().unwrap())?;
                    closed |= ticket.as_ref().is_none_or(|ticket| {
                        (!person && terminal_ticket(ticket.stage))
                            || (allow_delivered_worker && ticket.session_id != target.uuid_id())
                    });
                    if unbriefed && let Some(ticket) = &ticket {
                        closed = object.tombstone || terminal_ticket(ticket.stage);
                    }
                    match ticket {
                        Some(ticket) if ticket.stage == TicketStage::Queued => None,
                        Some(ticket) if unbriefed => {
                            replaces = target.uuid_id().filter(|id| Some(*id) != ticket.session_id);
                            ticket.session_id
                        }
                        _ => target.uuid_id(),
                    }
                } else {
                    target.uuid_id()
                }
            }
            _ => None,
        };
        // A review repair goes to the ticket's worker. The brain's batched
        // wake shares the system source and ticket cause, so it is excluded.
        let repair_ticket = match repair_ticket.map(|id| store.ticket(id)).transpose()? {
            Some(Some(ticket)) => {
                let brain = store
                    .requirement(ticket.requirement_id)?
                    .map(|requirement| requirement.brain_session_id);
                (requested != brain).then_some(ticket)
            }
            _ => None,
        };
        if let Some(ticket) = repair_ticket {
            closed |= ticket.stage != TicketStage::Review
                || ticket.session_id != requested
                || !ticket.acceptance.iter().any(|condition| {
                    condition
                        .review_retry
                        .as_ref()
                        .is_some_and(|retry| retry.repair_message == Some(route_id))
                });
        }
        if let Some(id) = id {
            closed |= store
                .get_session(id)?
                .is_none_or(|session| session.archived_at.is_some());
        }
        Ok(Recipient {
            id,
            closed,
            replaces,
        })
    })
    .await
}

pub(super) async fn person(
    state: &AppState,
    id: SessionId,
    input: &MessageInput,
    steer: bool,
) -> Result<Option<Value>> {
    let message_id = input
        .id
        .parse()
        .map_err(|_| ApiError::bad("Invalid message ID"))?;
    let explicit = input.target_ref.clone();
    let (role, ticket, terminal, explicit) = db(state, move |store| {
        let role = store.session_role(id)?;
        let ticket = if role == Some(AgentRole::Worker) {
            store.historical_ticket_id(id)?
        } else {
            None
        };
        let explicit = match explicit {
            None if matches!(role, Some(AgentRole::Worker | AgentRole::Brain)) => {
                store.person_message_target(message_id, id)?
            }
            given => given,
        };
        let terminal = match ticket {
            Some(id) => store
                .ticket(id)?
                .is_some_and(|ticket| terminal_ticket(ticket.stage)),
            None => false,
        };
        Ok((role, ticket, terminal, explicit))
    })
    .await?;
    let session = Ref::uuid(RefKind::Session, id);
    let target = match (role, ticket) {
        (Some(AgentRole::Worker), Some(ticket)) => {
            let ticket = Ref::uuid(RefKind::Ticket, ticket);
            match explicit {
                Some(target) if target != ticket && target != session => {
                    return Err(ApiError::missing("Target"));
                }
                Some(target) => target,
                None if terminal => session,
                None => {
                    let historical = db(state, move |store| store.object(&session)).await?;
                    if historical.is_some_and(|view| view.superseded_by.is_some()) {
                        Ref::uuid(RefKind::Session, id)
                    } else {
                        ticket
                    }
                }
            }
        }
        (Some(AgentRole::Brain), _) => match explicit {
            Some(target) if matches!(target.kind, RefKind::Requirement | RefKind::Ticket) => {
                let lookup = target.clone();
                if !db(state, move |store| store.object_owned_by(&lookup, id)).await? {
                    return Err(ApiError::missing("Target"));
                }
                target
            }
            Some(target) if target != session => return Err(ApiError::missing("Target")),
            _ => session,
        },
        _ if explicit.is_some_and(|target| target != session) => {
            return Err(ApiError::missing("Target"));
        }
        _ if !input.mentions.is_empty() => {
            return Err(ApiError::bad(
                "Only a super agent's conversation takes references",
            ));
        }
        _ => return Ok(None),
    };
    let mentions = if input.mentions.is_empty() {
        Vec::new()
    } else if role == Some(AgentRole::Brain) {
        mentions(state, id, &input.mentions).await?
    } else {
        return Err(ApiError::bad(
            "Only a super agent's conversation takes references",
        ));
    };
    let explicit_worker_from_brain =
        role == Some(AgentRole::Brain) && target.kind == RefKind::Ticket;
    let start_recipient = if (role == Some(AgentRole::Brain) && !explicit_worker_from_brain)
        || (terminal && target.kind == RefKind::Session)
    {
        StartRecipient::BestEffort
    } else {
        StartRecipient::Never
    };
    let message = MessageRoute {
        id: message_id,
        refs: RefEnvelope {
            target_ref: target,
            source_ref: Ref::person(),
            caused_by: None,
            supersedes: None,
        },
        requested_session: (!explicit_worker_from_brain).then_some(id),
        written_in: Some(id),
        allow_delivered_worker: false,
        steer,
        text: input.content.clone(),
        revision: input.configuration_revision,
        mentions,
    };
    let origin = Origin {
        chat: id,
        brain_revision: input
            .configuration_revision
            .filter(|_| role == Some(AgentRole::Brain)),
    };
    route(
        state,
        message,
        None,
        Vec::new(),
        start_recipient,
        Some(origin),
    )
    .await
    .map(Some)
}

/// The most references one message carries.
pub(crate) const MAX_MENTIONS: usize = 4;

/// The ledger's snapshot of each ticket or requirement a person's message to
/// `brain` references, in the order given, each once. Whatever the client
/// named them, the names come from the ledger; an object outside this
/// brain's ledger is refused as missing.
async fn mentions(state: &AppState, brain: SessionId, refs: &[Ref]) -> Result<Vec<Mention>> {
    let mut unique: Vec<Ref> = Vec::new();
    for reference in refs {
        if !unique.contains(reference) {
            unique.push(reference.clone());
        }
    }
    if unique.len() > MAX_MENTIONS {
        return Err(ApiError::bad(format!(
            "A message references at most {MAX_MENTIONS} tickets or requirements"
        )));
    }
    if unique
        .iter()
        .any(|reference| !matches!(reference.kind, RefKind::Ticket | RefKind::Requirement))
    {
        return Err(ApiError::bad(
            "A message can reference only tickets and requirements",
        ));
    }
    let found = db(state, move |store| {
        let mut found = Vec::with_capacity(unique.len());
        for reference in &unique {
            if !store.object_owned_by(reference, brain)? {
                return Ok(None);
            }
            match store.mention(reference)? {
                Some(mention) => found.push(mention),
                None => return Ok(None),
            }
        }
        Ok(Some(found))
    })
    .await?;
    found.ok_or_else(|| ApiError::missing("Mention"))
}

pub(crate) async fn from_brain(
    state: &AppState,
    brain: SessionId,
    target: Ref,
    requested: Option<SessionId>,
    start_recipient: StartRecipient,
    arguments: &Value,
) -> Result<Value> {
    let text =
        crate::agent::text(arguments, "text").ok_or_else(|| ApiError::bad("text is required"))?;
    let steer = match arguments.get("mode") {
        None => false,
        Some(value) if value == "queue" => false,
        Some(value) if value == "steer" => true,
        _ => return Err(ApiError::bad("mode must be queue or steer")),
    };
    let id = match arguments.get("message_id") {
        None => Uuid::new_v4(),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|_| ApiError::bad("Invalid message_id"))?,
    };
    let caused_by = arguments
        .get("caused_by")
        .filter(|value| !value.is_null())
        .map(|value| serde_json::from_value::<Ref>(value.clone()))
        .transpose()
        .map_err(|_| ApiError::bad("Invalid caused_by"))?;
    if let Some(cause) = caused_by.clone()
        && !db(state, move |store| store.object_owned_by(&cause, brain)).await?
    {
        return Err(ApiError::missing("Cause"));
    }
    let message = MessageRoute {
        id,
        refs: RefEnvelope {
            target_ref: target,
            source_ref: Ref::uuid(RefKind::Session, brain),
            caused_by,
            supersedes: None,
        },
        requested_session: requested,
        written_in: None,
        allow_delivered_worker: start_recipient == StartRecipient::LegacySessionId,
        steer,
        text: text.to_owned(),
        revision: None,
        mentions: Vec::new(),
    };
    route(state, message, None, Vec::new(), start_recipient, None).await
}

pub(crate) async fn system_message(
    state: &AppState,
    id: SessionId,
    target: Ref,
    text: String,
    causes: Vec<Ref>,
    cursor: Option<i64>,
) -> Result<Value> {
    let message = MessageRoute {
        id: Uuid::new_v4(),
        refs: RefEnvelope {
            target_ref: target,
            source_ref: Ref::system(),
            caused_by: causes.first().cloned(),
            supersedes: None,
        },
        requested_session: Some(id),
        written_in: None,
        allow_delivered_worker: false,
        steer: false,
        text,
        revision: None,
        mentions: Vec::new(),
    };
    route(
        state,
        message,
        cursor.map(|cursor| (id, cursor)),
        causes,
        StartRecipient::Never,
        None,
    )
    .await
}

fn receipt(message: &MessageRoute, to: &Recipient, delivery: &str, reason: Option<&str>) -> Value {
    json!({
        "accepted": delivery != "closed",
        "id": message.id,
        "message_id": message.id,
        "ref": message.reference(),
        "refs": message.refs,
        "target_ref": message.refs.target_ref,
        "session_ref": to.id.map(|id| Ref::uuid(RefKind::Session, id)),
        "delivery": delivery,
        "sent": matches!(delivery, "delivered" | "steered"),
        "reason": reason,
        "replaces_session": to.replaces.map(|id| Ref::uuid(RefKind::Session, id)),
    })
}

async fn route(
    state: &AppState,
    message: MessageRoute,
    cursor: Option<(SessionId, i64)>,
    causes: Vec<Ref>,
    start_recipient: StartRecipient,
    origin: Option<Origin>,
) -> Result<Value> {
    validate_message(&input(&message, false))?;
    if start_recipient != StartRecipient::Never
        && let Some(id) = message.requested_session
        && !crate::agent_sessions::starting(id)
    {
        crate::worktree_setup::ready_for(state, id).await;
    }
    let _guard = state.operations.lock().await;
    // Check the originating chat, even when the person addressed a worker.
    // A retry of an accepted id still goes through normal deduplication,
    // including the content and target checks. The lock spans acceptance.
    if let Some(Origin {
        chat,
        brain_revision,
    }) = origin
    {
        // An ID the page gave up (commands::release_message) is refused, by
        // whichever chat the message would have reached.
        if conflicts_with_submission(state, chat, &message).await? {
            return Err(ApiError::conflict(
                "This message ID was already used for a different message",
            ));
        }
        if let Some(revision) = brain_revision
            && session_record(state, chat).await?.configuration_revision != revision
        {
            let reference = message.reference();
            if db(state, move |s| s.message_status(&reference))
                .await?
                .is_none()
            {
                return Err(ApiError::conflict(
                    "The session configuration changed. Refresh before sending.",
                ));
            }
        }
    }
    let to = recipient(state, &message).await?;
    // A worker on another machine has no client here to start: the message is
    // sent there.
    // Nor is one started for a message that is on its way to its task, or that
    // ended without it: the message waits.
    let start_recipient = match to.id {
        Some(id)
            if crate::agent_sessions::starting(id)
                || crate::remote_dispatch::stands_in(state, id).await?
                || session_record(state, id)
                    .await
                    .is_ok_and(|session| crate::agent_sessions::never_briefed(&session)) =>
        {
            StartRecipient::Never
        }
        _ => start_recipient,
    };
    if to.closed && message.refs.source_ref.kind == RefKind::System {
        return Ok(receipt(
            &message,
            &to,
            "closed",
            Some("The target is closed"),
        ));
    }
    // A super agent may not start a stopped session while the person has
    // paused dispatch; the person's own messages still start one.
    if start_recipient != StartRecipient::Never
        && message.refs.source_ref.kind != RefKind::Person
        && !to.closed
        && let Some(id) = to.id
        && state.chats.get(id).is_none_or(|r| !r.running())
        && crate::scheduler::dispatch_paused(state)
    {
        crate::scheduler::held_start(id, "message recipient");
        return Err(ApiError::conflict(format!(
            "{}; the session is stopped and this message was not sent. Send it again after dispatch resumes.",
            crate::scheduler::PAUSED_START
        )));
    }
    let initial = if to.closed {
        receipt(&message, &to, "closed", Some("The target is closed"))
    } else if to.id.is_some_and(|id| {
        crate::agent_sessions::starting(id) || state.chats.get(id).is_some_and(|r| r.running())
    }) {
        receipt(&message, &to, "queued", None)
    } else {
        receipt(
            &message,
            &to,
            "parked",
            Some("Waiting for an active session"),
        )
    };
    let outcome = db(state, {
        let message = message.clone();
        let initial = initial.clone();
        move |store| store.enqueue_message(&message, &initial, &causes, cursor)
    })
    .await?;
    match outcome {
        RouteSubmission::Duplicate(mut ack) => {
            ack["duplicate"] = json!(true);
            return Ok(ack);
        }
        RouteSubmission::Conflict => {
            return Err(ApiError::conflict(
                "This message ID was already used for a different message",
            ));
        }
        RouteSubmission::New if to.closed => return Ok(initial),
        RouteSubmission::New => {}
    }
    // Acceptance is durable. If this message beats the scheduler to the
    // switch, its original row (including mentions) waits behind the brief.
    if let Some(id) = to.id
        && brain_switch::flush_locked(state, id).await
    {
        return Ok(initial);
    }
    if start_recipient != StartRecipient::Never
        && let Some(id) = to.id
        && state.chats.get(id).is_none_or(|r| !r.running())
        && let Ok(session) = session_record(state, id).await
        && let Err(error) = start_locked(state, &session).await
    {
        if start_recipient == StartRecipient::LegacySessionId {
            let ack = receipt(&message, &to, "closed", Some(&error.message));
            let reference = message.reference();
            let reason = error.message.clone();
            db(state, move |store| {
                store.finish_message(&reference, "closed", Some(&reason), Some(&ack))
            })
            .await?;
            return Err(error);
        }
        tracing::debug!(session = %id, reason = %error.message, "message parked while the session is off");
    }
    let ack = dispatch(state, &message, to, true).await?;
    crate::scheduler::wake();
    Ok(ack)
}

fn input(message: &MessageRoute, enforce_revision: bool) -> MessageInput {
    MessageInput {
        id: message.id.to_string(),
        content: message.text.clone(),
        configuration_revision: if enforce_revision {
            message.revision
        } else {
            None
        },
        target_ref: Some(message.refs.target_ref.clone()),
        mentions: Vec::new(),
        mentioned: message.mentions.clone(),
        routed_ref: Some(message.reference()),
        automated: false,
    }
}

async fn dispatch(
    state: &AppState,
    message: &MessageRoute,
    to: Recipient,
    first: bool,
) -> Result<Value> {
    let mut reason: Option<String> = None;
    let elsewhere = match to.id.filter(|_| !to.closed) {
        Some(_) if first && has_earlier(state, message).await? => None,
        Some(id) => match crate::remote_dispatch::sent_before(state, id, message.id).await? {
            Some(known) => Some(known),
            None => crate::remote_dispatch::hand_over(state, id, message.id, &message.text).await?,
        },
        None => None,
    };
    let delivery = if to.closed {
        reason = Some("The target is closed".into());
        "closed"
    } else if let Some((delivery, why)) = elsewhere {
        reason = why;
        delivery
    } else if to.id.is_some_and(crate::agent_sessions::starting) {
        reason = Some("The worker is being started; this follows its task".into());
        "queued"
    } else if let Some(id) = to.id
        && let Some(runtime) = state.chats.get(id).filter(|runtime| runtime.running())
    {
        // A turn may end between accepting and dispatching. Never use a
        // pre-switch batch or steer a message into the departing client.
        if brain_switch::pending(state, id).is_some() {
            return Ok(receipt(message, &to, "queued", None));
        }
        let session = session_record(state, id).await?;
        let supports_steer =
            crate::adapters::capabilities(session.provider).is_some_and(|cap| cap.steer);
        let steer = first
            && message.steer
            && supports_steer
            && runtime.busy.load(Ordering::Acquire)
            && runtime.approvals.lock().expect("approvals").is_empty();
        let enforce_revision = message.requested_session == Some(id) && to.replaces != Some(id);
        if enforce_revision
            && message
                .revision
                .is_some_and(|revision| revision != session.configuration_revision)
        {
            reason = Some("The session configuration changed".into());
            "closed"
        } else if !steer && !runtime.idle() {
            if message.steer && !supports_steer {
                reason = Some("This client does not support steering".into());
            }
            "queued"
        } else if first && !steer && has_earlier(state, message).await? {
            "queued"
        } else if conflicts_with_submission(state, id, message).await? {
            reason = Some("This message ID was already used for a different message".into());
            "closed"
        } else {
            let result = if steer {
                steer_locked(state, id, &runtime, input(message, enforce_revision)).await
            } else {
                send_locked(state, &session, input(message, enforce_revision), false).await
            };
            match result {
                Ok((_, Json(receipt))) if receipt["id"].is_string() => {
                    if steer {
                        "steered"
                    } else {
                        "delivered"
                    }
                }
                Ok(_) => "parked",
                Err(error) => {
                    let reference = message.reference();
                    let status = db(state, move |store| store.message_status(&reference)).await?;
                    if status.is_some_and(|status| status["delivery"] == "dispatching") {
                        reason = Some("The native dispatch outcome is unknown".into());
                        "uncertain"
                    } else if error.status == StatusCode::CONFLICT {
                        "queued"
                    } else {
                        tracing::warn!(session = %id, reason = %error.message, "could not dispatch routed message");
                        "queued"
                    }
                }
            }
        }
    } else {
        reason = Some("Waiting for an active session".into());
        "parked"
    };
    let ack = receipt(message, &to, delivery, reason.as_deref());
    let stored = first.then(|| ack.clone());
    let reference = message.reference();
    db(state, move |store| {
        store.finish_message(&reference, delivery, reason.as_deref(), stored.as_ref())
    })
    .await?;
    // Only mark a waiting question answered once a live worker accepts or queues the reply.
    if matches!(delivery, "delivered" | "steered" | "queued")
        && let Some(id) = to.id
    {
        crate::report_asks::answered(state, id, &message.refs.source_ref, &message.text).await;
        if let Some(previous) = to.replaces {
            crate::report_asks::answered(state, previous, &message.refs.source_ref, &message.text)
                .await;
        }
    }
    Ok(ack)
}

async fn has_earlier(state: &AppState, message: &MessageRoute) -> Result<bool> {
    let message = message.clone();
    db(state, move |store| store.has_earlier_message(&message)).await
}

async fn conflicts_with_submission(
    state: &AppState,
    id: SessionId,
    message: &MessageRoute,
) -> Result<bool> {
    let mid = message.id.to_string();
    let content = message.text.clone();
    Ok(db(state, move |store| {
        store.chat_submission(id, &mid, &content)
    })
    .await?
        == Some(false))
}

pub(super) async fn drain(state: &AppState) -> Result<()> {
    let _guard = state.operations.lock().await;
    let pending = db(state, |store| store.pending_messages(None, 4096)).await?;
    let mut deferred = std::collections::HashSet::new();
    for message in pending {
        let to = recipient(state, &message).await?;
        // The batch was read before the transaction advanced its revisions.
        // Read this brain's rows afresh next pass, in their original order.
        if let Some(id) = to.id
            && (deferred.contains(&id) || brain_switch::flush_locked(state, id).await)
        {
            deferred.insert(id);
            continue;
        }
        let destination = to.id;
        let ack = dispatch(state, &message, to, false).await?;
        // A busy turn can end between rows. If a row stayed in the queue,
        // no later row to that client may take the newly available turn.
        if let Some(id) = destination
            && matches!(ack["delivery"].as_str(), Some("queued" | "parked"))
        {
            deferred.insert(id);
        }
    }
    Ok(())
}

pub(super) async fn import(
    state: &AppState,
    session: SessionId,
    id: Uuid,
    text: String,
    ticket: Uuid,
) -> Result<()> {
    enqueue_system_message(
        state,
        id,
        text,
        session,
        Ref::uuid(RefKind::Ticket, ticket),
        None,
    )
    .await
}

pub(crate) async fn queue_review_repair(
    state: &AppState,
    session: SessionId,
    id: Uuid,
    text: String,
    ticket: Uuid,
) -> Result<()> {
    enqueue_system_message(
        state,
        id,
        text,
        session,
        Ref::uuid(RefKind::Session, session),
        Some(Ref::uuid(RefKind::Ticket, ticket)),
    )
    .await
}

async fn enqueue_system_message(
    state: &AppState,
    id: Uuid,
    text: String,
    session: SessionId,
    target_ref: Ref,
    caused_by: Option<Ref>,
) -> Result<()> {
    let message = MessageRoute {
        id,
        refs: RefEnvelope {
            target_ref,
            source_ref: Ref::system(),
            caused_by,
            supersedes: None,
        },
        requested_session: Some(session),
        written_in: None,
        allow_delivered_worker: false,
        steer: false,
        text,
        revision: None,
        mentions: Vec::new(),
    };
    let to = recipient(state, &message).await?;
    let ack = receipt(
        &message,
        &to,
        if to.closed { "closed" } else { "parked" },
        None,
    );
    match db(state, move |store| {
        store.enqueue_message(&message, &ack, &[], None)
    })
    .await?
    {
        RouteSubmission::New | RouteSubmission::Duplicate(_) => Ok(()),
        RouteSubmission::Conflict => Err(ApiError::conflict("Queued message ID already in use")),
    }
}
