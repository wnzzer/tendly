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

    async fn unpair(&self) {
        let path = format!("/api/peers/{}", self.machine);
        let (status, _) = call(self.here.app(), "DELETE", &path, Value::Null).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    /// How many things the sidebar says wait for the person.
    async fn waiting(&self) -> i64 {
        let (status, all) = call(
            self.here.app(),
            "GET",
            "/api/orchestrator/brains",
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{all}");
        all["brains"][0]["waiting"].as_i64().unwrap()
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
    assert_eq!(rig.waiting().await, 0);
    rig.interrupt(run).await;
    let view = rig.interrupted("A").await;
    assert_eq!(view["stage"], "running");
    assert_eq!(view["remote"]["head_there"], json!(half), "{view}");
    assert_eq!(rig.waiting().await, 1);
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
    assert_eq!(rig.waiting().await, 0, "the person has decided");
    // Asked for twice it is one message.
    let again = rig.go_on("A", json!({})).await;
    rig.until_heard(run, "Your work on this ticket was interrupted")
        .await;
    assert_eq!(again["run_id"], json!(run));
    assert_eq!(
        rig.heard(run, "Your work on this ticket was interrupted"),
        1
    );
    // What was noted of the interruption is no longer where it stands.
    let view = rig
        .until("A", "goes on", |view| view["stall"].is_null())
        .await;
    assert_eq!(view["last_report"], Value::Null, "{view}");
    assert_eq!(rig.waiting().await, 0);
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
    assert_eq!(rig.waiting().await, 1);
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

/// A run whose machine is away for good, for all this one knows. Its worker
/// commits something that is not here.
async fn away_with_work(rig: &mut Rig) -> (Uuid, String) {
    let run = rig.sent("A", "code", json!({ "task": STAYS })).await;
    rig.stop_there().await;
    rig.until("A", "cannot reach it", |view| {
        view["remote"]["reachable"] == false
    })
    .await;
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    (run, head)
}

impl Rig {
    /// What was not here yet when its branch went is on a branch of its own.
    async fn late_arrives(&mut self, run: Uuid, head: &str) {
        self.back().await;
        self.until("A", "ends the old run", |_| {
            let runs = self.all_runs("A");
            let row = runs.iter().find(|row| row.run_id == run).unwrap();
            row.state == RemoteDispatchState::Closed
        })
        .await;
        let repo = self.here.path.join("repo");
        let late = format!("refs/heads/tendly/late-{run}");
        assert_eq!(git(&repo, &["rev-parse", &late]), head);
    }
}

#[tokio::test]
async fn remote_recovery_lets_go_of_a_cancelled_tickets_worktree_while_the_machine_is_away() {
    for way in ["merge", "close", "remove"] {
        let mut rig = Rig::new().await;
        let (run, head) = away_with_work(&mut rig).await;
        let (session, branch) = (rig.stand_in("A").id, rig.row("A").branch);
        let place = rig.here_worktree("A");
        let confirm = rig.confirm("A").await;
        let task = format!("/api/sessions/{session}/task/{way}");
        let put_away = async |rig: &Rig| match way {
            "merge" => call(rig.here.app(), "POST", &task, json!({ "confirm": confirm })).await,
            "close" => {
                let body = json!({ "discard": true, "confirm": confirm });
                call(rig.here.app(), "POST", &task, body).await
            }
            _ => {
                let body = json!({ "path": place, "confirm": confirm });
                rig.git_call("A", "POST", "worktrees/remove", body).await
            }
        };
        let (status, said) = put_away(&rig).await;
        assert_eq!(status, StatusCode::CONFLICT, "{way}: {said}");
        assert!(error_of(&said).contains("unpair that machine"), "{said}");
        rig.cancel("A").await;
        // What cleans up by itself still leaves it alone.
        let state = &rig.here.state;
        assert!(
            crate::remote_dispatch::keeps(state, &place)
                .await
                .is_ok_and(|kept| kept)
        );
        let (status, said) = put_away(&rig).await;
        assert_eq!(status, StatusCode::OK, "{way}: {said}");
        assert!(!PathBuf::from(&place).exists());
        if way == "remove" {
            let body = json!({ "branch": branch, "force": true });
            let (status, said) = rig.git_call("A", "POST", "branches/delete", body).await;
            assert_eq!(status, StatusCode::OK, "{said}");
        }
        rig.late_arrives(run, &head).await;
        rig.end().await;
    }
}

#[tokio::test]
async fn remote_recovery_lets_go_of_the_worktree_once_another_worker_has_taken_over() {
    let mut rig = on_disk().await;
    let (run, head) = away_with_work(&mut rig).await;
    let (old, branch) = (rig.stand_in("A").id, rig.row("A").branch);
    let place = rig.here_worktree("A");
    // Sent out anew it still waits: its next worker starts from that worktree.
    rig.pause(true).await;
    rig.restart_on("A", rig.anew()).await;
    rig.assert_waits("A", old);
    let body = json!({ "from": branch, "to": "mine" });
    let (status, _) = rig
        .git_call("A", "POST", "branches/rename", body.clone())
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    rig.pause(false).await;
    rig.restart_on("A", rig.home()).await;
    rig.stage("A", "running").await;
    let new = rig.ticket("A").session_id.unwrap();
    assert_ne!(new, old);
    // From here on its own worker is all that holds it.
    rig.here.state.chats.stop(new).await.unwrap();
    let (status, said) = rig.git_call("A", "POST", "branches/rename", body).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    let body = json!({ "path": place, "confirm": rig.confirm("A").await });
    let (status, said) = rig.git_call("A", "POST", "worktrees/remove", body).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    rig.late_arrives(run, &head).await;
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_lets_go_of_a_delivered_tickets_worktree_once_unpaired() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({})).await;
    rig.still_arrives("A", run).await;
    rig.stop_there().await;
    rig.accept("A").await;
    let path = format!("/api/sessions/{}/task/merge", rig.stand_in("A").id);
    let body = json!({ "confirm": rig.confirm("A").await });
    let (status, said) = call(rig.here.app(), "POST", &path, body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{said}");
    assert!(error_of(&said).contains("unpair that machine"), "{said}");
    rig.unpair().await;
    rig.closed("A").await;
    let (status, said) = call(rig.here.app(), "POST", &path, body).await;
    assert_eq!(status, StatusCode::OK, "{said}");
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
    assert_eq!(rig.waiting().await, 1);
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
    assert_eq!(rig.waiting().await, 0);
    assert_eq!(rig.runs(), 1);
    rig.end().await;
}

/// The page lists them to send a ticket out anew: the lesser grant is enough.
#[tokio::test]
async fn remote_recovery_lists_the_endpoints_of_a_machine_for_the_person() {
    let mut rig = Rig::new().await;
    let path = format!("/api/peers/{}/endpoints", rig.machine);
    let ask = async |rig: &Rig| call(rig.here.app(), "GET", &path, Value::Null).await;
    let (status, said) = ask(&rig).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(said["problem"], Value::Null);
    let endpoints = said["endpoints"].as_array().unwrap();
    let id = json!(rig.there.endpoint("codex"));
    let found = endpoints.iter().find(|endpoint| endpoint["id"] == id);
    let found = found.unwrap().as_object().unwrap();
    assert_eq!(found["provider"], "codex");
    let named: Vec<_> = found.keys().map(String::as_str).collect();
    assert_eq!(
        named,
        [
            "id",
            "name",
            "provider",
            "model",
            "usable",
            "reason",
            "catalog_error"
        ]
    );

    // Away it is no error: the ticket's own endpoint can still be kept.
    let server = std::mem::replace(&mut rig.server, tokio::spawn(async {}));
    stop(server).await;
    let (status, said) = ask(&rig).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(said["endpoints"], json!([]));
    assert!(said["problem"].is_string(), "{said}");
    rig.back().await;
    rig.end().await;
}

/// One whose key and address do not go together there runs all the same, on the
/// model it has; what it cannot list its models for is said on both ways.
#[tokio::test]
async fn remote_recovery_tells_why_an_endpoint_there_lists_no_models() {
    let mut rig = Rig::new().await;
    let id = rig.there.endpoint("codex");
    let mut profile = rig
        .there
        .state
        .store
        .get_endpoint_profile(id)
        .unwrap()
        .unwrap();
    profile.endpoint_url = Some("http://saved.invalid".into());
    profile.environment = serde_json::from_value(json!({
        "OPENAI_BASE_URL": {"kind": "literal", "value": "http://other.invalid"},
        "OPENAI_API_KEY": {"kind": "secret_ref", "reference": "env:TENDLY_SECRET_THERE"},
    }))
    .unwrap();
    crate::secrets::store(
        &rig.there.state.state_dir,
        "TENDLY_SECRET_THERE",
        "fixture-key",
    )
    .unwrap();
    rig.there
        .state
        .store
        .update_endpoint_profile(&profile)
        .unwrap();

    let path = format!("/api/peers/{}/endpoints", rig.machine);
    let (status, said) = call(rig.here.app(), "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    let endpoints = said["endpoints"].as_array().unwrap();
    let found = endpoints
        .iter()
        .find(|found| found["id"] == json!(id))
        .unwrap();
    assert_eq!(found["usable"], true, "{found}");
    assert_eq!(found["reason"], Value::Null, "{found}");
    let why = found["catalog_error"].as_str().unwrap();
    assert!(
        why.contains("OPENAI_BASE_URL") && why.contains("wrong address"),
        "{why}"
    );

    let named = rig.remote("A", "conclusion", json!({ "model": "fixture-model" }));
    let arguments = json!({ "action": "plan", "title": "Work", "tickets": [named] });
    let said = agent_call(&rig.here, &rig.token, "tendly_ticket", arguments).await;
    assert_eq!(said["isError"], true, "{said}");
    let text = said["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("is unavailable on") && text.contains(why),
        "{text}"
    );
    // On its own model it is sent out and runs.
    rig.sent("B", "conclusion", json!({ "task": STAYS })).await;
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
    let half = json!({ "state": "progress", "summary": "Half way" });
    rig.report(run, half).await;
    rig.until("A", "hears of it", |view| {
        view["last_report"]["summary"] == "Half way"
    })
    .await;
    rig.unpair().await;
    let view = rig
        .until("A", "is held up", |view| view["stall"].is_object())
        .await;
    // What Tendly notes of it, with the reason in English, does not cover what the worker said.
    assert_eq!(view["last_report"]["summary"], "Half way", "{view}");
    rig.brain_told("send it out again").await;
    assert_eq!(view["remote"]["status"], "lost", "{view}");
    assert!(stall(&view).contains("失联"), "{view}");
    assert_eq!(view["stage"], "running", "neither over nor given away");
    assert_eq!(rig.waiting().await, 1);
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
async fn remote_recovery_sends_out_anew_from_review_once_contact_is_lost() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({})).await;
    commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Done").await;
    rig.stage("A", "review").await;
    rig.unpair().await;
    let view = rig
        .until("A", "is lost", |view| view["remote"]["status"] == "lost")
        .await;
    assert_eq!(view["stage"], "review", "it may still be accepted");
    assert_eq!(view["last_report"]["summary"], "Done");
    assert_eq!(rig.waiting().await, 1, "to be accepted, and only once");
    rig.restart_on("A", rig.home()).await;
    rig.until("A", "runs here", |view| {
        view["stage"] == "running" && view["remote"].is_null()
    })
    .await;
    rig.here.state.chats.shutdown().await;
    rig.there.state.chats.shutdown().await;
    stop(rig.server).await;
}

#[tokio::test]
async fn remote_recovery_goes_on_with_a_rework_that_was_interrupted_in_review() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({})).await;
    commit(&rig.worktree(run), "feature.txt", "bad\n");
    rig.ready(run, "Done").await;
    rig.stage("A", "review").await;
    rig.message("A", &format!("Mend it. {STAYS}")).await;
    rig.until("A", "is at work", |view| {
        view["remote"]["status"] == "running"
    })
    .await;
    // Nobody takes it from a worker that is at work.
    let (status, said) = rig.post("A", "restart", rig.anew()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{said}");
    rig.interrupt(run).await;
    let view = rig
        .until("A", "is interrupted", |view| {
            view["remote"]["status"] == "interrupted"
        })
        .await;
    assert_eq!(view["stage"], "review");
    assert_eq!(view["remote"]["can_continue"], true, "{view}");
    rig.go_on("A", json!({})).await;
    rig.until_heard(run, "Your work on this ticket was interrupted")
        .await;
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Mended").await;
    rig.until("A", "is handed over again", |view| {
        view["delivery_report"]["summary"] == "Mended"
    })
    .await;
    assert_eq!(rig.branch("A"), head);
    rig.end().await;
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
    assert_eq!(view["last_report"], Value::Null, "its worker said nothing");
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
    assert_eq!(view["last_report"], Value::Null, "its worker said nothing");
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

// ---- What the machine said, and what it was sent, before anything goes on.

impl Rig {
    /// Have calls about how a run stands answered with what was said last,
    /// changed like this.
    fn says(&self, run: Uuid, changes: Value) {
        let mut view = self.row("A").view;
        for (key, value) in changes.as_object().unwrap() {
            view[key] = value.clone();
        }
        self.fault(&format!("GET /{run}"), Fault::Refused(200, view));
    }

    /// Ask about every run once, on the side.
    fn asking(&self) -> tokio::task::JoinHandle<()> {
        let state = self.here.state.clone();
        tokio::spawn(async move { Box::pin(crate::remote_dispatch::poll_all(&state)).await })
    }

    /// What became of a message in the ledger.
    fn message_became(&self, sent: &Value) -> Value {
        let id = sent["message_id"].as_str().unwrap().parse().unwrap();
        let message = tendly_domain::Ref::uuid(tendly_domain::RefKind::Message, id);
        let status = self.here.state.store.message_status(&message).unwrap();
        status.unwrap()["delivery"].clone()
    }

    /// A message its worker got, while the answer to that was lost each time.
    async fn sent_unheard(&self, run: Uuid, text: &str) -> Value {
        self.fault("POST /messages", Fault::AnswerLost);
        let sent = self.message("A", text).await;
        self.until_heard(run, text).await;
        let kept = &self.sent_messages(run)[0];
        assert_eq!(kept.delivery, DispatchDelivery::Waiting);
        assert!(kept.sent > 0);
        assert_eq!(self.message_became(&sent), "parked");
        sent
    }

    /// Another machine that has the repository, and what `here` calls it.
    async fn another(&self) -> (Fixture, tokio::task::JoinHandle<()>, Uuid) {
        let (other, address, server) = proving().await;
        let theirs = other.path.join("repo");
        let mine = self.here.path.join("repo");
        git(&theirs, &["fetch", "-q", mine.to_str().unwrap(), "main"]);
        git(&theirs, &["checkout", "-q", "-B", "main", "FETCH_HEAD"]);
        let store = &other.state.store;
        store
            .create_workspace("shared", theirs.to_str().unwrap())
            .unwrap();
        let (id, _) = paired(&self.here, &other, address, peers::Grant::Spawn).await;
        (other, server, id.parse().unwrap())
    }

    /// End with a worker of the ticket on this machine.
    async fn end_here(self) {
        self.here.state.chats.shutdown().await;
        self.there.state.chats.shutdown().await;
        stop(self.server).await;
    }
}

/// `answer` is what became of the first try, `named` whether the run says which
/// message it cannot tell of.
async fn sends_nothing_that_is_uncertain(answer: Fault, named: bool) {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    rig.fault("POST /messages", answer);
    let sent = rig.message("A", "Use the other library").await;
    rig.until("A", "has it sent", |_| {
        rig.sent_messages(run)
            .first()
            .is_some_and(|each| each.sent > 0)
    })
    .await;
    assert!(rig.sent_messages(run)[0].delivery.open());
    let listed = json!([{ "message_id": sent["message_id"], "error": "Nobody knows" }]);
    let listed = if named { listed } else { Value::Null };
    rig.says(
        run,
        json!({ "status": "delivery_uncertain", "uncertain_messages": listed }),
    );
    let asked = rig.asked("/messages");
    rig.steps().await;
    assert_eq!(rig.asked("/messages"), asked, "it is not sent once more");
    let view = rig.view("A").await;
    let lost = &view["remote"]["messages"]["uncertain"][0];
    assert_eq!(lost["message_id"], sent["message_id"], "{view}");
    assert_eq!(lost["text"], "Use the other library");
    assert!(stall(&view).contains("Use the other library"), "{view}");
    assert_eq!(rig.message_became(&sent), "uncertain");
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_takes_the_runs_word_for_a_message_it_took() {
    let taken = Fault::Refused(200, json!({ "delivery": "queued" }));
    sends_nothing_that_is_uncertain(taken, true).await;
}

#[tokio::test]
async fn remote_recovery_takes_the_runs_word_for_a_message_without_an_answer() {
    sends_nothing_that_is_uncertain(Fault::AnswerLost, true).await;
}

#[tokio::test]
async fn remote_recovery_sends_nothing_again_when_the_run_names_no_message() {
    sends_nothing_that_is_uncertain(Fault::AnswerLost, false).await;
}

const NOT_GIVEN: &str = "the worker after it is not given it";

#[tokio::test]
async fn remote_recovery_gives_the_next_run_no_message_the_last_may_have() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    let sent = rig.sent_unheard(run, "Only for one of you").await;
    rig.pause(true).await;
    rig.restart_on("A", rig.anew()).await;
    rig.heal();
    rig.pause(false).await;
    let next = rig.running("A").await;
    assert_ne!(next, run);
    rig.brain_told(NOT_GIVEN).await;
    rig.steps().await;
    assert_eq!(rig.heard(run, "Only for one of you"), 1);
    assert_eq!(rig.heard(next, "Only for one of you"), 0);
    assert!(rig.sent_messages(next).is_empty());
    assert_eq!(rig.message_became(&sent), "uncertain");
    assert_eq!(rig.brain_heard(NOT_GIVEN), 1);
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_gives_the_worker_here_no_message_the_last_may_have() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    let old = rig.row("A").session_id;
    let sent = rig.sent_unheard(run, "Only for one of you").await;
    rig.restart_on("A", rig.home()).await;
    rig.heal();
    rig.until("A", "runs here", |view| {
        view["stage"] == "running" && view["session_id"] != json!(old)
    })
    .await;
    rig.brain_told(NOT_GIVEN).await;
    rig.steps().await;
    let new = rig.ticket("A").session_id.unwrap();
    assert!(!said_to(&rig.here, new, "Only for one of you"));
    assert_eq!(rig.message_became(&sent), "uncertain");
    rig.end_here().await;
}

#[tokio::test]
async fn remote_recovery_hands_on_a_message_that_was_never_sent() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    rig.stop_there().await;
    rig.message("A", "For whoever is next").await;
    rig.steps().await;
    assert_eq!(rig.sent_messages(run)[0].sent, 0);
    rig.restart_on("A", rig.anew()).await;
    rig.steps().await;
    rig.back().await;
    let next = rig.running("A").await;
    assert_ne!(next, run);
    rig.until_heard(next, "For whoever is next").await;
    rig.steps().await;
    assert_eq!(rig.heard(next, "For whoever is next"), 1);
    assert_eq!(rig.heard(run, "For whoever is next"), 0);
    assert_eq!(rig.brain_heard(NOT_GIVEN), 0);
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_keeps_the_new_run_when_an_older_try_comes_back() {
    let mut rig = Rig::faulty().await;
    let (other, other_server, second) = rig.another().await;
    let run = rig.sent("A", "conclusion", json!({ "task": STAYS })).await;
    // Sent out again to the same machine, which takes long to say what it has.
    let gate = rig.hold("POST /prepare");
    let asked = rig.asked("/prepare");
    rig.restart_on("A", rig.anew()).await;
    let state = rig.here.state.clone();
    let passing = tokio::spawn(async move { Box::pin(crate::scheduler::pass(&state)).await });
    rig.until_asked("/prepare", asked).await;
    // Meanwhile the person picks the other one, and it runs there.
    let to = json!({ "machine": second, "endpoint_id": other.endpoint("codex") });
    rig.restart_on("A", to).await;
    rig.until("A", "runs on the other", |view| {
        view["remote"]["machine_id"] == json!(second) && view["remote"]["session_id"].is_string()
    })
    .await;
    let row = rig.row("A");
    let sessions = || {
        let sessions = rig.here.state.store.list_sessions(None).unwrap();
        let mut ids: Vec<_> = sessions.iter().map(|session| session.id).collect();
        ids.sort();
        ids
    };
    let before = sessions();
    gate.add_permits(100);
    passing.await.unwrap();
    rig.steps().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    rig.steps().await;
    assert_eq!(rig.row("A").run_id, row.run_id, "nothing was put after it");
    assert_eq!(rig.all_runs("A").len(), 2);
    assert_eq!(sessions(), before, "no stand-in is left over");

    // Nor does one end it that was written down and never taken.
    let stray = RemoteDispatch {
        run_id: Uuid::new_v4(),
        session_id: rig.all_runs("A")[0].session_id,
        state: RemoteDispatchState::Placing,
        created_at: chrono::Utc::now(),
        ..row.clone()
    };
    rig.here.state.store.save_remote_dispatch(&stray).unwrap();
    let mut elsewhere = stray.clone();
    elsewhere.run_id = Uuid::new_v4();
    elsewhere.session_id = Uuid::new_v4();
    let ticket = rig.ticket("A");
    assert!(!crate::remote_dispatch::superseded(&elsewhere, &ticket));
    let workspace = ticket.workspace_id;
    let made = rig
        .here
        .state
        .store
        .create_session(workspace, tendly_domain::ProviderKind::Codex, "Stand-in")
        .unwrap();
    elsewhere.session_id = made.id;
    rig.here
        .state
        .store
        .save_remote_dispatch(&elsewhere)
        .unwrap();
    rig.steps().await;
    let store = &rig.here.state.store;
    let now = store.remote_dispatch(row.run_id).unwrap().unwrap();
    assert_eq!(now.state, RemoteDispatchState::Running);
    let ticket = rig.ticket("A");
    assert_eq!(ticket.stage, TicketStage::Running);
    assert_eq!(ticket.session_id, Some(row.session_id));
    let theirs = other.state.store.remote_run(row.run_id).unwrap().unwrap();
    assert!(crate::agent::live(&other.state, theirs.session_id.unwrap()));
    assert!(!crate::agent::live(&rig.there.state, rig.worker(run)));
    other.state.chats.shutdown().await;
    stop(other_server).await;
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_asks_nothing_of_a_ticket_cancelled_while_its_reports_come() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({ "task": STAYS })).await;
    let gate = rig.hold("GET /reports");
    let ask = json!({
        "state": "waiting", "summary": "Which one?", "question": "A or B?", "options": ["A", "B"],
    });
    rig.report(run, ask).await;
    let stuck = json!({ "state": "blocked", "summary": "Stuck" });
    rig.report(run, stuck).await;
    let asked = rig.asked("/reports");
    let polling = rig.asking();
    rig.until_asked("/reports", asked).await;
    rig.cancel("A").await;
    gate.add_permits(100);
    polling.await.unwrap();
    rig.closed("A").await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Cancelled);
    let reports = rig.reports("A");
    assert_eq!(reports.len(), 2, "{reports:?}");
    for report in &reports {
        assert_eq!(report.state, ReportState::Progress, "{report:?}");
        assert_eq!(report.question, None);
    }
    // What it wanted to know is kept as what it said.
    let said = reports.iter().find(|each| each.summary == "Which one?");
    let detail = said.unwrap().detail.as_deref().unwrap();
    assert!(detail.contains("after the ticket was over"), "{detail}");
    assert!(detail.contains("A or B?"), "{detail}");
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_goes_on_with_nothing_cancelled_while_the_run_is_asked() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({ "task": STAYS })).await;
    rig.interrupt(run).await;
    rig.interrupted("A").await;
    let end = format!("/{run}");
    let gate = rig.hold(&format!("GET {end}"));
    rig.go_on("A", json!({ "message": "Go on then" })).await;
    let asked = rig.asked(&end);
    let polling = rig.asking();
    rig.until_asked(&end, asked).await;
    rig.cancel("A").await;
    gate.add_permits(100);
    polling.await.unwrap();
    rig.closed("A").await;
    assert_eq!(rig.asked("/messages"), 0);
    assert_eq!(rig.heard(run, "Go on then"), 0);
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_goes_on_once_for_one_interruption() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({ "task": STAYS })).await;
    rig.interrupt(run).await;
    rig.interrupted("A").await;
    let go = json!({ "message": "SIMULATE_STALL go on" });
    rig.go_on("A", go.clone()).await;
    let end = format!("/{run}");
    let asked = rig.asked(&end);
    Box::pin(crate::remote_dispatch::poll_all(&rig.here.state)).await;
    // It has the message, and was not asked how it stands since.
    assert_eq!(rig.asked(&end), asked + 1);
    assert_eq!(rig.asked("/messages"), 1);
    assert!(!rig.sent_messages(run)[0].resume);
    let (status, said) = rig.post("A", "continue", go).await;
    assert_eq!(status, StatusCode::CONFLICT, "{said}");
    assert!(error_of(&said).contains("not interrupted"), "{said}");
    assert_eq!(rig.sent_messages(run).len(), 1);
    rig.steps().await;
    assert_eq!(rig.heard(run, "SIMULATE_STALL go on"), 1);
    // The next one is another matter.
    rig.interrupt(run).await;
    rig.interrupted("A").await;
    rig.go_on("A", json!({ "message": "And again" })).await;
    rig.until_heard(run, "And again").await;
    rig.end().await;
}

/// Bring a running and an interrupted ticket back while this machine is full.
async fn waits_for_a_place_here(full: impl AsyncFnOnce(&Rig)) {
    let mut rig = on_disk().await;
    let mut busy = ticket(&rig.here, "BUSY", &[], "conclusion");
    busy["task"] = json!(STAYS);
    let input = |key| rig.remote(key, "conclusion", json!({ "task": STAYS }));
    let tickets = vec![busy, input("A"), input("B")];
    rig.approve(tickets).await;
    rig.running("A").await;
    let interrupted = rig.running("B").await;
    rig.until("BUSY", "runs here", |view| {
        view["stage"] == "running" && view["session_id"].is_string()
    })
    .await;
    full(&rig).await;
    let old = [rig.row("A").session_id, rig.row("B").session_id];
    rig.restart_on("A", rig.home()).await;
    rig.assert_waits("A", old[0]);
    rig.interrupt(interrupted).await;
    rig.interrupted("B").await;
    rig.restart_on("B", rig.home()).await;
    rig.assert_waits("B", old[1]);
    rig.steps().await;
    rig.assert_waits("A", old[0]);
    rig.assert_waits("B", old[1]);
    let working = |rig: &Rig| {
        let store = &rig.here.state.store;
        let sessions = store.list_sessions(None).unwrap();
        let mut live = sessions.iter().map(|session| session.id);
        live.by_ref()
            .filter(|id| *id != rig.brain && crate::agent::live(&rig.here.state, *id))
            .count()
    };
    assert_eq!(working(&rig), 1);

    // One place is free, and one of them takes it.
    rig.cancel("BUSY").await;
    let started = std::time::Instant::now();
    let here = |rig: &Rig| {
        let running = |key: &&str| rig.ticket(key).stage == TicketStage::Running;
        ["A", "B"].iter().filter(|key| running(key)).count()
    };
    while here(&rig) == 0 {
        rig.step().await;
        assert!(started.elapsed() < Duration::from_secs(20));
    }
    rig.steps().await;
    assert_eq!(here(&rig), 1);
    assert_eq!(working(&rig), 1);
    rig.end_here().await;
}

#[tokio::test]
async fn remote_recovery_waits_for_a_free_place_on_this_machine() {
    waits_for_a_place_here(async |rig: &Rig| {
        limit(&rig.here, |settings| settings.slots = 1).await;
    })
    .await;
}

#[tokio::test]
async fn remote_recovery_waits_for_a_free_place_on_the_endpoint_here() {
    waits_for_a_place_here(async |rig: &Rig| {
        let endpoint = rig.here.endpoint("codex");
        limit(&rig.here, |settings| {
            settings.per_endpoint.insert(endpoint, 1);
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn remote_recovery_says_of_every_ticket_that_its_machine_is_away() {
    let mut rig = on_disk().await;
    let input = |key| rig.remote(key, "conclusion", json!({ "task": STAYS }));
    let tickets = vec![input("A"), input("B")];
    rig.approve(tickets).await;
    rig.running("A").await;
    rig.running("B").await;
    rig.stop_there().await;
    // Started again, this machine asks about both at once.
    rig.restart(DATABASE).await;
    let path = format!("/api/sessions/{}/start", rig.brain);
    let (status, said) = call(rig.here.app(), "POST", &path, json!({})).await;
    assert!(status.is_success(), "{said}");
    for key in ["A", "B"] {
        assert_eq!(rig.view(key).await["remote"]["reachable"], true);
        rig.silent_for(key, 31);
    }
    let away = crate::remote_dispatch::ask_when_due(&rig.here.state, rig.machine).await;
    assert_eq!(away, 1, "it is asked once");
    for key in ["A", "B"] {
        let view = rig.view(key).await;
        assert_eq!(view["remote"]["reachable"], false, "{view}");
        assert_eq!(view["remote"]["long_away"], true, "{view}");
        assert!(said_of(&view).contains("cannot be reached"), "{view}");
        assert!(rig.row(key).told.is_some(), "the person is reminded");
    }
    const REMINDER: &str = "It is not given to another machine by itself";
    rig.brain_told(REMINDER).await;
    rig.steps().await;
    assert_eq!(rig.brain_heard(REMINDER), 2);
    rig.back().await;
    for key in ["A", "B"] {
        rig.until(key, "is there again", |view| {
            view["remote"]["reachable"] == true
        })
        .await;
    }
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_lets_the_super_agent_find_and_send_a_lost_message() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "code", json!({})).await;
    let worktree = rig.worktree(run);
    commit(&worktree, "feature.txt", "bad\n");
    rig.ready(run, "First").await;
    rig.stage("A", "review").await;
    // What Tendly itself tells the worker, so that no one here has its id.
    const TOLD: &str = "Your ready report was not accepted";
    let refusal = json!({ "code": "delivery_uncertain", "error": "Nobody knows" });
    rig.fault("POST /messages", Fault::Refused(409, refusal));
    fs::write(worktree.join("feature.txt"), "good\n").unwrap();
    git(&worktree, &["commit", "-qa", "--amend", "-m", "Rewritten"]);
    rig.ready(run, "Second").await;
    rig.until("A", "may have lost it", |view| {
        view["remote"]["messages"]["uncertain"][0].is_object()
    })
    .await;
    rig.heal();
    let sent = rig.sent_messages(run)[0].message_id;

    let ask = async |rig: &Rig, arguments: Value| {
        let said = agent_call(&rig.here, &rig.token, "tendly_ticket", arguments).await;
        assert_eq!(said["isError"], false, "{said}");
        tool_text(&said)
    };
    let id = rig.ids["A"];
    let get = ask(&rig, json!({ "action": "get", "ticket_id": id })).await;
    let list = ask(&rig, json!({ "action": "list" })).await;
    let details = json!({ "action": "get", "ticket_id": id, "fields": ["details"] });
    let details = ask(&rig, details).await;
    for ticket in [
        &get["tickets"][0],
        &list["requirements"][0]["tickets"][0],
        &details["ticket"],
    ] {
        let lost = &ticket["remote"]["messages"];
        assert_eq!(lost["uncertain"][0]["message_id"], json!(sent), "{ticket}");
        let text = lost["uncertain"][0]["text"].as_str().unwrap();
        assert!(text.starts_with(TOLD), "{ticket}");
        assert_eq!(lost["uncertain_count"], 1);
    }

    let found = &get["tickets"][0]["remote"]["messages"]["uncertain"][0]["message_id"];
    let again = json!({ "action": "continue", "ticket_id": id, "resend": found });
    ask(&rig, again).await;
    rig.until_heard(run, TOLD).await;
    rig.steps().await;
    assert_eq!(rig.heard(run, TOLD), 1);
    let get = ask(&rig, json!({ "action": "get", "ticket_id": id })).await;
    let settled = &get["tickets"][0]["remote"];
    assert!(settled["message"].is_string(), "{get}");
    assert_eq!(settled["messages"], Value::Null, "{get}");
    rig.end().await;
}

// ---- Refused for certain, and sent again while that is on its way.

/// A message the last worker certainly did not get, whatever was sent.
async fn hands_on_what_was_refused(refusal: Value, home: bool) {
    const TEXT: &str = "For whoever is next";
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    let old = rig.row("A").session_id;
    rig.fault("POST /messages", Fault::Refused(409, refusal));
    let sent = rig.message("A", TEXT).await;
    Box::pin(crate::remote_dispatch::poll_all(&rig.here.state)).await;
    assert_eq!(rig.asked("/messages"), 1);
    assert_eq!(rig.message_became(&sent), "parked");
    // Before it is tried again.
    let to = if home { rig.home() } else { rig.anew() };
    rig.restart_on("A", to).await;
    rig.heal();
    if home {
        rig.until("A", "runs here", |view| {
            view["stage"] == "running" && view["session_id"] != json!(old)
        })
        .await;
        let new = rig.ticket("A").session_id.unwrap();
        rig.until("A", "has it", |_| said_to(&rig.here, new, TEXT))
            .await;
        rig.steps().await;
        let events = rig.here.state.store.conversation(new).unwrap().events;
        let told = events.iter().filter(|event| {
            let text = event["text"].as_str().unwrap_or_default();
            event["role"] == "user" && text.contains(TEXT)
        });
        assert_eq!(told.count(), 1);
    } else {
        let next = rig.running("A").await;
        assert_ne!(next, run);
        rig.until_heard(next, TEXT).await;
        rig.steps().await;
        assert_eq!(rig.heard(next, TEXT), 1);
    }
    assert_eq!(rig.heard(run, TEXT), 0);
    assert_eq!(rig.message_became(&sent), "delivered");
    assert_eq!(rig.brain_heard(NOT_GIVEN), 0);
    rig.end_here().await;
}

#[tokio::test]
async fn remote_recovery_hands_on_a_message_the_last_worker_did_not_take() {
    let failed = json!({ "code": "delivery_failed", "error": "No client" });
    hands_on_what_was_refused(failed, false).await;
}

#[tokio::test]
async fn remote_recovery_hands_a_message_that_was_not_taken_to_the_worker_here() {
    let failed = json!({ "code": "delivery_failed", "error": "No client" });
    hands_on_what_was_refused(failed, true).await;
}

#[tokio::test]
async fn remote_recovery_hands_on_a_message_there_was_no_place_for() {
    let busy = json!({ "code": "busy", "error": "Full", "reason": "slots" });
    hands_on_what_was_refused(busy, false).await;
}

/// Tendly ends right after it wrote down the refusal, and the ticket is restarted
/// before the other machine is there again.
#[tokio::test]
async fn remote_recovery_hands_on_a_refused_message_after_a_restart_here() {
    const TEXT: &str = "For whoever is next";
    let mut rig = on_disk().await;
    rig.break_calls().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    let old = rig.row("A").session_id;
    // Whatever would be written about the tries after the refusal is lost.
    rusqlite::Connection::open(rig.here.path.join(DATABASE))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER ended BEFORE UPDATE OF sent ON remote_dispatch_messages
             WHEN NEW.sent<OLD.sent AND NEW.failures=OLD.failures
             BEGIN SELECT RAISE(ABORT,'ended'); END",
        )
        .unwrap();
    let refusal = json!({ "code": "delivery_failed", "error": "No client" });
    rig.fault("POST /messages", Fault::Refused(409, refusal));
    let sent = rig.message("A", TEXT).await;
    Box::pin(crate::remote_dispatch::poll_all(&rig.here.state)).await;
    assert_eq!(rig.asked("/messages"), 1);
    rig.stop_there().await;
    rig.restart(DATABASE).await;
    let kept = rig.sent_messages(run).remove(0);
    assert_eq!(kept.delivery, DispatchDelivery::Waiting);
    assert_eq!((kept.failures, kept.sent), (1, 0));

    rig.restart_on("A", rig.home()).await;
    rig.until("A", "runs here", |view| {
        view["stage"] == "running" && view["session_id"] != json!(old)
    })
    .await;
    let new = rig.ticket("A").session_id.unwrap();
    rig.until("A", "has it", |_| said_to(&rig.here, new, TEXT))
        .await;
    rig.heal();
    rig.back().await;
    rig.steps().await;
    let events = rig.here.state.store.conversation(new).unwrap().events;
    let told = events.iter().filter(|event| {
        let text = event["text"].as_str().unwrap_or_default();
        event["role"] == "user" && text.contains(TEXT)
    });
    assert_eq!(told.count(), 1);
    assert_eq!(rig.heard(run, TEXT), 0);
    assert_eq!(rig.message_became(&sent), "delivered");
    rig.end_here().await;
}

/// An interrupted run with a message its worker may not have got, and the next
/// one taken there and not delivered.
async fn lost_then_taken(rig: &mut Rig, text: &str) -> (Uuid, Value) {
    let run = rig.sent("A", "conclusion", json!({ "task": STAYS })).await;
    let refusal = json!({ "code": "delivery_uncertain", "error": "Nobody knows" });
    rig.fault("POST /messages", Fault::Refused(409, refusal));
    let sent = rig.message("A", text).await;
    rig.until("A", "may have lost it", |view| {
        view["remote"]["messages"]["uncertain"][0].is_object()
    })
    .await;
    rig.interrupt(run).await;
    rig.interrupted("A").await;
    rig.heal();
    let taken = json!({ "delivery": "queued", "status": "running" });
    rig.fault("POST /messages", Fault::Refused(200, taken));
    (run, sent["message_id"].clone())
}

#[tokio::test]
async fn remote_recovery_sends_a_lost_message_again_once_while_that_is_on_its_way() {
    const TEXT: &str = "Use the other library";
    let mut rig = Rig::faulty().await;
    let (run, lost) = lost_then_taken(&mut rig, TEXT).await;
    let again = json!({ "resend": lost });
    let copy = rig.go_on("A", again.clone()).await["message_id"].clone();
    assert_ne!(copy, lost);
    let end = format!("/{run}");
    let (asked, posted) = (rig.asked(&end), rig.asked("/messages"));
    Box::pin(crate::remote_dispatch::poll_all(&rig.here.state)).await;
    assert_eq!(rig.asked(&end), asked + 1);
    assert_eq!(rig.asked("/messages"), posted + 1);
    let kept = rig.sent_messages(run);
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1].delivery, DispatchDelivery::Taken);
    assert!(!kept[1].resume);
    // The first may still be lost, and what sends it again is on its way.
    for _ in 0..2 {
        assert_eq!(rig.go_on("A", again.clone()).await["message_id"], copy);
        assert_eq!(rig.sent_messages(run).len(), 2);
    }

    // The run is interrupted all the same: the same message goes on with it.
    rig.heal();
    rig.interrupted("A").await;
    rig.steps().await;
    assert_eq!(rig.heard(run, TEXT), 0, "nobody decided that yet");
    assert_eq!(rig.go_on("A", again.clone()).await["message_id"], copy);
    rig.until_heard(run, TEXT).await;
    rig.steps().await;
    assert_eq!(rig.heard(run, TEXT), 1);
    assert_eq!(rig.sent_messages(run).len(), 2);
    let (status, said) = rig.post("A", "continue", again).await;
    assert_eq!(status, StatusCode::CONFLICT, "{said}");
    rig.end().await;
}

/// Go on with the run, while it may have lost another message, by saying `text`,
/// which `body` asks for, again and again.
async fn says_once(body: Value, text: &str) -> (Rig, Uuid) {
    let mut rig = Rig::faulty().await;
    let (run, _) = lost_then_taken(&mut rig, "Use the other library").await;
    let first = rig.go_on("A", body.clone()).await["message_id"].clone();
    Box::pin(crate::remote_dispatch::poll_all(&rig.here.state)).await;
    let kept = rig.sent_messages(run);
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1].delivery, DispatchDelivery::Taken);
    for _ in 0..2 {
        assert_eq!(rig.go_on("A", body.clone()).await["message_id"], first);
        assert_eq!(rig.sent_messages(run).len(), 2);
    }

    // The run is interrupted all the same: the same message goes on with it.
    rig.heal();
    rig.interrupted("A").await;
    assert_eq!(rig.go_on("A", body).await["message_id"], first);
    rig.until_heard(run, text).await;
    rig.steps().await;
    assert_eq!(rig.heard(run, text), 1);
    assert_eq!(rig.sent_messages(run).len(), 2);
    (rig, run)
}

#[tokio::test]
async fn remote_recovery_goes_on_once_while_that_is_on_its_way() {
    let (rig, _) = says_once(json!({}), "Your work on this ticket was interrupted").await;
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_goes_on_once_with_the_same_message() {
    const TEXT: &str = "SIMULATE_STALL go on with the tests";
    let (rig, run) = says_once(json!({ "message": TEXT }), TEXT).await;
    // Once that arrived, the same words are said anew.
    rig.until("A", "has it delivered", |_| {
        rig.sent_messages(run)[1].delivery == DispatchDelivery::Delivered
    })
    .await;
    rig.interrupt(run).await;
    rig.interrupted("A").await;
    let second = rig.go_on("A", json!({ "message": TEXT })).await["message_id"].clone();
    assert_eq!(second, json!(rig.sent_messages(run)[2].message_id));
    rig.until("A", "hears it again", |_| rig.heard(run, TEXT) == 2)
        .await;
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_takes_other_words_for_another_message() {
    let mut rig = Rig::faulty().await;
    let (run, _) = lost_then_taken(&mut rig, "Use the other library").await;
    let mut ids = Vec::new();
    for body in [
        json!({ "message": "One" }),
        json!({ "message": "Two" }),
        json!({}),
    ] {
        ids.push(rig.go_on("A", body).await["message_id"].clone());
        Box::pin(crate::remote_dispatch::poll_all(&rig.here.state)).await;
    }
    let kept = rig.sent_messages(run);
    let sent: Vec<_> = kept[1..]
        .iter()
        .map(|each| json!(each.message_id))
        .collect();
    assert_eq!(sent, ids);
    assert_eq!(kept.len(), 4);
    // An earlier one is still found.
    let said = rig.go_on("A", json!({ "message": "One" })).await;
    assert_eq!(said["message_id"], ids[0]);
    assert_eq!(rig.sent_messages(run).len(), 4);
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_sends_a_message_whose_copy_was_lost_too_once_more() {
    const TEXT: &str = "Use the other library";
    let mut rig = Rig::faulty().await;
    let (run, lost) = lost_then_taken(&mut rig, TEXT).await;
    rig.heal();
    let refusal = json!({ "code": "delivery_uncertain", "error": "Nobody knows" });
    rig.fault("POST /messages", Fault::Refused(409, refusal));
    let first = rig.go_on("A", json!({ "resend": lost })).await["message_id"].clone();
    rig.until("A", "lost both", |view| {
        view["remote"]["messages"]["uncertain"][1]["message_id"] == first
    })
    .await;
    // Whichever is asked for, it is one more and no more than that.
    rig.heal();
    let taken = json!({ "delivery": "queued", "status": "running" });
    rig.fault("POST /messages", Fault::Refused(200, taken));
    let second = rig.go_on("A", json!({ "resend": first })).await["message_id"].clone();
    assert!(second != first && second != lost);
    Box::pin(crate::remote_dispatch::poll_all(&rig.here.state)).await;
    assert_eq!(rig.sent_messages(run)[2].delivery, DispatchDelivery::Taken);
    for asked in [&lost, &first] {
        let said = rig.go_on("A", json!({ "resend": asked })).await;
        assert_eq!(said["message_id"], second);
    }
    assert_eq!(rig.sent_messages(run).len(), 3);
    rig.end().await;
}

/// A real placement (including its local branch), but the start was refused.
async fn waiting_for_pairing() -> Rig {
    let mut rig = Rig::faulty().await;
    let busy = json!({ "code": "busy", "error": "All slots are taken", "reason": "slots" });
    rig.fault("POST /start", Fault::Refused(409, busy));
    let input = rig.remote("A", "code", json!({}));
    rig.approve(vec![input]).await;
    rig.until("A", "waits", |view| {
        view["stage"] == "queued"
            && view["remote"]["status"] == "placing"
            && view["waiting_for"]["kind"] == "machine_slots"
    })
    .await;
    rig.heal();
    rig.unpair().await;
    rig
}

async fn pair_again(rig: &Rig) -> Uuid {
    let (id, _) = paired(&rig.here, &rig.there, rig.address, peers::Grant::Spawn).await;
    let id = id.parse().unwrap();
    // The synthetic server used to refuse starts speaks plain HTTP.
    rig.here.state.peers.amend(id, |peer| peer.old = Some(true));
    id
}

#[tokio::test]
async fn remote_recovery_follows_a_proven_new_pairing_after_removal_and_restart() {
    let mut rig = waiting_for_pairing().await;
    let first = rig.row("A");
    rig.steps().await;
    let held = rig.view("A").await;
    assert_eq!(held["remote"]["status"], "blocked", "{held}");
    assert_eq!(held["remote"]["reachable"], false);
    assert_eq!(held["blocked"], held["remote"]["message"]);
    assert!(held["waiting_for"].is_null());
    assert_eq!(rig.runs(), 0);
    for query in [
        json!({"action":"get","ticket_id":rig.ids["A"]}),
        json!({"action":"list"}),
    ] {
        let answer = tool_text(&agent_call(&rig.here, &rig.token, "tendly_ticket", query).await);
        let ticket = if answer["tickets"].is_array() {
            &answer["tickets"][0]
        } else {
            &answer["requirements"][0]["tickets"][0]
        };
        assert_eq!(ticket["remote"]["status"], "blocked", "{answer}");
        assert_eq!(ticket["blocked"], held["blocked"]);
    }
    // Both peers reload from disk. Even the name can have changed.
    rig.here.state.peers = peers::Peers::new(&rig.here.state.state_dir);
    stop(rig.server).await;
    rig.there.state.peers = peers::Peers::new(&rig.there.state.state_dir);
    rig.server = faulty(
        &rig.there,
        rig.address,
        rig.faults.clone(),
        rig.asked.clone(),
    )
    .await;
    let next = pair_again(&rig).await;
    rig.here
        .state
        .peers
        .amend(next, |peer| peer.name = "Renamed".into());
    assert_ne!(next, rig.machine);
    let run = rig.running("A").await;
    assert_ne!(run, first.run_id);
    assert_eq!(rig.ticket("A").machine, Some(next));
    assert_eq!(rig.row("A").machine_id, next);
    assert_eq!(rig.row("A").machine_name, "Renamed");
    assert_eq!(rig.runs(), 1);
    assert!(rig.view("A").await["blocked"].is_null());
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_never_follows_a_name_and_allows_an_explicit_update() {
    let rig = waiting_for_pairing().await;
    let (other, address, server) = proving().await;
    let (id, _) = paired(&rig.here, &other, address, peers::Grant::Spawn).await;
    let name = rig.row("A").machine_name;
    rig.here
        .state
        .peers
        .amend(id.parse().unwrap(), |peer| peer.name = name);
    rig.steps().await;
    let view = rig.view("A").await;
    assert_eq!(view["machine"], json!(rig.machine));
    assert_eq!(view["remote"]["status"], "blocked");
    assert!(
        view["blocked"]
            .as_str()
            .unwrap()
            .contains("update the ticket's machine")
    );
    assert!(other.state.store.list_sessions(None).unwrap().is_empty());
    // Explicitly pick a supported endpoint here.
    let changes = json!({"machine":"", "endpoint_id":rig.here.endpoint("codex")});
    let update = json!({"action":"update","ticket_id":rig.ids["A"],"changes":changes});
    let updated = agent_call(&rig.here, &rig.token, "tendly_ticket", update).await;
    assert_eq!(updated["isError"], false, "{updated}");
    rig.until("A", "runs here", |view| {
        view["stage"] == "running" && view["remote"].is_null()
    })
    .await;
    assert!(rig.ticket("A").machine.is_none());
    rig.here.state.chats.shutdown().await;
    stop(server).await;
    stop(rig.server).await;
}

#[tokio::test]
async fn remote_recovery_never_replays_a_start_on_a_new_pairing() {
    for lost_reply in [false, true] {
        let mut rig = Rig::faulty().await;
        let input = rig.remote("A", "code", json!({"task": STAYS}));
        if lost_reply {
            rig.fault("POST /start", Fault::AnswerLost);
        }
        rig.approve(vec![input]).await;
        if lost_reply {
            rig.until("A", "may have started", |view| {
                view["remote"]["problem"].is_string()
            })
            .await;
            assert_eq!(rig.row("A").state, RemoteDispatchState::Starting);
        } else {
            rig.running("A").await;
        }
        let first = rig.row("A");
        rig.unpair().await;
        rig.heal();
        let next = pair_again(&rig).await;
        assert_eq!(rig.here.state.peers.replacement(rig.machine), Some(next));
        let starts = rig.asked("/start");
        rig.steps().await;
        assert_eq!(rig.row("A").run_id, first.run_id);
        assert_eq!(rig.ticket("A").machine, Some(rig.machine));
        assert_eq!(rig.asked("/start"), starts);
        assert_eq!(rig.runs(), 1);
        assert_eq!(rig.view("A").await["remote"]["status"], "lost");
        rig.end().await;
    }
}
