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

    // The message that waited is a turn of its own, over at once. The restart is
    // to cut off the one after it, so that one has to be at work first.
    let started = std::time::Instant::now();
    loop {
        crate::scheduler::pass(&rig.there.state).await;
        let view = rig.view(run).await;
        if view["queued_messages"] == 0 && view["status"] == "running" {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(60), "still {view}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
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

/// The conversation has the message before the client works on it, as when a
/// worker is reminded to report right after its turn: nothing was interrupted.
#[tokio::test]
async fn a_message_on_its_way_to_the_client_is_no_interruption() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, session, _) = rig.finished("result.txt").await;
    let state = &rig.there.state;
    let handing_over = state.operations.lock().await;
    let message = json!({
        "type": "message", "role": "user", "id": Uuid::new_v4(), "text": "Report now",
    });
    crate::conversations::persist(state, session, message)
        .await
        .map_err(|error| error.message)
        .unwrap();
    let mut asked = Box::pin(rig.view(run));
    let early = tokio::time::timeout(Duration::from_millis(300), &mut asked).await;
    assert!(early.is_err(), "said before it is known: {early:?}");
    state.chats.get(session).unwrap().busy_for_test(true);
    drop(handing_over);
    let view = asked.await;
    assert_eq!(view["status"], "running", "{view}");
    // The same without anyone at it is one.
    state.chats.get(session).unwrap().busy_for_test(false);
    assert_eq!(rig.view(run).await["status"], "interrupted");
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
async fn unpairing_stops_what_that_machine_left_and_leaves_the_rest_to_the_person() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let repo = rig.there.path.join("repo");
    let (confirmed, _, head) = rig.finished("confirmed").await;
    fs::write(rig.worktree(confirmed).join("scratch"), "mine\n").unwrap();
    assert_eq!(rig.acknowledge(confirmed, &head).await["cleaned"], false);
    let (done, done_session, head) = rig.finished("result").await;
    let (idle, view) = rig.start("SIMULATE_STALL").await;
    let idle_session = Rig::session(&view);
    let (dirty, view) = rig.start("SIMULATE_STALL").await;
    let dirty_session = Rig::session(&view);
    let runs = [done, idle, dirty, confirmed];
    let trees = runs.map(|run| rig.worktree(run));
    fs::write(trees[2].join("draft"), "not committed\n").unwrap();
    let held = rig.cleanup_reasons(&trees[0]).await;
    assert!(held.contains(&"ticket_active".to_owned()), "{held:?}");

    let peer = rig.there.state.peers.list()[0].id;
    let (status, _) = rig
        .local("DELETE", &format!("/api/peers/{peer}"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let state = &rig.there.state;
    let record = |run: Uuid| state.store.remote_run(run).unwrap().unwrap();
    let settled = async |holds: &dyn Fn() -> bool| {
        for _ in 0..1000 {
            if holds() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("it did not settle");
    };
    let sessions = [done_session, idle_session, dirty_session];
    settled(&|| {
        runs.iter()
            .all(|run| record(*run).state == tendly_persistence::RemoteRunState::Cancelled)
            && !sessions
                .iter()
                .any(|id| state.chats.get(*id).is_some_and(|chat| chat.running()))
    })
    .await;

    // Neither this nor a start without that machine deletes any of it, though
    // it was confirmed and nothing keeps it any more.
    let branch = |run: Uuid| format!("refs/heads/tendly/run-{run}");
    let all_there = || {
        for (run, tree) in runs.iter().zip(&trees) {
            assert!(tree.exists(), "{run}");
            assert_ne!(git(&repo, &["for-each-ref", &branch(*run)]), "");
            let reference = format!("refs/tendly/run/{run}");
            assert_ne!(git(&repo, &["for-each-ref", &reference]), "");
            assert!(record(*run).cleaned_at.is_none());
        }
    };
    fs::remove_file(trees[3].join("scratch")).unwrap();
    crate::remote_runs::reconcile_after_restart(state)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let later = chrono::Utc::now() + chrono::Duration::days(30);
    crate::worktree_cleanup::sweep(state, later).await.unwrap();
    all_there();

    // It was stopped once. What the person goes on with here is theirs.
    let mine = "SIMULATE_STALL mine".to_owned();
    crate::conversations::say_once(state, dirty_session, Uuid::new_v4(), mine)
        .await
        .unwrap();
    crate::remote_runs::left_behind(state);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(state.chats.get(dirty_session).unwrap().running());
    state.chats.stop(dirty_session).await.unwrap();

    // The person sees them all among the worktrees to clean up.
    for tree in &trees {
        let reasons = rig.cleanup_reasons(tree).await;
        assert_eq!(reasons, ["not_managed"], "{tree:?}");
    }
    // The person can delete the sessions and worktrees now, one with
    // uncommitted work only after dealing with that.
    for session in sessions {
        let path = format!("/api/sessions/{session}");
        let archive = json!({ "archived": true });
        rig.local("PATCH", &format!("{path}/archive"), archive)
            .await;
        let (status, answer) = rig.local("DELETE", &path, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }
    assert!(!trees[1].exists(), "nothing was in it");
    assert!(trees[0].exists() && trees[2].join("draft").exists());
    let delete = async |tree: &PathBuf| {
        let path = tree.to_str().unwrap();
        let confirm = crate::worktree_cleanup::confirmation(path).await.unwrap();
        let path = json!({ "path": path, "confirm": confirm });
        let url = format!(
            "/api/workspaces/{}/git/worktrees/remove",
            record(done).workspace_id
        );
        rig.local("POST", &url, path).await.0
    };
    assert_ne!(delete(&trees[2]).await, StatusCode::OK);
    assert!(trees[2].join("draft").exists());
    fs::remove_file(trees[2].join("draft")).unwrap();
    for tree in [&trees[0], &trees[2], &trees[3]] {
        assert_eq!(delete(tree).await, StatusCode::OK);
        assert!(!tree.exists());
    }
    assert_eq!(git(&repo, &["rev-parse", &branch(done)]), head);
    rig.end().await;
}

/// Cleaning up many branches asks what deleting one asks.
#[tokio::test]
async fn a_branch_not_taken_yet_is_left_by_the_clean_up_of_many() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, _, _) = rig.finished("result").await;
    let repo = rig.there.path.join("repo");
    let branch = crate::remote_runs::branch_of(run);
    let peer = rig.there.state.peers.list()[0].clone();
    // Merged there, and checked out nowhere: only the run is a reason to keep it.
    git(&repo, &["merge", "-q", "--ff-only", &branch]);
    git(&rig.worktree(run), &["checkout", "-q", "--detach"]);
    git(&repo, &["branch", "other"]);
    let url = format!("/api/workspaces/{}/git/branches/cleanup", rig.workspace);
    let listed = async || {
        let (status, found) = rig.local("GET", &url, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{found}");
        let names = found["branches"].as_array().unwrap().iter();
        let names: Vec<_> = names.map(|one| one["name"].clone()).collect();
        (found["base"].clone(), names)
    };
    let (base, names) = listed().await;
    assert_eq!(names, ["other"]);
    let clean = |branches: Vec<&str>| {
        let worktrees: serde_json::Map<_, _> = branches
            .iter()
            .map(|name| ((*name).to_owned(), Value::Null))
            .collect();
        json!({ "branches": branches, "confirmed": { "base": base, "worktrees": worktrees } })
    };
    let both = clean(vec!["other", &branch]);
    let (status, said) = rig.local("POST", &url, both).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    let result = |name: &str| {
        let results = said["results"].as_array().unwrap();
        results.iter().find(|one| one["name"] == name).unwrap()
    };
    assert_eq!(result("other")["removed"], true, "{said}");
    assert_eq!(result(&branch)["removed"], false, "{said}");
    let one = json!({ "branch": branch, "force": true });
    let single = format!("/api/workspaces/{}/git/branches/delete", rig.workspace);
    let (status, refused) = rig.local("POST", &single, one).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(result(&branch)["reason"], refused["error"]);
    assert!(refused["error"].as_str().unwrap().contains(&peer.name));
    assert_ne!(git(&repo, &["branch", "--list", &branch]), "");

    // Once that machine cannot take it any more, it goes like any other.
    let (status, _) = rig
        .local("DELETE", &format!("/api/peers/{}", peer.id), Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(listed().await.1, [branch.as_str()]);
    let (status, said) = rig.local("POST", &url, clean(vec![&branch])).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(said["results"][0]["removed"], true, "{said}");
    assert_eq!(git(&repo, &["branch", "--list", &branch]), "");
    rig.end().await;
}

#[tokio::test]
async fn what_was_not_taken_yet_is_put_away_by_hand_only_once_unpaired() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, session, _) = rig.finished("result").await;
    let tree = rig.worktree(run);
    let repo = rig.there.path.join("repo");
    let branch = crate::remote_runs::branch_of(run);
    let peer = rig.there.state.peers.list()[0].clone();
    let confirm = crate::worktree_cleanup::confirmation(tree.to_str().unwrap())
        .await
        .unwrap();
    let git_url = format!("/api/workspaces/{}/git", rig.workspace);
    let task = format!("/api/sessions/{session}/task");
    let close = json!({ "discard": true, "confirm": confirm });
    let remove = json!({ "path": tree, "confirm": confirm });
    let tries = [
        (format!("{task}/merge"), json!({ "confirm": confirm })),
        (format!("{task}/close"), close.clone()),
        (format!("{git_url}/worktrees/remove"), remove.clone()),
        (
            format!("{git_url}/branches/rename"),
            json!({ "from": branch, "to": "mine" }),
        ),
        (
            format!("{git_url}/branches/delete"),
            json!({ "branch": branch, "force": true }),
        ),
    ];
    for (url, body) in &tries {
        let (status, said) = rig.local("POST", url, body.clone()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{url}: {said}");
        let why = said["error"].as_str().unwrap();
        for part in [&*peer.name, "Cancel the ticket there", "unpair"] {
            assert!(why.contains(part), "{url}: {why}");
        }
    }
    assert!(tree.exists());
    assert_ne!(git(&repo, &["branch", "--list", &branch]), "");
    // Another branch and worktree are the person's as before.
    git(&repo, &["branch", "other"]);
    let (status, said) = rig
        .local(
            "POST",
            &format!("{git_url}/branches/delete"),
            json!({ "branch": "other", "force": true }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{said}");

    let (status, _) = rig
        .local("DELETE", &format!("/api/peers/{}", peer.id), Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, said) = rig.local("POST", &tries[1].0, close).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert!(!tree.exists());
    assert_eq!(git(&repo, &["branch", "--list", &branch]), "");
    rig.end().await;
}

#[tokio::test]
async fn a_worktree_that_is_not_the_runs_own_is_never_deleted() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let repo = rig.there.path.join("repo");
    // The person took the branch over: once elsewhere, once at the same path.
    for same_place in [false, true] {
        let (run, _, head) = rig.finished(&format!("result-{same_place}")).await;
        let branch = format!("tendly/run-{run}");
        let first = rig.worktree(run);
        let place = if same_place {
            first.clone()
        } else {
            rig.there.path.join("mine")
        };
        let session = rig.view(run).await["session_id"].clone();
        rig.there
            .state
            .chats
            .stop(session.as_str().unwrap().parse().unwrap())
            .await
            .unwrap();
        git(&repo, &["worktree", "remove", first.to_str().unwrap()]);
        git(
            &repo,
            &["worktree", "add", "-q", place.to_str().unwrap(), &branch],
        );
        let ended = rig.acknowledge(run, &head).await;
        assert_eq!(ended["cleaned"], false, "{ended}");
        assert_eq!(ended["kept"]["reason"], "unknown_worktree", "{ended}");
        assert!(place.join(".git").exists());
        assert_eq!(git(&repo, &["rev-parse", &branch]), head);

        // Gone, the rest of the run can go too.
        git(&repo, &["worktree", "remove", place.to_str().unwrap()]);
        assert_eq!(rig.acknowledge(run, &head).await["cleaned"], true);
        rig.assert_gone(run);
    }
    rig.end().await;
}

#[tokio::test]
async fn a_worktree_put_in_the_place_of_the_runs_own_meanwhile_is_kept() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let repo = rig.there.path.join("repo");
    let (run, _, head) = rig.finished("result").await;
    let work = rig.worktree(run);
    let branch = format!("tendly/run-{run}");
    // Found to be the run's own, and then another one: same path, same branch,
    // same commit and nothing in it.
    let (at, on, from) = (work.clone(), branch.clone(), repo.clone());
    crate::worktree_cleanup::STEPS.lock().unwrap().insert(
        (work.to_str().unwrap().to_owned(), "sealing"),
        Box::new(move || {
            git(&from, &["worktree", "remove", at.to_str().unwrap()]);
            git(&from, &["worktree", "add", "-q", at.to_str().unwrap(), &on]);
        }),
    );
    let ended = rig.acknowledge(run, &head).await;
    assert_eq!(ended["cleaned"], false, "{ended}");
    assert_eq!(ended["kept"]["reason"], "unknown_worktree", "{ended}");
    assert!(work.join(".git").exists());
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&repo, &["rev-parse", &branch]), head);
    rig.end().await;
}

/// A pairing asked for by a machine reached at `url`.
async fn pair_again(rig: &Rig, url: &str) {
    let code = rig.there.state.peers.invite(peers::Grant::Spawn);
    let key = "k".repeat(40);
    let asked = json!({ "name": "again", "url": url, "token": key, "grant": "view",
        "peer_api": 1, "code": code });
    let (status, answer) = rig.ask_as("", "POST", "pair", asked).await;
    assert_eq!(status, 200, "{answer}");
}

#[tokio::test]
async fn pairing_again_stops_the_runs_of_the_pairing_it_replaces() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let state = &rig.there.state;
    let url = "http://192.0.2.7:8787/";
    let before = state.peers.list()[0].id;
    state
        .peers
        .amend(before, |peer| peer.url = Some(url.to_owned()));
    let (run, view) = rig.start("SIMULATE_APPROVAL").await;
    let session = Rig::session(&view);
    rig.status(run, "waiting_for_approval").await;
    let work = rig.worktree(run);

    pair_again(&rig, url).await;
    let machines = state.peers.list();
    assert!(machines.len() == 1 && machines[0].id != before);
    let started = std::time::Instant::now();
    while state.chats.get(session).is_some_and(|chat| chat.running()) {
        assert!(started.elapsed() < Duration::from_secs(10), "still running");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let record = state.store.remote_run(run).unwrap().unwrap();
    assert_eq!(record.state, tendly_persistence::RemoteRunState::Cancelled);
    assert!(crate::conversations::pending_permissions(state, session).is_empty());
    let working = crate::remote_runs::working(state).await.unwrap();
    assert!(working.is_empty(), "its place is free");
    // What it did stays, and is the person's to delete.
    assert!(work.exists() && record.cleaned_at.is_none());
    let repo = rig.there.path.join("repo");
    git(&repo, &["rev-parse", &format!("tendly/run-{run}")]);
    git(&repo, &["rev-parse", &format!("refs/tendly/run/{run}")]);
    assert_eq!(rig.cleanup_reasons(&work).await, ["not_managed"]);
    rig.end().await;
}

#[tokio::test]
async fn pairings_that_cannot_be_read_are_not_taken_for_none() {
    let mut rig = Rig::new(peers::Grant::Spawn).await;
    let (run, session, head) = rig.finished("result").await;
    let work = rig.worktree(run);
    let file = rig.there.state.peers.file().to_owned();
    let saved = fs::read_to_string(&file).unwrap();
    let folder = file.parent().unwrap().to_owned();
    fs::write(&file, &saved[..saved.len() / 2]).unwrap();
    rig.there.state.peers = peers::Peers::new(&folder);
    let state = &rig.there.state;
    assert!(state.peers.unread() && state.peers.list().is_empty());
    crate::remote_runs::reconcile_after_restart(state)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let record = || state.store.remote_run(run).unwrap().unwrap();
    assert_eq!(record().state, tendly_persistence::RemoteRunState::Running);
    assert!(
        crate::remote_runs::keeps_session(state, session)
            .await
            .unwrap()
    );
    let held = rig.cleanup_reasons(&work).await;
    assert!(held.contains(&"ticket_active".to_owned()), "{held:?}");
    // Nothing that adds no machine writes over it.
    state.peers.amend(Uuid::new_v4(), |_| {});
    assert_eq!(fs::read_to_string(&file).unwrap().len(), saved.len() / 2);

    // Readable again, it is as it was.
    fs::write(&file, &saved).unwrap();
    state.peers.amend(Uuid::new_v4(), |_| {});
    assert!(!state.peers.unread());
    assert_eq!(state.peers.list().len(), 1);

    // Pairing with it damaged keeps the damaged one, and settles who is paired.
    fs::write(&file, "[{").unwrap();
    rig.there.state.peers = peers::Peers::new(&folder);
    let state = &rig.there.state;
    let server = std::mem::replace(&mut rig.server, tokio::spawn(async {}));
    stop(server).await;
    (_, rig.server) = serve_at(&rig.there, rig.address.port()).await;
    pair_again(&rig, "http://192.0.2.7:8787/").await;
    assert!(!state.peers.unread());
    let aside = fs::read_dir(&folder).unwrap().flatten().find(|entry| {
        let name = entry.file_name();
        name.to_string_lossy().starts_with("peers.json.unreadable-")
    });
    assert_eq!(fs::read_to_string(aside.unwrap().path()).unwrap(), "[{");
    assert!(
        !crate::remote_runs::keeps_session(state, session)
            .await
            .unwrap()
    );
    assert!(work.exists());
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), head);
    rig.end().await;
}

#[tokio::test]
async fn what_git_does_not_show_is_told_and_kept() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, _, _) = rig.finished("result").await;
    let work = rig.worktree(run);
    let head = commit(
        &work,
        ".gitignore",
        b".env.local\ndist/\ntarget/\nnode_modules/\n",
    );
    // What a build makes again is no reason to keep it.
    for built in ["target", "web/node_modules"] {
        fs::create_dir_all(work.join(built)).unwrap();
        fs::write(work.join(built).join("made"), "again\n").unwrap();
    }
    let view = rig.view(run).await;
    assert_eq!(view["uncommitted"], 0, "{view}");
    fs::write(work.join(".env.local"), "ONLY=here\n").unwrap();
    fs::create_dir(work.join("dist")).unwrap();
    fs::write(work.join("dist/report"), "found\n").unwrap();
    git(&work, &["update-index", "--assume-unchanged", "readme"]);
    fs::write(work.join("readme"), "changed\n").unwrap();
    let view = rig.view(run).await;
    assert_eq!(view["ignored_files"], 2, "{view}");
    assert_eq!(view["hidden_changes"], 1, "{view}");
    assert_eq!(view["uncommitted"], 3, "{view}");

    let kept = async |reason: &str, files: Value| {
        let ended = rig.acknowledge(run, &head).await;
        assert_eq!(ended["cleaned"], false, "{ended}");
        assert_eq!(ended["kept"]["reason"], reason, "{ended}");
        assert_eq!(ended["kept"]["files"], files, "{ended}");
        assert!(work.join("target/made").exists());
    };
    kept("hidden_changes", json!(["readme"])).await;
    assert_eq!(
        fs::read_to_string(work.join("readme")).unwrap(),
        "changed\n"
    );
    git(&work, &["update-index", "--no-assume-unchanged", "readme"]);
    git(&work, &["checkout", "-q", "readme"]);
    git(&work, &["update-index", "--skip-worktree", "readme"]);
    kept("hidden_changes", json!(["readme"])).await;
    git(&work, &["update-index", "--no-skip-worktree", "readme"]);
    kept("ignored_files", json!([".env.local", "dist/"])).await;
    fs::remove_dir_all(work.join("dist")).unwrap();
    kept("ignored_files", json!([".env.local"])).await;
    assert_eq!(
        fs::read_to_string(work.join(".env.local")).unwrap(),
        "ONLY=here\n"
    );
    fs::remove_file(work.join(".env.local")).unwrap();
    assert_eq!(rig.acknowledge(run, &head).await["cleaned"], true);
    assert!(!work.exists());
    rig.assert_gone(run);
    rig.end().await;
}

#[tokio::test]
async fn a_worktree_another_session_uses_is_kept() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, _, head) = rig.finished("result").await;
    let work = rig.worktree(run);
    let store = &rig.there.state.store;
    let other = store
        .create_session(rig.workspace, ProviderKind::Codex, "mine")
        .unwrap();
    let path = work.to_str();
    store
        .set_session_checkout(other.id, path, None, None, "there")
        .unwrap();
    let ended = rig.acknowledge(run, &head).await;
    assert_eq!(ended["cleaned"], false, "{ended}");
    assert_eq!(ended["kept"]["reason"], "in_use", "{ended}");
    assert!(work.exists());
    store
        .set_session_checkout(other.id, None, None, None, "home")
        .unwrap();
    assert_eq!(rig.acknowledge(run, &head).await["cleaned"], true);
    rig.assert_gone(run);
    rig.end().await;
}

#[tokio::test]
async fn a_message_that_failed_while_nobody_waited_is_not_passed_over() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, session, _) = rig.finished("result").await;
    let store = &rig.there.state.store;
    let first = Uuid::new_v4();
    let text = "SIMULATE_APPROVAL rework";
    store.queue_remote_message(run, first, text).unwrap();
    let failed = tendly_persistence::RemoteDelivery::Failed;
    store
        .set_remote_delivery(run, first, failed, Some("no client"))
        .unwrap();
    let view = rig.view(run).await;
    assert_eq!(view["status"], "delivery_failed", "{view}");
    assert_eq!(view["last_report_state"], "ready");
    let expected = json!([{ "message_id": first, "error": "no client" }]);
    assert_eq!(view["failed_messages"], expected);
    assert_eq!(view["queued_messages"], 0);

    // Another sent since stands in for it.
    let path = format!("runs/{run}/messages");
    let second = json!({ "message_id": Uuid::new_v4(), "text": text });
    assert_eq!(rig.ok("POST", &path, second).await["delivery"], "delivered");
    let view = rig.status(run, "waiting_for_approval").await;
    assert_eq!(view["failed_messages"], json!([]));
    rig.approve(session).await;

    // The same one sent again does too.
    rig.status(run, "finished").await;
    let third = Uuid::new_v4();
    store.queue_remote_message(run, third, text).unwrap();
    store
        .set_remote_delivery(run, third, failed, Some("no client"))
        .unwrap();
    rig.status(run, "delivery_failed").await;
    let again = json!({ "message_id": third, "text": text });
    assert_eq!(rig.ok("POST", &path, again).await["delivery"], "delivered");
    let view = rig.status(run, "waiting_for_approval").await;
    assert_eq!(view["failed_messages"], json!([]));
    rig.end().await;
}

impl Rig {
    /// Why the list of worktrees to clean up says that one stays.
    async fn cleanup_reasons(&self, tree: &std::path::Path) -> Vec<String> {
        let url = format!("/api/workspaces/{}/worktrees/cleanup", self.workspace);
        let (status, listed) = self.local("GET", &url, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{listed}");
        let all = listed["worktrees"].as_array().unwrap();
        let one = all.iter().find(|one| one["path"] == tree.to_str().unwrap());
        serde_json::from_value(one.unwrap()["reasons"].clone()).unwrap()
    }

    async fn upload(&self, run: Uuid, commit: &str, bytes: Vec<u8>) -> (u16, Value) {
        let url = format!(
            "http://{}/api/peer/runs/{run}/bundle?workspace={}&commit={commit}",
            self.address, self.workspace
        );
        let sent = client(&self.key)(reqwest::Method::PUT, url)
            .body(bytes)
            .send()
            .await
            .unwrap();
        (sent.status().as_u16(), sent.json().await.unwrap())
    }

    async fn limits(&self, slots: usize) {
        let mut settings = crate::scheduler::settings(&self.there.state);
        settings.slots = slots;
        crate::scheduler::save_settings(&self.there.state, &settings)
            .await
            .unwrap();
    }

    /// The person there ends a run's client in the middle of its turn.
    async fn interrupt(&self, run: Uuid) {
        let session = Self::session(&self.view(run).await);
        let path = format!("/api/sessions/{session}/stop");
        let (status, stopped) = self.local("POST", &path, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{stopped}");
        self.status(run, "interrupted").await;
    }
}

async fn packed(repo: &std::path::Path, commit: &str, have: &[String]) -> Vec<u8> {
    let packed = ticket_bundle::pack_for_peer(repo, commit, have, MAX_BUNDLE_BYTES);
    let Outbound::Bundle(bundle) = packed.await.unwrap() else {
        panic!("a bundle is needed");
    };
    fs::read(bundle.path()).unwrap()
}

#[tokio::test]
async fn a_run_confirmed_before_it_started_is_over() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let mine = rig.here.path.join("repo");
    let from = commit(&mine, "ticket.txt", b"to do\n");
    let bytes = packed(&mine, &from, std::slice::from_ref(&rig.base)).await;
    let run = Uuid::new_v4();
    assert_eq!(rig.upload(run, &from, bytes.clone()).await.0, 200);
    assert_eq!(rig.view(run).await["status"], "received");
    assert_eq!(rig.acknowledge(run, &from).await["cleaned"], true);
    rig.assert_gone(run);

    let (status, answer) = rig.upload(run, &from, bytes.clone()).await;
    assert_eq!((status, &answer["code"]), (409, &json!("acknowledged")));
    let mut body = rig.start_body("SIMULATE_STALL");
    body["commit"] = json!(from);
    let path = format!("runs/{run}/start");
    rig.refused("POST", &path, body.clone(), (409, "acknowledged"))
        .await;
    rig.assert_gone(run);
    assert_eq!(rig.sessions(), 0);

    // Under an id of its own the same work can start.
    let run = Uuid::new_v4();
    assert_eq!(rig.upload(run, &from, bytes).await.0, 200);
    rig.ok("POST", &format!("runs/{run}/start"), body).await;
    rig.status(run, "running").await;
    rig.end().await;
}

#[tokio::test]
async fn code_of_another_repository_is_not_taken() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let stranger = rig.here.path.join("stranger");
    fs::create_dir(&stranger).unwrap();
    git(&stranger, &["init", "-q"]);
    git(&stranger, &["config", "user.name", "Test"]);
    git(&stranger, &["config", "user.email", "test@example.invalid"]);
    let foreign = commit(&stranger, "other", b"another repository\n");
    let run = Uuid::new_v4();
    let whole = packed(&stranger, &foreign, &[]).await;
    let (status, answer) = rig.upload(run, &foreign, whole).await;
    assert_eq!((status, &answer["code"]), (409, &json!("no_repository")));
    let repo = rig.there.path.join("repo");
    let known = Command::new("git")
        .args(["cat-file", "-e", &foreign])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(!known.status.success(), "nothing of it was let in");
    let mut body = rig.start_body("Work");
    body["commit"] = json!(foreign);
    rig.refused(
        "POST",
        &format!("runs/{run}/start"),
        body,
        (409, "missing_commits"),
    )
    .await;
    rig.end().await;
}

#[tokio::test]
async fn tickets_here_leave_the_places_that_runs_have() {
    use crate::endpoint_routing::{Pool, Start};
    let rig = Rig::new(peers::Grant::Spawn).await;
    rig.limits(2).await;
    let state = &rig.there.state;
    let requirement = Uuid::new_v4();
    let asked = async || {
        let pool = Pool::load(state).await.unwrap();
        let limits = crate::scheduler::settings(state);
        let profile = pool
            .profiles
            .iter()
            .find(|profile| profile.id == rig.endpoint)
            .unwrap();
        (
            pool.room(&limits, requirement, Start::New)
                .map_err(|wait| wait.kind),
            pool.capacity(profile, &limits, None, Start::New)
                .map_err(|wait| wait.kind),
        )
    };
    assert_eq!(asked().await, (Ok(()), Ok(())));
    let (first, _) = rig.start("SIMULATE_STALL").await;
    assert_eq!(asked().await, (Ok(()), Ok(())));

    let mut settings = crate::scheduler::settings(state);
    settings.per_endpoint.insert(rig.endpoint, 1);
    crate::scheduler::save_settings(state, &settings)
        .await
        .unwrap();
    assert_eq!(asked().await, (Ok(()), Err("endpoint_slots")));
    rig.limits(1).await;
    assert_eq!(asked().await.0, Err("global_slots"));
    let (_, shown) = rig
        .local("GET", "/api/orchestrator/settings", Value::Null)
        .await;
    let shown = &shown["slots_in_use"];
    assert_eq!(
        (&shown["total"], &shown["remote_runs"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(shown["by_endpoint"][rig.endpoint.to_string()], 1);

    let path = format!("runs/{first}/cancel");
    rig.ok("POST", &path, json!({})).await;
    assert_eq!(asked().await, (Ok(()), Ok(())));
    rig.end().await;
}

#[tokio::test]
async fn runs_told_to_go_on_at_once_do_not_share_a_place() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    rig.limits(16).await;
    let mut cut_off = Vec::new();
    for _ in 0..4 {
        cut_off.push(rig.start("SIMULATE_STALL").await.0);
    }
    for run in &cut_off {
        rig.interrupt(*run).await;
    }
    for _ in 0..3 {
        rig.start("SIMULATE_STALL").await;
    }
    let asks = cut_off.iter().map(async |run| {
        let go_on = json!({ "message_id": Uuid::new_v4(), "text": "SIMULATE_STALL",
            "resume": true });
        rig.ask("POST", &format!("runs/{run}/messages"), go_on)
            .await
    });
    let answers = futures_util::future::join_all(asks).await;
    let went_on = answers.iter().filter(|(status, _)| *status == 200).count();
    assert_eq!(went_on, 1, "{answers:?}");
    for (status, answer) in &answers {
        assert!(
            *status == 200 || answer["reason"] == "machine_limit",
            "{answer}"
        );
    }
    // What was refused was not kept to be delivered later.
    crate::remote_runs::deliver_queued(&rig.there.state).await;
    let peer = rig.there.state.peers.list()[0].id;
    let running = crate::remote_runs::running_for(&rig.there.state, peer);
    assert_eq!(running.await.unwrap(), 4);
    rig.end().await;
}

#[tokio::test]
async fn being_told_to_go_on_counts_for_one_interruption() {
    let database = "resumed.sqlite";
    let mut rig = Rig::on(peers::Grant::Spawn, Some(database)).await;
    let (run, _) = rig.start("SIMULATE_STALL").await;
    rig.status(run, "running").await;
    let path = format!("runs/{run}/messages");
    let earlier = json!({ "message_id": Uuid::new_v4(), "text": "SIMULATE_STALL earlier" });
    let sent = rig.ok("POST", &path, earlier).await;
    assert_eq!(sent["delivery"], "queued");
    rig.interrupt(run).await;
    // The earlier message is the first to go, so this one waits.
    let go_on = json!({ "message_id": Uuid::new_v4(), "text": "SIMULATE_STALL go on",
        "resume": true });
    let sent = rig.ok("POST", &path, go_on.clone()).await;
    assert_eq!(sent["delivery"], "queued");
    rig.status(run, "running").await;

    rig.interrupt(run).await;
    let still = async |rig: &Rig| {
        crate::scheduler::pass(&rig.there.state).await;
        crate::remote_runs::deliver_queued(&rig.there.state).await;
        let view = rig.view(run).await;
        assert_eq!(view["status"], "interrupted", "{view}");
        assert_eq!(view["queued_messages"], 1);
    };
    still(&rig).await;
    rig.restart(database, true).await;
    still(&rig).await;
    // The person says so again.
    assert_eq!(rig.ok("POST", &path, go_on).await["delivery"], "delivered");
    rig.status(run, "running").await;
    rig.end().await;
}

#[tokio::test]
async fn a_message_the_client_never_got_is_really_sent_again() {
    let rig = Rig::new(peers::Grant::Spawn).await;
    let (run, session, _) = rig.finished("result").await;
    let state = &rig.there.state;
    // As it is left when the client is gone just as it is handed the message:
    // the conversation has it, with its id, and the client does not.
    let id = Uuid::new_v4();
    let text = "SIMULATE_APPROVAL again";
    state.store.queue_remote_message(run, id, text).unwrap();
    let system = tendly_domain::Ref::system();
    state
        .store
        .submit_chat_message_from(session, &id.to_string(), text, false, &system)
        .unwrap();
    crate::conversations::persist(
        state,
        session,
        json!({ "type": "turn", "id": id, "status": "failed" }),
    )
    .await
    .unwrap();
    let failed = tendly_persistence::RemoteDelivery::Failed;
    state
        .store
        .set_remote_delivery(run, id, failed, Some("no client"))
        .unwrap();

    let path = format!("runs/{run}/messages");
    let again = json!({ "message_id": id, "text": text });
    let sent = rig.ok("POST", &path, again.clone()).await;
    assert_eq!(sent["delivery"], "delivered");
    // Only a client that got it asks for this.
    rig.status(run, "waiting_for_approval").await;
    let sent = rig.ok("POST", &path, again).await;
    assert_eq!(sent["delivery"], "delivered");
    let events = state.store.conversation(session).unwrap().events;
    let times = events.iter().filter(|event| event["text"] == text).count();
    assert_eq!(times, 2, "the try that failed and the one that did not");
    rig.end().await;
}

#[tokio::test]
async fn a_message_cut_off_on_its_way_to_the_client_is_not_taken_for_delivered() {
    let database = "cut-off.sqlite";
    let mut rig = Rig::on(peers::Grant::Spawn, Some(database)).await;
    let (run, session, _) = rig.finished("result").await;
    let path = format!("runs/{run}/messages");
    let tried = |rig: &Rig, id: Uuid, text: &str| {
        let store = &rig.there.state.store;
        store.queue_remote_message(run, id, text).unwrap();
        let system = tendly_domain::Ref::system();
        store
            .submit_chat_message_from(session, &id.to_string(), text, false, &system)
            .unwrap();
    };
    let said = |rig: &Rig, text: &str| {
        let events = rig.there.state.store.conversation(session).unwrap().events;
        events.iter().filter(|event| event["text"] == text).count()
    };

    // It ended before the failure was recorded with the message.
    let id = Uuid::new_v4();
    let text = "SIMULATE_APPROVAL turned away";
    tried(&rig, id, text);
    let turn = json!({ "type": "turn", "id": id, "status": "failed" });
    crate::conversations::persist(&rig.there.state, session, turn)
        .await
        .unwrap();
    rig.restart(database, true).await;
    // Nothing sends it by itself.
    crate::remote_runs::deliver_queued(&rig.there.state).await;
    let view = rig.view(run).await;
    assert_eq!(view["status"], "delivery_failed", "{view}");
    assert_eq!(view["failed_messages"][0]["message_id"], json!(id));
    assert_eq!(view["queued_messages"], 0);
    let again = json!({ "message_id": id, "text": text });
    let sent = rig.ok("POST", &path, again).await;
    assert_eq!(sent["delivery"], "delivered");
    // Only a client that got it asks for this.
    rig.status(run, "waiting_for_approval").await;
    rig.approve(session).await;
    let view = rig.status(run, "finished").await;
    assert_eq!(view["failed_messages"], json!([]));
    assert_eq!(said(&rig, text), 2, "the try that failed and the one after");

    // It ended before anything of the outcome was kept. Whether the client got
    // it, as the second time, cannot be told from what is left.
    for got in [false, true] {
        let id = Uuid::new_v4();
        let text = format!("SIMULATE_APPROVAL got {got}");
        let message = json!({ "message_id": id, "text": text, "resume": true });
        if got {
            let sent = rig.ok("POST", &path, message.clone()).await;
            assert_eq!(sent["delivery"], "delivered");
            rig.status(run, "waiting_for_approval").await;
            rig.restart(database, true).await;
            let file = rusqlite::Connection::open(rig.there.path.join(database)).unwrap();
            let lost = file
                .execute(
                    "DELETE FROM conversation_events WHERE session_id=?1 AND seq>
                     (SELECT max(seq) FROM conversation_events WHERE session_id=?1
                      AND event_json->>'type'='message' AND event_json->>'text'=?2)",
                    [&session.to_string(), &text],
                )
                .unwrap();
            assert!(lost > 0, "the client had begun");
            file.execute(
                "UPDATE remote_run_messages SET delivery='queued' WHERE message_id=?1",
                [id.to_string()],
            )
            .unwrap();
        } else {
            tried(&rig, id, &text);
        }
        rig.restart(database, true).await;
        crate::remote_runs::deliver_queued(&rig.there.state).await;
        let view = rig.view(run).await;
        assert_eq!(view["status"], "interrupted", "{view}");
        assert_eq!(view["uncertain_messages"][0]["message_id"], json!(id));
        assert_eq!(view["failed_messages"], json!([]));
        assert_eq!(view["queued_messages"], 0);

        // Told so, and not given it a second time, however often it is sent.
        for _ in 0..2 {
            let refused = (409, "delivery_uncertain");
            rig.refused("POST", &path, message.clone(), refused).await;
        }
        let chats = &rig.there.state.chats;
        assert!(!chats.get(session).is_some_and(|chat| chat.running()));
        assert_eq!(said(&rig, &text), 1);

        // Another message is how it goes on.
        let next = json!({ "message_id": Uuid::new_v4(), "resume": true,
            "text": format!("SIMULATE_APPROVAL after {got}") });
        assert_eq!(rig.ok("POST", &path, next).await["delivery"], "delivered");
        rig.status(run, "waiting_for_approval").await;
        rig.approve(session).await;
        let view = rig.status(run, "finished").await;
        assert_eq!(view["uncertain_messages"], json!([]));
        assert_eq!(said(&rig, &text), 1);
    }

    // The client was at work on it: nothing is uncertain.
    let id = Uuid::new_v4();
    tried(&rig, id, "SIMULATE_APPROVAL begun");
    let turn = json!({ "type": "turn", "id": id, "status": "running" });
    crate::conversations::persist(&rig.there.state, session, turn)
        .await
        .unwrap();
    rig.restart(database, true).await;
    let view = rig.view(run).await;
    assert_eq!(view["status"], "interrupted", "{view}");
    assert_eq!(view["failed_messages"], json!([]));
    assert_eq!(view["uncertain_messages"], json!([]));
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_delivers_the_next_message_after_one_the_worker_had_begun() {
    let database = "begun.sqlite";
    let mut rig = Rig::on(peers::Grant::Spawn, Some(database)).await;
    let (run, session, _) = rig.finished("result").await;
    // The client went to work on it, and Tendly ended before that was noted.
    let id = Uuid::new_v4();
    let text = "SIMULATE_APPROVAL begun";
    let store = &rig.there.state.store;
    store.queue_remote_message(run, id, text).unwrap();
    let system = tendly_domain::Ref::system();
    store
        .submit_chat_message_from(session, &id.to_string(), text, false, &system)
        .unwrap();
    let turn = json!({ "type": "turn", "id": id, "status": "running" });
    crate::conversations::persist(&rig.there.state, session, turn)
        .await
        .unwrap();
    rig.restart(database, true).await;
    let view = rig.view(run).await;
    assert_eq!(view["status"], "interrupted", "{view}");
    assert_eq!(view["queued_messages"], 0, "it is not to be sent any more");
    // One message is enough to go on, and it is the new one that arrives.
    let next = "SIMULATE_APPROVAL next";
    let body = json!({ "message_id": Uuid::new_v4(), "text": next, "resume": true });
    let sent = rig.ok("POST", &format!("runs/{run}/messages"), body).await;
    assert_eq!(sent["delivery"], "delivered", "{sent}");
    rig.status(run, "waiting_for_approval").await;
    let events = rig.there.state.store.conversation(session).unwrap().events;
    let times = |text: &str| events.iter().filter(|event| event["text"] == text).count();
    assert_eq!((times(text), times(next)), (1, 1));
    rig.end().await;
}

#[tokio::test]
async fn remote_recovery_says_that_the_first_task_was_turned_away() {
    let database = "turned-away.sqlite";
    let mut rig = Rig::on(peers::Grant::Spawn, Some(database)).await;
    let (run, view) = rig.start("SIMULATE_STALL").await;
    let session = Rig::session(&view);
    rig.restart(database, true).await;
    // As it is left when the client turns the task away and Tendly ends before
    // it says that the start failed.
    let file = rusqlite::Connection::open(rig.there.path.join(database)).unwrap();
    file.execute(
        "DELETE FROM conversation_events WHERE session_id=?1 AND seq>
         (SELECT min(seq) FROM conversation_events WHERE session_id=?1
          AND event_json->>'type'='message' AND event_json->>'role'='user')",
        [session.to_string()],
    )
    .unwrap();
    file.execute(
        "UPDATE remote_runs SET state='starting' WHERE id=?1",
        [run.to_string()],
    )
    .unwrap();
    let turn = json!({ "type": "turn", "id": run, "status": "failed" });
    crate::conversations::persist(&rig.there.state, session, turn)
        .await
        .unwrap();
    rig.restart(database, false).await;
    let view = rig.view(run).await;
    assert_eq!(view["status"], "start_failed", "never `finished`: {view}");
    assert!(view["error"].is_string(), "{view}");
    rig.end().await;
}
