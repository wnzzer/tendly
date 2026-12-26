//! What is done with a ticket on another machine when things go wrong: the
//! machine is away, ends, lets this one do less, or does not know it any more;
//! a message may be lost; the ticket is cancelled or restarted meanwhile.

use super::*;
use tendly_domain::ReportState;

const STAYS: &str = "SIMULATE_STALL";

impl Rig {
    /// `there` answers again, at the address it had.
    async fn back(&mut self) {
        (_, self.server) = serve_at(&self.there, self.address.port()).await;
    }

    /// Tendly ends there and starts again while the worker is at it.
    async fn interrupt(&self, run: Uuid) {
        self.there.state.chats.shutdown_and_join().await;
        let (store, worker) = (&self.there.state.store, self.worker(run));
        store
            .set_session_status(worker, SessionStatus::Running)
            .unwrap();
        store.reconcile_after_restart_keeping(&[]).unwrap();
        crate::remote_runs::reconcile_after_restart(&self.there.state)
            .await
            .unwrap();
    }

    async fn interrupted(&self, key: &str) -> Value {
        self.until(key, "is held up as interrupted", |view| {
            view["remote"]["status"] == "interrupted" && view["stall"].is_object()
        })
        .await
    }

    async fn post(&self, key: &str, what: &str, body: Value) -> (StatusCode, Value) {
        let path = format!("/api/orchestrator/tickets/{}/{what}", self.ids[key]);
        call(self.here.app(), "POST", &path, body).await
    }

    async fn go_on(&self, key: &str, body: Value) -> Value {
        let (status, said) = self.post(key, "continue", body).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        said["continued"].clone()
    }

    async fn restart_on(&self, key: &str, body: Value) -> Value {
        let (status, said) = self.post(key, "restart", body).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        said
    }

    /// The body of a restart on the other machine.
    fn anew(&self) -> Value {
        json!({ "machine": self.machine, "endpoint_id": self.there.endpoint("codex") })
    }

    /// The body of a restart on this machine.
    fn home(&self) -> Value {
        json!({ "machine": "", "endpoint_id": self.here.endpoint("codex") })
    }

    fn all_runs(&self, key: &str) -> Vec<RemoteDispatch> {
        let store = &self.here.state.store;
        store.remote_dispatches_of_ticket(self.ids[key]).unwrap()
    }

    /// No more than one run of the ticket counts.
    fn assert_one_run(&self, key: &str) {
        let ticket = self.ticket(key);
        let runs = self.all_runs(key);
        let counting = runs
            .iter()
            .filter(|row| !crate::remote_dispatch::superseded(row, &ticket));
        assert!(counting.count() <= 1, "{runs:?}");
    }

    /// How two workers of a ticket follow each other in the ledger, which is
    /// read from the database itself: what replaced `old`, what `new`
    /// replaces, and how often a worker was replaced.
    fn chain(&self, key: &str, old: Uuid, new: Uuid) -> (Option<String>, Option<String>, i64) {
        let ledger = rusqlite::Connection::open(self.here.path.join(DATABASE)).unwrap();
        let of = |column: &str, session: Uuid| {
            let ask = format!("SELECT {column} FROM orchestration_objects WHERE ref=?1");
            ledger
                .query_row(&ask, [format!("session:{session}")], |row| row.get(0))
                .unwrap()
        };
        let replaced = ledger
            .query_row(
                "SELECT count(*) FROM orchestration_events WHERE kind='worker_replaced' AND target_ref=?1",
                [format!("ticket:{}", self.ids[key])],
                |row| row.get(0),
            )
            .unwrap();
        (of("superseded_by", old), of("replaces", new), replaced)
    }

    fn assert_replaced(&self, key: &str, old: Uuid, new: Uuid) {
        let reference = |id: Uuid| Some(format!("session:{id}"));
        let expected = (reference(new), reference(old), 1);
        assert_eq!(self.chain(key, old, new), expected);
        let ticket = self.ticket(key);
        assert_eq!(ticket.session_id, Some(new));
        assert_eq!(ticket.restarts.len(), 1, "{:?}", ticket.restarts);
        assert_eq!(ticket.restarts[0].from_session_id, Some(old));
        assert_eq!(ticket.restarts[0].to_session_id, new);
        // It is saved as any other from then on.
        self.here.state.store.update_ticket(&ticket).unwrap();
        assert_eq!(self.chain(key, old, new), expected);
    }

    /// While it waits to be sent out nobody has replaced the last worker yet.
    fn assert_waits(&self, key: &str, old: Uuid) {
        let ticket = self.ticket(key);
        assert_eq!(ticket.stage, TicketStage::Queued);
        assert_eq!(ticket.session_id, Some(old));
        assert!(ticket.restarts.is_empty());
        self.here.state.store.update_ticket(&ticket).unwrap();
        assert_eq!(self.chain(key, old, old), (None, None, 0));
    }

    async fn pause(&self, paused: bool) {
        limit(&self.here, |settings| settings.paused = paused).await;
    }

    /// A row as if the machine had last answered that long ago.
    fn silent_for(&self, key: &str, minutes: i64) {
        let mut row = self.row(key);
        row.answered_at = Some(chrono::Utc::now() - chrono::Duration::minutes(minutes));
        self.here.state.store.save_remote_dispatch(&row).unwrap();
    }

    fn sent_messages(&self, run: Uuid) -> Vec<tendly_persistence::DispatchMessage> {
        self.here.state.store.dispatch_messages(run).unwrap()
    }
}

/// This machine's store where a test looks at it or starts Tendly again.
const DATABASE: &str = "mine.db";

async fn on_disk() -> Rig {
    Rig::on(peers::Grant::Spawn, Some(DATABASE), true).await
}

fn stall(view: &Value) -> &str {
    view["stall"]["reason"].as_str().unwrap_or_default()
}

fn said_of(view: &Value) -> &str {
    view["remote"]["message"].as_str().unwrap_or_default()
}

fn error_of(said: &Value) -> &str {
    said["error"].as_str().unwrap_or_default()
}

// ---- The machine is away.

#[tokio::test]
async fn remote_recovery_goes_on_from_the_cursor_after_a_short_absence() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    rig.report(run, json!({ "state": "progress", "summary": "one" }))
        .await;
    rig.until("A", "hears of it", |view| {
        view["last_report"]["summary"] == "one"
    })
    .await;
    rig.stop_there().await;
    let view = rig
        .until("A", "cannot reach it", |view| {
            view["remote"]["reachable"] == false
        })
        .await;
    assert_eq!(view["stage"], "running");
    assert_eq!(view["stall"], Value::Null, "{view}");
    assert!(said_of(&view).contains("cannot be reached"), "{view}");
    assert!(said_of(&view).contains("Last updated"), "{view}");
    assert_eq!(view["remote"]["long_away"], false);
    // It goes on there meanwhile.
    rig.report(run, json!({ "state": "progress", "summary": "two" }))
        .await;
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Done").await;
    rig.steps().await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Running);
    rig.back().await;
    rig.stage("A", "review").await;
    assert_eq!(rig.branch("A"), head);
    let summaries: Vec<_> = rig
        .reports("A")
        .into_iter()
        .map(|report| report.summary)
        .collect();
    assert_eq!(summaries, ["one", "two", "Done"]);
    assert_eq!(rig.row("A").run_id, run);
    assert!(
        rig.reports("A")
            .iter()
            .all(|report| report.state != ReportState::Blocked)
    );
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_reminds_once_of_a_machine_that_stays_away() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    rig.stop_there().await;
    rig.until("A", "cannot reach it", |view| {
        view["remote"]["reachable"] == false
    })
    .await;
    rig.silent_for("A", 31);
    const REMINDER: &str = "It is not given to another machine by itself";
    rig.brain_told(REMINDER).await;
    rig.steps().await;
    assert_eq!(rig.brain_heard(REMINDER), 1);
    let view = rig.view("A").await;
    assert_eq!(view["remote"]["long_away"], true);
    assert_eq!(view["stage"], "running", "nobody else gets it: {view}");
    assert_eq!(view["stall"], Value::Null);
    assert_eq!(rig.all_runs("A").len(), 1);
    rig.back().await;
    let view = rig
        .until("A", "is there again", |view| {
            view["remote"]["reachable"] == true
        })
        .await;
    assert_eq!(view["remote"]["long_away"], false);
    rig.still_arrives("A", run).await;
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_follows_a_run_after_both_were_away() {
    let mut rig = on_disk().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    rig.report(run, json!({ "state": "progress", "summary": "one" }))
        .await;
    rig.until("A", "hears of it", |view| {
        view["last_report"]["summary"] == "one"
    })
    .await;
    rig.stop_there().await;
    rig.steps().await;
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Done").await;
    // This machine ends and starts again while the other is away.
    rig.restart(DATABASE).await;
    let view = rig
        .until("A", "cannot reach it", |view| {
            view["remote"]["reachable"] == false
        })
        .await;
    assert_eq!(view["stage"], "running");
    assert_eq!(view["stall"], Value::Null, "{view}");
    rig.back().await;
    rig.stage("A", "review").await;
    assert_eq!(rig.branch("A"), head);
    assert_eq!(rig.row("A").run_id, run);
    assert_eq!(rig.reports("A").len(), 2);
    assert_eq!(rig.runs(), 1);
    rig.end().await;
}

// ---- Interrupted there.

#[tokio::test]
async fn remote_recovery_goes_on_with_an_interrupted_run_when_told_to() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    let half = commit(&rig.worktree(run), "half.txt", "half\n");
    rig.interrupt(run).await;
    let view = rig.interrupted("A").await;
    assert_eq!(view["stage"], "running");
    let name = view["machine_name"].as_str().unwrap();
    for part in [name, "重启", "继续", "重派"] {
        assert!(stall(&view).contains(part), "{part}: {view}");
    }
    assert_eq!(view["remote"]["can_continue"], true);
    rig.brain_told("tendly_ticket continue").await;
    // Neither time nor what looks after local workers sets it going.
    crate::stall::sweep(&rig.here.state).await.unwrap();
    let now = chrono::Duration::zero();
    crate::worker_watchdog::sweep(&rig.here.state, now, now, 1, 1)
        .await
        .unwrap();
    rig.steps().await;
    assert!(!crate::agent::live(&rig.there.state, rig.worker(run)));
    assert!(rig.sent_messages(run).is_empty());

    let said = rig.go_on("A", Value::Null).await;
    assert_eq!(said["run_id"], json!(run));
    // Asked for twice it is one message.
    let again = rig.go_on("A", json!({})).await;
    rig.until_heard(run, "Your work on this ticket was interrupted")
        .await;
    assert_eq!(again["run_id"], json!(run));
    assert_eq!(
        rig.heard(run, "Your work on this ticket was interrupted"),
        1
    );
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Done").await;
    let view = rig.stage("A", "review").await;
    assert_eq!(view["stall"], Value::Null, "{view}");
    assert_eq!(rig.branch("A"), head);
    let repo = rig.here.path.join("repo");
    git(&repo, &["merge-base", "--is-ancestor", &half, &head]);
    rig.accept("A").await;
    rig.closed("A").await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Delivered);
    assert_eq!(rig.runs(), 1, "it is the same worker");
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_goes_on_again_after_a_second_interruption() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "conclusion", json!({ "task": STAYS })).await;
    rig.interrupt(run).await;
    rig.interrupted("A").await;
    let said = rig
        .go_on("A", json!({ "message": "SIMULATE_STALL first" }))
        .await;
    let first: Uuid = said["message_id"].as_str().unwrap().parse().unwrap();
    rig.until("A", "goes on", |view| view["remote"]["status"] == "running")
        .await;
    // The other machine has the message, and here it is still on its way.
    let state = |rig: &Rig, id: Uuid| {
        let messages = rig.sent_messages(run);
        let found = messages.into_iter().find(|each| each.message_id == id);
        found.unwrap()
    };
    assert!(!state(&rig, first).resume, "that decision is used up");
    assert_ne!(state(&rig, first).delivery, DispatchDelivery::Waiting);
    rig.interrupt(run).await;
    let view = rig.interrupted("A").await;
    assert_eq!(view["remote"]["can_continue"], true, "{view}");
    let said = rig.go_on("A", json!({ "message": "And now again" })).await;
    let second: Uuid = said["message_id"].as_str().unwrap().parse().unwrap();
    assert_ne!(first, second);
    rig.until_heard(run, "And now again").await;
    assert_eq!(rig.heard(run, "SIMULATE_STALL first"), 1);
    rig.ready(run, "Done").await;
    rig.stage("A", "review").await;
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_can_go_on_while_the_last_message_is_only_taken() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({ "task": STAYS })).await;
    rig.interrupt(run).await;
    rig.interrupted("A").await;
    // It is taken there and not delivered, and then the run ends once more.
    let taken = json!({ "delivery": "queued" });
    rig.fault("POST /messages", Fault::Refused(200, taken));
    let said = rig.go_on("A", json!({ "message": "Taken only" })).await;
    let first = said["message_id"].clone();
    rig.until("A", "has it taken", |view| {
        view["remote"]["messages"]["taken"] == 1
    })
    .await;
    let view = rig.interrupted("A").await;
    assert_eq!(view["remote"]["continuing"], false, "{view}");
    assert_eq!(view["remote"]["can_continue"], true, "{view}");
    let said = rig.go_on("A", json!({ "message": "Once more" })).await;
    assert_ne!(said["message_id"], first);
    assert!(said["message_id"].is_string(), "{said}");
    rig.heal();
    rig.until_heard(run, "Once more").await;
    assert_eq!(rig.heard(run, "Taken only"), 1);
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_keeps_the_decision_to_go_on_while_the_machine_is_away() {
    let mut rig = on_disk().await;
    let run = rig.sent("A", "conclusion", json!({ "task": STAYS })).await;
    rig.interrupt(run).await;
    rig.interrupted("A").await;
    rig.stop_there().await;
    rig.go_on("A", json!({ "message": "Go on then" })).await;
    rig.steps().await;
    rig.restart(DATABASE).await;
    let view = rig.view("A").await;
    assert_eq!(view["remote"]["continuing"], true, "{view}");
    rig.back().await;
    rig.until_heard(run, "Go on then").await;
    rig.steps().await;
    assert_eq!(rig.heard(run, "Go on then"), 1);
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_continues_nothing_that_was_not_interrupted() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "conclusion", json!({ "task": STAYS })).await;
    let (status, said) = rig.post("A", "continue", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{said}");
    assert!(error_of(&said).contains("not interrupted"), "{said}");
    rig.interrupt(run).await;
    rig.interrupted("A").await;
    for body in [
        json!({ "message": "Both", "resend": Uuid::new_v4() }),
        json!({ "resend": Uuid::new_v4() }),
        json!({ "message": "x".repeat(40 * 1024) }),
        json!({ "other": 1 }),
    ] {
        let (status, said) = rig.post("A", "continue", body).await;
        assert!(status.is_client_error(), "{said}");
    }
    assert!(rig.sent_messages(run).is_empty());
    // The super agent can, unless everything is paused.
    let go = json!({ "action": "continue", "ticket_id": rig.ids["A"], "message": "By the brain" });
    rig.pause(true).await;
    let said = agent_call(&rig.here, &rig.token, "tendly_ticket", go.clone()).await;
    assert_eq!(said["isError"], true, "{said}");
    rig.pause(false).await;
    let said = agent_call(&rig.here, &rig.token, "tendly_ticket", go).await;
    assert_eq!(said["isError"], false, "{said}");
    rig.until_heard(run, "By the brain").await;
    rig.end().await;
}

// ---- A message that may be lost.

#[tokio::test]
async fn remote_recovery_sends_a_lost_message_again_only_when_told_to() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    let refusal = json!({ "code": "delivery_uncertain", "error": "Nobody knows" });
    rig.fault("POST /messages", Fault::Refused(409, refusal));
    let sent = rig.message("A", "Use the other library").await;
    let view = rig
        .until("A", "is held up", |view| {
            stall(view).contains("Use the other library")
        })
        .await;
    assert!(stall(&view).contains("不确定"), "{view}");
    let lost = &view["remote"]["messages"]["uncertain"][0];
    assert_eq!(lost["message_id"], sent["message_id"]);
    assert_eq!(lost["text"], "Use the other library");
    assert_eq!(view["remote"]["can_continue"], true);
    rig.heal();
    let asked = rig.asked("/messages");
    rig.steps().await;
    assert_eq!(rig.asked("/messages"), asked, "nothing goes out by itself");
    assert_eq!(rig.heard(run, "Use the other library"), 0);

    let said = rig
        .go_on("A", json!({ "resend": sent["message_id"] }))
        .await;
    assert_ne!(said["message_id"], sent["message_id"]);
    rig.until_heard(run, "Use the other library").await;
    let view = rig
        .until("A", "is settled", |view| {
            view["remote"]["messages"]["uncertain"] == json!([])
        })
        .await;
    assert!(!stall(&view).contains("不确定"), "{view}");
    rig.steps().await;
    assert_eq!(rig.heard(run, "Use the other library"), 1);
    rig.end().await;
}

// ---- Cancelled.

#[tokio::test]
async fn remote_recovery_cancels_at_once_and_there_once_it_is_back() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    rig.stop_there().await;
    rig.until("A", "cannot reach it", |view| {
        view["remote"]["reachable"] == false
    })
    .await;
    let (status, said) = rig.post("A", "cancel", json!({})).await;
    assert!(status.is_success(), "{said}");
    assert_eq!(rig.ticket("A").stage, TicketStage::Cancelled);
    // It did not hear of that, and hands over.
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Too late").await;
    rig.steps().await;
    assert!(crate::agent::live(&rig.there.state, rig.worker(run)));
    let branch = rig.branch("A");
    rig.back().await;
    rig.closed("A").await;
    assert!(!crate::agent::live(&rig.there.state, rig.worker(run)));
    assert_eq!(rig.ticket("A").stage, TicketStage::Cancelled);
    let late = rig.reports("A").pop().unwrap();
    assert_eq!(late.summary, "Too late");
    assert_eq!(late.state, ReportState::Progress, "it hands nothing over");
    // The commits are not lost, wherever they are.
    let repo = rig.here.path.join("repo");
    assert!(git(&repo, &["log", "--branches", "--format=%H"]).contains(&head));
    assert!(branch == rig.base || !branch.is_empty());
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_cancels_while_the_result_is_on_its_way() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    commit(&rig.worktree(run), "feature.txt", "good\n");
    let gate = rig.hold("GET /bundle");
    rig.ready(run, "Done").await;
    let asked = rig.asked("/bundle");
    let state = rig.here.state.clone();
    let polling =
        tokio::spawn(async move { Box::pin(crate::remote_dispatch::poll_all(&state)).await });
    rig.until_asked("/bundle", asked).await;
    let started = std::time::Instant::now();
    rig.cancel("A").await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Cancelled);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "it does not wait for the transfer"
    );
    gate.add_permits(100);
    polling.await.unwrap();
    rig.closed("A").await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Cancelled);
    let ready = |report: &tendly_domain::AgentReport| report.state == ReportState::Ready;
    assert!(!rig.reports("A").iter().any(ready));
    assert!(!crate::agent::live(&rig.there.state, rig.worker(run)));
    rig.end().await;
}

// ---- Restarted.

#[tokio::test]
async fn remote_recovery_restarts_there_as_a_new_run() {
    let mut rig = on_disk().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    let old = rig.row("A").session_id;
    let first = commit(&rig.worktree(run), "one.txt", "one\n");
    rig.ready(run, "One").await;
    rig.stage("A", "review").await;
    // Sent back, it works on and is interrupted.
    rig.message("A", "SIMULATE_STALL more").await;
    rig.steps().await;
    let not_here = commit(&rig.worktree(run), "two.txt", "two\n");
    rig.stop_there().await;
    rig.steps().await;
    rig.pause(true).await;
    let said = rig.restart_on("A", rig.anew()).await;
    let note = said["restart"]["note"].as_str().unwrap();
    assert!(note.contains(&first), "what is here is named: {note}");
    assert!(note.contains("cannot be asked now"), "{note}");

    // It waits. What the old worker says does not count, nor is it gone on with.
    rig.assert_waits("A", old);
    let (status, _) = rig.post("A", "continue", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    rig.ready(run, "Late one").await;
    rig.back().await;
    rig.until("A", "ends the old run", |_| {
        rig.all_runs("A")[0].state == RemoteDispatchState::Closed
    })
    .await;
    rig.assert_waits("A", old);
    let reports = rig.here.state.store.reports(old, 100).unwrap();
    let late = reports.iter().find(|report| report.summary == "Late one");
    assert_eq!(late.unwrap().state, ReportState::Progress);
    assert!(!crate::agent::live(&rig.there.state, rig.worker(run)));

    rig.pause(false).await;
    let next = rig.running("A").await;
    assert_ne!(next, run);
    let new = rig.row("A").session_id;
    rig.assert_replaced("A", old, new);
    rig.assert_one_run("A");
    // It starts from what was here, and what was not is kept apart.
    assert_eq!(rig.row("A").base_commit, first);
    assert_eq!(rig.branch("A"), first);
    let repo = rig.here.path.join("repo");
    let late = format!("refs/heads/tendly/late-{run}");
    assert_eq!(git(&repo, &["rev-parse", &late]), not_here);
    let view = rig.view("A").await;
    let earlier = &view["remote_earlier"][0];
    assert_eq!(earlier["run_id"], json!(run), "{view}");
    assert!(
        earlier["message"].as_str().unwrap().contains(&not_here),
        "{earlier}"
    );
    assert!(rig.heard(next, "You take over this ticket") > 0);

    // A late report once the new one is there does not count either.
    let head = commit(&rig.worktree(next), "feature.txt", "good\n");
    rig.ready(next, "Done").await;
    rig.stage("A", "review").await;
    assert_eq!(rig.branch("A"), head);
    rig.assert_replaced("A", old, new);
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_ignores_the_old_run_after_the_new_one_started() {
    let mut rig = on_disk().await;
    let (other, other_address, other_server) = proving().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    let old = rig.row("A").session_id;
    // Another machine that has the repository.
    let theirs = other.path.join("repo");
    let mine = rig.here.path.join("repo");
    git(&theirs, &["fetch", "-q", mine.to_str().unwrap(), "main"]);
    git(&theirs, &["checkout", "-q", "-B", "main", "FETCH_HEAD"]);
    let store = &other.state.store;
    store
        .create_workspace("shared", theirs.to_str().unwrap())
        .unwrap();
    let (second, _) = paired(&rig.here, &other, other_address, peers::Grant::Spawn).await;

    rig.stop_there().await;
    rig.until("A", "cannot reach it", |view| {
        view["remote"]["reachable"] == false
    })
    .await;
    // An endpoint belongs to one machine.
    let (status, said) = rig.post("A", "restart", json!({ "machine": second })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
    let to = json!({ "machine": second, "endpoint_id": other.endpoint("codex") });
    rig.restart_on("A", to).await;
    let view = rig
        .until("A", "runs on the other", |view| {
            view["remote"]["machine_id"] == *second && view["remote"]["session_id"].is_string()
        })
        .await;
    assert_eq!(view["remote_earlier"][0]["cancel_pending"], true, "{view}");
    let new = rig.row("A").session_id;
    rig.assert_replaced("A", old, new);
    rig.assert_one_run("A");

    // The first comes back with a result.
    let head = commit(&rig.worktree(run), "feature.txt", "old\n");
    rig.ready(run, "From the old run").await;
    rig.back().await;
    rig.until("A", "ends the old run", |_| {
        rig.all_runs("A")[0].state == RemoteDispatchState::Closed
    })
    .await;
    let ticket = rig.ticket("A");
    assert_eq!(ticket.stage, TicketStage::Running);
    assert_eq!(ticket.session_id, Some(new));
    assert!(!crate::agent::live(&rig.there.state, rig.worker(run)));
    assert_eq!(
        rig.branch("A"),
        rig.base,
        "the new branch has nothing of it"
    );
    let repo = rig.here.path.join("repo");
    let late = format!("refs/heads/tendly/late-{run}");
    assert_eq!(git(&repo, &["rev-parse", &late]), head);
    let reports = rig.here.state.store.reports(old, 100).unwrap();
    let late = reports
        .iter()
        .find(|each| each.summary == "From the old run");
    assert_eq!(late.unwrap().state, ReportState::Progress);
    rig.assert_replaced("A", old, new);
    other.state.chats.shutdown().await;
    stop(other_server).await;
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_brings_a_ticket_back_to_this_machine() {
    let mut rig = on_disk().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    let old = rig.row("A").session_id;
    let first = commit(&rig.worktree(run), "one.txt", "one\n");
    rig.ready(run, "One").await;
    rig.stage("A", "review").await;
    rig.message("A", "SIMULATE_STALL more").await;
    rig.interrupt(run).await;
    rig.until("A", "is interrupted", |view| {
        view["remote"]["status"] == "interrupted"
    })
    .await;
    let (status, said) = rig.post("A", "restart", json!({ "machine": "" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");

    // There is no place for it here yet.
    limit(&rig.here, |settings| settings.slots = 1).await;
    let busy = ticket(&rig.here, "BUSY", &[], "conclusion");
    let mut busy = busy;
    busy["task"] = json!(STAYS);
    let (_, ids) = Box::pin(approved(&rig.here, &rig.token, json!([busy]))).await;
    let busy: Uuid = ids["BUSY"].parse().unwrap();
    let busy = |rig: &Rig| rig.here.state.store.ticket(busy).unwrap().unwrap();
    let started = std::time::Instant::now();
    while busy(&rig).stage != TicketStage::Running {
        rig.step().await;
        assert!(started.elapsed() < Duration::from_secs(20));
    }
    rig.restart_on("A", rig.home()).await;
    let ticket = rig.ticket("A");
    assert_eq!(ticket.machine, None);
    rig.assert_waits("A", old);
    rig.report(
        run,
        json!({ "state": "blocked", "summary": "Late and stuck" }),
    )
    .await;
    rig.until("A", "ends the old run", |_| {
        rig.all_runs("A")[0].state == RemoteDispatchState::Closed
    })
    .await;
    rig.assert_waits("A", old);

    let worker = busy(&rig).session_id.unwrap();
    let path = format!("/api/orchestrator/tickets/{}/cancel", busy(&rig).id);
    let (status, _) = call(rig.here.app(), "POST", &path, json!({})).await;
    assert!(status.is_success());
    assert!(!crate::agent::live(&rig.here.state, worker));
    rig.until("A", "runs here", |view| {
        view["stage"] == "running" && view["session_id"] != json!(old)
    })
    .await;
    let ticket = rig.ticket("A");
    let new = ticket.session_id.unwrap();
    assert_eq!(ticket.machine, None);
    rig.assert_replaced("A", old, new);
    assert!(crate::agent::live(&rig.here.state, new));
    // It has the commits that were here, in the worktree they were in.
    let store = &rig.here.state.store;
    let place = store.get_session(new).unwrap().unwrap();
    let place = PathBuf::from(place.checkout_path.unwrap());
    assert_eq!(git(&place, &["rev-parse", "HEAD"]), first);
    assert!(said_to(&rig.here, new, "ran on another machine"));
    let view = rig.view("A").await;
    assert_eq!(view["remote"], Value::Null, "{view}");
    assert_eq!(view["remote_earlier"][0]["run_id"], json!(run));
    rig.here.state.chats.shutdown().await;
    rig.there.state.chats.shutdown().await;
    stop(rig.server).await;
}

#[tokio::test]
async fn remote_recovery_sends_a_ticket_of_this_machine_out() {
    let mut rig = on_disk().await;
    let mut input = ticket(&rig.here, "A", &[], "code");
    input["task"] = json!(STAYS);
    input["review"] = json!(false);
    input["acceptance"] = json!([{ "label": "Looked at", "kind": "person" }]);
    rig.approve(vec![input]).await;
    let view = rig
        .until("A", "runs here", |view| {
            view["stage"] == "running" && view["session_id"].is_string()
        })
        .await;
    let old: Uuid = view["session_id"].as_str().unwrap().parse().unwrap();
    let token = token_of(&rig.here, old);
    let place = rig.here.state.store.get_session(old).unwrap().unwrap();
    let place = PathBuf::from(place.checkout_path.unwrap());
    let mine = commit(&place, "mine.txt", "mine\n");
    fs::write(place.join("draft.txt"), "not committed\n").unwrap();

    rig.pause(true).await;
    let said = rig.restart_on("A", rig.anew()).await;
    let note = said["restart"]["note"].as_str().unwrap();
    assert!(note.contains("1 files uncommitted"), "{note}");
    assert!(!crate::agent::live(&rig.here.state, old));
    rig.assert_waits("A", old);
    // What the last worker says now hands nothing over.
    let late = json!({ "state": "ready", "summary": "Late" });
    agent_call(&rig.here, &token, "tendly_report", late.clone()).await;
    rig.steps().await;
    rig.assert_waits("A", old);

    rig.pause(false).await;
    let run = rig.running("A").await;
    let new = rig.row("A").session_id;
    rig.assert_replaced("A", old, new);
    assert_eq!(rig.row("A").base_commit, mine);
    assert_eq!(git(&rig.worktree(run), &["rev-parse", "HEAD"]), mine);
    agent_call(&rig.here, &token, "tendly_report", late).await;
    rig.steps().await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Running);
    assert!(place.join("draft.txt").exists());
    rig.still_arrives("A", run).await;
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_restarts_by_the_rules_of_planning() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    let endpoint = rig.there.endpoint("codex");
    for (body, why) in [
        (json!({}), "machine"),
        (json!({ "machine": "Nowhere" }), "machine"),
        (
            json!({ "machine": rig.machine, "endpoint_id": Uuid::new_v4() }),
            "endpoint",
        ),
        (
            json!({ "machine": rig.machine, "provider": "claude_code" }),
            "endpoint",
        ),
    ] {
        let (status, said) = rig.post("A", "restart", body.clone()).await;
        assert!(status.is_client_error(), "{body}: {said}");
        assert!(error_of(&said).contains(why), "{body}: {said}");
    }
    assert_eq!(rig.row("A").run_id, run);
    assert_eq!(rig.ticket("A").stage, TicketStage::Running);
    // The super agent names the machine as it knows it.
    let name = rig.view("A").await["machine_name"].clone();
    let again = json!({
        "action": "restart", "ticket_id": rig.ids["A"], "machine": name, "endpoint_id": endpoint,
    });
    let said = agent_call(&rig.here, &rig.token, "tendly_ticket", again).await;
    assert_eq!(said["isError"], false, "{said}");
    let said = tool_text(&said);
    assert_eq!(said["machine"], json!(rig.machine), "{said}");
    assert!(said["note"].as_str().unwrap().contains("new run"), "{said}");
    rig.until("A", "runs anew", |view| {
        view["remote"]["run_id"] != json!(run) && view["remote"]["session_id"].is_string()
    })
    .await;
    rig.assert_one_run("A");
    assert!(!crate::agent::live(&rig.there.state, rig.worker(run)));
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_sends_a_ticket_out_again_from_review() {
    let mut rig = on_disk().await;
    let run = rig.sent("A", "code", json!({})).await;
    let old = rig.row("A").session_id;
    let first = commit(&rig.worktree(run), "feature.txt", "bad\n");
    rig.ready(run, "Done").await;
    rig.stage("A", "review").await;
    // Only the person takes a ticket out of review.
    let mut again = rig.anew();
    again["action"] = json!("restart");
    again["ticket_id"] = json!(rig.ids["A"]);
    let said = agent_call(&rig.here, &rig.token, "tendly_ticket", again).await;
    assert_eq!(said["isError"], true, "{said}");
    rig.restart_on("A", rig.anew()).await;
    rig.until("A", "runs anew", |view| {
        view["remote"]["run_id"] != json!(run) && view["remote"]["session_id"].is_string()
    })
    .await;
    let next = rig.row("A").run_id;
    rig.assert_replaced("A", old, rig.row("A").session_id);
    rig.until_heard(next, "handed it over as ready").await;
    assert_eq!(rig.row("A").base_commit, first);
    // It is judged from where the ticket began.
    assert_eq!(
        rig.ticket("A").review_base.as_deref(),
        Some(&*rig.base.clone())
    );
    rig.still_arrives("A", next).await;
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_cancels_all_of_a_requirement() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    rig.stop_there().await;
    rig.until("A", "cannot reach it", |view| {
        view["remote"]["reachable"] == false
    })
    .await;
    let cancel = json!({ "action": "cancel", "requirement_id": rig.requirement });
    let said = agent_call(&rig.here, &rig.token, "tendly_ticket", cancel).await;
    assert_eq!(said["isError"], false, "{said}");
    let said = tool_text(&said).to_string();
    assert!(said.contains("told to stop as soon as it can be"), "{said}");
    assert_eq!(rig.ticket("A").stage, TicketStage::Cancelled);
    rig.back().await;
    rig.closed("A").await;
    assert!(!crate::agent::live(&rig.there.state, rig.worker(run)));
    rig.end().await;
}

// ---- The other machine does not take it any more.

#[tokio::test]
async fn remote_recovery_holds_a_ticket_up_when_less_is_allowed() {
    let mut rig = Rig::faulty().await;
    rig.sent("A", "code", json!({ "task": STAYS })).await;
    let peer = rig.there.state.peers.list()[0].id;
    let grant = |grant: &str| json!({ "grant": grant });
    let path = format!("/api/peers/{peer}");
    rig.there_does("PUT", &path, grant("view")).await;
    let view = rig
        .until("A", "is held up", |view| view["stall"].is_object())
        .await;
    assert_eq!(view["remote"]["refused"], "not_allowed", "{view}");
    assert!(stall(&view).contains("授权"), "{view}");
    assert_eq!(view["stage"], "running");
    assert_eq!(view["remote"]["can_continue"], false);
    rig.brain_told("does not take this ticket any more").await;
    let pause = crate::remote_dispatch::pause(&rig.row("A"), 0);
    assert!(
        pause >= Duration::from_secs(300),
        "it is not asked all the time"
    );
    // Put right there, it goes on.
    rig.there_does("PUT", &path, grant("spawn")).await;
    let view = rig
        .until("A", "goes on", |view| view["stall"].is_null())
        .await;
    assert_eq!(view["remote"]["refused"], Value::Null, "{view}");
    assert_eq!(rig.runs(), 1);
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_says_when_the_version_there_runs_no_tickets() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    let old = json!({ "peer_api": 1, "version": "0.1.100", "grant": "spawn", "name": "Old" });
    rig.fault("GET /hello", Fault::Refused(200, old));
    rig.fault(&format!("GET /{run}"), Fault::Refused(404, json!({})));
    let view = rig
        .until("A", "is held up", |view| view["stall"].is_object())
        .await;
    assert_eq!(view["remote"]["refused"], "unsupported", "{view}");
    assert!(stall(&view).contains("更新"), "{view}");
    assert_ne!(view["remote"]["status"], "lost", "the run may be there");
    rig.brain_told("0.1.100").await;
    rig.heal();
    rig.until("A", "goes on", |view| view["stall"].is_null())
        .await;
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_stops_when_the_machine_is_unpaired() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    let path = format!("/api/peers/{}", rig.machine);
    let (status, _) = call(rig.here.app(), "DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let view = rig
        .until("A", "is held up", |view| view["stall"].is_object())
        .await;
    assert_eq!(view["remote"]["status"], "lost", "{view}");
    assert!(stall(&view).contains("失联"), "{view}");
    assert_eq!(view["stage"], "running", "neither over nor given away");
    assert_eq!(rig.row("A").run_id, run);
    let (status, said) = rig.post("A", "continue", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{said}");
    // The person takes it back here.
    let said = rig.restart_on("A", rig.home()).await;
    let note = said["restart"]["note"].as_str().unwrap();
    assert!(note.contains("No commit of it was fetched"), "{note}");
    let view = rig
        .until("A", "runs here", |view| {
            view["stage"] == "running" && view["remote"].is_null()
        })
        .await;
    assert_eq!(view["machine"], Value::Null);
    rig.here.state.chats.shutdown().await;
    rig.there.state.chats.shutdown().await;
    stop(rig.server).await;
}

#[tokio::test]
async fn remote_recovery_leaves_a_run_the_machine_does_not_know_to_the_person() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    let refusal = json!({ "code": "not_found", "error": "No such run" });
    for call in ["GET", "POST"] {
        let path = format!("{call} /{run}");
        rig.fault(&path, Fault::Refused(404, refusal.clone()));
    }
    rig.fault(&format!("POST /{run}/cancel"), Fault::Refused(404, refusal));
    let view = rig
        .until("A", "is held up", |view| view["stall"].is_object())
        .await;
    assert_eq!(view["remote"]["status"], "lost", "{view}");
    assert!(stall(&view).contains("不会自动重派"), "{view}");
    rig.steps().await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Running);
    assert_eq!(rig.all_runs("A").len(), 1);
    // As a new run it goes to the same machine again.
    rig.restart_on("A", rig.anew()).await;
    rig.until("A", "runs anew", |view| {
        view["remote"]["run_id"] != json!(run) && view["remote"]["session_id"].is_string()
    })
    .await;
    rig.assert_one_run("A");
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_says_what_a_cancelled_run_left_there() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    fs::write(rig.worktree(run).join("draft.txt"), "mine\n").unwrap();
    rig.cancel("A").await;
    let view = rig.closed("A").await;
    assert_eq!(view["stage"], "cancelled", "nothing failed: {view}");
    assert!(said_of(&view).contains("draft.txt"), "{view}");
    assert!(view["remote"]["kept"].is_object(), "{view}");
    assert!(rig.worktree(run).join("draft.txt").exists());
    rig.end().await;
}

// ---- The worker there stops.

#[tokio::test]
async fn remote_recovery_names_the_endpoint_that_has_no_quota() {
    let mut rig = Rig::new().await;
    let run = rig
        .sent("A", "conclusion", json!({ "task": "SIMULATE_QUOTA" }))
        .await;
    let view = rig
        .until("A", "is held up", |view| view["stall"].is_object())
        .await;
    let name = view["machine_name"].as_str().unwrap();
    assert_eq!(view["stall"]["kind"], "quota", "{view}");
    for part in [name, "codex fixture", "额度"] {
        assert!(stall(&view).contains(part), "{part}: {view}");
    }
    assert_eq!(view["last_report"]["state"], "blocked");
    // The endpoint of the same name here is not held for it.
    assert!(crate::stall::held(rig.here.endpoint("codex")).is_none());
    rig.brain_told("codex fixture").await;
    assert_eq!(rig.row("A").run_id, run);
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_names_the_endpoint_a_worker_reports_as_failed() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "conclusion", json!({ "task": STAYS })).await;
    rig.report(
        run,
        json!({ "state": "blocked", "summary": "Signed out", "endpoint_failure": "auth" }),
    )
    .await;
    let view = rig
        .until("A", "hears of it", |view| {
            view["last_report"]["state"] == "blocked"
        })
        .await;
    let name = view["machine_name"].as_str().unwrap();
    let said = view["last_report"]["summary"].as_str().unwrap();
    for part in [name, "codex fixture", "Signed out"] {
        assert!(said.contains(part), "{part}: {said}");
    }
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_does_not_take_a_failed_turn_for_the_end() {
    let mut rig = Rig::new().await;
    rig.sent("A", "conclusion", json!({ "task": "SIMULATE_FAIL" }))
        .await;
    let view = rig
        .until("A", "is held up", |view| view["stall"].is_object())
        .await;
    assert_eq!(view["stage"], "running");
    assert_eq!(view["stall"]["kind"], "failed", "{view}");
    assert!(stall(&view).contains("The model crashed"), "{view}");
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_reminds_a_silent_worker_once_and_takes_its_reply_when_told_to() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({})).await;
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    let view = rig
        .until("A", "is held up", |view| view["stall"].is_object())
        .await;
    assert_eq!(view["stall"]["kind"], "unreported", "{view}");
    assert_eq!(rig.heard(run, crate::agent_roles::REMINDER), 1);
    rig.steps().await;
    assert_eq!(rig.heard(run, crate::agent_roles::REMINDER), 1);
    assert_eq!(view["last_report"]["state"], "blocked");
    // Its files first, if it left any.
    let draft = rig.worktree(run).join("draft.txt");
    fs::write(&draft, "mine\n").unwrap();
    let adopt = json!({ "action": "adopt_report", "ticket_id": rig.ids["A"] });
    rig.until("A", "sees the file", |view| {
        view["remote"]["uncommitted"] == 1
    })
    .await;
    let said = agent_call(&rig.here, &rig.token, "tendly_ticket", adopt.clone()).await;
    assert_eq!(said["isError"], true, "{said}");
    fs::remove_file(draft).unwrap();
    rig.until("A", "sees it gone", |view| {
        view["remote"]["uncommitted"] == 0
    })
    .await;
    let said = agent_call(&rig.here, &rig.token, "tendly_ticket", adopt).await;
    assert_eq!(said["isError"], false, "{said}");
    assert_eq!(rig.ticket("A").stage, TicketStage::Review);
    assert_eq!(rig.branch("A"), head);
    rig.accept("A").await;
    rig.closed("A").await;
    rig.end().await;
}

// ---- Which commit counts.

/// As a ticket is whose review goes on after the person accepted it.
fn reviewed(mut ticket: tendly_domain::Ticket) -> tendly_domain::Ticket {
    let review = json!([{
        "id": Uuid::new_v4(), "label": "Peer review", "kind": "review", "met": false,
        "status": "running",
    }]);
    ticket.acceptance = serde_json::from_value(review).unwrap();
    ticket
}

#[tokio::test]
async fn remote_recovery_names_the_commit_that_will_be_taken() {
    let mut rig = Rig::new().await;
    let (run, place, first, second) = second_round_held_up(&mut rig).await;
    // The second is here and in no report yet; its worker rewrites it.
    let worktree = rig.worktree(run);
    git(&worktree, &["reset", "-q", "--hard", &first]);
    let other = commit(&worktree, "more.txt", "rewritten\n");
    assert_ne!(other, second);
    rig.ready(run, "Rewritten").await;
    rig.until_heard(run, "Your ready report was not accepted")
        .await;
    rig.steps().await;
    // Both reports that wait for it are answered alike.
    let told = rig.heard(run, "build on commit");
    assert_eq!(rig.heard(run, &format!("build on commit {second}")), told);
    // Doing as told is enough.
    let branch = rig.row("A").branch;
    git(&place, &["checkout", "-q", &branch]);
    git(&worktree, &["reset", "-q", "--hard", &second]);
    let third = commit(&worktree, "more.txt", "as told\n");
    rig.ready(run, "As told").await;
    rig.until("A", "has it", |view| {
        view["delivery_report"]["summary"] == "As told"
    })
    .await;
    assert_eq!(rig.branch("A"), third);
    assert_eq!(rig.heard(run, "build on commit"), told, "once is enough");
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_judges_the_reported_commit_wherever_its_worktree_is() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Done").await;
    rig.stage("A", "review").await;
    let place = PathBuf::from(rig.here_worktree("A"));
    git(&place, &["checkout", "-q", "-b", "elsewhere", &rig.base]);
    commit(&place, "other.txt", "not the ticket's\n");
    let ticket = reviewed(rig.ticket("A"));
    let delivered = crate::verifier::head_to_deliver(&rig.here.state, &ticket).await;
    assert_eq!(delivered.as_deref(), Some(&*head));
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_judges_the_branch_of_a_ticket_here_as_well() {
    let mut rig = Rig::new().await;
    let mut input = ticket(&rig.here, "A", &[], "code");
    input["task"] = json!(STAYS);
    rig.approve(vec![input]).await;
    let view = rig
        .until("A", "runs here", |view| {
            view["stage"] == "running" && view["checkout_path"].is_string()
        })
        .await;
    let place = PathBuf::from(view["checkout_path"].as_str().unwrap());
    let head = commit(&place, "feature.txt", "good\n");
    let ticket = reviewed(rig.ticket("A"));
    let state = rig.here.state.clone();
    let delivered = crate::verifier::head_to_deliver(&state, &ticket).await;
    assert_eq!(delivered.as_deref(), Some(&*head));
    git(&place, &["checkout", "-q", "-b", "elsewhere", &rig.base]);
    commit(&place, "other.txt", "not the ticket's\n");
    let delivered = crate::verifier::head_to_deliver(&state, &ticket).await;
    assert_eq!(delivered.as_deref(), Some(&*head));
    rig.here.state.chats.shutdown().await;
    stop(rig.server).await;
}
