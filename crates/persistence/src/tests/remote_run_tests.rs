use super::*;
use tendly_domain::ReportState;

const BASE: &str = "1111111111111111111111111111111111111111";

fn wanted(id: Uuid, peer: Uuid, workspace: WorkspaceId, hash: &str) -> RemoteRun {
    RemoteRun {
        id,
        peer_id: peer,
        workspace_id: workspace,
        base_commit: BASE.into(),
        request_hash: Some(hash.into()),
        title: "Fix it".into(),
        endpoint_id: Some(Uuid::new_v4()),
        session_id: None,
        branch: Some(format!("tendly/run-{id}")),
        worktree: None,
        state: RemoteRunState::Starting,
        error: None,
        phase: None,
        notes: serde_json::json!({}),
        notes_revision: 0,
        cut_off_at: None,
        report_cursor: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        acknowledged_at: None,
        cleaned_at: None,
    }
}

fn begun(store: &Store) -> (Uuid, SessionId) {
    let workspace = store.create_workspace("one", "/one").unwrap();
    let session = store
        .create_session(workspace.id, ProviderKind::Codex, "Run")
        .unwrap();
    let id = Uuid::new_v4();
    let run = wanted(id, Uuid::new_v4(), workspace.id, "a");
    assert!(matches!(
        store.begin_remote_run(&run).unwrap(),
        RemoteStart::Begun(_)
    ));
    store.set_remote_run_session(id, session.id).unwrap();
    assert!(
        store
            .move_remote_run(id, RemoteRunState::Starting, RemoteRunState::Running, None)
            .unwrap()
    );
    (id, session.id)
}

fn report(store: &Store, run: Uuid, session: SessionId, notes: Option<&ProgressUpdate>) -> i64 {
    let report = NewReport {
        state: ReportState::Progress,
        summary: "On it",
        detail: None,
        question: None,
    };
    store
        .add_remote_report(run, session, report, Some("coding"), None, notes, None)
        .unwrap()
        .id
}

#[test]
fn a_remote_run_is_begun_once_and_only_by_its_own_machine() {
    let store = Store::open(":memory:").unwrap();
    let workspace = store.create_workspace("one", "/one").unwrap().id;
    let other = store.create_workspace("two", "/two").unwrap().id;
    let (id, peer) = (Uuid::new_v4(), Uuid::new_v4());

    // Its code arrives, any number of times.
    assert!(store.receive_remote_run(id, peer, workspace, BASE).unwrap());
    assert!(store.receive_remote_run(id, peer, workspace, BASE).unwrap());
    let moved = "2".repeat(40);
    for (peer, workspace, commit) in [
        (Uuid::new_v4(), workspace, BASE),
        (peer, other, BASE),
        (peer, workspace, moved.as_str()),
    ] {
        assert!(
            !store
                .receive_remote_run(id, peer, workspace, commit)
                .unwrap()
        );
    }

    let stranger = wanted(id, Uuid::new_v4(), workspace, "a");
    let elsewhere = wanted(id, peer, other, "a");
    for refused in [stranger, elsewhere] {
        assert!(matches!(
            store.begin_remote_run(&refused).unwrap(),
            RemoteStart::Conflict
        ));
    }
    let run = wanted(id, peer, workspace, "a");
    assert!(matches!(
        store.begin_remote_run(&run).unwrap(),
        RemoteStart::Begun(_)
    ));
    assert!(matches!(
        store.begin_remote_run(&run).unwrap(),
        RemoteStart::Known(known) if known.state == RemoteRunState::Starting
    ));
    assert!(matches!(
        store
            .begin_remote_run(&wanted(id, peer, workspace, "b"))
            .unwrap(),
        RemoteStart::Conflict
    ));

    // One cancelled before it was started is never started.
    let early = Uuid::new_v4();
    store
        .receive_remote_run(early, peer, workspace, BASE)
        .unwrap();
    store.cancel_remote_run(early).unwrap();
    assert!(matches!(
        store
            .begin_remote_run(&wanted(early, peer, workspace, "a"))
            .unwrap(),
        RemoteStart::Known(known) if known.state == RemoteRunState::Cancelled
    ));
}

#[test]
fn a_remote_run_its_messages_and_cursor_survive_reopening() {
    let fixture = TempProfileDatabase::new();
    let message = Uuid::new_v4();
    let (run, session, last);
    {
        let store = Store::open(&fixture.path).unwrap();
        (run, session) = begun(&store);
        store
            .set_remote_run_worktree(run, "/one.worktrees/run")
            .unwrap();
        let first = ProgressUpdate {
            done: Some("half".into()),
            next: Some("the rest".into()),
            ..Default::default()
        };
        report(&store, run, session, Some(&first));
        let second = ProgressUpdate {
            next: Some(String::new()),
            ..Default::default()
        };
        last = report(&store, run, session, Some(&second));
        store.read_remote_reports_to(run, last).unwrap();
        store.queue_remote_message(run, message, "Go on").unwrap();
        store.cut_off_remote_run(run).unwrap();
    }
    let store = Store::open(&fixture.path).unwrap();
    let kept = store.remote_run(run).unwrap().unwrap();
    assert_eq!(kept.state, RemoteRunState::Running);
    assert_eq!(kept.worktree.as_deref(), Some("/one.worktrees/run"));
    assert_eq!(kept.phase.as_deref(), Some("coding"));
    assert_eq!(
        kept.notes,
        serde_json::json!({ "done": "half", "next": "" })
    );
    assert_eq!((kept.notes_revision, kept.report_cursor), (2, last));
    assert!(kept.cut_off_at.is_some());
    assert_eq!(
        store.remote_run_of_session(session).unwrap().unwrap().id,
        run
    );
    assert_eq!(store.runs_with_queued_messages().unwrap(), [run]);
    let queued = store.remote_message(run, message).unwrap().unwrap();
    assert_eq!(queued.sent_as, message);
    assert_eq!(queued.delivery, RemoteDelivery::Queued);

    // Told to go on, it is no longer cut off.
    store
        .set_remote_delivery(run, message, RemoteDelivery::Delivered, None)
        .unwrap();
    assert!(store.remote_run(run).unwrap().unwrap().cut_off_at.is_none());

    // It stays known, and to be cleaned up, without its session.
    store.delete_session(session).unwrap();
    assert_eq!(store.uncleaned_remote_runs().unwrap().len(), 1);
    store.remote_run_cleaned(run).unwrap();
    assert!(store.uncleaned_remote_runs().unwrap().is_empty());
    assert!(store.remote_run(run).unwrap().is_some());
}

#[test]
fn remote_reports_are_read_from_a_cursor_that_never_goes_back() {
    let store = Store::open(":memory:").unwrap();
    let (run, session) = begun(&store);
    let ids: Vec<i64> = (0..5).map(|_| report(&store, run, session, None)).collect();
    let read = |after, limit| -> Vec<i64> {
        store
            .remote_reports(session, after, limit)
            .unwrap()
            .iter()
            .map(|found| found.report.id)
            .collect()
    };
    assert_eq!(read(0, 2), ids[..2]);
    assert_eq!(read(ids[1], 10), ids[2..]);
    assert_eq!(read(ids[1], 10), ids[2..], "reading changes nothing");
    assert!(read(ids[4], 10).is_empty());

    store.read_remote_reports_to(run, ids[3]).unwrap();
    store.read_remote_reports_to(run, ids[0]).unwrap();
    let cursor = || store.remote_run(run).unwrap().unwrap().report_cursor;
    assert_eq!(cursor(), ids[3]);
    store.acknowledge_remote_run(run, ids[4]).unwrap();
    let confirmed = store.remote_run(run).unwrap().unwrap().acknowledged_at;
    assert!(confirmed.is_some());
    store.acknowledge_remote_run(run, ids[0]).unwrap();
    assert_eq!(cursor(), ids[4]);
    let again = store.remote_run(run).unwrap().unwrap().acknowledged_at;
    assert_eq!(again, confirmed, "confirmed once");
}

#[test]
fn a_remote_question_is_recorded_with_what_it_offers_or_not_at_all() {
    let store = Store::open(":memory:").unwrap();
    let (run, session) = begun(&store);
    let options = ["A".to_owned(), "B".to_owned()];
    let asked = || {
        let report = NewReport {
            state: ReportState::Waiting,
            summary: "Stuck",
            detail: None,
            question: Some("A or B?"),
        };
        let ask = NewAsk {
            options: &options,
            command: Some("git status"),
            check: None,
        };
        store.add_remote_report(run, session, report, Some("coding"), None, None, Some(&ask))
    };
    let id = asked().unwrap().id;
    let ask = store.report_ask(id).unwrap().unwrap();
    assert_eq!(ask.options, options);
    assert_eq!(ask.command.as_deref(), Some("git status"));

    // Without a place for the options the report is not there to be read
    // either, so no cursor can pass it.
    store
        .connection
        .lock()
        .unwrap()
        .execute_batch("DROP TABLE report_asks")
        .unwrap();
    assert!(asked().is_err());
    let read = store.remote_reports(session, 0, 10).unwrap();
    assert_eq!(read.len(), 1);
}

#[test]
fn a_remote_message_is_kept_once_and_withdrawn_when_the_run_is_cancelled() {
    let store = Store::open(":memory:").unwrap();
    let (run, _) = begun(&store);
    let [first, second, third] = [(); 3].map(|()| Uuid::new_v4());
    let delivery = |id| store.remote_message(run, id).unwrap().unwrap().delivery;
    for id in [first, second, first, third] {
        store.queue_remote_message(run, id, "Text").unwrap();
    }
    let order: Vec<Uuid> = store
        .remote_messages(run)
        .unwrap()
        .iter()
        .map(|message| message.message_id)
        .collect();
    assert_eq!(order, [first, second, third]);

    store
        .set_remote_delivery(run, first, RemoteDelivery::Delivered, None)
        .unwrap();
    store.queue_remote_message(run, first, "Text").unwrap();
    assert_eq!(delivery(first), RemoteDelivery::Delivered, "not again");
    store
        .set_remote_delivery(run, second, RemoteDelivery::Failed, Some("no client"))
        .unwrap();
    let tried = || store.remote_message(run, second).unwrap().unwrap().sent_as;
    let again = tried();
    assert_ne!(again, second, "the conversation may know the first id");
    store.queue_remote_message(run, second, "Text").unwrap();
    assert_eq!(delivery(second), RemoteDelivery::Queued, "tried again");
    assert_eq!(tried(), again);

    for _ in 0..2 {
        store.cancel_remote_run(run).unwrap();
        assert_eq!(delivery(first), RemoteDelivery::Delivered);
        assert_eq!(delivery(second), RemoteDelivery::Withdrawn);
        assert_eq!(delivery(third), RemoteDelivery::Withdrawn);
    }
    let state = store.remote_run(run).unwrap().unwrap().state;
    assert_eq!(state, RemoteRunState::Cancelled);
    assert!(store.runs_with_queued_messages().unwrap().is_empty());
}

#[test]
fn remote_starts_a_restart_cut_short_have_failed() {
    let store = Store::open(":memory:").unwrap();
    let (running, _) = begun(&store);
    let workspace = store.create_workspace("two", "/two").unwrap().id;
    let starting = wanted(Uuid::new_v4(), Uuid::new_v4(), workspace, "a");
    store.begin_remote_run(&starting).unwrap();
    assert_eq!(store.fail_unfinished_remote_starts("Restarted").unwrap(), 1);
    let failed = store.remote_run(starting.id).unwrap().unwrap();
    assert_eq!(failed.state, RemoteRunState::StartFailed);
    assert_eq!(failed.error.as_deref(), Some("Restarted"));
    // Too late: what it was moved from is no longer so.
    assert!(
        !store
            .move_remote_run(
                starting.id,
                RemoteRunState::Starting,
                RemoteRunState::Running,
                None
            )
            .unwrap()
    );
    let running = store.remote_run(running).unwrap().unwrap();
    assert_eq!(running.state, RemoteRunState::Running);
}
