use super::*;
use serde_json::{Value, json};
use tendly_domain::{Ref, RefEnvelope, RefKind, ReportState};

fn sent_out(ticket: Uuid, session: SessionId, workspace: WorkspaceId) -> RemoteDispatch {
    let now = Utc::now();
    RemoteDispatch {
        run_id: Uuid::new_v4(),
        ticket_id: ticket,
        machine_id: Uuid::new_v4(),
        machine_name: "Studio".into(),
        session_id: session,
        workspace_id: workspace,
        branch: "tendly/fix".into(),
        base_name: Some("main".into()),
        base_commit: "1".repeat(40),
        state: RemoteDispatchState::Placing,
        workspace: Value::Null,
        other_workspaces: json!([]),
        request: None,
        status: None,
        view: Value::Null,
        answered_at: None,
        problem: None,
        lost: false,
        head: None,
        fetch_error: None,
        cursor: 0,
        notes_revision: 0,
        told: None,
        acknowledged_at: None,
        kept: Value::Null,
        created_at: now,
        updated_at: now,
    }
}

fn fixture(store: &Store) -> (RemoteDispatch, SessionId) {
    let workspace = store.create_workspace("one", "/one").unwrap();
    let session = store
        .create_session(workspace.id, ProviderKind::Codex, "Stand-in")
        .unwrap();
    let row = sent_out(Uuid::new_v4(), session.id, workspace.id);
    store.save_remote_dispatch(&row).unwrap();
    (row, session.id)
}

fn news(state: ReportState, question: Option<&str>) -> NewReport<'_> {
    NewReport {
        state,
        summary: "On it",
        detail: None,
        question,
    }
}

/// The row as it was saved: only when it was saved last is the store's.
fn same(found: Option<RemoteDispatch>, row: &RemoteDispatch) {
    let mut found = found.expect("a run");
    found.updated_at = row.updated_at;
    assert_eq!(&found, row);
}

#[test]
fn a_dispatch_is_kept_whole_and_the_newest_counts() {
    let store = Store::open(":memory:").unwrap();
    let (mut first, session) = fixture(&store);
    same(store.remote_dispatch(first.run_id).unwrap(), &first);

    first.state = RemoteDispatchState::Running;
    first.workspace = json!({ "id": Uuid::new_v4(), "name": "repo", "path": "/there/repo" });
    first.other_workspaces = json!([{ "name": "copy" }]);
    first.request = Some("{\"title\":\"Fix\"}".into());
    first.status = Some("running".into());
    first.view = json!({ "status": "running" });
    first.answered_at = Some(Utc::now());
    first.problem = Some("cannot be reached".into());
    first.lost = true;
    first.head = Some("2".repeat(40));
    first.fetch_error = Some("not a fast-forward".into());
    first.cursor = 7;
    first.notes_revision = 3;
    first.told = Some("interrupted".into());
    first.acknowledged_at = Some(Utc::now());
    first.kept = json!({ "reason": "in_use" });
    store.save_remote_dispatch(&first).unwrap();
    same(store.remote_dispatch(first.run_id).unwrap(), &first);

    // Sent out anew under another id, the ticket's newest run is the one.
    let second = sent_out(first.ticket_id, session, first.workspace_id);
    store.save_remote_dispatch(&second).unwrap();
    // Saving the older one again does not make it the newest.
    store.save_remote_dispatch(&first).unwrap();
    same(
        store.remote_dispatch_of_ticket(first.ticket_id).unwrap(),
        &second,
    );
    same(store.remote_dispatch_of_session(session).unwrap(), &second);
    assert_eq!(
        store.remote_dispatch_of_ticket(Uuid::new_v4()).unwrap(),
        None
    );

    let open = |store: &Store| -> Vec<Uuid> {
        let rows = store.open_remote_dispatches().unwrap();
        rows.into_iter().map(|row| row.run_id).collect()
    };
    assert_eq!(open(&store), [first.run_id, second.run_id]);
    first.state = RemoteDispatchState::Closing;
    store.save_remote_dispatch(&first).unwrap();
    assert_eq!(open(&store), [first.run_id, second.run_id]);
    first.state = RemoteDispatchState::Closed;
    store.save_remote_dispatch(&first).unwrap();
    assert_eq!(open(&store), [second.run_id]);
}

#[test]
fn a_report_from_elsewhere_is_taken_once_and_stays_until_it_is_applied() {
    let store = Store::open(":memory:").unwrap();
    let (row, session) = fixture(&store);
    let take = |remote, state| {
        store
            .add_dispatch_report(row.run_id, remote, session, news(state, None), None, None)
            .unwrap()
    };
    let first = take(41, ReportState::Progress).unwrap();
    let ask = NewAsk {
        options: &["A".to_owned()],
        command: Some("git push"),
        check: None,
    };
    let second = store
        .add_dispatch_report(
            row.run_id,
            45,
            session,
            news(ReportState::Waiting, Some("A?")),
            Some(&ask),
            None,
        )
        .unwrap()
        .unwrap();
    // The answer to the first fetch was lost: the same ones come again.
    assert!(take(41, ReportState::Progress).is_none());
    assert!(take(45, ReportState::Waiting).is_none());
    assert_eq!(
        store.remote_dispatch(row.run_id).unwrap().unwrap().cursor,
        45
    );

    // An older number does not move the cursor back, and a number is one
    // run's: another run may have the same.
    take(43, ReportState::Progress).unwrap();
    assert_eq!(
        store.remote_dispatch(row.run_id).unwrap().unwrap().cursor,
        45
    );
    let other = sent_out(Uuid::new_v4(), session, row.workspace_id);
    store.save_remote_dispatch(&other).unwrap();
    assert!(
        store
            .add_dispatch_report(
                other.run_id,
                41,
                session,
                news(ReportState::Ready, None),
                None,
                None
            )
            .unwrap()
            .is_some()
    );

    let waiting = || -> Vec<(i64, i64)> {
        let reports = store.unapplied_dispatch_reports(row.run_id).unwrap();
        reports
            .into_iter()
            .map(|(remote, report)| (remote, report.id))
            .collect()
    };
    let numbers: Vec<i64> = waiting().into_iter().map(|(remote, _)| remote).collect();
    assert_eq!(numbers, [41, 43, 45]);
    assert_eq!(waiting()[0].1, first.id);
    // The commit goes with the report that brings it, and stays with one that
    // brings none; a report that is here already moves neither.
    let head = || store.remote_dispatch(row.run_id).unwrap().unwrap().head;
    let before = head();
    let add = |remote, head| {
        let ready = news(ReportState::Ready, None);
        let added = store.add_dispatch_report(row.run_id, remote, session, ready, None, head);
        store.dispatch_report_applied(row.run_id, remote).unwrap();
        added.unwrap().is_some()
    };
    assert!(!add(41, Some("c1")));
    assert_eq!(head(), before);
    assert!(add(46, Some("c1")) && head().as_deref() == Some("c1"));
    assert!(add(47, None) && head().as_deref() == Some("c1"));
    // Known by its run and number, applied or not.
    assert!(store.has_dispatch_report(row.run_id, 41).unwrap());
    assert!(!store.has_dispatch_report(row.run_id, 9999).unwrap());
    assert!(!store.has_dispatch_report(Uuid::new_v4(), 41).unwrap());
    store.dispatch_report_applied(row.run_id, 41).unwrap();
    store.dispatch_report_applied(row.run_id, 43).unwrap();
    assert_eq!(waiting(), [(45, second.id)]);
    store.dispatch_report_applied(row.run_id, 45).unwrap();
    assert!(waiting().is_empty());
}

#[test]
fn a_message_for_elsewhere_ends_once_and_an_uncertain_one_is_never_sent_again() {
    let store = Store::open(":memory:").unwrap();
    let (row, _) = fixture(&store);
    let run = row.run_id;
    let (one, two, three) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let queued = store.queue_dispatch_message(run, one, "Go on").unwrap();
    assert_eq!(
        (queued.text.as_str(), queued.delivery, queued.sent),
        ("Go on", DispatchDelivery::Waiting, 0)
    );
    // Queued again, it is the same one.
    store.queue_dispatch_message(run, two, "Second").unwrap();
    store.queue_dispatch_message(run, three, "Third").unwrap();
    store.queue_dispatch_message(run, one, "Go on").unwrap();
    let messages = || store.dispatch_messages(run).unwrap();
    let order: Vec<Uuid> = messages()
        .iter()
        .map(|message| message.message_id)
        .collect();
    assert_eq!(order, [one, two, three]);

    // Not taken by the worker: it keeps its text and may be sent again.
    assert!(store.sending_dispatch_message(run, one).unwrap());
    store
        .move_dispatch_message(run, one, DispatchDelivery::Waiting, Some("no client"), true)
        .unwrap();
    assert!(store.sending_dispatch_message(run, one).unwrap());
    store
        .move_dispatch_message(run, one, DispatchDelivery::Taken, None, false)
        .unwrap();
    let now = messages().remove(0);
    assert_eq!(
        (now.text.as_str(), now.delivery, now.sent, now.failures),
        ("Go on", DispatchDelivery::Taken, 2, 1)
    );
    store
        .move_dispatch_message(run, one, DispatchDelivery::Delivered, None, false)
        .unwrap();
    assert_eq!(messages()[0].text, "");

    assert!(store.sending_dispatch_message(run, two).unwrap());
    store
        .move_dispatch_message(run, two, DispatchDelivery::Uncertain, Some("?"), false)
        .unwrap();
    // Nothing brings back one that came to an end.
    for ended in [one, two] {
        assert!(!store.sending_dispatch_message(run, ended).unwrap());
        store
            .move_dispatch_message(run, ended, DispatchDelivery::Waiting, None, true)
            .unwrap();
        store.queue_dispatch_message(run, ended, "Again").unwrap();
    }
    let now = messages();
    assert_eq!(now[0].delivery, DispatchDelivery::Delivered);
    assert_eq!(now[1].delivery, DispatchDelivery::Uncertain);
    assert_eq!(now[1].error.as_deref(), Some("?"));
    assert!(now[2].delivery.open());
}

#[test]
fn a_person_takes_back_a_message_only_before_it_went_elsewhere() {
    let store = Store::open(":memory:").unwrap();
    let (row, session) = fixture(&store);
    let route = |id| MessageRoute {
        id,
        refs: RefEnvelope {
            target_ref: Ref::uuid(RefKind::Session, session),
            source_ref: Ref::person(),
            caused_by: None,
            supersedes: None,
        },
        requested_session: Some(session),
        written_in: None,
        allow_delivered_worker: false,
        steer: false,
        text: "Go on".into(),
        revision: None,
        mentions: Vec::new(),
    };
    let (kept, gone) = (Uuid::new_v4(), Uuid::new_v4());
    for id in [kept, gone] {
        store
            .enqueue_message(&route(id), &json!({ "delivery": "queued" }), &[], None)
            .unwrap();
        store
            .queue_dispatch_message(row.run_id, id, "Go on")
            .unwrap();
    }
    assert!(store.sending_dispatch_message(row.run_id, gone).unwrap());
    let back = |id| {
        store
            .withdraw_message(&Ref::uuid(RefKind::Message, id))
            .unwrap()
    };
    assert_eq!(back(kept).as_deref(), Some("withdrawn"));
    assert_eq!(back(gone).as_deref(), Some("queued"));
    // Taken back, it does not go out; the other goes on.
    assert!(!store.sending_dispatch_message(row.run_id, kept).unwrap());
    let messages = store.dispatch_messages(row.run_id).unwrap();
    assert_eq!(messages[0].delivery, DispatchDelivery::Closed);
    assert_eq!(messages[0].text, "");
    assert_eq!(messages[1].delivery, DispatchDelivery::Waiting);
    assert_eq!(messages[1].text, "Go on");
}

#[test]
fn dispatches_come_with_an_upgrade_from_52_and_outlive_a_restart() {
    let store = Store::open(":memory:").unwrap();
    let mut connection = store.connection.into_inner().unwrap();
    connection
        .execute_batch(
            "DROP TABLE remote_dispatch_messages; DROP TABLE remote_dispatch_reports;
             DROP TABLE remote_dispatches; PRAGMA user_version=52;",
        )
        .unwrap();
    let store = Store::open_connection(connection).unwrap();
    let (row, session) = fixture(&store);
    let message = Uuid::new_v4();
    store
        .queue_dispatch_message(row.run_id, message, "Go on")
        .unwrap();
    store
        .add_dispatch_report(
            row.run_id,
            1,
            session,
            news(ReportState::Ready, None),
            None,
            None,
        )
        .unwrap();

    connection = store.connection.into_inner().unwrap();
    let store = Store::open_connection(connection).unwrap();
    assert_eq!(
        store.open_remote_dispatches().unwrap()[0].run_id,
        row.run_id
    );
    assert_eq!(
        store.dispatch_messages(row.run_id).unwrap()[0].message_id,
        message
    );
    assert_eq!(
        store.unapplied_dispatch_reports(row.run_id).unwrap().len(),
        1
    );
}

#[test]
fn going_on_comes_with_an_upgrade_from_53_and_opens_again() {
    let store = Store::open(":memory:").unwrap();
    let (row, _) = fixture(&store);
    let old = Uuid::new_v4();
    store
        .queue_dispatch_message(row.run_id, old, "Before the upgrade")
        .unwrap();
    let mut connection = store.connection.into_inner().unwrap();
    connection
        .execute_batch(
            "ALTER TABLE remote_dispatch_messages DROP COLUMN resume; PRAGMA user_version=53;",
        )
        .unwrap();
    // The upgrade, and the same database opened again after it.
    for _ in 0..3 {
        let store = Store::open_connection(connection).unwrap();
        same(store.remote_dispatch(row.run_id).unwrap(), &row);
        let messages = store.dispatch_messages(row.run_id).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text, "Before the upgrade");
        assert!(!messages[0].resume, "nobody decided that yet");
        connection = store.connection.into_inner().unwrap();
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 54);
    }
    // An upgrade that ended half way: the column is there, the version is not.
    connection.execute_batch("PRAGMA user_version=53;").unwrap();
    let store = Store::open_connection(connection).unwrap();
    assert!(
        store
            .queue_dispatch_resume(row.run_id, Uuid::new_v4(), "Go on", None, 1)
            .unwrap()
    );
    assert!(store.dispatch_messages(row.run_id).unwrap()[1].resume);
}

#[test]
fn a_run_is_gone_on_with_once_until_the_message_was_taken() {
    let store = Store::open(":memory:").unwrap();
    let (row, _) = fixture(&store);
    let run = row.run_id;
    let (older, first, second) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    store.queue_dispatch_message(run, older, "Earlier").unwrap();
    let go = |id: Uuid, text: &str, known: usize| {
        store
            .queue_dispatch_resume(run, id, text, None, known)
            .unwrap()
    };
    assert!(go(first, "Go on", 1));
    assert!(!go(second, "Again", 2));
    let resumes = |store: &Store| {
        let messages = store.dispatch_messages(run).unwrap();
        messages
            .iter()
            .map(|message| message.resume)
            .collect::<Vec<_>>()
    };
    assert_eq!(resumes(&store), [false, true]);

    // Not taken this time: the decision holds.
    assert!(store.sending_dispatch_message(run, first).unwrap());
    let waiting = DispatchDelivery::Waiting;
    store
        .move_dispatch_message(run, first, waiting, Some("busy"), false)
        .unwrap();
    assert_eq!(resumes(&store), [false, true]);
    // The older one was what the run went on with, so the decision is used up.
    let taken = DispatchDelivery::Taken;
    store
        .move_dispatch_message(run, older, taken, None, false)
        .unwrap();
    assert_eq!(resumes(&store), [false, false]);
    // Interrupted again, with a message there that is not delivered yet.
    store
        .move_dispatch_message(run, first, taken, None, false)
        .unwrap();
    assert!(go(second, "Again", 2));
    assert_eq!(resumes(&store), [false, false, true]);
}

#[test]
fn a_message_that_may_be_lost_keeps_its_text_and_is_not_sent_again() {
    let store = Store::open(":memory:").unwrap();
    let (row, _) = fixture(&store);
    let (run, lost, unsent) = (row.run_id, Uuid::new_v4(), Uuid::new_v4());
    for (id, text) in [(lost, "Use the other library"), (unsent, "And test it")] {
        store.queue_dispatch_message(run, id, text).unwrap();
        assert!(store.sending_dispatch_message(run, id).unwrap());
    }
    let uncertain = DispatchDelivery::Uncertain;
    store
        .move_dispatch_message(run, lost, uncertain, None, false)
        .unwrap();
    let message = store.dispatch_message(run, lost).unwrap().unwrap();
    assert_eq!(message.text, "Use the other library");
    assert!(!store.sending_dispatch_message(run, lost).unwrap());

    // It certainly did not get there, so it counts as not sent.
    store.unsent_dispatch_message(run, unsent).unwrap();
    let message = store.dispatch_message(run, unsent).unwrap().unwrap();
    assert_eq!(
        (message.sent, message.delivery),
        (0, DispatchDelivery::Waiting)
    );
}

#[test]
fn every_run_of_a_ticket_is_listed_oldest_first() {
    let store = Store::open(":memory:").unwrap();
    let (first, session) = fixture(&store);
    let mut second = sent_out(first.ticket_id, session, first.workspace_id);
    second.created_at = first.created_at + chrono::Duration::seconds(1);
    store.save_remote_dispatch(&second).unwrap();
    let runs = store.remote_dispatches_of_ticket(first.ticket_id).unwrap();
    let runs: Vec<_> = runs.iter().map(|row| row.run_id).collect();
    assert_eq!(runs, [first.run_id, second.run_id]);
}

#[test]
fn a_run_is_gone_on_with_only_as_it_was_looked_at() {
    let store = Store::open(":memory:").unwrap();
    let (mut row, _) = fixture(&store);
    let run = row.run_id;
    row.status = Some("interrupted".into());
    store.save_remote_dispatch(&row).unwrap();
    let go = |status: Option<&str>, known: usize| {
        store
            .queue_dispatch_resume(run, Uuid::new_v4(), "Go on", status, known)
            .unwrap()
    };
    assert!(!go(Some("running"), 0));
    assert!(!go(None, 0));
    // Someone else's decision came and went since.
    assert!(!go(Some("interrupted"), 1));
    assert!(store.dispatch_messages(run).unwrap().is_empty());
    assert!(go(Some("interrupted"), 0));
}

#[test]
fn what_the_other_machine_cannot_tell_of_uses_up_only_earlier_decisions() {
    let store = Store::open(":memory:").unwrap();
    let (row, _) = fixture(&store);
    let run = row.run_id;
    let (lost, later) = (Uuid::new_v4(), Uuid::new_v4());
    assert!(
        store
            .queue_dispatch_resume(run, lost, "Go on", None, 0)
            .unwrap()
    );
    assert!(store.sending_dispatch_message(run, lost).unwrap());
    let unknown = |id| {
        let why = "Nobody knows";
        store.dispatch_message_uncertain(run, id, why).unwrap()
    };
    assert!(unknown(lost));
    assert!(!unknown(lost), "it is no news twice");
    assert!(!unknown(Uuid::new_v4()));
    let message = store.dispatch_message(run, lost).unwrap().unwrap();
    assert_eq!(message.delivery, DispatchDelivery::Uncertain);
    assert_eq!(message.text, "Go on");
    assert_eq!(message.error.as_deref(), Some("Nobody knows"));
    assert!(!message.resume);

    // Decided after that one was sent, before the machine told of it.
    let sent = Uuid::new_v4();
    store.queue_dispatch_message(run, sent, "And test").unwrap();
    assert!(store.sending_dispatch_message(run, sent).unwrap());
    std::thread::sleep(std::time::Duration::from_millis(2));
    assert!(
        store
            .queue_dispatch_resume(run, later, "Go on again", None, 2)
            .unwrap()
    );
    assert!(unknown(sent));
    assert!(store.dispatch_message(run, later).unwrap().unwrap().resume);
}

#[test]
fn a_message_goes_to_another_worker_only_when_it_was_not_sent() {
    let store = Store::open(":memory:").unwrap();
    let (first, session) = fixture(&store);
    let second = sent_out(first.ticket_id, session, first.workspace_id);
    store.save_remote_dispatch(&second).unwrap();
    let (old, new) = (first.run_id, second.run_id);
    let (sent, kept) = (Uuid::new_v4(), Uuid::new_v4());
    store.queue_dispatch_message(old, sent, "Sent").unwrap();
    store.queue_dispatch_message(old, kept, "Kept").unwrap();
    assert!(store.sending_dispatch_message(old, sent).unwrap());
    // For the run it is with, nothing changes.
    for id in [sent, kept] {
        let found = store.release_dispatch_message(id, Some(old)).unwrap();
        assert!(found.is_none());
        let message = store.dispatch_message(old, id).unwrap().unwrap();
        assert!(message.delivery.open());
    }
    for next in [Some(new), None] {
        let found = store.release_dispatch_message(sent, next).unwrap().unwrap();
        assert_eq!((found.run_id, &*found.text), (old, "Sent"));
        let found = store.release_dispatch_message(kept, next).unwrap();
        assert!(found.is_none());
    }
    // The earlier one is not sent it from here on.
    assert!(!store.sending_dispatch_message(old, kept).unwrap());
    let message = store.dispatch_message(old, kept).unwrap().unwrap();
    assert_eq!(message.delivery, DispatchDelivery::Closed);
}

#[test]
fn a_message_its_worker_did_not_take_can_go_to_another() {
    let store = Store::open(":memory:").unwrap();
    let (row, _) = fixture(&store);
    let (run, id) = (row.run_id, Uuid::new_v4());
    store.queue_dispatch_message(run, id, "Go on").unwrap();
    // The answer to the first try was lost, and the second says what became of
    // both.
    for _ in 0..2 {
        assert!(store.sending_dispatch_message(run, id).unwrap());
    }
    let refused = || {
        let waiting = DispatchDelivery::Waiting;
        store
            .refuse_dispatch_message(run, id, waiting, Some("no client"), true, u32::MAX)
            .unwrap()
    };
    refused();
    let message = store.dispatch_message(run, id).unwrap().unwrap();
    assert_eq!((message.sent, message.failures), (0, 1));
    // Sent once more without an answer it may have arrived again.
    assert!(store.sending_dispatch_message(run, id).unwrap());
    let found = store.release_dispatch_message(id, None).unwrap();
    assert_eq!(found.unwrap().run_id, run);
    refused();
    assert!(store.release_dispatch_message(id, None).unwrap().is_none());
}

#[test]
fn a_refusal_and_what_it_says_of_the_tries_are_kept_together() {
    let path = std::env::temp_dir().join(format!("tendly-refused-{}.db", Uuid::new_v4()));
    let store = Store::open(&path).unwrap();
    let (row, _) = fixture(&store);
    let run = row.run_id;
    // Refused for every try, for the last one only, and with nothing said of them.
    let messages = [(u32::MAX, 0), (1, 1), (0, 2)].map(|(unsent, left)| {
        let id = Uuid::new_v4();
        store.queue_dispatch_message(run, id, "Go on").unwrap();
        for _ in 0..2 {
            assert!(store.sending_dispatch_message(run, id).unwrap());
        }
        let waiting = DispatchDelivery::Waiting;
        store
            .refuse_dispatch_message(run, id, waiting, Some("refused"), true, unsent)
            .unwrap();
        (id, left)
    });
    drop(store);
    let store = Store::open(&path).unwrap();
    for (id, left) in messages {
        let message = store.dispatch_message(run, id).unwrap().unwrap();
        assert_eq!((message.sent, message.failures), (left, 1));
        let may_have_it = store.release_dispatch_message(id, None).unwrap();
        assert_eq!(may_have_it.is_some(), left > 0);
    }
    drop(store);
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{end}", path.display()));
    }
}

#[test]
fn a_message_on_its_way_can_be_what_a_run_is_gone_on_with() {
    let store = Store::open(":memory:").unwrap();
    let (row, _) = fixture(&store);
    let (run, id) = (row.run_id, Uuid::new_v4());
    let go = |id: Uuid, known: usize| {
        store
            .queue_dispatch_resume(run, id, "Go on", None, known)
            .unwrap()
    };
    let to = |delivery| {
        store
            .move_dispatch_message(run, id, delivery, None, false)
            .unwrap()
    };
    assert!(go(id, 0));
    to(DispatchDelivery::Taken);
    assert!(!store.dispatch_messages(run).unwrap()[0].resume);
    assert!(go(id, 1));
    let messages = store.dispatch_messages(run).unwrap();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].resume);
    assert!(!go(Uuid::new_v4(), 1), "one at a time");
    to(DispatchDelivery::Uncertain);
    assert!(!go(id, 1), "nothing brings it back");
}
