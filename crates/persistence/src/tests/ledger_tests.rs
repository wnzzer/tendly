use super::*;
use tendly_domain::{
    Acceptance, AcceptanceCheck, Deliverable, ReportState, Requirement, RequirementStatus, Restart,
    Ticket, TicketStage,
};

fn ticket(requirement: &Requirement, workspace: WorkspaceId, key: &str) -> Ticket {
    Ticket {
        kind: None,
        follow_up_to: None,
        id: Uuid::new_v4(),
        requirement_id: requirement.id,
        key: key.to_owned(),
        title: format!("Ticket {key}"),
        task: "Do it".to_owned(),
        deliverable: Deliverable::Code,
        stage: TicketStage::Draft,
        provider: ProviderKind::Codex,
        endpoint_id: None,
        machine: None,
        model: None,
        effort: None,
        codex_fast: false,
        workspace_id: workspace,
        isolated: true,
        base: None,
        review_base: None,
        review: None,
        integration: false,
        push_to: Vec::new(),
        scope: vec!["src/".to_owned()],
        depends_on: Vec::new(),
        acceptance: Acceptance::defaults(Deliverable::Code),
        session_id: None,
        created_by: "brain".to_owned(),
        stall: None,
        routing: Default::default(),
        restarts: Vec::new(),
        risk_record: None,
        forced: None,
        stall_recoveries: Vec::new(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

#[test]
fn a_plan_round_trips_and_its_tickets_keep_their_order() {
    let store = Store::open(":memory:").unwrap();
    let workspace = store.create_workspace("fixture", "/fixture").unwrap();
    let brain = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "Brain")
        .unwrap();
    let now = Utc::now();
    let requirement = Requirement {
        id: Uuid::new_v4(),
        brain_session_id: brain.id,
        title: "Onboarding".to_owned(),
        goal: "Guide new writers".to_owned(),
        priority: 1,
        status: RequirementStatus::Draft,
        acceptance: vec![Acceptance {
            id: Uuid::new_v4(),
            workspace: None,
            label: "Tests pass".to_owned(),
            check: AcceptanceCheck::Command {
                run: "cargo test".to_owned(),
            },
            met: false,
            met_at: None,
            status: tendly_domain::AcceptanceStatus::Pending,
            checked_at: None,
            output: None,
            manual: false,
            judged_by: None,
            run_as: None,
            verifier: None,
            reruns: 0,
            review_retry: None,
            implicit: false,
        }],
        created_at: now,
        updated_at: now,
    };
    let first = ticket(&requirement, workspace.id, "A");
    let mut second = ticket(&requirement, workspace.id, "B");
    second.depends_on = vec![first.id];
    store
        .create_plan(&requirement, &[first.clone(), second.clone()])
        .unwrap();
    let third = ticket(&requirement, workspace.id, "C");
    store.add_ticket(&third).unwrap();

    assert_eq!(
        store.requirement(requirement.id).unwrap().unwrap(),
        requirement
    );
    assert_eq!(
        store.requirements_of(brain.id).unwrap(),
        vec![requirement.clone()]
    );
    let keys: Vec<String> = store
        .tickets_of(requirement.id)
        .unwrap()
        .into_iter()
        .map(|ticket| ticket.key)
        .collect();
    assert_eq!(keys, ["A", "B", "C"]);
    assert_eq!(store.ticket(second.id).unwrap().unwrap(), second);

    let worker = store
        .create_session(workspace.id, ProviderKind::Codex, "Worker")
        .unwrap();
    let mut running = second.clone();
    running.stage = TicketStage::Running;
    running.session_id = Some(worker.id);
    store.update_ticket(&running).unwrap();
    assert_eq!(
        store.ticket_of_session(worker.id).unwrap().unwrap(),
        running
    );

    // A worker session going away leaves its ticket, without the session.
    store.set_session_archived(worker.id, true).unwrap();
    assert!(store.delete_session(worker.id).unwrap());
    assert_eq!(store.ticket(second.id).unwrap().unwrap().session_id, None);

    // A duplicate key in one requirement is refused, and the plan with it.
    let other = Requirement {
        id: Uuid::new_v4(),
        ..requirement.clone()
    };
    let twice = [
        ticket(&other, workspace.id, "A"),
        ticket(&other, workspace.id, "A"),
    ];
    assert!(store.create_plan(&other, &twice).is_err());
    assert_eq!(store.requirement(other.id).unwrap(), None);

    // The brain going away takes its requirements and their tickets.
    store.set_session_archived(brain.id, true).unwrap();
    assert!(store.delete_session(brain.id).unwrap());
    assert_eq!(store.requirement(requirement.id).unwrap(), None);
    assert_eq!(store.ticket(first.id).unwrap(), None);
}

/// One active requirement with a running ticket, its brain and its worker.
fn brain_fixture(store: &Store, key: &str) -> (Session, Requirement, Ticket, Session) {
    let workspace = store.create_workspace("fixture", "/fixture").unwrap();
    let brain = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "Brain")
        .unwrap();
    let now = Utc::now();
    let requirement = Requirement {
        id: Uuid::new_v4(),
        brain_session_id: brain.id,
        title: format!("Requirement {key}"),
        goal: String::new(),
        priority: 0,
        status: RequirementStatus::Active,
        acceptance: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    let planned = ticket(&requirement, workspace.id, key);
    store
        .create_plan(&requirement, std::slice::from_ref(&planned))
        .unwrap();
    let worker = store
        .create_session(workspace.id, ProviderKind::Codex, "Worker")
        .unwrap();
    let mut running = planned;
    running.stage = TicketStage::Running;
    running.session_id = Some(worker.id);
    store.update_ticket(&running).unwrap();
    (brain, requirement, running, worker)
}

fn report(
    store: &Store,
    worker: SessionId,
    state: ReportState,
    summary: &str,
    question: Option<&str>,
) -> tendly_domain::AgentReport {
    store
        .add_report(
            worker,
            NewReport {
                state,
                summary,
                detail: None,
                question,
            },
        )
        .unwrap()
}

#[test]
fn upgrading_a_delivery_with_a_rewritten_timestamp_leaves_its_report_missing() {
    let fixture = TempProfileDatabase::new();
    let id = {
        let store = Store::open(&fixture.path).unwrap();
        let (_, _, ticket, worker) = brain_fixture(&store, "A");
        let accepted = report(&store, worker.id, ReportState::Ready, "v2", None);
        let follow_up = report(&store, worker.id, ReportState::Ready, "v3", None);
        let connection = store.connection.lock().unwrap();
        connection
            .execute_batch(
                "ALTER TABLE tickets DROP COLUMN delivery_report_id; PRAGMA user_version=36;",
            )
            .unwrap();
        connection
            .execute(
                "UPDATE tickets SET stage='delivered', updated_at=?2 WHERE id=?1",
                params![ticket.id.to_string(), accepted.created_at.to_rfc3339()],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE tickets SET updated_at=?2 WHERE id=?1",
                params![ticket.id.to_string(), follow_up.created_at.to_rfc3339()],
            )
            .unwrap();
        ticket.id
    };

    let store = Store::open(&fixture.path).unwrap();
    let mut ticket = store.ticket(id).unwrap().unwrap();
    assert_eq!(ticket.stage, TicketStage::Delivered);
    assert!(store.delivery_report(id).unwrap().is_none());
    ticket.updated_at = Utc::now();
    store.update_ticket(&ticket).unwrap();
    assert!(store.delivery_report(id).unwrap().is_none());
}

#[test]
fn review_follow_up_migration_runs_on_schema_38_39_and_partial_states() {
    // 38: 0.1.149, before both 0039 (report_asks) and 0040. 39: a build with
    // 0039 only. Partial: one column already there; the rest must still be added.
    for (version, drops) in [
        (
            38,
            "ALTER TABLE tickets DROP COLUMN kind; ALTER TABLE agent_reports DROP COLUMN review_repair;
             DROP TABLE report_asks;",
        ),
        (
            39,
            "ALTER TABLE tickets DROP COLUMN kind; ALTER TABLE agent_reports DROP COLUMN review_repair;",
        ),
        (39, "ALTER TABLE agent_reports DROP COLUMN review_repair;"),
    ] {
        let store = Store::open(":memory:").unwrap();
        let (_, _, ticket, worker) = brain_fixture(&store, "A");
        let ready = report(&store, worker.id, ReportState::Ready, "Done", None);
        let connection = store.connection.into_inner().unwrap();
        connection
            .execute_batch(&format!(
                "DROP INDEX tickets_follow_up_to;
                 ALTER TABLE tickets DROP COLUMN follow_up_to;
                 ALTER TABLE tickets DROP COLUMN stall_recoveries;
                 {drops}
                 PRAGMA user_version={version};"
            ))
            .unwrap();
        let mut connection = connection;
        for _ in 0..2 {
            let store = Store::open_connection(connection).unwrap();
            let upgraded = store.ticket(ticket.id).unwrap().unwrap();
            assert_eq!(upgraded.kind, None);
            assert_eq!(upgraded.follow_up_to, None);
            assert!(upgraded.stall_recoveries.is_empty());
            assert_eq!(store.follow_up_ticket(ticket.id).unwrap(), None);
            connection = store.connection.into_inner().unwrap();
            let repair: i64 = connection
                .query_row(
                    "SELECT review_repair FROM agent_reports WHERE id=?1",
                    [ready.id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(repair, 0);
            for name in ["tickets_follow_up_to", "report_asks", "report_asks_watching"] {
                assert!(
                    connection
                        .prepare("SELECT 1 FROM sqlite_master WHERE name=?1")
                        .unwrap()
                        .exists([name])
                        .unwrap(),
                    "{name} after upgrading from {version}"
                );
            }
            assert!(
                connection
                    .prepare("SELECT 1 FROM sqlite_master WHERE name='tickets_follow_up_to'")
                    .unwrap()
                    .exists([])
                    .unwrap()
            );
            assert_eq!(
                connection
                    .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                    .unwrap(),
                crate::migrations::SCHEMA_VERSION,
            );
        }
    }
}

#[test]
fn upgrades_both_orders_of_0037_and_0038_without_rewriting_deliveries() {
    for version in [36, 37, 38] {
        let store = Store::open(":memory:").unwrap();
        let (_, _, mut ticket, worker) = brain_fixture(&store, "A");
        let ready = report(&store, worker.id, ReportState::Ready, "Accepted", None);
        ticket.stage = TicketStage::Review;
        store.update_ticket(&ticket).unwrap();
        ticket.stage = TicketStage::Delivered;
        assert!(
            store
                .update_ticket_with_report(&ticket, Some(Some(ready.id)))
                .unwrap()
        );
        report(&store, worker.id, ReportState::Ready, "Follow-up", None);
        let connection = store.connection.into_inner().unwrap();
        connection
            .execute_batch("ALTER TABLE tickets DROP COLUMN review_report_confirmed;")
            .unwrap();
        if version != 38 {
            connection
                .execute_batch("ALTER TABLE tickets DROP COLUMN delivery_report_id;")
                .unwrap();
        }
        if version != 37 {
            let s9 = include_str!("../../../../migrations/0037_orchestration_refs.sql");
            for line in s9
                .lines()
                .filter_map(|line| line.strip_prefix("CREATE TRIGGER "))
            {
                let trigger = line.split_whitespace().next().unwrap();
                connection
                    .execute_batch(&format!("DROP TRIGGER {trigger};"))
                    .unwrap();
            }
            connection
                .execute_batch(
                    "DROP VIEW orchestration_worker_sessions;
                     DROP TABLE routed_messages;
                     DROP TABLE native_approval_refs;
                     DROP TABLE orchestration_events;
                     DROP TABLE orchestration_objects;",
                )
                .unwrap();
        }
        connection
            .pragma_update(None, "user_version", version)
            .unwrap();
        let mut connection = connection;
        for _ in 0..2 {
            let store = Store::open_connection(connection).unwrap();
            assert_eq!(
                store
                    .object(&tendly_domain::Ref::uuid(
                        tendly_domain::RefKind::Ticket,
                        ticket.id
                    ))
                    .unwrap()
                    .unwrap()
                    .state,
                "delivered",
            );
            assert_eq!(
                store
                    .delivery_report(ticket.id)
                    .unwrap()
                    .map(|report| report.id),
                (version == 38).then_some(ready.id),
            );
            connection = store.connection.into_inner().unwrap();
            assert_eq!(
                connection
                    .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                    .unwrap(),
                crate::migrations::SCHEMA_VERSION,
            );
            // A question's extras have their table whichever way the database came.
            connection
                .query_row("SELECT count(*) FROM report_asks", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap();
            connection
                .query_row("SELECT count(*) FROM ticket_progress_notes", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap();
        }
    }
}

#[test]
fn automatic_delivery_does_not_replace_a_confirmed_review_report() {
    let store = Store::open(":memory:").unwrap();
    let (_, _, mut ticket, worker) = brain_fixture(&store, "A");
    ticket.stage = TicketStage::Review;
    store.update_ticket(&ticket).unwrap();
    let v2 = report(&store, worker.id, ReportState::Ready, "v2", None);
    assert!(
        store
            .update_ticket_with_report(&ticket, Some(Some(v2.id)))
            .unwrap()
    );
    let v3 = report(&store, worker.id, ReportState::Ready, "v3", None);
    ticket.stage = TicketStage::Delivered;
    assert!(!store.update_ticket_with_report(&ticket, None).unwrap());
    assert_eq!(
        store.ticket(ticket.id).unwrap().unwrap().stage,
        TicketStage::Review
    );
    assert!(
        store
            .update_ticket_with_report(&ticket, Some(Some(v3.id)))
            .unwrap()
    );
    assert_eq!(store.delivery_report(ticket.id).unwrap().unwrap().id, v3.id);
}

#[test]
fn the_brain_inbox_folds_progress_and_keeps_what_needs_a_decision() {
    let store = Store::open(":memory:").unwrap();
    let (brain, _requirement, _ticket, worker) = brain_fixture(&store, "A");
    report(
        &store,
        worker.id,
        ReportState::Progress,
        "Old progress",
        None,
    );
    report(
        &store,
        worker.id,
        ReportState::Progress,
        "Latest progress",
        None,
    );
    report(
        &store,
        worker.id,
        ReportState::NoAction,
        "Nothing to do",
        None,
    );
    // Progress and no_action are news, not decisions: nobody to wake. The
    // reports stay in the ledger for the ticket's detail view, and the inbox
    // holds only the latest progress line, ready to ride along with a real
    // decision.
    assert!(store.brains_with_pending_decisions().unwrap().is_empty());
    let inbox = store.brain_inbox(brain.id).unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].report.summary, "Latest progress");
    assert_eq!(store.pending_reports(brain.id, 10).unwrap().len(), 3);

    // Waiting without a question is waiting on work the scheduler owns, so
    // it does not wake the brain either.
    report(
        &store,
        worker.id,
        ReportState::Waiting,
        "Waiting for the other ticket",
        None,
    );
    assert!(store.brains_with_pending_decisions().unwrap().is_empty());
    assert_eq!(store.brain_inbox(brain.id).unwrap().len(), 1);

    // Waiting with a question needs the person, so it does.
    report(
        &store,
        worker.id,
        ReportState::Waiting,
        "Needs a choice",
        Some("Which key?"),
    );
    assert_eq!(
        store.brains_with_pending_decisions().unwrap(),
        vec![brain.id]
    );
    let inbox = store.brain_inbox(brain.id).unwrap();
    let summaries: Vec<_> = inbox
        .iter()
        .map(|item| item.report.summary.as_str())
        .collect();
    assert_eq!(summaries, ["Latest progress", "Needs a choice"]);
    assert!(inbox.iter().all(|item| !item.superseded));
    // The full report stream, not the folded inbox, keeps every progress row.
    assert_eq!(store.pending_reports(brain.id, 10).unwrap().len(), 5);

    // A terminal report still wakes, and carries the latest progress beside it.
    report(
        &store,
        worker.id,
        ReportState::Ready,
        "Ready to review",
        None,
    );
    let inbox = store.brain_inbox(brain.id).unwrap();
    let summaries: Vec<_> = inbox
        .iter()
        .map(|item| item.report.summary.as_str())
        .collect();
    assert_eq!(
        summaries,
        ["Latest progress", "Needs a choice", "Ready to review"]
    );
}

#[test]
fn a_report_still_waiting_when_its_worker_is_replaced_still_reaches_the_brain() {
    let store = Store::open(":memory:").unwrap();
    let (brain, _requirement, ticket, old) = brain_fixture(&store, "A");
    let blocked = report(
        &store,
        old.id,
        ReportState::Blocked,
        "Stuck on OSS credentials",
        None,
    );
    let replacement = store
        .create_session(ticket.workspace_id, ProviderKind::ClaudeCode, "Replacement")
        .unwrap();
    let mut restarted = store.ticket(ticket.id).unwrap().unwrap();
    restarted.restarts.push(Restart {
        from_session_id: Some(old.id),
        from_provider: ProviderKind::Codex,
        from_endpoint_id: None,
        to_session_id: replacement.id,
        to_provider: ProviderKind::ClaudeCode,
        to_endpoint_id: None,
        by: "person".to_owned(),
        reason: Some("stuck".to_owned()),
        at: Utc::now(),
    });
    restarted.session_id = Some(replacement.id);
    restarted.provider = ProviderKind::ClaudeCode;
    store.update_ticket(&restarted).unwrap();

    // The old session no longer owns the ticket, but its undelivered report
    // must not fall out of the inbox.
    assert_eq!(
        store.brains_with_pending_decisions().unwrap(),
        vec![brain.id]
    );
    let inbox = store.brain_inbox(brain.id).unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].report.id, blocked.id);
    assert_eq!(inbox[0].ticket_id, ticket.id);
    assert!(inbox[0].superseded);
    // The report names the client that made it, not the ticket's new one.
    assert_eq!(inbox[0].provider, ProviderKind::Codex);
    assert!(store.pending_reports(brain.id, 10).unwrap()[0].superseded);
}

#[test]
fn delivery_cursor_survives_reopening_and_undelivered_reports_are_not_lost() {
    let path = std::env::temp_dir().join(format!("tendly-inbox-{}.db", Uuid::new_v4()));
    let (brain, ticket, worker, blocked) = {
        let store = Store::open(&path).unwrap();
        let (brain, _requirement, ticket, worker) = brain_fixture(&store, "A");
        report(
            &store,
            worker.id,
            ReportState::Progress,
            "Old progress",
            None,
        );
        let blocked = report(
            &store,
            worker.id,
            ReportState::Blocked,
            "Blocked before the restart",
            None,
        );
        let inbox = store.brain_inbox(brain.id).unwrap();
        assert_eq!(inbox.len(), 2, "latest progress and the decision");
        store
            .mark_reports_delivered(brain.id, inbox.last().unwrap().report.id)
            .unwrap();
        (brain.id, ticket, worker.id, blocked)
    };

    // A new process: the cursor is in the ledger, so nothing is repeated.
    let store = Store::open(&path).unwrap();
    assert!(store.brain_inbox(brain).unwrap().is_empty());
    assert!(store.brains_with_pending_decisions().unwrap().is_empty());

    // Reports made after the cursor still wait for the brain, without the
    // progress and decision it already got.
    report(
        &store,
        worker,
        ReportState::Waiting,
        "Needs a choice",
        Some("Which?"),
    );
    assert_eq!(store.brains_with_pending_decisions().unwrap(), vec![brain]);
    let inbox = store.brain_inbox(brain).unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].report.summary, "Needs a choice");
    assert_ne!(inbox[0].report.id, blocked.id);
    assert_eq!(store.ticket(ticket.id).unwrap().unwrap().id, ticket.id);
    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn ref_preview_upgrade_keeps_pending_messages_and_events() {
    use tendly_domain::{Ref, RefEnvelope};

    let fixture = TempProfileDatabase::new();
    let message = MessageRoute {
        id: Uuid::new_v4(),
        refs: RefEnvelope {
            target_ref: Ref::system(),
            source_ref: Ref::person(),
            caused_by: None,
            supersedes: None,
        },
        requested_session: None,
        written_in: None,
        allow_delivered_worker: false,
        steer: false,
        text: "Still waiting in the REF preview".into(),
        revision: None,
        mentions: Vec::new(),
    };
    let ack = serde_json::json!({"message_id": message.id, "delivery": "parked"});
    let event;
    {
        let store = Store::open(&fixture.path).unwrap();
        assert!(matches!(
            store.enqueue_message(&message, &ack, &[], None).unwrap(),
            RouteSubmission::New
        ));
        event = store.object_event(&message.reference()).unwrap().unwrap();
        // The published REF preview installed the same S9 schema as 0037.
        store
            .connection
            .lock()
            .unwrap()
            .pragma_update(None, "user_version", 35)
            .unwrap();
    }
    let store = Store::open(&fixture.path).unwrap();
    let pending = store.pending_messages(None, 10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, message.id);
    assert_eq!(pending[0].text, message.text);
    let reference = message.reference();
    assert_eq!(
        store.object_event(&reference).unwrap().unwrap().event_id,
        event.event_id
    );
    assert!(matches!(
        store.enqueue_message(&message, &ack, &[], None).unwrap(),
        RouteSubmission::Duplicate(saved) if saved == ack
    ));
    assert_eq!(
        store
            .connection
            .lock()
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        crate::migrations::SCHEMA_VERSION
    );
}

#[test]
fn incomplete_ref_preview_rolls_back_and_keeps_the_old_version() {
    for (change, missing) in [
        ("DROP TABLE routed_messages", "routed_messages"),
        ("DROP TABLE orchestration_objects", "orchestration_objects"),
        (
            "ALTER TABLE native_approval_refs DROP COLUMN approval_ref",
            "approval_ref",
        ),
        (
            "DROP TABLE native_approval_refs;
             CREATE TABLE native_approval_refs (
                 session_id TEXT NOT NULL, request_id TEXT NOT NULL,
                 request_event_ref TEXT NOT NULL, approval_ref TEXT NOT NULL
             );",
            "native_approval_refs columns",
        ),
        (
            "DROP TABLE orchestration_events;
             CREATE TABLE orchestration_events (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT, ref TEXT NOT NULL,
                 kind TEXT NOT NULL, at TEXT NOT NULL, target_ref TEXT NOT NULL,
                 source_ref TEXT NOT NULL, caused_by TEXT, supersedes TEXT,
                 object_ref TEXT NOT NULL, replaces TEXT,
                 refs_derived INTEGER NOT NULL DEFAULT 0, payload TEXT NOT NULL DEFAULT '{}'
             );
             CREATE INDEX orchestration_events_target ON orchestration_events(target_ref, seq);
             CREATE INDEX orchestration_events_object ON orchestration_events(object_ref, seq);",
            "orchestration_events indexes",
        ),
        (
            "DROP INDEX orchestration_events_target;
             CREATE INDEX orchestration_events_target ON orchestration_events(seq, target_ref);",
            "orchestration_events_target index columns",
        ),
        (
            "DROP VIEW orchestration_worker_sessions",
            "orchestration_worker_sessions",
        ),
        (
            "DROP TRIGGER object_worker_replace",
            "object_worker_replace",
        ),
    ] {
        let fixture = TempProfileDatabase::new();
        {
            let store = Store::open(&fixture.path).unwrap();
            let workspace = store.create_workspace("Repo", "/fixture").unwrap();
            store
                .create_session(workspace.id, ProviderKind::Codex, "Worker")
                .unwrap();
            let connection = store.connection.lock().unwrap();
            connection
                .execute("UPDATE sessions SET updated_at=''", [])
                .unwrap();
            connection.execute_batch(change).unwrap();
            connection.pragma_update(None, "user_version", 36).unwrap();
        }
        let error = Store::open(&fixture.path)
            .err()
            .expect("incomplete S9 schema accepted")
            .to_string();
        assert!(
            error.contains("Incomplete S9 schema for migration 0037"),
            "{error}"
        );
        assert!(error.contains(missing), "{error}");
        let connection = Connection::open(&fixture.path).unwrap();
        assert_eq!(
            connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            36
        );
        assert_eq!(
            connection
                .query_row("SELECT updated_at FROM sessions", [], |row| row
                    .get::<_, String>(0))
                .unwrap(),
            ""
        );
    }
}

#[test]
fn incomplete_delivery_schema_rolls_back_and_keeps_the_old_version() {
    for (change, problem, delivery_column_count) in [
        (
            "ALTER TABLE tickets DROP COLUMN delivery_report_id;
             ALTER TABLE tickets ADD COLUMN delivery_report_id INTEGER;",
            "delivery_report_id foreign keys",
            1,
        ),
        (
            "ALTER TABLE tickets DROP COLUMN delivery_report_id;
             ALTER TABLE tickets ADD COLUMN delivery_report_id INTEGER REFERENCES agent_reports(id) ON DELETE CASCADE;",
            "delivery_report_id foreign keys",
            1,
        ),
        (
            "ALTER TABLE tickets DROP COLUMN review_report_confirmed;
             ALTER TABLE tickets ADD COLUMN review_report_confirmed INTEGER DEFAULT 0;",
            "review_report_confirmed column",
            1,
        ),
        (
            "ALTER TABLE tickets DROP COLUMN delivery_report_id;
             ALTER TABLE tickets DROP COLUMN review_report_confirmed;
             ALTER TABLE tickets ADD COLUMN review_report_confirmed INTEGER NOT NULL;",
            "review_report_confirmed column",
            0,
        ),
        (
            "ALTER TABLE tickets DROP COLUMN review_report_confirmed;
             ALTER TABLE tickets ADD COLUMN review_report_confirmed INTEGER NOT NULL DEFAULT 1;",
            "review_report_confirmed column",
            1,
        ),
    ] {
        let fixture = TempProfileDatabase::new();
        {
            let store = Store::open(&fixture.path).unwrap();
            let workspace = store.create_workspace("Repo", "/fixture").unwrap();
            store.create_session(workspace.id, ProviderKind::Codex, "Worker").unwrap();
            let db = store.connection.lock().unwrap();
            db.execute("UPDATE sessions SET updated_at=''", []).unwrap();
            db.execute_batch(change).unwrap();
            db.pragma_update(None, "user_version", 37).unwrap();
        }
        let error = Store::open(&fixture.path)
            .err()
            .expect("incomplete delivery schema accepted")
            .to_string();
        assert!(error.contains("migration 0038"), "{error}");
        assert!(error.contains(problem), "{error}");
        let db = Connection::open(&fixture.path).unwrap();
        assert_eq!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0)).unwrap(),
            37
        );
        assert_eq!(
            db.query_row("SELECT updated_at FROM sessions", [], |row| row.get::<_, String>(0)).unwrap(),
            ""
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM pragma_table_info('tickets') WHERE name='delivery_report_id'",
                [],
                |row| row.get::<_, i64>(0),
            ).unwrap(),
            delivery_column_count,
        );
    }
}

#[test]
fn references_survive_v36_upgrade_worker_replacement_and_deletion() {
    use tendly_domain::{Ref, RefKind, ReportState, Restart};

    let fixture = TempProfileDatabase::new();
    let workspace_id;
    let brain_id;
    let requirement;
    let mut work;
    let first;
    let next;
    let report;
    {
        let store = Store::open(&fixture.path).unwrap();
        let workspace = store.create_workspace("Repo", "/fixture").unwrap();
        workspace_id = workspace.id;
        let brain = store
            .create_session(workspace_id, ProviderKind::Codex, "Brain")
            .unwrap();
        brain_id = brain.id;
        requirement = Requirement {
            id: Uuid::new_v4(),
            brain_session_id: brain_id,
            title: "Requirement".into(),
            goal: String::new(),
            priority: 0,
            status: RequirementStatus::Active,
            acceptance: vec![Acceptance::person("Delivery")],
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        first = store
            .create_session(workspace_id, ProviderKind::Codex, "First worker")
            .unwrap()
            .id;
        next = store
            .create_session(workspace_id, ProviderKind::ClaudeCode, "Replacement")
            .unwrap()
            .id;
        work = ticket(&requirement, workspace_id, "A");
        work.stage = TicketStage::Running;
        work.session_id = Some(first);
        store.create_plan(&requirement, &[work.clone()]).unwrap();
        report = store
            .add_report(
                first,
                NewReport {
                    state: ReportState::Ready,
                    summary: "Ready before replacement",
                    detail: None,
                    question: None,
                },
            )
            .unwrap()
            .id;
        work.restarts.push(Restart {
            from_session_id: Some(first),
            from_provider: ProviderKind::Codex,
            from_endpoint_id: None,
            to_session_id: next,
            to_provider: ProviderKind::ClaudeCode,
            to_endpoint_id: None,
            by: "person".into(),
            reason: None,
            at: Utc::now(),
        });
        work.session_id = Some(next);
        store.update_ticket(&work).unwrap();

        let connection = store.connection.lock().unwrap();
        let triggers = {
            let mut statement = connection.prepare(
                "SELECT name FROM sqlite_schema WHERE type='trigger' AND (name LIKE 'object_%' OR name LIKE 'event_%')"
            ).unwrap();
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>>>()
                .unwrap()
        };
        for trigger in triggers {
            connection
                .execute_batch(&format!("DROP TRIGGER {trigger}"))
                .unwrap();
        }
        connection
            .execute_batch(
                "DROP VIEW orchestration_worker_sessions;
             DROP TABLE routed_messages;
             DROP TABLE orchestration_events;
             DROP TABLE orchestration_objects;
             DROP TABLE native_approval_refs;
             UPDATE tickets SET acceptance=json_remove(acceptance, '$[0].id');
             UPDATE requirements SET acceptance=json_remove(acceptance, '$[0].id');
             PRAGMA user_version=36;",
            )
            .unwrap();
    }
    let work_ref = Ref::uuid(RefKind::Ticket, work.id);
    let old = Ref::uuid(RefKind::Session, first);
    let replacement = Ref::uuid(RefKind::Session, next);
    let report_ref = Ref::report(report);
    let migrated_condition;
    {
        let store = Store::open(&fixture.path).unwrap();
        let old_view = store.object(&old).unwrap().unwrap();
        assert_eq!(old_view.state, "superseded");
        assert_eq!(old_view.parent_ref.as_ref(), Some(&work_ref));
        assert_eq!(old_view.workspace_id, Some(workspace_id));
        assert_eq!(old_view.superseded_by, Some(replacement.clone()));
        assert_eq!(
            store.object(&replacement).unwrap().unwrap().replaces,
            Some(old.clone())
        );
        assert_eq!(
            store.object(&report_ref).unwrap().unwrap().state,
            "superseded"
        );

        let event = store.object_event(&report_ref).unwrap().unwrap();
        assert!(event.refs_derived);
        assert_eq!(event.refs.target_ref, work_ref);
        assert_eq!(event.refs.source_ref, old);
        assert_eq!(
            event.correlation_id,
            Some(Ref::uuid(RefKind::Requirement, requirement.id))
        );
        let envelope = serde_json::to_value(event).unwrap();
        assert_eq!(envelope.get("caused_by"), Some(&serde_json::Value::Null));
        assert_eq!(envelope.get("supersedes"), Some(&serde_json::Value::Null));
        assert_eq!(store.brain_inbox(brain_id).unwrap()[0].report.id, report);
        store.mark_reports_delivered(brain_id, report).unwrap();
        assert!(store.brain_inbox(brain_id).unwrap().is_empty());

        migrated_condition = store
            .requirement(requirement.id)
            .unwrap()
            .unwrap()
            .acceptance[0]
            .id;
        assert!(
            store
                .object(&Ref::uuid(RefKind::Condition, migrated_condition))
                .unwrap()
                .is_some()
        );
        store.set_session_archived(first, true).unwrap().unwrap();
        assert!(store.delete_session(first).unwrap());
    }
    let store = Store::open(&fixture.path).unwrap();
    assert_eq!(
        store
            .requirement(requirement.id)
            .unwrap()
            .unwrap()
            .acceptance[0]
            .id,
        migrated_condition
    );
    assert!(store.object(&old).unwrap().unwrap().tombstone);
    assert_eq!(store.historical_ticket_id(first).unwrap(), Some(work.id));
    assert!(store.object_event(&report_ref).unwrap().is_some());

    let child = store
        .create_session(workspace_id, ProviderKind::Codex, "Child")
        .unwrap();
    store.set_agent_parent(child.id, next).unwrap();
    let child_ref = Ref::uuid(RefKind::Session, child.id);
    assert_eq!(
        store.object(&child_ref).unwrap().unwrap().ticket_ref,
        Some(work_ref)
    );
    assert_eq!(store.historical_ticket_id(child.id).unwrap(), None);
}

#[test]
fn a_progress_note_merges_updates_belongs_to_the_current_worker_and_goes_with_its_ticket() {
    let store = Store::open(":memory:").unwrap();
    let (_, _, ticket, worker) = brain_fixture(&store, "A");
    assert_eq!(store.progress_note(ticket.id).unwrap(), None);
    let update = |done: Option<&str>, next: Option<&str>| ProgressUpdate {
        done: done.map(str::to_owned),
        next: next.map(str::to_owned),
        ..ProgressUpdate::default()
    };

    let first = store
        .update_progress_note(worker.id, &update(Some("read the code"), Some("write it")))
        .unwrap()
        .unwrap();
    assert_eq!(
        (first.revision, first.done.as_str(), first.next.as_str()),
        (1, "read the code", "write it")
    );
    assert_eq!(first.session_id, Some(worker.id));
    // What an update leaves out stays; an empty field clears.
    let second = store
        .update_progress_note(worker.id, &update(None, Some("")))
        .unwrap()
        .unwrap();
    assert_eq!(
        (second.revision, second.done.as_str(), second.next.as_str()),
        (2, "read the code", "")
    );
    assert!(!second.is_blank());
    assert_eq!(store.progress_note(ticket.id).unwrap(), Some(second));

    // A session that works on no ticket (one a restart replaced) writes nothing.
    let stranger = store
        .create_session(
            store.get_session(worker.id).unwrap().unwrap().workspace_id,
            ProviderKind::Codex,
            "Replaced",
        )
        .unwrap();
    assert_eq!(
        store
            .update_progress_note(stranger.id, &update(Some("x"), None))
            .unwrap(),
        None
    );
    // The next worker of the ticket continues the same note.
    let mut moved = store.ticket(ticket.id).unwrap().unwrap();
    moved.session_id = Some(stranger.id);
    store.update_ticket(&moved).unwrap();
    let third = store
        .update_progress_note(stranger.id, &update(None, Some("go on")))
        .unwrap()
        .unwrap();
    assert_eq!(
        (third.revision, third.done.as_str(), third.session_id),
        (3, "read the code", Some(stranger.id))
    );

    // The note outlives its worker sessions, and not its ticket.
    store.set_session_archived(worker.id, true).unwrap();
    assert!(store.delete_session(worker.id).unwrap());
    assert!(store.progress_note(ticket.id).unwrap().is_some());
    store
        .connection
        .lock()
        .unwrap()
        .execute("DELETE FROM tickets WHERE id=?1", [ticket.id.to_string()])
        .unwrap();
    assert_eq!(store.progress_note(ticket.id).unwrap(), None);
}

#[test]
fn the_progress_note_table_is_added_to_a_database_that_has_none_and_survives_reopening() {
    let path = std::env::temp_dir().join(format!("tendly-progress-note-{}.db", Uuid::new_v4()));
    let ticket_id;
    {
        let store = Store::open(&path).unwrap();
        let (_, _, ticket, worker) = brain_fixture(&store, "A");
        ticket_id = ticket.id;
        store
            .update_progress_note(
                worker.id,
                &ProgressUpdate {
                    current: Some("halfway".into()),
                    ..ProgressUpdate::default()
                },
            )
            .unwrap();
        // As a database from before the table: dropped, and marked as old as 40.
        store
            .connection
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE ticket_progress_notes; PRAGMA user_version=40;")
            .unwrap();
    }
    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        assert_eq!(store.progress_note(ticket_id).unwrap(), None);
        assert_eq!(
            store
                .connection
                .lock()
                .unwrap()
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            crate::migrations::SCHEMA_VERSION
        );
    }
    let _ = std::fs::remove_file(&path);
}

/// A database a 0.1.150 (40) or 0.1.151 (41) build left behind reaches the
/// 0.1.152 schema in one open, keeps its tickets, and opening it again
/// changes nothing: 0041 to 0045 are each applied only when missing.
#[test]
fn upgrades_from_40_and_41_through_0046_idempotently() {
    for version in [40, 41] {
        let store = Store::open(":memory:").unwrap();
        let (_, _, ticket, worker) = brain_fixture(&store, "A");
        let connection = store.connection.into_inner().unwrap();
        // Undo 0042 to 0045 (and 0041 for a version-40 database).
        connection
            .execute_batch(&format!(
                "ALTER TABLE tickets DROP COLUMN risk;
                 ALTER TABLE tickets DROP COLUMN forced;
                 ALTER TABLE tickets DROP COLUMN stall_recoveries;
                 DROP INDEX endpoint_outcomes_recent;
                 DROP TABLE endpoint_outcomes;
                 ALTER TABLE tickets DROP COLUMN routing;
                 ALTER TABLE tickets DROP COLUMN integration;
                 DROP TABLE ticket_progress_notes;
                 {}
                 PRAGMA user_version={version};",
                if version == 40 {
                    "ALTER TABLE sessions DROP COLUMN stop_reason;"
                } else {
                    ""
                }
            ))
            .unwrap();
        let mut connection = connection;
        let mut schema: Option<Vec<String>> = None;
        for _ in 0..2 {
            let store = Store::open_connection(connection).unwrap();
            let upgraded = store.ticket(ticket.id).unwrap().unwrap();
            assert_eq!(upgraded.id, ticket.id);
            assert!(upgraded.risk_record.is_none());
            assert!(upgraded.forced.is_none());
            assert!(upgraded.stall_recoveries.is_empty());
            assert_eq!(upgraded.routing, tendly_domain::TicketRouting::default());
            assert_eq!(store.progress_note(ticket.id).unwrap(), None);
            assert!(store.get_session(worker.id).unwrap().is_some());
            connection = store.connection.into_inner().unwrap();
            for (table, column) in [
                ("sessions", "stop_reason"),
                ("sessions", "codex_fast"),
                ("tickets", "codex_fast"),
                ("tickets", "risk"),
                ("tickets", "forced"),
                ("workspaces", "sensitive_paths"),
                ("tickets", "stall_recoveries"),
                ("tickets", "routing"),
                ("tickets", "integration"),
            ] {
                assert!(
                    connection
                        .prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name=?2")
                        .unwrap()
                        .exists([table, column])
                        .unwrap(),
                    "{table}.{column} after upgrading from {version}"
                );
            }
            for name in [
                "endpoint_outcomes",
                "endpoint_outcomes_recent",
                "ticket_progress_notes",
            ] {
                assert!(
                    connection
                        .prepare("SELECT 1 FROM sqlite_master WHERE name=?1")
                        .unwrap()
                        .exists([name])
                        .unwrap(),
                    "{name} after upgrading from {version}"
                );
            }
            assert_eq!(
                connection
                    .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                    .unwrap(),
                crate::migrations::SCHEMA_VERSION,
            );
            // The second open leaves the schema exactly as the first left it.
            let now: Vec<String> = connection
                .prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            if let Some(before) = &schema {
                assert_eq!(before, &now, "reopening changed the schema");
            }
            schema = Some(now);
        }
    }
    assert_eq!(crate::migrations::SCHEMA_VERSION, 54);
}

/// A 0.1.152 (version 45) database upgrades cleanly through 0046, 0047
/// (endpoint_disabled), and 0048 (review_light), and reopening it is
/// idempotent. A test database that previously ran the withdrawn
/// 0047_context_cap (version 47 with `endpoint_profiles.context_cap`) also
/// upgrades to 48 without failing and receives both `disabled` and
/// `integration`.
#[test]
fn upgrades_from_45_to_48_and_handles_old_47_context_cap_idempotently() {
    for old_47_context_cap in [false, true] {
        let store = Store::open(":memory:").unwrap();
        let profile = ordinary_profile();
        store.create_endpoint_profile(&profile).unwrap();
        let (_, _, ticket, _) = brain_fixture(&store, "A");
        let connection = store.connection.into_inner().unwrap();
        connection
            .execute_batch(&format!(
                "ALTER TABLE endpoint_profiles DROP COLUMN disabled;
                 ALTER TABLE tickets DROP COLUMN integration;
                 {}
                 PRAGMA user_version={};",
                if old_47_context_cap {
                    "ALTER TABLE endpoint_profiles ADD COLUMN context_cap INTEGER;
                     UPDATE endpoint_profiles SET context_cap = 400000;"
                } else {
                    "DROP TABLE notes;
                     CREATE TABLE notes (
                        id TEXT PRIMARY KEY NOT NULL,
                        workspace_id TEXT REFERENCES workspaces(id) ON DELETE CASCADE,
                        content TEXT NOT NULL,
                        reason TEXT NOT NULL,
                        source TEXT NOT NULL CHECK (source IN ('person', 'confirmed_inference')),
                        updated_at TEXT NOT NULL,
                        kind TEXT NOT NULL DEFAULT 'preference',
                        requirement_id TEXT REFERENCES requirements(id) ON DELETE CASCADE
                     );
                     CREATE TABLE workspace_briefs (
                        workspace_id TEXT PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
                        directories TEXT NOT NULL DEFAULT '',
                        verify TEXT NOT NULL DEFAULT '',
                        constraints TEXT NOT NULL DEFAULT '',
                        pitfalls TEXT NOT NULL DEFAULT '',
                        updated_at TEXT NOT NULL,
                        updated_by TEXT NOT NULL,
                        sensitive_paths TEXT NOT NULL DEFAULT '[]'
                     );
                     CREATE TABLE workspace_brief_revisions (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
                        directories TEXT NOT NULL, verify TEXT NOT NULL,
                        constraints TEXT NOT NULL, pitfalls TEXT NOT NULL,
                        actor TEXT NOT NULL, created_at TEXT NOT NULL,
                        sensitive_paths TEXT NOT NULL DEFAULT '[]'
                     );
                     CREATE TABLE brain_client_switches (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL);
                     ALTER TABLE workspaces DROP COLUMN sensitive_paths;"
                },
                if old_47_context_cap { 47 } else { 45 }
            ))
            .unwrap();
        let mut connection = connection;
        let mut schema: Option<Vec<String>> = None;
        for _ in 0..2 {
            let store = Store::open_connection(connection).unwrap();
            let upgraded_profile = store.get_endpoint_profile(profile.id).unwrap().unwrap();
            assert_eq!(upgraded_profile.disabled, None);
            let upgraded_ticket = store.ticket(ticket.id).unwrap().unwrap();
            assert!(!upgraded_ticket.integration);
            // Creating and reading another endpoint profile succeeds even with leftover context_cap.
            let extra = ordinary_profile();
            store.create_endpoint_profile(&extra).unwrap();
            assert!(store.get_endpoint_profile(extra.id).unwrap().is_some());
            connection = store.connection.into_inner().unwrap();
            for (table, column) in [
                ("endpoint_profiles", "disabled"),
                ("tickets", "integration"),
            ] {
                assert!(
                    connection
                        .prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name=?2")
                        .unwrap()
                        .exists([table, column])
                        .unwrap(),
                    "{table}.{column}"
                );
            }
            assert_eq!(
                connection
                    .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                    .unwrap(),
                crate::migrations::SCHEMA_VERSION
            );
            let now: Vec<String> = connection
                .prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            if let Some(before) = &schema {
                assert_eq!(before, &now, "reopening changed the schema");
            }
            schema = Some(now);
        }
    }
}

#[test]
fn a_message_keeps_the_snapshot_of_what_it_references() {
    use tendly_domain::{Ref, RefEnvelope, RefKind};

    let store = Store::open(":memory:").unwrap();
    let workspace = store.create_workspace("fixture", "/fixture").unwrap();
    let brain = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "Brain")
        .unwrap();
    let now = Utc::now();
    let requirement = Requirement {
        id: Uuid::new_v4(),
        brain_session_id: brain.id,
        title: "Feishu".to_owned(),
        goal: "Connect".to_owned(),
        priority: 0,
        status: RequirementStatus::Active,
        acceptance: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    let first = ticket(&requirement, workspace.id, "A");
    store
        .create_plan(&requirement, std::slice::from_ref(&first))
        .unwrap();

    let ticket_ref = Ref::uuid(RefKind::Ticket, first.id);
    let requirement_ref = Ref::uuid(RefKind::Requirement, requirement.id);
    let mention = store.mention(&ticket_ref).unwrap().unwrap();
    assert_eq!(mention.key.as_deref(), Some("A"));
    assert_eq!(mention.title, "Ticket A");
    assert_eq!(mention.state, "draft");
    assert_eq!(mention.requirement_ref.as_ref(), Some(&requirement_ref));
    assert_eq!(mention.requirement_title.as_deref(), Some("Feishu"));
    let whole = store.mention(&requirement_ref).unwrap().unwrap();
    assert_eq!(
        (whole.title.as_str(), whole.state.as_str()),
        ("Feishu", "active")
    );
    assert!(
        store
            .mention(&Ref::uuid(RefKind::Ticket, Uuid::new_v4()))
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .mention(&Ref::uuid(RefKind::Session, brain.id))
            .unwrap()
            .is_none()
    );

    let message = MessageRoute {
        id: Uuid::new_v4(),
        refs: RefEnvelope {
            target_ref: Ref::uuid(RefKind::Session, brain.id),
            source_ref: Ref::person(),
            caused_by: None,
            supersedes: None,
        },
        requested_session: Some(brain.id),
        written_in: None,
        allow_delivered_worker: false,
        steer: false,
        text: "Write the doc".into(),
        revision: None,
        mentions: vec![mention.clone(), whole.clone()],
    };
    let ack = serde_json::json!({"message_id": message.id, "delivery": "parked"});
    assert!(matches!(
        store.enqueue_message(&message, &ack, &[], None).unwrap(),
        RouteSubmission::New
    ));
    let pending = store.pending_messages(None, 10).unwrap();
    assert_eq!(pending[0].mentions, vec![mention.clone(), whole.clone()]);

    // Once delivered, the person's message in the conversation shows them.
    store
        .submit_routed_message(
            brain.id,
            &message.id.to_string(),
            &message.text,
            false,
            &message.reference(),
        )
        .unwrap();
    let events = store.conversation(brain.id).unwrap().events;
    let sent = events
        .iter()
        .find(|event| event["id"] == message.id.to_string())
        .unwrap();
    assert_eq!(sent["text"], "Write the doc");
    assert_eq!(sent["mentions"][0]["ref"], serde_json::json!(ticket_ref));
    assert_eq!(sent["mentions"][0]["key"], "A");
    assert_eq!(
        sent["mentions"][1]["ref"],
        serde_json::json!(requirement_ref)
    );
}

#[test]
fn a_message_to_a_ticket_belongs_to_the_chat_it_was_written_in() {
    use tendly_domain::{Ref, RefEnvelope, RefKind};

    let fixture = TempProfileDatabase::new();
    let store = Store::open(&fixture.path).unwrap();
    let (first, _, ticket, _) = brain_fixture(&store, "A");
    let (next, _, _, stranger) = brain_fixture(&store, "B");
    let target = Ref::uuid(RefKind::Ticket, ticket.id);
    let write = |written_in| {
        let message = MessageRoute {
            id: Uuid::new_v4(),
            refs: RefEnvelope {
                target_ref: target.clone(),
                source_ref: Ref::person(),
                caused_by: None,
                supersedes: None,
            },
            requested_session: None,
            written_in,
            allow_delivered_worker: false,
            steer: false,
            text: "For the ticket".into(),
            revision: None,
            mentions: Vec::new(),
        };
        let ack = serde_json::json!({"delivery": "parked"});
        store.enqueue_message(&message, &ack, &[], None).unwrap();
        message.reference()
    };
    let knows = |session: SessionId, message: &Ref| {
        let status = store.message_status_in(session, message).unwrap();
        status.is_some()
    };

    let before = write(Some(first.id));
    store.hand_off_brain(first.id, next.id).unwrap();
    let after = write(Some(next.id));
    // As stored before the chat was recorded: nothing tells which one it was,
    // so neither is told that there is no such message.
    let unrecorded = write(None);

    assert!(knows(first.id, &before) && knows(next.id, &before));
    assert!(!knows(first.id, &after) && knows(next.id, &after));
    assert!(knows(first.id, &unrecorded) && knows(next.id, &unrecorded));
    for message in [&before, &after, &unrecorded] {
        assert!(!knows(stranger.id, message));
    }
    let pending = store.pending_messages(None, 10).unwrap();
    let written_in: Vec<_> = pending.iter().map(|message| message.written_in).collect();
    assert_eq!(written_in, [Some(first.id), Some(next.id), None]);
}

#[test]
fn codex_fast_survives_reopen_and_follows_only_the_current_worker() {
    let path = std::env::temp_dir().join(format!("speed-{}.db", Uuid::new_v4()));
    let store = Store::open(&path).unwrap();
    let (_, _, mut ticket, worker) = brain_fixture(&store, "A");
    let (_, _, other, second) = brain_fixture(&store, "B");
    ticket.codex_fast = true;
    store.update_ticket(&ticket).unwrap();
    let chat = store
        .create_session(ticket.workspace_id, ProviderKind::Codex, "Chat")
        .unwrap();
    store.set_codex_fast(chat.id, true).unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert!(store.codex_fast(worker.id).unwrap());
    assert!(store.codex_fast(chat.id).unwrap());
    assert!(!store.codex_fast(second.id).unwrap());
    assert!(!store.ticket(other.id).unwrap().unwrap().codex_fast);
    store.set_codex_fast(worker.id, false).unwrap();
    assert!(!store.ticket(ticket.id).unwrap().unwrap().codex_fast);
    let replacement = store
        .create_session(ticket.workspace_id, ProviderKind::Codex, "Replacement")
        .unwrap();
    ticket.session_id = Some(replacement.id);
    store.update_ticket(&ticket).unwrap();
    store.set_codex_fast(worker.id, false).unwrap();
    assert!(store.codex_fast(replacement.id).unwrap());
    assert!(store.codex_fast(chat.id).unwrap());
    drop(store);
    std::fs::remove_file(path).unwrap();
}

fn worktree(ticket: &Ticket, path: &str) -> TicketWorktree {
    TicketWorktree {
        id: Uuid::new_v4(),
        path: path.to_owned(),
        workspace_id: ticket.workspace_id,
        ticket_id: ticket.id,
        branch: "tendly/a".to_owned(),
        base: "main".to_owned(),
        base_commit: "0".repeat(40),
        created_at: Utc::now(),
        saved_commit: None,
        saved_at: None,
    }
}

/// 0050 adds a table and nothing else: every other table keeps its shape and
/// its rows, and worktrees from before it get no record.
#[test]
fn upgrading_from_49_only_adds_an_empty_worktree_table() {
    let store = Store::open(":memory:").unwrap();
    let (_, _, ticket, worker) = brain_fixture(&store, "A");
    let ticket = store.ticket(ticket.id).unwrap().unwrap();
    store
        .set_session_checkout(
            worker.id,
            Some("/old/worktree"),
            Some("tendly/old"),
            Some("main"),
            "old",
        )
        .unwrap();
    let worker = store.get_session(worker.id).unwrap().unwrap();
    let mut connection = store.connection.into_inner().unwrap();
    connection
        .execute_batch("DROP TABLE ticket_worktrees; PRAGMA user_version=49;")
        .unwrap();
    let schema = |connection: &rusqlite::Connection| -> Vec<(String, String)> {
        connection
            .prepare("SELECT name,sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let before = schema(&connection);
    for _ in 0..2 {
        let store = Store::open_connection(connection).unwrap();
        assert_eq!(store.ticket_worktrees().unwrap(), []);
        assert_eq!(store.ticket(ticket.id).unwrap().unwrap(), ticket);
        assert_eq!(
            store.get_session(worker.id).unwrap().unwrap().checkout_path,
            worker.checkout_path
        );
        connection = store.connection.into_inner().unwrap();
        let mut after = schema(&connection);
        after.retain(|(name, _)| name != "ticket_worktrees");
        assert_eq!(after, before);
    }
}

#[test]
fn a_worktree_made_again_at_the_same_path_replaces_the_record() {
    let store = Store::open(":memory:").unwrap();
    let (_, _, ticket, _) = brain_fixture(&store, "A");
    let first = worktree(&ticket, "/repo.worktrees/tendly-a");
    let second = worktree(&ticket, "/repo.worktrees/tendly-a");
    store.record_ticket_worktree(&first).unwrap();
    store.record_ticket_worktree(&second).unwrap();
    let kept: Vec<Uuid> = store
        .ticket_worktrees()
        .unwrap()
        .iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(kept, [second.id]);
}

/// 0051 adds one column: a ticket from before it runs on this machine.
#[test]
fn ticket_machine_round_trips_and_is_empty_after_an_upgrade_from_50() {
    let store = Store::open(":memory:").unwrap();
    let (_, _, ticket, _) = brain_fixture(&store, "A");
    let mut ticket = store.ticket(ticket.id).unwrap().unwrap();
    assert_eq!(ticket.machine, None);
    ticket.machine = Some(Uuid::new_v4());
    store.update_ticket(&ticket).unwrap();
    assert_eq!(store.ticket(ticket.id).unwrap().unwrap(), ticket);
    let mut added = ticket.clone();
    (added.id, added.key) = (Uuid::new_v4(), "Z".to_owned());
    // A condition's id is its own, and one row's.
    added.acceptance = Vec::new();
    added.session_id = None;
    store.add_ticket(&added).unwrap();
    assert_eq!(
        store.ticket(added.id).unwrap().unwrap().machine,
        added.machine
    );

    let mut connection = store.connection.into_inner().unwrap();
    connection
        .execute_batch("ALTER TABLE tickets DROP COLUMN machine; PRAGMA user_version=50;")
        .unwrap();
    ticket.machine = None;
    for _ in 0..2 {
        let store = Store::open_connection(connection).unwrap();
        assert_eq!(store.ticket(ticket.id).unwrap().unwrap(), ticket);
        connection = store.connection.into_inner().unwrap();
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, crate::migrations::SCHEMA_VERSION);
    }
}

/// 0051 to 0054, for tickets on other machines, only add: what was there keeps
/// its rows and its values, and opening the database once more changes nothing.
#[test]
fn upgrading_from_50_keeps_everything_and_can_be_opened_again() {
    type Rows = Vec<Vec<rusqlite::types::Value>>;
    const NEW: [&str; 6] = [
        "remote_dispatch_messages",
        "remote_dispatch_reports",
        "remote_run_messages",
        "remote_run_reports",
        "remote_dispatches",
        "remote_runs",
    ];
    let store = Store::open(":memory:").unwrap();
    let (_, _, ticket, _) = brain_fixture(&store, "A");
    store
        .record_ticket_worktree(&worktree(&ticket, "/repo.worktrees/tendly-a"))
        .unwrap();
    let ticket = store.ticket(ticket.id).unwrap().unwrap();
    let mut connection = store.connection.into_inner().unwrap();
    let tables = |connection: &rusqlite::Connection| -> Vec<String> {
        connection
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let columns = |connection: &rusqlite::Connection, table: &str| -> Vec<String> {
        connection
            .prepare(&format!("SELECT * FROM {table} LIMIT 0"))
            .unwrap()
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    let rows = |connection: &rusqlite::Connection, table: &str, columns: &[String]| -> Rows {
        connection
            .prepare(&format!("SELECT {} FROM {table}", columns.join(",")))
            .unwrap()
            .query_map([], |row| {
                (0..columns.len()).map(|index| row.get(index)).collect()
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    // As 0050 left it.
    let current = tables(&connection);
    for table in NEW {
        connection
            .execute_batch(&format!("DROP TABLE {table};"))
            .unwrap();
    }
    connection
        .execute_batch("ALTER TABLE tickets DROP COLUMN machine; PRAGMA user_version=50;")
        .unwrap();
    let before: Vec<(String, Vec<String>, Rows)> = tables(&connection)
        .into_iter()
        .map(|table| {
            let columns = columns(&connection, &table);
            let rows = rows(&connection, &table, &columns);
            (table, columns, rows)
        })
        .collect();
    for _ in 0..2 {
        let store = Store::open_connection(connection).unwrap();
        assert_eq!(store.ticket(ticket.id).unwrap().unwrap(), ticket);
        connection = store.connection.into_inner().unwrap();
        assert_eq!(tables(&connection), current);
        for (table, columns, was) in &before {
            assert_eq!(&rows(&connection, table, columns), was, "{table}");
        }
        for table in NEW {
            let all = columns(&connection, table);
            assert!(rows(&connection, table, &all).is_empty(), "{table}");
        }
        let broken: i64 = connection
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(broken, 0);
    }
}

/// Every row of every table, and every schema object but the tickets table's
/// own text, to compare a database before and after an upgrade.
fn contents(connection: &Connection) -> Vec<String> {
    let objects: Vec<(String, String, Option<String>)> = connection
        .prepare("SELECT type, name, sql FROM sqlite_schema ORDER BY type, name")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_>>()
        .unwrap();
    let mut found = Vec::new();
    for (kind, name, sql) in objects {
        if name != "tickets" {
            found.push(format!("{kind} {name}: {sql:?}"));
        }
        if kind != "table" {
            continue;
        }
        let mut statement = connection
            .prepare(&format!("SELECT * FROM \"{name}\""))
            .unwrap();
        let columns = statement.column_count();
        let rows = statement
            .query_map([], |row| {
                (0..columns)
                    .map(|i| row.get::<_, rusqlite::types::Value>(i))
                    .collect::<Result<Vec<_>>>()
            })
            .unwrap();
        for row in rows {
            found.push(format!("{name} row: {:?}", row.unwrap()));
        }
    }
    found
}

/// Put back the tickets table as 0026 wrote it, without `release`: what every
/// database up to 0.1.179 has, new or upgraded.
fn without_release(connection: &Connection) {
    connection
        .execute_batch(
            "PRAGMA writable_schema=ON;
             UPDATE sqlite_schema SET sql=replace(sql, ', ''release'')', ')')
             WHERE type='table' AND name='tickets';
             PRAGMA writable_schema=RESET;",
        )
        .unwrap();
    let sql: String = connection
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='table' AND name='tickets'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        sql.contains("CHECK (deliverable IN ('code', 'file', 'conclusion', 'external'))"),
        "{sql}"
    );
}

fn plan_of(store: &Store) -> (Requirement, Ticket) {
    let workspace = store.create_workspace("fixture", "/fixture").unwrap();
    let brain = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "Brain")
        .unwrap();
    let requirement = Requirement {
        id: Uuid::new_v4(),
        brain_session_id: brain.id,
        title: "Ship it".to_owned(),
        goal: "Released".to_owned(),
        priority: 0,
        status: RequirementStatus::Active,
        acceptance: Vec::new(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let first = ticket(&requirement, workspace.id, "A");
    store
        .create_plan(&requirement, std::slice::from_ref(&first))
        .unwrap();
    (requirement, first)
}

#[test]
fn every_deliverable_can_be_stored() {
    let store = Store::open(":memory:").unwrap();
    let (requirement, first) = plan_of(&store);
    // With and without a scope: only the deliverable ever mattered.
    for scope in [Vec::new(), vec!["src/".to_owned()]] {
        for deliverable in [
            Deliverable::Code,
            Deliverable::File,
            Deliverable::Conclusion,
            Deliverable::External,
            Deliverable::Release,
        ] {
            let key = format!("{deliverable:?}-{}", scope.len());
            let mut next = ticket(&requirement, first.workspace_id, &key);
            next.deliverable = deliverable;
            next.scope = scope.clone();
            store
                .add_ticket(&next)
                .unwrap_or_else(|error| panic!("{key}: {error}"));
            let stored = store.ticket(next.id).unwrap().unwrap();
            assert_eq!(stored.deliverable, deliverable);
        }
    }
}

#[test]
fn an_older_database_takes_release_tickets_and_keeps_everything_it_had() {
    let store = Store::open(":memory:").unwrap();
    let (requirement, mut first) = plan_of(&store);
    let worker = store
        .create_session(first.workspace_id, ProviderKind::Codex, "Worker")
        .unwrap();
    first.session_id = Some(worker.id);
    first.stage = TicketStage::Running;
    store.update_ticket(&first).unwrap();
    let connection = store.connection.into_inner().unwrap();
    // What refers to a ticket, and would go with it if the table were dropped.
    connection
        .execute(
            "INSERT INTO ticket_progress_notes (ticket_id, done, updated_at) VALUES (?1, 'Half', '')",
            [first.id.to_string()],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO ticket_worktrees (id, path, workspace_id, ticket_id, branch, base, base_commit, created_at)
             VALUES ('w', '/w', ?1, ?2, 'b', 'main', 'c', '')",
            [first.workspace_id.to_string(), first.id.to_string()],
        )
        .unwrap();
    without_release(&connection);
    let before = contents(&connection);

    let mut release = ticket(&requirement, first.workspace_id, "B");
    release.deliverable = Deliverable::Release;
    // The upgrade, and the same database opened again after it.
    let mut connection = connection;
    for _ in 0..2 {
        let store = Store::open_connection(connection).unwrap();
        connection = store.connection.into_inner().unwrap();
        assert_eq!(contents(&connection), before);
    }
    for check in ["integrity_check", "foreign_key_check"] {
        let problems: Vec<String> = connection
            .prepare(&format!("PRAGMA {check}"))
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert!(problems.is_empty() || problems == ["ok"], "{problems:?}");
    }
    // Still a check: what is no deliverable is refused.
    connection
        .execute("UPDATE tickets SET deliverable='parcel'", [])
        .unwrap_err();
    // And the schema can no longer be written by hand.
    connection
        .execute("UPDATE sqlite_schema SET sql=sql", [])
        .unwrap_err();

    let store = Store::open_connection(connection).unwrap();
    store.add_ticket(&release).unwrap();
    first.deliverable = Deliverable::Release;
    store.update_ticket(&first).unwrap();
    let stored = store.ticket(first.id).unwrap().unwrap();
    assert_eq!(stored.deliverable, Deliverable::Release);
    assert_eq!(stored.session_id, Some(worker.id));
}
