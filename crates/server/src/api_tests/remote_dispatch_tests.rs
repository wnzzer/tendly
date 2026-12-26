//! Tickets of this machine that another one runs, from being sent out to being
//! cleaned up there: two instances over real HTTP, with the synthetic client of
//! the chat tests as the worker and as the reviewer.

use super::agent_roles_tests::agent_call;
use super::conversation_tests::new_chat;
use super::orchestrator_tests::{approved, ticket, token_of, view_of};
use super::peer_tests::{listen, paired, proving, serve_at, stop};
use super::verifier_tests::{block_review, claude_profile, pass_review, said_to};
use super::*;
use crate::agent::Caller;
use std::collections::HashMap;
use tendly_domain::TicketStage;
use tendly_persistence::{DispatchDelivery, RemoteDispatch, RemoteDispatchState};

/// What goes wrong with a call that ends in some path.
#[derive(Clone)]
enum Fault {
    /// It is done there, and the answer breaks off.
    AnswerLost,
    /// It is refused with this, and not done.
    Refused(u16, Value),
}

type Faults = Arc<std::sync::Mutex<Vec<(String, Fault)>>>;

/// This machine, which has the tickets, and the one that runs them, with a
/// commit both have.
struct Rig {
    here: Fixture,
    there: Fixture,
    address: SocketAddr,
    server: tokio::task::JoinHandle<()>,
    faults: Faults,
    /// What each call of this machine about a run asked for.
    asked: Arc<std::sync::Mutex<Vec<String>>>,
    /// What `here` calls `there`.
    machine: Uuid,
    base: String,
    brain: Uuid,
    token: String,
    requirement: String,
    ids: HashMap<String, Uuid>,
}

fn git(repo: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

pub(super) fn commit(repo: &std::path::Path, file: &str, content: &str) -> String {
    fs::write(repo.join(file), content).unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", &format!("{file}: {content}")]);
    git(repo, &["rev-parse", "HEAD"])
}

/// Serve `there` so that calls about runs can go wrong. Without a channel, so
/// that they can be told apart.
async fn faulty(
    there: &Fixture,
    address: SocketAddr,
    faults: Faults,
    asked: Arc<std::sync::Mutex<Vec<String>>>,
) -> tokio::task::JoinHandle<()> {
    use axum::response::IntoResponse;
    let app = there.app().layer(axum::middleware::from_fn(
        move |mut request: Request<Body>, next: axum::middleware::Next| {
            let path = request.uri().path().to_owned();
            if path.starts_with("/api/peer/runs/") {
                let call = format!("{} {path}", request.method());
                asked.lock().unwrap().push(call);
            }
            let fault = faults
                .lock()
                .unwrap()
                .iter()
                .find(|(end, _)| {
                    let (method, end) = end.split_once(' ').unwrap();
                    request.method().as_str() == method && path.ends_with(end)
                })
                .map(|(_, fault)| fault.clone());
            async move {
                if path == "/api/peer/channel" {
                    return StatusCode::NOT_FOUND.into_response();
                }
                request.headers_mut().remove("x-tendly-channel");
                match fault {
                    None => next.run(request).await,
                    Some(Fault::Refused(status, body)) => {
                        (StatusCode::from_u16(status).unwrap(), axum::Json(body)).into_response()
                    }
                    Some(Fault::AnswerLost) => {
                        let answer = next.run(request).await;
                        let status = answer.status();
                        let _ = to_bytes(answer.into_body(), usize::MAX).await;
                        let broken = futures_util::stream::iter([
                            Ok(axum::body::Bytes::from_static(b"{")),
                            Err(std::io::Error::other("cut")),
                        ]);
                        (status, Body::from_stream(broken)).into_response()
                    }
                }
            }
        },
    ));
    let listener = listen(address).await;
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() })
}

impl Rig {
    async fn new() -> Self {
        Self::on(peers::Grant::Spawn, None, true).await
    }

    /// With calls that can be made to fail.
    async fn faulty() -> Self {
        let mut rig = Self::new().await;
        rig.break_calls().await;
        rig
    }

    async fn break_calls(&mut self) {
        let server = std::mem::replace(&mut self.server, tokio::spawn(async {}));
        stop(server).await;
        let (faults, asked) = (self.faults.clone(), self.asked.clone());
        self.server = faulty(&self.there, self.address, faults, asked).await;
        // Without a channel it is only called as a version that has none.
        self.here
            .state
            .peers
            .amend(self.machine, |peer| peer.old = Some(true));
        let (_, listed) = call(self.here.app(), "GET", "/api/peers", Value::Null).await;
        assert_eq!(listed["peers"][0]["online"], true, "{listed}");
    }

    /// `database` keeps this machine's store on disk, for a restart. `known`
    /// when the repository is a workspace there.
    async fn on(grant: peers::Grant, database: Option<&str>, known: bool) -> Self {
        let (there, address, server) = proving().await;
        let mut here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        if let Some(name) = database {
            here.state.store = Arc::new(Store::open(here.path.join(name)).unwrap());
        }
        let (id, _) = paired(&here, &there, address, grant).await;
        let (mine, theirs) = (here.path.join("repo"), there.path.join("repo"));
        git(&theirs, &["checkout", "-q", "-B", "main"]);
        let base = commit(&theirs, "readme", "shared\n");
        git(&mine, &["fetch", "-q", theirs.to_str().unwrap()]);
        git(&mine, &["checkout", "-q", "-B", "main", "FETCH_HEAD"]);
        if known {
            let store = &there.state.store;
            store
                .create_workspace("shared", theirs.to_str().unwrap())
                .unwrap();
        }
        there.endpoint("codex");
        here.endpoint("codex");
        let brain = new_chat(&here).await;
        let path = format!("/api/sessions/{brain}");
        let (status, _) = call(
            here.app(),
            "PUT",
            &format!("{path}/role"),
            json!({"role": "brain"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, said) = call(here.app(), "POST", &format!("{path}/start"), json!({})).await;
        assert!(status.is_success(), "{said}");
        let token = token_of(&here, brain);
        Self {
            here,
            there,
            address,
            server,
            faults: Faults::default(),
            asked: Default::default(),
            machine: id.parse().unwrap(),
            base,
            brain,
            token,
            requirement: String::new(),
            ids: HashMap::new(),
        }
    }

    /// A ticket for the other machine, on an endpoint of its own.
    fn remote(&self, key: &str, deliverable: &str, changes: Value) -> Value {
        let mut input = ticket(&self.here, key, &[], deliverable);
        input["machine"] = json!(self.machine);
        input["endpoint_id"] = json!(self.there.endpoint("codex"));
        input["review"] = json!(false);
        // Handed over, it waits for the person.
        input["acceptance"] = json!([{ "label": "Looked at", "kind": "person" }]);
        for (key, value) in changes.as_object().unwrap() {
            input[key] = value.clone();
        }
        input
    }

    /// Plan and approve; nothing is started yet.
    async fn approve(&mut self, tickets: Vec<Value>) {
        let planned = approved(&self.here, &self.token, json!(tickets));
        let (requirement, ids) = Box::pin(planned).await;
        self.requirement = requirement;
        self.ids = ids
            .into_iter()
            .map(|(key, id)| (key, id.parse().unwrap()))
            .collect();
    }

    /// Plan one ticket, and wait until its worker is there.
    async fn sent(&mut self, key: &str, deliverable: &str, changes: Value) -> Uuid {
        let input = self.remote(key, deliverable, changes);
        self.approve(vec![input]).await;
        self.running(key).await
    }

    async fn running(&self, key: &str) -> Uuid {
        self.until(key, "runs there", |view| {
            view["remote"]["session_id"].is_string() && view["remote"]["status"] != "starting"
        })
        .await;
        self.row(key).run_id
    }

    fn ticket(&self, key: &str) -> tendly_domain::Ticket {
        let found = self.here.state.store.ticket(self.ids[key]);
        found.unwrap().unwrap()
    }

    fn row(&self, key: &str) -> RemoteDispatch {
        let found = self
            .here
            .state
            .store
            .remote_dispatch_of_ticket(self.ids[key]);
        found.unwrap().expect("a run of the ticket")
    }

    async fn view(&self, key: &str) -> Value {
        let id = self.ids[key].to_string();
        let view = view_of(&self.here, &self.requirement).await;
        let tickets = view["tickets"].as_array().unwrap();
        tickets
            .iter()
            .find(|ticket| ticket["id"] == *id)
            .unwrap()
            .clone()
    }

    /// What Tendly does by itself as time passes.
    async fn step(&self) {
        Box::pin(crate::scheduler::pass(&self.here.state)).await;
        Box::pin(crate::remote_dispatch::poll_all(&self.here.state)).await;
    }

    async fn steps(&self) {
        for _ in 0..3 {
            self.step().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn until(&self, key: &str, what: &str, holds: impl Fn(&Value) -> bool) -> Value {
        let started = std::time::Instant::now();
        loop {
            self.step().await;
            let view = self.view(key).await;
            if holds(&view) {
                return view;
            }
            assert!(
                started.elapsed() < Duration::from_secs(25),
                "{key} never {what}: {view}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn stage(&self, key: &str, stage: &str) -> Value {
        self.until(key, stage, |view| view["stage"] == stage).await
    }

    async fn closed(&self, key: &str) -> Value {
        self.until(key, "is over there", |view| {
            view["remote"]["state"] == "closed"
        })
        .await
    }

    /// The worker's session on the other machine.
    fn worker(&self, run: Uuid) -> Uuid {
        let run = self.there.state.store.remote_run(run).unwrap().unwrap();
        run.session_id.unwrap()
    }

    fn worktree(&self, run: Uuid) -> PathBuf {
        let run = self.there.state.store.remote_run(run).unwrap().unwrap();
        run.worktree.unwrap().into()
    }

    /// What the worker says with `tendly_report`.
    async fn report(&self, run: Uuid, arguments: Value) {
        let caller = Caller::Session(self.worker(run));
        crate::agent_roles::report(&self.there.state, caller, &arguments)
            .await
            .map_err(|error| error.message)
            .unwrap();
    }

    async fn ready(&self, run: Uuid, summary: &str) {
        let report = json!({ "state": "ready", "summary": summary });
        self.report(run, report).await;
    }

    /// What the person at the other machine does.
    async fn there_does(&self, method: &str, path: &str, body: Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", self.address.to_string())
            .header("x-tendly-client", "web")
            .header("x-tendly-window", crate::activity::TEST_WINDOW)
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, "Bearer there-token")
            .body(Body::from(body.to_string()))
            .unwrap();
        let answer = self.there.app().oneshot(request).await.unwrap();
        assert!(answer.status().is_success(), "{method} {path}");
    }

    /// How often the worker there was told something.
    fn heard(&self, run: Uuid, needle: &str) -> usize {
        let worker = self.worker(run);
        let conversation = self.there.state.store.conversation(worker).unwrap();
        let told = conversation.events.iter().filter(|event| {
            event["role"] == "user"
                && event["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(needle))
        });
        told.count()
    }

    async fn until_heard(&self, run: Uuid, needle: &str) {
        let started = std::time::Instant::now();
        while self.heard(run, needle) == 0 {
            self.step().await;
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the worker was not told {needle:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn brain_told(&self, needle: &str) {
        let started = std::time::Instant::now();
        while !said_to(&self.here, self.brain, needle) {
            self.step().await;
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the super agent was not told {needle:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn brain_heard(&self, needle: &str) -> usize {
        let store = &self.here.state.store;
        let events = store.conversation(self.brain).unwrap().events;
        let all: String = events
            .iter()
            .filter(|event| event["role"] == "user")
            .filter_map(|event| event["text"].as_str())
            .collect();
        all.matches(needle).count()
    }

    /// The super agent messages the ticket's worker.
    async fn message(&self, key: &str, text: &str) -> Value {
        let arguments = json!({ "action": "message", "session_id": self.ids[key], "text": text });
        let sent = agent_call(&self.here, &self.token, "tendly_session", arguments).await;
        assert_eq!(sent["isError"], false, "{sent}");
        tool_text(&sent)
    }

    fn fault(&self, call: &str, fault: Fault) {
        self.faults.lock().unwrap().push((call.to_owned(), fault));
    }

    fn heal(&self) {
        self.faults.lock().unwrap().clear();
    }

    fn asked(&self, end: &str) -> usize {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|call| call.ends_with(end)).count()
    }

    async fn accept(&self, key: &str) {
        let path = format!("/api/orchestrator/tickets/{}/accept", self.ids[key]);
        let seen = json!({ "report_id": self.view(key).await["delivery_report"]["id"] });
        let (status, said) = call(self.here.app(), "POST", &path, seen).await;
        assert_eq!(status, StatusCode::OK, "{said}");
    }

    /// The commit the ticket's branch is at on this machine.
    fn branch(&self, key: &str) -> String {
        let name = format!("refs/heads/{}", self.row(key).branch);
        git(&self.here.path.join("repo"), &["rev-parse", &name])
    }

    fn reports(&self, key: &str) -> Vec<tendly_domain::AgentReport> {
        let session = self.row(key).session_id;
        self.here.state.store.reports(session, 100).unwrap()
    }

    /// The runs the other machine was ever asked for.
    fn runs(&self) -> usize {
        let store = &self.there.state.store;
        let sessions = store.list_sessions(None).unwrap();
        sessions.len()
    }

    /// Nothing of a run is left in the repository there.
    fn assert_gone(&self, run: Uuid) {
        let repo = self.there.path.join("repo");
        let branch = format!("refs/heads/tendly/run-{run}");
        assert_eq!(git(&repo, &["for-each-ref", &branch]), "");
        assert_eq!(git(&repo, &["for-each-ref", "refs/tendly"]), "");
        assert!(!git(&repo, &["worktree", "list"]).contains(&run.to_string()));
    }

    /// No client runs on this machine but the super agent and reviewers.
    fn assert_no_worker_here(&self) {
        let store = &self.here.state.store;
        for session in store.list_sessions(None).unwrap() {
            let stands_in = store
                .remote_dispatch_of_session(session.id)
                .unwrap()
                .is_some();
            if stands_in {
                assert!(self.here.state.chats.get(session.id).is_none());
                assert!(!crate::agent::live(&self.here.state, session.id));
                assert!(!said_to(&self.here, session.id, ""), "it has no task here");
            }
        }
    }

    async fn stop_there(&mut self) {
        let server = std::mem::replace(&mut self.server, tokio::spawn(async {}));
        stop(server).await;
    }

    /// End this machine as a kill would, and start it again.
    async fn restart(&mut self, database: &str) {
        self.here.state.chats.shutdown_and_join().await;
        // What was asked for on the side holds the store a moment longer.
        for _ in 0..500 {
            if Arc::strong_count(&self.here.state.store) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let database = self.here.path.join(database);
        self.here.reopen_chat_store(&database).await;
        let state = &self.here.state;
        state.store.reconcile_after_restart_keeping(&[]).unwrap();
        crate::stall::reconcile_after_restart(state).await.unwrap();
        crate::remote_dispatch::reconcile_after_restart(state)
            .await
            .unwrap();
    }

    async fn end(self) {
        self.assert_no_worker_here();
        self.here.state.chats.shutdown().await;
        self.there.state.chats.shutdown().await;
        stop(self.server).await;
    }
}

async fn limit(f: &Fixture, change: impl FnOnce(&mut crate::scheduler::Settings)) {
    let mut settings = crate::scheduler::settings(&f.state);
    change(&mut settings);
    crate::scheduler::save_settings(&f.state, &settings)
        .await
        .unwrap();
}

fn feature() -> Value {
    json!([{ "label": "Feature", "kind": "command", "run": "grep -q good feature.txt" }])
}

#[tokio::test]
async fn remote_dispatch_takes_a_code_ticket_all_the_way_to_delivery() {
    let mut rig = Rig::new().await;
    claude_profile(&rig.here).await;
    // The work starts from a commit the other machine does not have.
    let mine = commit(&rig.here.path.join("repo"), "mine", "only here\n");
    let mut acceptance = json!([{ "label": "Peer review", "kind": "review" }]);
    acceptance
        .as_array_mut()
        .unwrap()
        .extend(feature().as_array().unwrap().clone());
    let run = rig
        .sent(
            "A",
            "code",
            json!({ "acceptance": acceptance, "review": true }),
        )
        .await;

    let view = rig.view("A").await;
    let remote = &view["remote"];
    assert_eq!(view["stage"], "running");
    assert_eq!(remote["machine_id"], json!(rig.machine));
    assert_eq!(remote["machine_name"], view["machine_name"]);
    assert_eq!(remote["workspace"]["name"], "shared", "{remote}");
    let theirs = fs::canonicalize(rig.there.path.join("repo")).unwrap();
    let shown = remote["workspace"]["path"].as_str().unwrap();
    assert_eq!(fs::canonicalize(shown).unwrap(), theirs);
    assert_eq!(remote["other_workspaces"], json!([]));
    assert_eq!(remote["workspace_note"], Value::Null);
    assert_eq!(remote["session_id"], json!(rig.worker(run)));
    assert_eq!(
        remote["can_open"], false,
        "it may only start sessions there"
    );
    assert_eq!(remote["base"], json!(mine));
    assert!(remote["updated_at"].is_string(), "{remote}");
    assert_eq!(rig.ticket("A").review_base.as_deref(), Some(&*mine));
    // The super agent sees where it is, too.
    let get = json!({ "action": "get", "ticket_id": rig.ids["A"] });
    let get = agent_call(&rig.here, &rig.token, "tendly_ticket", get).await;
    let get = tool_text(&get);
    assert_eq!(get["tickets"][0]["remote"]["workspace"], "shared", "{get}");
    let list = json!({ "action": "list" });
    let list = agent_call(&rig.here, &rig.token, "tendly_ticket", list).await;
    let list = tool_text(&list);
    let listed = &list["requirements"][0]["tickets"][0]["remote"];
    assert!(listed["message"].is_string(), "{list}");

    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    assert_eq!(rig.branch("A"), mine);
    rig.ready(run, "Feature added").await;
    rig.stage("A", "review").await;
    // The code was here before the report was.
    assert_eq!(rig.branch("A"), head);
    assert_eq!(rig.row("A").head.as_deref(), Some(&*head));
    let view = rig
        .until("A", "is reviewed", |view| {
            view["acceptance"][1]["status"] == "passed"
                && view["acceptance"][0]["status"] == "running"
        })
        .await;
    assert_eq!(view["last_report"]["summary"], "Feature added");
    // It stays there for as long as it may have to go on.
    assert_eq!(view["remote"]["acknowledged"], false);
    assert!(rig.worktree(run).is_dir());

    let round = rig.ticket("A").acceptance[0]
        .review_retry
        .as_ref()
        .unwrap()
        .round
        .unwrap();
    let verdict = pass_review(&rig.here, round.reviewer, round.id, "Fine").await;
    assert_eq!(verdict["isError"], false, "{verdict}");
    rig.until("A", "passed", |view| {
        view["stage"] == "delivered" || view["acceptance"][0]["met"] == true
    })
    .await;
    if rig.ticket("A").stage != TicketStage::Delivered {
        rig.accept("A").await;
    }
    let view = rig.closed("A").await;
    assert_eq!(view["remote"]["acknowledged"], true);
    assert_eq!(view["remote"]["kept"], Value::Null, "{view}");
    rig.assert_gone(run);
    let repo = rig.here.path.join("repo");
    assert_eq!(git(&repo, &["for-each-ref", "refs/tendly"]), "");
    assert_eq!(rig.branch("A"), head);
    assert_eq!(rig.runs(), 1);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_fetches_again_for_work_sent_back() {
    let mut rig = Rig::new().await;
    claude_profile(&rig.here).await;
    let mut acceptance = json!([{ "label": "Peer review", "kind": "review" }]);
    acceptance
        .as_array_mut()
        .unwrap()
        .extend(feature().as_array().unwrap().clone());
    let run = rig
        .sent(
            "A",
            "code",
            json!({ "acceptance": acceptance, "review": true }),
        )
        .await;
    let worktree = rig.worktree(run);
    let first = commit(&worktree, "feature.txt", "bad\n");
    rig.ready(run, "First try").await;
    // The command runs here, on the code from there, and says no.
    rig.until("A", "failed", |view| {
        view["acceptance"][1]["status"] == "failed"
    })
    .await;
    assert_eq!(rig.branch("A"), first);
    assert_eq!(rig.row("A").state, RemoteDispatchState::Running);
    let sent = rig.message("A", "Make it good and report again").await;
    assert_ne!(sent["delivery"], "uncertain", "{sent}");
    rig.until_heard(run, "Make it good").await;

    let second = commit(&worktree, "feature.txt", "good\n");
    rig.ready(run, "Second try").await;
    rig.until("A", "passed its command", |view| {
        view["acceptance"][1]["status"] == "passed" && view["acceptance"][0]["status"] == "running"
    })
    .await;
    assert_eq!(rig.branch("A"), second);

    // The review's own blockers go to the worker there by themselves.
    let round = |rig: &Rig| {
        let ticket = rig.ticket("A");
        ticket.acceptance[0].review_retry.as_ref().unwrap().round
    };
    let judged = round(&rig).unwrap();
    let verdict = block_review(&rig.here, judged.reviewer, judged.id, "no test yet").await;
    assert_eq!(verdict["isError"], false, "{verdict}");
    rig.until_heard(run, "no test yet").await;
    let third = commit(&worktree, "test.txt", "tested\n");
    rig.ready(run, "Third try").await;
    let started = std::time::Instant::now();
    let again = loop {
        rig.step().await;
        if let Some(next) = round(&rig).filter(|next| next.id != judged.id) {
            break next;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "no new round");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(rig.branch("A"), third);
    let verdict = pass_review(&rig.here, again.reviewer, again.id, "Fine now").await;
    assert_eq!(verdict["isError"], false, "{verdict}");
    rig.until("A", "passed", |view| {
        view["stage"] == "delivered" || view["acceptance"][0]["met"] == true
    })
    .await;
    if rig.ticket("A").stage != TicketStage::Delivered {
        rig.accept("A").await;
    }
    rig.closed("A").await;
    // One run and one worker all along, told each thing once.
    assert_eq!(rig.runs(), 1);
    assert_eq!(rig.heard(run, "Make it good"), 1);
    assert_eq!(rig.heard(run, "no test yet"), 1);
    rig.assert_gone(run);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_takes_a_conclusion_without_code() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    assert_eq!(rig.ticket("A").review_base, None);
    rig.report(
        run,
        json!({ "state": "ready", "summary": "It is the cache", "detail": "Measured twice" }),
    )
    .await;
    let view = rig.stage("A", "review").await;
    assert_eq!(view["last_report"]["detail"], "Measured twice");
    assert_eq!(view["remote"]["head"], Value::Null, "nothing was committed");
    rig.brain_told("It is the cache").await;
    rig.accept("A").await;
    let view = rig.closed("A").await;
    assert_eq!(view["remote"]["acknowledged"], true);
    rig.assert_gone(run);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_carries_the_code_a_ticket_depends_on() {
    let mut rig = Rig::new().await;
    let first = rig.remote("A", "code", json!({}));
    let second = rig.remote("B", "code", json!({ "depends_on": ["A"] }));
    rig.approve(vec![first, second]).await;
    let run = rig.running("A").await;
    let head = commit(&rig.worktree(run), "groundwork.txt", "laid\n");
    rig.ready(run, "Laid").await;
    rig.stage("A", "review").await;
    rig.steps().await;
    assert_eq!(rig.ticket("B").stage, TicketStage::Queued, "it waits for A");
    // It builds on that branch, as the super agent says for any ticket.
    let base = json!({ "base": rig.row("A").branch });
    let update = json!({ "action": "update", "ticket_id": rig.ids["B"], "changes": base });
    let updated = agent_call(&rig.here, &rig.token, "tendly_ticket", update).await;
    assert_eq!(updated["isError"], false, "{updated}");
    rig.accept("A").await;
    rig.closed("A").await;

    let next = rig.running("B").await;
    let laid = fs::read_to_string(rig.worktree(next).join("groundwork.txt")).unwrap();
    assert_eq!(laid, "laid\n");
    assert_eq!(rig.row("B").base_commit, head);
    let worker = rig.worker(next);
    assert!(said_to(&rig.there, worker, "Laid"), "with its report");
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_asks_again_under_the_same_id_when_the_answer_to_start_is_lost() {
    let mut rig = Rig::faulty().await;
    rig.fault("POST /start", Fault::AnswerLost);
    let input = rig.remote("A", "conclusion", json!({}));
    rig.approve(vec![input]).await;
    let view = rig
        .until("A", "is asked for", |view| {
            view["remote"]["state"] == "starting" && !view["remote"]["problem"].is_null()
        })
        .await;
    // It may be running there, so it is neither queued nor failed.
    assert_eq!(view["stage"], "running", "{view}");
    assert_eq!(view["blocked"], Value::Null);
    let run = rig.row("A").run_id;
    rig.steps().await;
    assert_eq!(rig.row("A").run_id, run);
    rig.heal();
    assert_eq!(rig.running("A").await, run);
    assert!(rig.asked("/start") > 1);
    assert_eq!(rig.runs(), 1, "one worker, however often it was asked for");
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_starts_anew_under_another_id_only_when_nothing_was_started() {
    let mut rig = Rig::faulty().await;
    // Not one answer that says that it may have started.
    let refusal = json!({ "code": "cancelled", "error": "This run was cancelled" });
    rig.fault("POST /start", Fault::Refused(409, refusal));
    let input = rig.remote("A", "conclusion", json!({}));
    rig.approve(vec![input]).await;
    let view = rig
        .until("A", "is refused", |view| {
            view["stage"] == "queued" && !view["start_error"].is_null()
        })
        .await;
    let why = view["start_error"].as_str().unwrap();
    assert!(why.contains("cancelled"), "{why}");
    let used = rig.row("A").run_id;
    rig.heal();
    crate::scheduler::retry_now(rig.ids["A"]);
    let run = rig.running("A").await;
    assert_ne!(run, used);
    assert_eq!(rig.runs(), 1);
    // Both used the one stand-in and its worktree.
    let store = &rig.here.state.store;
    let session = store.remote_dispatch(used).unwrap().unwrap().session_id;
    assert_eq!(rig.row("A").session_id, session);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_takes_every_report_once() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    for step in ["one", "two"] {
        rig.report(run, json!({ "state": "progress", "summary": step }))
            .await;
    }
    rig.fault("GET /reports", Fault::AnswerLost);
    rig.steps().await;
    assert!(rig.reports("A").is_empty());
    rig.heal();
    rig.until("A", "hears of it", |view| {
        view["last_report"]["summary"] == "two"
    })
    .await;
    assert_eq!(rig.reports("A").len(), 2);
    // As if Tendly had ended before it wrote down how far it was.
    let mut row = rig.row("A");
    row.cursor = 0;
    rig.here.state.store.save_remote_dispatch(&row).unwrap();
    rig.steps().await;
    assert_eq!(rig.reports("A").len(), 2);
    rig.ready(run, "three").await;
    rig.stage("A", "review").await;
    let mut row = rig.row("A");
    row.cursor = 0;
    rig.here.state.store.save_remote_dispatch(&row).unwrap();
    rig.steps().await;
    assert_eq!(rig.reports("A").len(), 3);
    rig.brain_told("three").await;
    rig.steps().await;
    assert_eq!(rig.brain_heard("three"), 1);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_keeps_a_ticket_out_of_review_until_its_code_is_here() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "code", json!({})).await;
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    let refusal = json!({ "code": "busy", "error": "Too much is going on" });
    rig.fault("GET /bundle", Fault::Refused(409, refusal));
    rig.ready(run, "Done").await;
    let view = rig
        .until("A", "says why", |view| {
            view["remote"]["fetch_error"].is_string()
        })
        .await;
    assert_eq!(view["stage"], "running");
    assert_eq!(view["remote"]["fetch_error"], "Too much is going on");
    assert_eq!(
        view["last_report"],
        Value::Null,
        "nor is it said to be ready"
    );
    rig.brain_told("Too much is going on").await;
    rig.steps().await;
    assert_eq!(rig.brain_heard("Too much is going on"), 1, "told once");
    assert_eq!(rig.branch("A"), rig.base);

    // Cut off half way is the same.
    rig.heal();
    rig.fault("GET /bundle", Fault::AnswerLost);
    rig.steps().await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Running);
    rig.heal();
    let view = rig.stage("A", "review").await;
    assert_eq!(rig.branch("A"), head);
    assert_eq!(view["remote"]["fetch_error"], Value::Null);
    assert_eq!(rig.reports("A").len(), 1);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_does_not_move_a_branch_that_has_other_commits() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({})).await;
    let session = rig.row("A").session_id;
    let session = rig.here.state.store.get_session(session).unwrap().unwrap();
    let mine = PathBuf::from(session.checkout_path.unwrap());
    let other = commit(&mine, "someone.txt", "else\n");
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Done").await;
    let view = rig
        .until("A", "says why", |view| {
            view["remote"]["fetch_error"].is_string()
        })
        .await;
    assert_eq!(view["stage"], "running", "{view}");
    assert_eq!(rig.branch("A"), other, "nothing of it was lost");
    git(&mine, &["reset", "-q", "--hard", &rig.base]);
    rig.stage("A", "review").await;
    assert_eq!(rig.branch("A"), head);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_sends_rewritten_history_back_to_the_worker() {
    let mut rig = Rig::new().await;
    let changes = json!({ "acceptance": feature() });
    let run = rig.sent("A", "code", changes).await;
    let worktree = rig.worktree(run);
    let first = commit(&worktree, "feature.txt", "bad\n");
    rig.ready(run, "First").await;
    rig.until("A", "failed", |view| {
        view["acceptance"][0]["status"] == "failed"
    })
    .await;

    fs::write(worktree.join("feature.txt"), "good\n").unwrap();
    git(&worktree, &["commit", "-qa", "--amend", "-m", "Rewritten"]);
    rig.ready(run, "Second").await;
    rig.until_heard(run, "Your ready report was not accepted")
        .await;
    let view = rig.view("A").await;
    assert_eq!(view["acceptance"][0]["status"], "failed", "not run again");
    assert_eq!(rig.branch("A"), first);
    // It is in the ledger as what it is worth.
    let last = rig.reports("A");
    assert!(
        last.iter().any(|report| report.summary == "Second"
            && report.state == tendly_domain::ReportState::Progress)
    );
    rig.steps().await;
    assert_eq!(rig.heard(run, "Your ready report was not accepted"), 1);

    git(&worktree, &["reset", "-q", "--hard", &first]);
    let good = commit(&worktree, "feature.txt", "good\n");
    rig.ready(run, "Third").await;
    rig.until("A", "passed", |view| {
        view["stage"] == "delivered" || view["acceptance"][0]["status"] == "passed"
    })
    .await;
    assert_eq!(rig.branch("A"), good);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_asks_here_and_answers_there() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    let marker = rig.here.path.join("ran-here");
    rig.report(
        run,
        json!({ "state": "waiting", "summary": "Two ways", "question": "Which one?",
            "options": ["Left", "Right"], "command": format!("touch {}", marker.display()) }),
    )
    .await;
    let view = rig
        .until("A", "asks", |view| {
            view["last_report"]["question"] == "Which one?"
        })
        .await;
    let ask = &view["last_report"]["ask"];
    assert_eq!(ask["options"], json!(["Left", "Right"]), "{view}");
    // It is shown to the person, and nothing is run by itself.
    assert!(ask["command"].as_str().unwrap().starts_with("touch "));
    assert!(ask["check"].is_null(), "{ask}");
    rig.brain_told("Which one?").await;

    // The person answers in the window, as for any worker.
    let session = rig.row("A").session_id;
    let path = format!("/api/sessions/{session}/conversation/message");
    let (status, said) = call(
        rig.here.app(),
        "POST",
        &path,
        json!({ "id": Uuid::new_v4(), "content": "Left, please" }),
    )
    .await;
    assert!(status.is_success(), "{said}");
    rig.until_heard(run, "Left, please").await;
    // So does the super agent, by the ticket.
    let sent = rig.message("A", "And quickly").await;
    let message: Uuid = sent["message_id"].as_str().unwrap().parse().unwrap();
    rig.until_heard(run, "And quickly").await;
    rig.steps().await;
    assert_eq!(rig.heard(run, "Left, please"), 1);
    assert_eq!(rig.heard(run, "And quickly"), 1);
    let reference = tendly_domain::Ref::uuid(tendly_domain::RefKind::Message, message);
    let status = rig.here.state.store.message_status(&reference);
    assert_eq!(status.unwrap().unwrap()["delivery"], "delivered");
    assert!(!marker.exists());
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_never_repeats_a_message_that_may_have_arrived() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    // A lost answer is asked for again under the same id: it arrives once.
    rig.fault("POST /messages", Fault::AnswerLost);
    rig.message("A", "First thing").await;
    rig.steps().await;
    assert!(rig.view("A").await["remote"]["messages"]["uncertain"] == json!([]));
    rig.heal();
    rig.steps().await;
    rig.until_heard(run, "First thing").await;
    rig.steps().await;
    assert_eq!(rig.heard(run, "First thing"), 1);

    // One nobody knows of is left to the person.
    let refusal = json!({ "code": "delivery_uncertain", "error": "Nobody knows" });
    rig.fault("POST /messages", Fault::Refused(409, refusal));
    let sent = rig.message("A", "Second thing").await;
    let view = rig
        .until("A", "says so", |view| {
            view["remote"]["messages"]["uncertain"][0]["message_id"] == sent["message_id"]
        })
        .await;
    let said = view["remote"]["message"].as_str().unwrap();
    assert!(said.contains("not known"), "{said}");
    rig.brain_told("not known").await;
    rig.heal();
    let asked = rig.asked("/messages");
    rig.steps().await;
    assert_eq!(rig.asked("/messages"), asked, "it is not sent again");
    assert_eq!(rig.heard(run, "Second thing"), 0);
    // Another one is, and settles it.
    rig.message("A", "Third thing").await;
    rig.until_heard(run, "Third thing").await;
    rig.until("A", "is settled", |view| {
        view["remote"]["messages"]["uncertain"] == json!([])
    })
    .await;
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_says_that_a_worker_waits_for_approval_there() {
    let mut rig = Rig::new().await;
    let run = rig
        .sent("A", "conclusion", json!({ "task": "SIMULATE_APPROVAL" }))
        .await;
    let view = rig
        .until("A", "waits", |view| {
            view["remote"]["status"] == "waiting_for_approval"
        })
        .await;
    let name = view["machine_name"].as_str().unwrap();
    assert_eq!(
        view["remote"]["message"],
        json!(format!("Waiting for approval on {name}"))
    );
    assert_eq!(view["activity"], "waiting_for_approval");
    // Neither the watch for stalls nor the one for silence takes it for stuck.
    crate::stall::sweep(&rig.here.state).await.unwrap();
    rig.steps().await;
    let view = rig.view("A").await;
    assert_eq!(view["blocked"], Value::Null, "{view}");
    assert_eq!(view["stage"], "running");
    assert_eq!(view["watchdog_warning"], Value::Null);
    assert!(rig.ticket("A").stall.is_none());
    assert!(rig.reports("A").is_empty());
    rig.brain_told("waits for approval").await;

    let worker = rig.worker(run);
    let path = format!("/api/sessions/{worker}/conversation/approval");
    let decision = json!({ "request_id": "fixture-approval", "decision": "accept" });
    rig.there_does("POST", &path, decision).await;
    rig.ready(run, "Approved and done").await;
    rig.stage("A", "review").await;
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_queues_while_the_other_machine_is_busy() {
    let mut rig = Rig::new().await;
    limit(&rig.there, |settings| settings.paused = true).await;
    let input = rig.remote("A", "conclusion", json!({}));
    rig.approve(vec![input]).await;
    let view = rig
        .until("A", "waits", |view| {
            view["waiting_for"]["kind"] == "machine_slots"
        })
        .await;
    let name = view["machine_name"].as_str().unwrap();
    let said = view["waiting_for"].to_string();
    assert!(said.contains(name), "it says which machine: {said}");
    assert_eq!(view["stage"], "queued");
    assert_eq!(view["blocked"], Value::Null, "{view}");
    assert_eq!(view["session_id"], Value::Null);
    assert_eq!(rig.runs(), 0);
    limit(&rig.there, |settings| settings.paused = false).await;
    crate::scheduler::retry_now(rig.ids["A"]);
    rig.running("A").await;
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_waits_for_a_workspace_there_and_picks_none_at_random() {
    let mut rig = Rig::on(peers::Grant::Spawn, None, false).await;
    // One of the same name with other code is not it.
    let stranger = rig.there.path.join("stranger");
    fs::create_dir_all(&stranger).unwrap();
    git(&stranger, &["init", "-q"]);
    for (key, value) in [("user.name", "Test"), ("user.email", "t@tendly.invalid")] {
        git(&stranger, &["config", key, value]);
    }
    commit(&stranger, "readme", "something else\n");
    let store = rig.there.state.store.clone();
    store
        .create_workspace("Chat fixture", stranger.to_str().unwrap())
        .unwrap();
    let input = rig.remote("A", "conclusion", json!({}));
    rig.approve(vec![input]).await;
    let view = rig
        .until("A", "is held", |view| !view["blocked"].is_null())
        .await;
    let why = view["blocked"].as_str().unwrap();
    assert!(why.contains("no workspace with this repository"), "{why}");
    assert_eq!(view["stage"], "queued");
    rig.brain_told("no workspace with this repository").await;
    assert_eq!(rig.runs(), 0);

    let theirs = rig.there.path.join("repo");
    store
        .create_workspace("shared", theirs.to_str().unwrap())
        .unwrap();
    crate::scheduler::retry_now(rig.ids["A"]);
    let run = rig.running("A").await;
    let view = rig.view("A").await;
    assert_eq!(view["remote"]["workspace"]["name"], "shared");
    assert_eq!(view["blocked"], Value::Null);
    drop(store);
    assert!(rig.worktree(run).join("readme").exists());
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_says_which_of_several_workspaces_was_chosen() {
    let mut rig = Rig::new().await;
    // A clone that is behind: the one with the commit to start from is taken,
    // although the clone is newer.
    let theirs = rig.there.path.join("repo");
    let clone = rig.there.path.join("clone");
    git(
        &rig.there.path,
        &[
            "clone",
            "-q",
            theirs.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let base = commit(&theirs, "more", "newer\n");
    let mine = rig.here.path.join("repo");
    git(&mine, &["fetch", "-q", theirs.to_str().unwrap()]);
    git(&mine, &["reset", "-q", "--hard", "FETCH_HEAD"]);
    let store = &rig.there.state.store;
    store
        .create_workspace("clone", clone.to_str().unwrap())
        .unwrap();
    rig.sent("A", "conclusion", json!({})).await;
    let view = rig.view("A").await;
    let remote = &view["remote"];
    assert_eq!(remote["base"], json!(base));
    assert_eq!(remote["workspace"]["name"], "shared", "{remote}");
    assert_eq!(remote["other_workspaces"][0]["name"], "clone", "{remote}");
    assert!(remote["other_workspaces"][0]["path"].is_string());
    let note = remote["workspace_note"].as_str().unwrap();
    assert!(
        note.contains("2 workspaces") && note.contains("shared was chosen"),
        "{note}"
    );
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_takes_no_place_on_this_machine() {
    let mut rig = Rig::new().await;
    let endpoint = rig.here.endpoint("codex");
    limit(&rig.here, |settings| {
        settings.slots = 1;
        settings.per_endpoint = HashMap::from([(endpoint, 1)]);
    })
    .await;
    let mut local = ticket(&rig.here, "B", &[], "conclusion");
    local["task"] = json!("SIMULATE_STALL");
    let changes = json!({ "task": "SIMULATE_STALL" });
    let tickets = vec![
        rig.remote("A", "conclusion", changes.clone()),
        local.clone(),
        rig.remote("C", "conclusion", changes),
    ];
    rig.approve(tickets).await;
    rig.running("A").await;
    rig.running("C").await;
    let view = rig
        .until("B", "runs here", |view| view["stage"] == "running")
        .await;
    assert!(view.get("remote").is_none_or(Value::is_null));
    let (_, settings) = call(
        rig.here.app(),
        "GET",
        "/api/orchestrator/settings",
        Value::Null,
    )
    .await;
    assert_eq!(settings["slots_in_use"]["total"], 1, "{settings}");
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_counts_towards_what_a_requirement_may_run() {
    let mut rig = Rig::new().await;
    limit(&rig.here, |settings| settings.per_requirement = Some(1)).await;
    let changes = json!({ "task": "SIMULATE_STALL" });
    let tickets = vec![
        rig.remote("A", "conclusion", changes.clone()),
        rig.remote("B", "conclusion", changes),
        ticket(&rig.here, "C", &[], "conclusion"),
    ];
    rig.approve(tickets).await;
    // Whichever is first, here or there: the others wait for it.
    let started = std::time::Instant::now();
    let running = |rig: &Rig| {
        let stages = ["A", "B", "C"].map(|key| rig.ticket(key).stage);
        let running = stages
            .iter()
            .filter(|stage| **stage == TicketStage::Running);
        running.count()
    };
    while running(&rig) == 0 {
        rig.step().await;
        assert!(started.elapsed() < Duration::from_secs(20), "none started");
    }
    rig.steps().await;
    assert_eq!(running(&rig), 1);
    for key in ["A", "B", "C"] {
        let view = rig.view(key).await;
        if view["stage"] == "queued" {
            let kind = &view["waiting_for"]["kind"];
            assert_eq!(*kind, "requirement_slots", "{view}");
        }
    }
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_goes_on_after_this_machine_restarts() {
    let mut rig = Rig::on(peers::Grant::Spawn, Some("here.db"), true).await;
    let run = rig.sent("A", "code", json!({})).await;
    rig.report(run, json!({ "state": "progress", "summary": "Half way" }))
        .await;
    rig.until("A", "hears of it", |view| {
        view["last_report"]["summary"] == "Half way"
    })
    .await;
    // It goes on there while this machine is down.
    rig.restart("here.db").await;
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Done meanwhile").await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Running);
    let view = rig.stage("A", "review").await;
    assert_eq!(view["last_report"]["summary"], "Done meanwhile");
    assert_eq!(rig.row("A").run_id, run);
    assert_eq!(rig.branch("A"), head);
    assert_eq!(rig.reports("A").len(), 2);
    assert_eq!(rig.runs(), 1);

    // What is still to be cleaned up there is not forgotten either.
    let up = std::mem::replace(&mut rig.server, tokio::spawn(async {}));
    stop(up).await;
    rig.accept("A").await;
    rig.steps().await;
    rig.restart("here.db").await;
    assert_eq!(rig.row("A").state, RemoteDispatchState::Closing);
    (_, rig.server) = serve_at(&rig.there, rig.address.port()).await;
    rig.closed("A").await;
    rig.assert_gone(run);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_knows_after_a_restart_what_was_sent_and_what_was_not() {
    let mut rig = Rig::on(peers::Grant::Spawn, Some("here.db"), true).await;
    rig.break_calls().await;
    rig.fault("POST /start", Fault::AnswerLost);
    let input = rig.remote("A", "conclusion", json!({}));
    rig.approve(vec![input]).await;
    rig.until("A", "is asked for", |view| {
        view["remote"]["state"] == "starting"
    })
    .await;
    let run = rig.row("A").run_id;
    rig.restart("here.db").await;
    // It may be running there: it is not taken back.
    assert_eq!(rig.ticket("A").stage, TicketStage::Running);
    rig.heal();
    assert_eq!(rig.running("A").await, run);
    assert_eq!(rig.runs(), 1);

    // One that was only being prepared goes back to the queue.
    let mut row = rig.row("A");
    row.state = RemoteDispatchState::Placing;
    rig.here.state.store.save_remote_dispatch(&row).unwrap();
    rig.restart("here.db").await;
    let ticket = rig.ticket("A");
    assert_eq!(ticket.stage, TicketStage::Queued);
    assert_eq!(ticket.session_id, None);
    // The same id and the same request: it is that run again.
    assert_eq!(rig.running("A").await, run);
    assert_eq!(rig.runs(), 1);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_never_starts_a_client_for_a_stand_in() {
    let mut rig = Rig::new().await;
    let run = rig
        .sent("A", "conclusion", json!({ "task": "SIMULATE_STALL" }))
        .await;
    let session = rig.row("A").session_id;
    let app = || rig.here.app();
    for (method, path) in [
        ("POST", format!("/api/sessions/{session}/start")),
        ("POST", format!("/api/sessions/{session}/launch-plan")),
        ("DELETE", format!("/api/sessions/{session}")),
        (
            "POST",
            format!("/api/orchestrator/tickets/{}/restart", rig.ids["A"]),
        ),
    ] {
        let (status, said) = call(app(), method, &path, json!({})).await;
        assert!(!status.is_success(), "{method} {path}: {status} {said}");
        rig.assert_no_worker_here();
    }
    for action in [
        json!({ "action": "restart", "ticket_id": rig.ids["A"] }),
        json!({ "action": "restart", "ticket_id": rig.ids["A"], "message": "Again" }),
    ] {
        let said = agent_call(&rig.here, &rig.token, "tendly_ticket", action).await;
        assert_eq!(said["isError"], true, "{said}");
    }
    // Nor is it taken for one that ended, or cleaned up under its feet.
    crate::stall::sweep(&rig.here.state).await.unwrap();
    let now = chrono::Duration::zero();
    crate::worker_watchdog::sweep(&rig.here.state, now, now, 1, 1)
        .await
        .unwrap();
    rig.message("A", "Go on").await;
    rig.steps().await;
    let view = rig.view("A").await;
    assert_eq!(view["stage"], "running");
    assert_eq!(view["blocked"], Value::Null, "{view}");
    assert_eq!(view["watchdog_warning"], Value::Null, "{view}");
    let store = &rig.here.state.store;
    let kept = store.get_session(session).unwrap().unwrap();
    assert!(PathBuf::from(kept.checkout_path.unwrap()).is_dir());
    assert_eq!(rig.heard(run, "Go on"), 0, "its turn has not ended");
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_cleans_up_once_the_other_machine_is_back() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({})).await;
    let head = commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Done").await;
    rig.stage("A", "review").await;
    // What was not committed is not Tendly's to delete.
    fs::write(rig.worktree(run).join("notes.txt"), "mine").unwrap();
    rig.stop_there().await;
    rig.accept("A").await;
    let view = rig
        .until("A", "cannot reach it", |view| {
            view["remote"]["state"] == "closing" && !view["remote"]["problem"].is_null()
        })
        .await;
    assert_eq!(
        view["stage"], "delivered",
        "the ticket does not wait for it"
    );
    assert_eq!(view["remote"]["acknowledged"], false);
    (_, rig.server) = serve_at(&rig.there, rig.address.port()).await;
    let view = rig.closed("A").await;
    let kept = &view["remote"]["kept"];
    assert_eq!(view["remote"]["acknowledged"], true);
    assert!(kept.to_string().contains("notes.txt"), "{kept}");
    let said = view["remote"]["message"].as_str().unwrap();
    assert!(said.contains("It kept"), "{said}");
    assert!(rig.worktree(run).join("notes.txt").exists());
    assert_eq!(rig.branch("A"), head);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_cleans_up_a_delivered_ticket_whose_worker_asked_something_since() {
    let mut rig = Rig::new().await;
    let run = rig.sent("A", "code", json!({})).await;
    commit(&rig.worktree(run), "feature.txt", "good\n");
    rig.ready(run, "Done").await;
    rig.stage("A", "review").await;
    let head = commit(&rig.worktree(run), "extra.txt", "more\n");
    rig.report(
        run,
        json!({ "state": "waiting", "summary": "One thing", "question": "Also this?" }),
    )
    .await;
    rig.accept("A").await;
    rig.closed("A").await;
    // What it did beyond what was accepted is kept beside the ticket's branch.
    assert_ne!(rig.branch("A"), head);
    let repo = rig.here.path.join("repo");
    let late = format!("refs/heads/tendly/late-{run}");
    assert_eq!(git(&repo, &["rev-parse", &late]), head);
    rig.brain_told("is kept on branch").await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Delivered);
    rig.assert_gone(run);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_ends_the_run_of_a_cancelled_ticket() {
    let mut rig = Rig::new().await;
    let run = rig
        .sent("A", "code", json!({ "task": "SIMULATE_STALL" }))
        .await;
    commit(&rig.worktree(run), "half.txt", "half\n");
    let path = format!("/api/orchestrator/tickets/{}/cancel", rig.ids["A"]);
    let (status, said) = call(rig.here.app(), "POST", &path, json!({})).await;
    assert!(status.is_success(), "{said}");
    rig.closed("A").await;
    assert_eq!(rig.ticket("A").stage, TicketStage::Cancelled);
    assert!(!crate::agent::live(&rig.there.state, rig.worker(run)));
    rig.assert_gone(run);
    // Its commits came here first.
    let repo = rig.here.path.join("repo");
    assert!(git(&repo, &["log", "--all", "--format=%s"]).contains("half.txt"));
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_says_that_contact_is_lost_and_runs_nothing_anew() {
    let mut rig = Rig::faulty().await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    // Paired anew there, this machine is another one that has no such run.
    let refusal = json!({ "code": "not_found", "error": "No such run" });
    rig.fault(&format!("GET /{run}"), Fault::Refused(404, refusal));
    let lost = |view: &Value| view["remote"]["status"] == "lost";
    let view = rig.until("A", "is lost", lost).await;
    assert_eq!(view["stage"], "running", "neither over nor queued: {view}");
    assert_eq!(view["remote"]["reachable"], false);
    let said = view["remote"]["message"].as_str().unwrap();
    assert!(said.starts_with("Contact with"), "{said}");
    rig.brain_told("Contact with").await;
    rig.steps().await;
    assert_eq!(rig.row("A").run_id, run);
    // Should it know the run after all, it is followed as before.
    rig.heal();
    rig.until("A", "is there again", |view| {
        view["remote"]["status"] == "finished" && view["remote"]["reachable"] == true
    })
    .await;

    // Removed and paired again here, it goes by another id.
    let path = format!("/api/peers/{}", rig.machine);
    let (status, said) = call(rig.here.app(), "DELETE", &path, Value::Null).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    paired(&rig.here, &rig.there, rig.address, peers::Grant::Spawn).await;
    rig.until("A", "is lost", lost).await;
    rig.steps().await;
    assert_eq!(rig.row("A").run_id, run);
    assert_eq!(rig.runs(), 1);
    assert_eq!(rig.ticket("A").stage, TicketStage::Running);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_shows_an_interrupted_run_and_leaves_it_alone() {
    let mut rig = Rig::new().await;
    let run = rig
        .sent("A", "conclusion", json!({ "task": "SIMULATE_STALL" }))
        .await;
    rig.there.state.chats.shutdown_and_join().await;
    // Nothing had the time to say that the client ended.
    let (store, worker) = (&rig.there.state.store, rig.worker(run));
    store
        .set_session_status(worker, SessionStatus::Running)
        .unwrap();
    store.reconcile_after_restart_keeping(&[]).unwrap();
    crate::remote_runs::reconcile_after_restart(&rig.there.state)
        .await
        .unwrap();
    let view = rig
        .until("A", "is interrupted", |view| {
            view["remote"]["status"] == "interrupted"
        })
        .await;
    assert_eq!(view["stage"], "running", "{view}");
    assert_eq!(view["activity"], "stopped");
    rig.brain_told("The person decides").await;
    rig.message("A", "Hello?").await;
    rig.steps().await;
    // The message waits: it is not what goes on with the run.
    let store = &rig.here.state.store;
    let messages = store.dispatch_messages(run).unwrap();
    assert_eq!(messages[0].delivery, DispatchDelivery::Waiting);
    assert_eq!(rig.heard(run, "Hello?"), 0);
    assert_eq!(rig.view("A").await["remote"]["status"], "interrupted");
    assert_eq!(rig.runs(), 1);
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_looks_at_the_rules_of_planning_again() {
    let mut rig = Rig::new().await;
    limit(&rig.here, |settings| settings.paused = true).await;
    let input = rig.remote("A", "code", json!({}));
    rig.approve(vec![input]).await;
    // As an older version may have written it.
    let mut old = rig.ticket("A");
    old.isolated = false;
    rig.here.state.store.update_ticket(&old).unwrap();
    limit(&rig.here, |settings| settings.paused = false).await;
    rig.steps().await;
    let view = rig.view("A").await;
    assert_eq!(view["stage"], "queued");
    let why = view["blocked"].as_str().unwrap();
    assert!(why.contains("set isolated to true"), "{why}");
    assert_eq!(rig.runs(), 0);
    old.isolated = true;
    rig.here.state.store.update_ticket(&old).unwrap();
    rig.running("A").await;
    rig.end().await;
}

#[tokio::test]
async fn remote_dispatch_opens_the_worker_with_full_control_only() {
    let mut rig = Rig::on(peers::Grant::Control, None, true).await;
    let run = rig.sent("A", "conclusion", json!({})).await;
    let view = rig.view("A").await;
    assert_eq!(view["remote"]["can_open"], true, "{view}");
    assert_eq!(view["remote"]["session_id"], json!(rig.worker(run)));
    rig.end().await;
}
