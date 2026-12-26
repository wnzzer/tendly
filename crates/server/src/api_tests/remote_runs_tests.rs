//! Tickets one machine runs for another: two instances over real HTTP, with
//! the synthetic client of the chat tests as the worker.

use super::peer_tests::{listed, only, paired, proving, serve_at, stop};
use super::*;
use crate::agent::Caller;
use crate::ticket_bundle::{self, MAX_BUNDLE_BYTES, Outbound};

/// A machine with a ticket and one that runs it, with a commit both have.
struct Rig {
    here: Fixture,
    there: Fixture,
    address: SocketAddr,
    server: tokio::task::JoinHandle<()>,
    key: String,
    /// What `here` calls `there`.
    id: String,
    /// The commit both have.
    base: String,
    workspace: Uuid,
    endpoint: Uuid,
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

fn commit(repo: &std::path::Path, file: &str, content: &[u8]) -> String {
    fs::write(repo.join(file), content).unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", file]);
    git(repo, &["rev-parse", "HEAD"])
}

fn client(key: &str) -> impl Fn(reqwest::Method, String) -> reqwest::RequestBuilder {
    let key = key.to_owned();
    let client = reqwest::Client::new();
    move |method, url| {
        client
            .request(method, url)
            .header("x-tendly-client", "peer")
            .bearer_auth(&key)
    }
}

impl Rig {
    async fn new(grant: peers::Grant) -> Self {
        Self::on(grant, None).await
    }

    /// `database` keeps the running machine's store on disk, for a restart.
    async fn on(grant: peers::Grant, database: Option<&str>) -> Self {
        let (mut there, mut address, mut server) = proving().await;
        if let Some(name) = database {
            stop(server).await;
            there.state.store = Arc::new(Store::open(there.path.join(name)).unwrap());
            (address, server) = serve_at(&there, address.port()).await;
        }
        let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        let (id, key) = paired(&here, &there, address, grant).await;
        let theirs = there.path.join("repo");
        let base = commit(&theirs, "readme", b"shared\n");
        let mine = here.path.join("repo");
        git(&mine, &["fetch", "-q", theirs.to_str().unwrap()]);
        git(&mine, &["reset", "-q", "--hard", "FETCH_HEAD"]);
        let workspace = there
            .state
            .store
            .create_workspace("shared", theirs.to_str().unwrap())
            .unwrap()
            .id;
        let endpoint = there.endpoint("codex");
        Self {
            here,
            there,
            address,
            server,
            key,
            id,
            base,
            workspace,
            endpoint,
        }
    }

    async fn ask_as(&self, key: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        let method: reqwest::Method = method.parse().unwrap();
        let get = method == reqwest::Method::GET;
        let mut request = client(key)(method, format!("http://{}/api/peer/{path}", self.address));
        if !get {
            request = request.json(&body);
        }
        let answer = request.send().await.unwrap();
        let status = answer.status().as_u16();
        (status, answer.json().await.unwrap_or(Value::Null))
    }

    async fn ask(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.ask_as(&self.key, method, path, body).await
    }

    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, answer) = self.ask(method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {answer}");
        answer
    }

    /// Refused with this status and code.
    async fn refused(&self, method: &str, path: &str, body: Value, expected: (u16, &str)) -> Value {
        let (status, answer) = self.ask(method, path, body).await;
        assert_eq!(
            (status, answer["code"].as_str().unwrap_or_default()),
            expected,
            "{method} {path}: {answer}"
        );
        assert!(answer["error"].is_string(), "{answer}");
        answer
    }

    fn start_body(&self, task: &str) -> Value {
        json!({ "workspace_id": self.workspace, "commit": self.base, "title": "Fix it",
            "task": task, "provider": "codex", "endpoint_id": self.endpoint })
    }

    /// Start a run on the shared commit, and wait until its worker has the task.
    async fn start(&self, task: &str) -> (Uuid, Value) {
        let run = Uuid::new_v4();
        let path = format!("runs/{run}/start");
        let started = self.ok("POST", &path, self.start_body(task)).await;
        assert_eq!(started["created"], true);
        (
            run,
            self.until(run, |view| view["status"] != "starting").await,
        )
    }

    async fn view(&self, run: Uuid) -> Value {
        self.ok("GET", &format!("runs/{run}"), Value::Null).await
    }

    async fn until(&self, run: Uuid, holds: impl Fn(&Value) -> bool) -> Value {
        let started = std::time::Instant::now();
        loop {
            let view = self.view(run).await;
            if holds(&view) {
                return view;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "still {view}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn status(&self, run: Uuid, status: &str) -> Value {
        self.until(run, |view| view["status"] == status).await
    }

    fn session(view: &Value) -> Uuid {
        view["session_id"].as_str().unwrap().parse().unwrap()
    }

    fn worktree(&self, run: Uuid) -> PathBuf {
        let run = self.there.state.store.remote_run(run).unwrap().unwrap();
        run.worktree.unwrap().into()
    }

    /// What the worker says with `tendly_report`.
    async fn report(&self, session: Uuid, arguments: Value) -> std::result::Result<Value, String> {
        crate::agent_roles::report(&self.there.state, Caller::Session(session), &arguments)
            .await
            .map_err(|error| error.message)
    }

    /// The person at that machine answers what the client asks, which ends the
    /// synthetic client's turn.
    async fn approve(&self, session: Uuid) {
        let (status, answer) = self
            .local(
                "POST",
                &format!("/api/sessions/{session}/conversation/approval"),
                json!({ "request_id": "fixture-approval", "decision": "accept" }),
            )
            .await;
        assert!(status.is_success(), "{answer}");
    }

    /// A request of the person at the running machine.
    async fn local(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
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
        let response = self.there.app().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// Run a worker to the end: it commits `file`, says so, and its turn ends.
    async fn finished(&self, file: &str) -> (Uuid, Uuid, String) {
        let (run, _) = self.start("SIMULATE_APPROVAL").await;
        let session = Self::session(&self.status(run, "waiting_for_approval").await);
        let head = commit(&self.worktree(run), file, b"done\n");
        self.report(session, json!({ "state": "ready", "summary": "Done" }))
            .await
            .unwrap();
        self.approve(session).await;
        self.status(run, "finished").await;
        (run, session, head)
    }

    async fn bundle(&self, run: Uuid) -> reqwest::Response {
        let url = format!("http://{}/api/peer/runs/{run}/bundle", self.address);
        client(&self.key)(reqwest::Method::GET, url)
            .send()
            .await
            .unwrap()
    }

    /// Fetch the result and take it into this machine's `ticket` branch.
    async fn fetch(&self, run: Uuid) -> String {
        let answer = self.bundle(run).await;
        assert_eq!(answer.status(), 200);
        let head = answer.headers()["x-tendly-head"]
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(answer.headers()["x-tendly-base"], self.base.as_str());
        let bytes = answer.bytes().await.unwrap();
        let bundle = ticket_bundle::BundleFile::receive(&bytes[..], MAX_BUNDLE_BYTES)
            .await
            .unwrap();
        let repo = self.here.path.join("repo");
        ticket_bundle::import_result(&repo, run, &self.base, &head, &bundle, "ticket")
            .await
            .unwrap();
        assert_eq!(git(&repo, &["rev-parse", "ticket"]), head);
        head
    }

    async fn all_reports(&self, run: Uuid) -> Vec<Value> {
        let path = format!("runs/{run}/reports");
        let page = self.ok("GET", &path, Value::Null).await;
        page["reports"].as_array().unwrap().clone()
    }

    async fn acknowledge(&self, run: Uuid, head: &str) -> Value {
        let cursor = self.view(run).await["last_report_id"].clone();
        let path = format!("runs/{run}/acknowledge");
        self.ok(
            "POST",
            &path,
            json!({ "report_cursor": cursor, "head": head }),
        )
        .await
    }

    /// Nothing of a run is left in the repository there.
    fn assert_gone(&self, run: Uuid) {
        let repo = self.there.path.join("repo");
        assert_eq!(git(&repo, &["for-each-ref", "refs/tendly"]), "");
        let branch = format!("refs/heads/tendly/run-{run}");
        assert_eq!(git(&repo, &["for-each-ref", &branch]), "");
        assert!(!git(&repo, &["worktree", "list"]).contains(&run.to_string()));
    }

    fn sessions(&self) -> usize {
        self.there.state.store.list_sessions(None).unwrap().len()
    }

    /// End the machine, in good order or as a kill would, and start it again.
    async fn restart(&mut self, database: &str, killed: bool) {
        let server = std::mem::replace(&mut self.server, tokio::spawn(async {}));
        stop(server).await;
        if !killed {
            crate::remote_runs::shutting_down(&self.there.state).await;
        }
        self.there.state.chats.shutdown_and_join().await;
        // Connections and what they began hold the store a moment longer.
        for _ in 0..500 {
            if Arc::strong_count(&self.there.state.store) == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if killed {
            // Nothing had the time to say that the clients ended.
            for run in self.there.state.store.uncleaned_remote_runs().unwrap() {
                let session = run.session_id.unwrap();
                let running = SessionStatus::Running;
                let store = &self.there.state.store;
                store.set_session_status(session, running).unwrap();
            }
        }
        let database = self.there.path.join(database);
        self.there.reopen_chat_store(&database).await;
        let state = &self.there.state;
        state.store.reconcile_after_restart_keeping(&[]).unwrap();
        crate::stall::reconcile_after_restart(state).await.unwrap();
        crate::remote_runs::reconcile_after_restart(state)
            .await
            .unwrap();
        (_, self.server) = serve_at(&self.there, self.address.port()).await;
    }

    async fn end(self) {
        self.there.state.chats.shutdown().await;
        stop(self.server).await;
    }
}

#[tokio::test]
async fn a_ticket_goes_over_is_worked_on_and_comes_back_more_than_once() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let mine = rig.here.path.join("repo");
    let hello = rig.ok("GET", "hello", Value::Null).await;
    assert_eq!(hello["ticket_runs"], 1);
    assert_eq!(hello["peer_api"], 1);
    assert_eq!(listed(&rig.here).await["ticket_runs"], 1);

    // The ticket starts from a commit that machine does not have.
    let from = commit(&mine, "ticket.txt", b"to do\n");
    git(&mine, &["branch", "ticket"]);
    let reported = ticket_bundle::reported_commits(&mine).await.unwrap();
    let asked = json!({ "commit": from, "commits": reported, "provider": "codex",
        "endpoint_id": rig.endpoint });
    let ready = rig.ok("POST", "runs/prepare", asked.clone()).await;
    assert_eq!(ready["workspace"]["id"], json!(rig.workspace));
    assert_eq!(ready["has_commit"], false);
    assert_eq!(ready["have"], json!([rig.base]));
    assert_eq!(ready["endpoint"]["usable"], true, "{ready}");
    assert_eq!(ready["slot"]["available"], true);
    assert_eq!(ready["max_bundle_bytes"], json!(MAX_BUNDLE_BYTES));

    let run = Uuid::new_v4();
    let mut body = rig.start_body("SIMULATE_APPROVAL");
    body["commit"] = json!(from);
    let start = format!("runs/{run}/start");
    rig.refused("POST", &start, body.clone(), (409, "missing_commits"))
        .await;
    let have = [rig.base.clone()];
    let Outbound::Bundle(bundle) =
        ticket_bundle::pack_for_peer(&mine, &from, &have, MAX_BUNDLE_BYTES)
            .await
            .unwrap()
    else {
        panic!("a bundle is needed");
    };
    let bytes = fs::read(bundle.path()).unwrap();
    let url = format!(
        "http://{}/api/peer/runs/{run}/bundle?workspace={}&commit={from}",
        rig.address, rig.workspace
    );
    for _ in 0..2 {
        let sent = client(&rig.key)(reqwest::Method::PUT, url.clone())
            .body(bytes.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(sent.status(), 200, "{}", sent.text().await.unwrap());
    }
    assert_eq!(rig.view(run).await["status"], "received");

    let started = rig.ok("POST", &start, body).await;
    assert_eq!(started["created"], true);
    let view = rig.status(run, "waiting_for_approval").await;
    assert_eq!(
        view["approval"],
        json!({ "kind": "permission", "count": 1 })
    );
    let session = Rig::session(&view);
    let record = rig.there.state.store.get_session(session).unwrap().unwrap();
    assert!(record.title.starts_with("⇠ "), "{}", record.title);
    assert!(record.title.ends_with("Fix it"));
    assert_eq!(
        rig.there.state.store.session_role(session).unwrap(),
        Some(tendly_domain::AgentRole::Worker)
    );
    let work = rig.worktree(run);
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), from);
    assert!(fs::read_to_string(work.join("ticket.txt")).is_ok());

    // It cannot push, to a remote that would take it.
    let remote = rig.there.path.join("remote.git");
    git(&rig.there.path, &["init", "-q", "--bare", "remote.git"]);
    git(
        &work,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    let pushed = Command::new("git")
        .args(["push", "origin", "HEAD:refs/heads/main"])
        .current_dir(&work)
        .output()
        .unwrap();
    assert!(!pushed.status.success(), "pushes are refused");
    assert_eq!(git(&remote, &["for-each-ref"]), "");

    // Ready is for what can be fetched.
    fs::write(work.join("result.txt"), "one\n").unwrap();
    let ready = json!({ "state": "ready", "summary": "Done", "phase": "wrap_up" });
    let why = rig.report(session, ready.clone()).await.unwrap_err();
    assert!(
        why.contains("result.txt") && why.contains("Commit"),
        "{why}"
    );
    assert_eq!(rig.all_reports(run).await.len(), 0);
    let first = commit(&work, "result.txt", b"one\n");
    rig.report(session, ready.clone()).await.unwrap();
    rig.approve(session).await;
    let view = rig.status(run, "finished").await;
    assert_eq!(view["last_turn"], "completed");
    assert_eq!(view["reported"], true);
    assert_eq!(view["last_report_state"], "ready");
    assert_eq!(view["head"], json!(first));
    assert_eq!(view["uncommitted"], 0);
    assert_eq!(view["phase"], "wrap_up");

    let rig = Rig { base: from, ..rig };
    assert_eq!(rig.fetch(run).await, first);
    assert_eq!(rig.fetch(run).await, first, "as often as it is asked for");

    // Sent back for more, the same run goes on from there.
    let again = json!({ "message_id": Uuid::new_v4(), "text": "SIMULATE_APPROVAL once more" });
    let path = format!("runs/{run}/messages");
    let sent = rig.ok("POST", &path, again).await;
    assert_eq!(sent["delivery"], "delivered");
    rig.status(run, "waiting_for_approval").await;
    let second = commit(&work, "more.txt", b"two\n");
    rig.report(session, ready).await.unwrap();
    rig.approve(session).await;
    rig.status(run, "finished").await;
    assert_eq!(rig.fetch(run).await, second);

    // Only what the other machine really has is confirmed.
    let end = format!("runs/{run}/acknowledge");
    let last = rig.view(run).await["last_report_id"].clone();
    let early = json!({ "report_cursor": last.as_i64().unwrap() - 1, "head": second });
    let refused = rig.refused("POST", &end, early, (409, "not_final")).await;
    assert_eq!(refused["last_report_id"], last);
    let old = json!({ "report_cursor": last, "head": first });
    let refused = rig.refused("POST", &end, old, (409, "not_final")).await;
    assert_eq!(refused["head"], json!(second));
    assert!(work.exists());
    for _ in 0..2 {
        let ended = rig.acknowledge(run, &second).await;
        assert_eq!(ended["cleaned"], true, "{ended}");
    }
    assert!(!work.exists());
    rig.assert_gone(run);
    let answer = rig.bundle(run).await;
    assert_eq!(answer.status(), 409);
    let answer: Value = answer.json().await.unwrap();
    assert_eq!(answer["code"], "cleaned");
    assert_eq!(rig.all_reports(run).await.len(), 2, "still to be read");
    rig.end().await;
}

#[tokio::test]
async fn a_start_asked_for_again_or_at_once_is_one_start() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let run = Uuid::new_v4();
    let path = format!("runs/{run}/start");
    let body = rig.start_body("SIMULATE_STALL");
    // At once, and the answers of two of them are never read.
    let asks = (0..4).map(|_| rig.ask("POST", &path, body.clone()));
    let answers = futures_util::future::join_all(asks).await;
    assert!(
        answers.iter().all(|(status, _)| *status == 200),
        "{answers:?}"
    );
    let created = answers
        .iter()
        .filter(|(_, answer)| answer["created"] == true);
    assert_eq!(created.count(), 1);
    rig.status(run, "running").await;
    let again = rig.ok("POST", &path, body.clone()).await;
    assert_eq!(again["created"], false);
    assert_eq!(again["status"], "running");
    assert_eq!(rig.sessions(), 1);

    let mut other = body;
    other["task"] = json!("Something else");
    rig.refused("POST", &path, other, (409, "run_conflict"))
        .await;
    assert_eq!(rig.sessions(), 1);
    rig.end().await;
}

#[tokio::test]
async fn a_restart_leaves_a_run_interrupted_until_told_to_go_on() {
    let database = "runs.sqlite";
    let mut rig = Rig::on(peers::Grant::Spawn, Some(database)).await;
    let (run, _) = rig.start("SIMULATE_STALL").await;
    let session = Rig::session(&rig.status(run, "running").await);
    // Said while it worked: it waits for the turn to end.
    let messages = format!("runs/{run}/messages");
    let waiting = json!({ "message_id": Uuid::new_v4(), "text": "One more thing", "resume": true });
    let sent = rig.ok("POST", &messages, waiting).await;
    assert_eq!(sent["delivery"], "queued");
    let note = json!({ "state": "progress", "summary": "Half way",
        "notes": { "done": "half", "next": "the rest" } });
    assert_eq!(
        rig.report(session, note).await.unwrap()["notes_revision"],
        1
    );

    rig.restart(database, false).await;
    let view = rig.view(run).await;
    assert_eq!(view["status"], "interrupted", "{view}");
    assert_eq!(view["reason"], "restarted");
    assert_eq!(view["notes"]["next"], "the rest");
    assert_eq!(rig.all_reports(run).await.len(), 1);
    // By itself nothing goes on, not even with the message that waited.
    crate::scheduler::pass(&rig.there.state).await;
    let view = rig.view(run).await;
    assert_eq!(view["status"], "interrupted");
    assert_eq!(view["queued_messages"], 1);
    let refused = json!({ "message_id": Uuid::new_v4(), "text": "Go on" });
    rig.refused("POST", &messages, refused, (409, "interrupted"))
        .await;

    let go_on = json!({ "message_id": Uuid::new_v4(), "text": "SIMULATE_STALL", "resume": true });
    rig.ok("POST", &messages, go_on).await;
    rig.until(run, |view| view["status"] == "running").await;
    let said = rig.there.state.store.conversation(session).unwrap().events;
    let said = |text: &str| said.iter().filter(|event| event["text"] == text).count();
    assert_eq!(said("One more thing"), 1, "in the order they were sent");

    // After another restart it can still be cancelled and cleaned up.
    rig.restart(database, true).await;
    let view = rig.view(run).await;
    assert_eq!(view["status"], "interrupted", "{view}");
    assert_eq!(view["reason"], "restarted");
    let view = rig
        .ok("POST", &format!("runs/{run}/cancel"), json!({}))
        .await;
    assert_eq!(view["status"], "cancelled");
    let base = rig.base.clone();
    assert_eq!(rig.acknowledge(run, &base).await["cleaned"], true);
    rig.assert_gone(run);
    rig.end().await;
}

#[tokio::test]
async fn a_client_that_dies_or_a_start_that_fails_says_so() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, _) = rig.start("SIMULATE_EXIT").await;
    // The turn ends a moment before the client is gone.
    let view = rig
        .until(run, |view| view["reason"] == "client_exited")
        .await;
    assert_eq!(view["status"], "interrupted", "{view}");

    // A branch of that name is in the way of its worktree.
    let run = Uuid::new_v4();
    let repo = rig.there.path.join("repo");
    git(&repo, &["branch", &format!("tendly/run-{run}/x")]);
    let path = format!("runs/{run}/start");
    rig.ok("POST", &path, rig.start_body("Work")).await;
    let view = rig.status(run, "start_failed").await;
    assert!(view["error"].is_string(), "{view}");
    rig.end().await;
}

#[tokio::test]
async fn reports_are_read_by_cursor_without_a_gap_or_a_repeat() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, view) = rig.start("SIMULATE_STALL").await;
    let session = Rig::session(&view);
    for number in 0..5 {
        let said = json!({ "state": "progress", "summary": format!("step {number}") });
        rig.report(session, said).await.unwrap();
    }
    let question = json!({ "state": "waiting", "summary": "Stuck", "question": "A or B?",
        "options": ["A", "B"], "phase": "coding" });
    rig.report(session, question).await.unwrap();
    for (extra, why) in [
        (
            "operation",
            json!({ "id": Uuid::new_v4(), "name": "x", "receipt": "y" }),
        ),
        ("check", json!({ "run": "git status" })),
    ] {
        let mut said = json!({ "state": "waiting", "summary": "x", "question": "y" });
        said[extra] = why;
        let refused = rig.report(session, said).await.unwrap_err();
        assert!(refused.contains("of this machine"), "{refused}");
    }

    let page = async |after: &Value| {
        let path = format!("runs/{run}/reports?after={after}&limit=2");
        rig.ok("GET", &path, Value::Null).await
    };
    let (mut cursor, mut all) = (json!(0), Vec::new());
    loop {
        let read = page(&cursor).await;
        // The answer was lost: the same page comes again.
        assert_eq!(page(&cursor).await, read);
        all.extend(read["reports"].as_array().unwrap().clone());
        cursor = read["cursor"].clone();
        if read["more"] == false {
            break;
        }
    }
    let said: Vec<_> = all.iter().map(|report| &report["summary"]).collect();
    assert_eq!(
        said,
        ["step 0", "step 1", "step 2", "step 3", "step 4", "Stuck"]
    );
    assert_eq!(all[5]["options"], json!(["A", "B"]));
    assert_eq!(all[5]["phase"], "coding");
    let end = page(&cursor).await;
    assert_eq!((&end["reports"], &end["cursor"]), (&json!([]), &cursor));
    assert_eq!(rig.view(run).await["report_cursor"], cursor);
    // One far ahead of what there is claims nothing.
    let ahead = page(&json!(1_000_000)).await;
    assert_eq!(ahead["reports"], json!([]));
    assert_eq!(rig.view(run).await["report_cursor"], cursor);
    rig.end().await;
}

#[tokio::test]
async fn a_message_answers_a_question_once_however_often_it_is_sent() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, _) = rig.start("SIMULATE_APPROVAL").await;
    let session = Rig::session(&rig.status(run, "waiting_for_approval").await);
    let question = json!({ "state": "waiting", "summary": "Stuck", "question": "A or B?" });
    rig.report(session, question).await.unwrap();
    rig.approve(session).await;
    rig.status(run, "waiting_for_answer").await;

    let path = format!("runs/{run}/messages");
    let id = Uuid::new_v4();
    let answer = json!({ "message_id": id, "text": "Take A" });
    let asks = (0..3).map(|_| rig.ok("POST", &path, answer.clone()));
    for sent in futures_util::future::join_all(asks).await {
        assert_eq!(sent["delivery"], "delivered");
    }
    rig.until(run, |view| view["status"] != "waiting_for_answer")
        .await;
    let events = rig.there.state.store.conversation(session).unwrap().events;
    let times = events.iter().filter(|event| event["text"] == "Take A");
    assert_eq!(times.count(), 1);
    let other = json!({ "message_id": id, "text": "Take B" });
    rig.refused("POST", &path, other, (409, "message_conflict"))
        .await;
    for text in ["", "a\0b"] {
        let bad = json!({ "message_id": Uuid::new_v4(), "text": text });
        rig.refused("POST", &path, bad, (400, "invalid")).await;
    }
    rig.end().await;
}

#[tokio::test]
async fn a_message_sent_while_it_works_is_delivered_when_the_turn_ends() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, _) = rig.start("SIMULATE_APPROVAL").await;
    let session = Rig::session(&rig.status(run, "waiting_for_approval").await);
    let path = format!("runs/{run}/messages");
    let later = json!({ "message_id": Uuid::new_v4(), "text": "SIMULATE_STALL later" });
    let sent = rig.ok("POST", &path, later.clone()).await;
    assert_eq!(sent["delivery"], "queued");
    assert_eq!(
        rig.ok("POST", &path, later.clone()).await["delivery"],
        "queued"
    );
    rig.report(session, json!({ "state": "progress", "summary": "On it" }))
        .await
        .unwrap();
    rig.approve(session).await;
    crate::api_tests::orchestrator_tests::wait_for_worker_idle(&rig.there, session).await;
    crate::remote_runs::deliver_queued(&rig.there.state).await;
    assert_eq!(rig.ok("POST", &path, later).await["delivery"], "delivered");
    assert_eq!(rig.view(run).await["queued_messages"], 0);
    let events = rig.there.state.store.conversation(session).unwrap().events;
    let times = events
        .iter()
        .filter(|event| event["text"] == "SIMULATE_STALL later");
    assert_eq!(times.count(), 1);
    rig.end().await;
}

#[tokio::test]
async fn cancelling_stops_it_withdraws_what_it_asks_and_may_be_repeated() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, _) = rig.start("SIMULATE_APPROVAL").await;
    let session = Rig::session(&rig.status(run, "waiting_for_approval").await);
    let messages = format!("runs/{run}/messages");
    let queued = json!({ "message_id": Uuid::new_v4(), "text": "Too late" });
    rig.ok("POST", &messages, queued).await;
    let path = format!("runs/{run}/cancel");
    for _ in 0..2 {
        let view = rig.ok("POST", &path, json!({})).await;
        assert_eq!(view["status"], "cancelled");
        assert_eq!(view["queued_messages"], 0);
    }
    let state = &rig.there.state;
    assert!(crate::conversations::pending_permissions(state, session).is_empty());
    assert!(!state.chats.get(session).is_some_and(|chat| chat.running()));
    let more = json!({ "message_id": Uuid::new_v4(), "text": "Go on", "resume": true });
    rig.refused("POST", &messages, more, (409, "cancelled"))
        .await;
    // What it had done can still be fetched.
    let answer = rig.bundle(run).await;
    let answer: Value = answer.json().await.unwrap();
    assert_eq!(answer["changes"], false, "{answer}");
    assert_eq!(answer["head"], json!(rig.base));

    // One that is done can be cancelled too, and one never started.
    let (run, ..) = rig.finished("result").await;
    let path = format!("runs/{run}/cancel");
    assert_eq!(
        rig.ok("POST", &path, json!({})).await["status"],
        "cancelled"
    );
    rig.refused(
        "POST",
        &format!("runs/{}/cancel", Uuid::new_v4()),
        json!({}),
        (404, "not_found"),
    )
    .await;
    rig.end().await;
}

#[tokio::test]
async fn nothing_goes_before_it_is_confirmed_or_while_it_is_uncommitted() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (running, _) = rig.start("SIMULATE_STALL").await;
    let early = json!({ "report_cursor": 0 });
    let path = format!("runs/{running}/acknowledge");
    rig.refused("POST", &path, early, (409, "not_finished"))
        .await;

    let (run, session, head) = rig.finished("result").await;
    let work = rig.worktree(run);
    let state = &rig.there.state;
    let later = chrono::Utc::now() + chrono::Duration::days(30);
    crate::worktree_cleanup::sweep(state, later).await.unwrap();
    assert!(work.exists());
    let id = format!("/api/sessions/{session}");
    let (_, archived) = rig
        .local(
            "PATCH",
            &format!("{id}/archive"),
            json!({ "archived": true }),
        )
        .await;
    assert!(archived["archived_at"].is_string(), "{archived}");
    let (status, refused) = rig.local("DELETE", &id, Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(refused["error"].as_str().unwrap().contains("unpair"));

    fs::write(work.join("scratch"), "mine\n").unwrap();
    let ended = rig.acknowledge(run, &head).await;
    assert_eq!(ended["acknowledged"], true);
    assert_eq!(ended["cleaned"], false);
    assert_eq!(ended["kept"]["reason"], "uncommitted_changes");
    assert_eq!(ended["kept"]["files"], json!(["scratch"]));
    assert!(work.join("scratch").exists());
    fs::remove_file(work.join("scratch")).unwrap();
    assert_eq!(rig.acknowledge(run, &head).await["cleaned"], true);
    assert!(!work.exists());

    // Only its own: the run still going has all of its things.
    let repo = rig.there.path.join("repo");
    assert!(rig.worktree(running).exists());
    let kept = git(&repo, &["for-each-ref", "refs/tendly"]);
    assert!(kept.contains(&running.to_string()) && !kept.contains(&run.to_string()));
    rig.end().await;
}

#[tokio::test]
async fn a_machine_reaches_only_its_own_runs_and_only_when_allowed() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, _) = rig.start("SIMULATE_STALL").await;
    let other = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (_, key) = paired(&other, &rig.there, rig.address, peers::Grant::Control).await;
    let message = json!({ "message_id": Uuid::new_v4(), "text": "hi" });
    for (method, path, body) in [
        ("GET", format!("runs/{run}"), Value::Null),
        ("GET", format!("runs/{run}/reports"), Value::Null),
        ("GET", format!("runs/{run}/bundle"), Value::Null),
        ("POST", format!("runs/{run}/messages"), message),
        ("POST", format!("runs/{run}/cancel"), json!({})),
        ("POST", format!("runs/{run}/acknowledge"), json!({})),
    ] {
        let (status, answer) = rig.ask_as(&key, method, &path, body).await;
        assert_eq!(
            (status, &answer["code"]),
            (404, &json!("not_found")),
            "{path}"
        );
    }
    let start = format!("runs/{run}/start");
    let body = rig.start_body("SIMULATE_STALL");
    let (status, answer) = rig.ask_as(&key, "POST", &start, body).await;
    assert_eq!((status, &answer["code"]), (409, &json!("run_conflict")));
    // Nor is there a way in for a machine behind the one that is paired.
    let forwarded = format!("proxy/peer/runs/{run}");
    let (status, _) = rig.ask_as(&key, "GET", &forwarded, Value::Null).await;
    assert_eq!(status, 403);

    let viewer = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (_, key) = paired(&viewer, &rig.there, rig.address, peers::Grant::View).await;
    let asked = json!({ "commit": rig.base, "provider": "codex" });
    for (method, path, body) in [
        ("POST", "runs/prepare".to_owned(), asked),
        ("POST", start, rig.start_body("x")),
        ("GET", format!("runs/{run}"), Value::Null),
    ] {
        let (status, answer) = rig.ask_as(&key, method, &path, body).await;
        assert_eq!(
            (status, &answer["code"]),
            (403, &json!("not_allowed")),
            "{path}"
        );
    }
    let (status, _) = rig
        .ask_as("tdp_nobody", "GET", &format!("runs/{run}"), Value::Null)
        .await;
    assert_eq!(status, 401);
    assert_eq!(rig.view(run).await["status"], "running", "untouched");
    rig.end().await;
}

#[tokio::test]
async fn what_cannot_run_there_is_refused_with_a_reason() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let nowhere = "1".repeat(40);
    let asked = |commit: &str| {
        json!({ "commit": commit, "commits": [commit], "provider": "codex",
            "endpoint_id": rig.endpoint })
    };
    let refused = rig
        .refused(
            "POST",
            "runs/prepare",
            asked(&nowhere),
            (409, "no_repository"),
        )
        .await;
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("Add the repository")
    );

    // An endpoint that machine does not have.
    let run = Uuid::new_v4();
    let start = format!("runs/{run}/start");
    let mut body = rig.start_body("Work");
    body["endpoint_id"] = json!(Uuid::new_v4());
    let refused = rig
        .refused("POST", &start, body.clone(), (409, "endpoint_unavailable"))
        .await;
    assert_eq!(refused["reason"], "not_found");
    let mut unknown = asked(&rig.base);
    unknown["endpoint_id"] = body["endpoint_id"].clone();
    let answer = rig.ok("POST", "runs/prepare", unknown).await;
    assert_eq!(answer["endpoint"]["usable"], false);
    let text = answer.to_string();
    assert!(
        !text.contains("environment") && !text.contains("account"),
        "{text}"
    );

    // Nothing that is not what it says it is.
    for (field, value) in [
        ("commit", json!("HEAD")),
        ("commit", json!("--upload-pack=x")),
        ("title", json!("two\nlines")),
        ("title", json!("")),
        ("task", json!("nul\0")),
        ("task", json!("x".repeat(31 * 1024))),
        ("provider", json!("nobody")),
        ("push_to", json!("main")),
    ] {
        let mut body = rig.start_body("Work");
        body[field] = value;
        let (status, answer) = rig.ask("POST", &start, body).await;
        assert!(matches!(status, 400 | 422), "{field}: {status} {answer}");
        assert_eq!(answer["code"], "invalid");
    }
    rig.refused("GET", "runs/..%2Fx", Value::Null, (400, "invalid"))
        .await;

    // Its places: four a machine, whatever they are.
    let mut settings = crate::scheduler::settings(&rig.there.state);
    settings.slots = 8;
    crate::scheduler::save_settings(&rig.there.state, &settings)
        .await
        .unwrap();
    for _ in 0..4 {
        rig.start("SIMULATE_STALL").await;
    }
    let slot = rig.ok("POST", "runs/prepare", asked(&rig.base)).await["slot"].clone();
    assert_eq!(slot["available"], false);
    assert_eq!((&slot["running"], &slot["limit"]), (&json!(4), &json!(4)));
    let body = rig.start_body("Work");
    let refused = rig
        .refused("POST", &start, body.clone(), (409, "busy"))
        .await;
    assert_eq!(refused["reason"], "machine_limit");
    let spawn = json!({ "name": "tendly_spawn", "arguments": {
        "provider": "codex", "prompt": "hi", "workspace": "shared" } });
    let (_, spawned) = rig.ask("POST", "call", spawn).await;
    assert!(
        spawned["error"].as_str().unwrap().contains("still running"),
        "{spawned}"
    );
    settings.slots = 2;
    settings.paused = true;
    crate::scheduler::save_settings(&rig.there.state, &settings)
        .await
        .unwrap();
    let refused = rig.refused("POST", &start, body, (409, "busy")).await;
    assert_eq!(refused["reason"], "paused");
    let (status, _) = rig.ask("GET", &format!("runs/{run}"), Value::Null).await;
    assert_eq!(status, 404, "a refusal records nothing");
    rig.end().await;
}

#[tokio::test]
async fn only_the_code_may_be_large_and_not_without_limit() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let run = Uuid::new_v4();
    let url = format!(
        "http://{}/api/peer/runs/{run}/bundle?workspace={}&commit={}",
        rig.address, rig.workspace, rig.base
    );
    let chunk = axum::body::Bytes::from(vec![0u8; 1024 * 1024]);
    let pieces =
        futures_util::stream::iter((0..65).map(move |_| Ok::<_, std::io::Error>(chunk.clone())));
    // Once without saying how much is coming, once saying it.
    let sent = client(&rig.key)(reqwest::Method::PUT, url.clone())
        .body(reqwest::Body::wrap_stream(pieces))
        .send()
        .await;
    if let Ok(answer) = sent {
        assert_eq!(answer.status(), 413);
        let answer: Value = answer.json().await.unwrap();
        assert_eq!(answer["code"], "too_large");
    }
    let said = client(&rig.key)(reqwest::Method::PUT, url)
        .body(vec![0u8; 65 * 1024 * 1024])
        .send()
        .await;
    if let Ok(answer) = said {
        assert_eq!(answer.status(), 413);
    }
    let (status, _) = rig.ask("GET", &format!("runs/{run}"), Value::Null).await;
    assert_eq!(status, 404, "nothing of it is recorded");

    // Everything else keeps the limit it had.
    let long = "x".repeat(4 * 1024 * 1024);
    let body = json!({ "message_id": Uuid::new_v4(), "text": long });
    let url = format!("http://{}/api/peer/runs/{run}/messages", rig.address);
    let answer = client(&rig.key)(reqwest::Method::POST, url)
        .json(&body)
        .send()
        .await;
    if let Ok(answer) = answer {
        assert_eq!(answer.status(), 413);
    }
    rig.end().await;
}

#[tokio::test]
async fn a_bundle_over_the_usual_limit_goes_through_the_channel() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let mine = rig.here.path.join("repo");
    let (mut noise, mut seed) = (Vec::new(), 7u64);
    while noise.len() < 5 * 1024 * 1024 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        noise.extend_from_slice(&(seed >> 16).to_le_bytes()[..4]);
    }
    let from = commit(&mine, "noise.bin", &noise);
    let have = [rig.base.clone()];
    let packed = ticket_bundle::pack_for_peer(&mine, &from, &have, MAX_BUNDLE_BYTES)
        .await
        .unwrap();
    let Outbound::Bundle(bundle) = packed else {
        panic!("a bundle is needed");
    };
    assert!(bundle.size() > 3 * 1024 * 1024);
    let through = async |method: reqwest::Method, path: String, body: Option<Vec<u8>>| {
        let mut walk = crate::peer_route::Walk::new(&rig.here.state, &only(&rig.here));
        let route = walk.next().await.unwrap();
        let mut request = client(&route.secret)(method, format!("{}api/peer/{path}", route.base));
        if let Some(body) = body {
            request = request.body(body);
        }
        let channel = route.channel.expect("an encrypted channel");
        channel.send(request.build().unwrap()).await.unwrap()
    };
    let run = Uuid::new_v4();
    let path = format!(
        "runs/{run}/bundle?workspace={}&commit={from}",
        rig.workspace
    );
    let bytes = fs::read(bundle.path()).unwrap();
    let sent = through(reqwest::Method::PUT, path, Some(bytes)).await;
    assert_eq!(sent.status(), 200, "{}", sent.text().await.unwrap());
    let mut body = rig.start_body("SIMULATE_APPROVAL");
    body["commit"] = json!(from);
    rig.ok("POST", &format!("runs/{run}/start"), body).await;
    rig.status(run, "waiting_for_approval").await;
    noise.reverse();
    let head = commit(&rig.worktree(run), "noise.bin", &noise);

    // And back.
    let answer = through(reqwest::Method::GET, format!("runs/{run}/bundle"), None).await;
    assert_eq!(answer.status(), 200);
    assert_eq!(answer.headers()["x-tendly-head"], head.as_str());
    let bytes = answer.bytes().await.unwrap();
    assert!(bytes.len() > 3 * 1024 * 1024);
    let bundle = ticket_bundle::BundleFile::receive(&bytes[..], MAX_BUNDLE_BYTES)
        .await
        .unwrap();
    git(&mine, &["branch", "ticket", &from]);
    ticket_bundle::import_result(&mine, run, &from, &head, &bundle, "ticket")
        .await
        .unwrap();
    assert_eq!(git(&mine, &["rev-parse", "ticket"]), head);
    rig.end().await;
}

#[tokio::test]
async fn an_older_machine_is_known_by_what_it_does_not_say() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    assert_eq!(listed(&rig.here).await["ticket_runs"], 1);
    stop(rig.server).await;
    // As it was before: the greeting without the field, and none of the calls.
    // It said so itself when it was paired, so it is called without a channel.
    let app = axum::Router::new().route(
        "/api/peer/hello",
        axum::routing::get(|| async {
            axum::Json(json!({ "name": "old", "version": "0.1.174", "peer_api": 1,
                "grant": "spawn" }))
        }),
    );
    let listener = super::peer_tests::listen(rig.address).await;
    let old = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    rig.here
        .state
        .peers
        .amend(rig.id.parse().unwrap(), |peer| peer.old = Some(true));
    let machine = listed(&rig.here).await;
    assert_eq!(machine["online"], true, "{machine}");
    assert_eq!(machine["ticket_runs"], 0);
    assert!(machine.get("problem").is_none(), "still the same peer API");
    stop(old).await;
    rig.there.state.chats.shutdown().await;
}

#[tokio::test]
async fn the_person_there_can_always_stop_it() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, view) = rig.start("SIMULATE_STALL").await;
    let session = Rig::session(&view);
    let messages = format!("runs/{run}/messages");
    let queued = json!({ "message_id": Uuid::new_v4(), "text": "And this", "resume": true });
    assert_eq!(
        rig.ok("POST", &messages, queued).await["delivery"],
        "queued"
    );

    let path = format!("/api/sessions/{session}/stop");
    let (status, stopped) = rig.local("POST", &path, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    let state = &rig.there.state;
    let running = || state.chats.get(session).is_some_and(|chat| chat.running());
    assert!(!running());
    // Neither what was sent before nor the scheduler starts it again.
    crate::scheduler::pass(state).await;
    crate::remote_runs::deliver_queued(state).await;
    assert!(!running());
    let view = rig.view(run).await;
    assert_eq!(view["status"], "interrupted", "{view}");
    assert_eq!(view["queued_messages"], 1);
    assert!(rig.worktree(run).exists(), "its work stays");

    // With less allowed, the other machine cannot go on with it either.
    let peer = state.peers.list()[0].id;
    let less = json!({ "grant": "view" });
    let (status, _) = rig.local("PUT", &format!("/api/peers/{peer}"), less).await;
    assert_eq!(status, StatusCode::OK);
    let more = json!({ "message_id": Uuid::new_v4(), "text": "Go on", "resume": true });
    rig.refused("POST", &messages, more, (403, "not_allowed"))
        .await;
    assert!(!running());
    rig.end().await;
}

#[tokio::test]
async fn unpairing_puts_away_what_that_machine_left_but_not_uncommitted_work() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let repo = rig.there.path.join("repo");
    let (done, done_session, head) = rig.finished("result").await;
    let (idle, view) = rig.start("SIMULATE_STALL").await;
    let idle_session = Rig::session(&view);
    let (dirty, view) = rig.start("SIMULATE_STALL").await;
    let dirty_session = Rig::session(&view);
    let trees = [done, idle, dirty].map(|run| rig.worktree(run));
    fs::write(trees[2].join("draft"), "not committed\n").unwrap();

    let peer = rig.there.state.peers.list()[0].id;
    let (status, _) = rig
        .local("DELETE", &format!("/api/peers/{peer}"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let state = &rig.there.state;
    let put_away = async |run: Uuid| {
        for _ in 0..1000 {
            let run = state.store.remote_run(run).unwrap().unwrap();
            if run.cleaned_at.is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{run} was not put away");
    };
    put_away(done).await;
    put_away(idle).await;
    // Its turn is the last: wait until its client was stopped.
    for _ in 0..500 {
        if !state
            .chats
            .get(dirty_session)
            .is_some_and(|chat| chat.running())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    for session in [done_session, idle_session, dirty_session] {
        assert!(!state.chats.get(session).is_some_and(|chat| chat.running()));
    }
    assert!(!trees[0].exists() && !trees[1].exists());
    // Commits nobody fetched are on their branch still.
    let branch = |run: Uuid| format!("refs/heads/tendly/run-{run}");
    assert_eq!(git(&repo, &["rev-parse", &branch(done)]), head);
    assert_eq!(git(&repo, &["for-each-ref", &branch(idle)]), "");
    assert_eq!(
        fs::read_to_string(trees[2].join("draft")).unwrap(),
        "not committed\n"
    );
    assert!(
        state
            .store
            .remote_run(dirty)
            .unwrap()
            .unwrap()
            .cleaned_at
            .is_none()
    );

    // The sessions can be deleted now. The one with a draft leaves it where it
    // is, and goes with the rest once the person has dealt with that.
    let delete = async |session: Uuid| {
        let path = format!("/api/sessions/{session}");
        let archive = json!({ "archived": true });
        rig.local("PATCH", &format!("{path}/archive"), archive)
            .await;
        let (status, answer) = rig.local("DELETE", &path, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    };
    delete(dirty_session).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(trees[2].join("draft").exists());
    fs::remove_file(trees[2].join("draft")).unwrap();
    delete(idle_session).await;
    put_away(dirty).await;
    assert!(!trees[2].exists());
    assert_eq!(git(&repo, &["for-each-ref", "refs/tendly"]), "");
    delete(done_session).await;
    rig.end().await;
}
