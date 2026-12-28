//! One slow thing keeps no other change to the ledger waiting: git, an
//! endpoint's model list and a check's command run while other tickets are
//! accepted, and what they found is not applied to a ticket that moved
//! meanwhile. Each is held for good here, until the test lets it go.

use super::agent_roles_tests::{agent_call, running};
use super::orchestrator_tests::{approved, stall_fixture, ticket, view_of};
use super::*;
use std::fs::{File, OpenOptions};
use std::future::Future;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::Duration;
use tendly_domain::{AcceptanceCheck, Deliverable, RiskTier, Ticket, TicketStage};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Long enough for a busy machine; what is held would take for ever.
const PROMPT: Duration = Duration::from_secs(15);

/// The repository's git, stopped: its configuration includes a pipe nobody
/// writes to, so each command waits as it starts.
struct HeldGit {
    config: PathBuf,
    original: Vec<u8>,
    pipe: PathBuf,
}
impl HeldGit {
    fn new(f: &Fixture) -> Self {
        let config = f.path.join("repo/.git/config");
        let original = fs::read(&config).unwrap();
        let pipe = f.path.join("git-waits");
        let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
        assert!(made.success());
        let mut text = original.clone();
        text.extend(format!("\n[include]\n\tpath = {}\n", pipe.display()).into_bytes());
        fs::write(&config, text).unwrap();
        Self {
            config,
            original,
            pipe,
        }
    }
    /// The pipe's other end, once a git waits on it.
    fn reader(&self) -> Option<File> {
        OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&self.pipe)
            .ok()
    }
    /// Wait for a git to be held; it stays so while the file is kept.
    async fn reached(&self) -> File {
        loop {
            if let Some(file) = self.reader() {
                return file;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    /// Let git go on: the one held, any that started meanwhile, and those to come.
    async fn release<T>(&self, held: File, work: impl Future<Output = T>) -> T {
        fs::write(&self.config, &self.original).unwrap();
        drop(held);
        tokio::pin!(work);
        tokio::time::timeout(PROMPT, async {
            loop {
                tokio::select! {
                    done = &mut work => return done,
                    () = tokio::time::sleep(Duration::from_millis(20)) => drop(self.reader()),
                }
            }
        })
        .await
        .expect("it goes on once git does")
    }
}

struct Ledger {
    f: Fixture,
    token: String,
    requirement: String,
    slow: Uuid,
    other: Uuid,
    worker: Uuid,
}
impl Ledger {
    /// Ticket `SLOW`, run by a worker, and `OTHER`, which waits for the person.
    async fn new() -> Self {
        let (f, brain, token, _, _) = stall_fixture().await;
        let (requirement, ids) = approved(
            &f,
            &token,
            json!([
                ticket(&f, "SLOW", &[], "conclusion"),
                ticket(&f, "OTHER", &[], "conclusion")
            ]),
        )
        .await;
        let (slow, other) = (ids["SLOW"].parse().unwrap(), ids["OTHER"].parse().unwrap());
        let worker = super::conversation_tests::new_chat(&f).await;
        let store = &f.state.store;
        store.set_agent_parent(worker, brain).unwrap();
        store
            .set_session_role(worker, Some(tendly_domain::AgentRole::Worker))
            .unwrap();
        let ledger = Self {
            f,
            token,
            requirement,
            slow,
            other,
            worker,
        };
        ledger.set(slow, |ticket| {
            ticket.stage = TicketStage::Running;
            ticket.session_id = Some(worker);
        });
        ledger.set(other, |ticket| ticket.stage = TicketStage::Review);
        ledger
    }
    fn ticket(&self, id: Uuid) -> Ticket {
        self.f.state.store.ticket(id).unwrap().unwrap()
    }
    fn set(&self, id: Uuid, change: impl FnOnce(&mut Ticket)) {
        let mut ticket = self.ticket(id);
        change(&mut ticket);
        self.f.state.store.update_ticket(&ticket).unwrap();
    }
    async fn send(&self, method: &str, id: Uuid, action: &str, body: Value) -> (StatusCode, Value) {
        let path = format!("/api/orchestrator/tickets/{id}/{action}");
        call(self.f.app(), method, &path, body).await
    }
    /// How much the sidebar says waits for the person.
    async fn waiting(&self) -> u64 {
        let (_, body) = call(self.f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
        let brains = body["brains"].as_array().unwrap();
        brains
            .iter()
            .map(|brain| brain["waiting"].as_u64().unwrap())
            .sum()
    }
    /// The person accepts `OTHER`, and is answered while the slow thing goes on.
    async fn accept_other(&self) {
        let accepted = self.send("POST", self.other, "accept", Value::Null);
        let (code, view) = tokio::time::timeout(PROMPT, accepted)
            .await
            .expect("another ticket's acceptance does not wait");
        assert_eq!(code, StatusCode::OK, "{view}");
        assert_eq!(self.ticket(self.other).stage, TicketStage::Delivered);
    }
    /// Start `work`, accept the other ticket while git holds it, do
    /// `meanwhile`, and let it finish.
    async fn during_git<T: std::fmt::Debug>(
        &self,
        work: impl Future<Output = T>,
        meanwhile: impl FnOnce(),
    ) -> T {
        let git = HeldGit::new(&self.f);
        tokio::pin!(work);
        let held = tokio::select! {
            answer = &mut work => panic!("it asks git first: {answer:?}"),
            held = tokio::time::timeout(PROMPT, git.reached()) => held.expect("git is asked"),
        };
        self.accept_other().await;
        meanwhile();
        git.release(held, work).await
    }
    async fn report_ready(&self) -> Value {
        let session = self
            .f
            .state
            .store
            .get_session(self.worker)
            .unwrap()
            .unwrap();
        let token = running(&self.f, &session).await;
        let report = json!({ "state": "ready", "summary": "Done" });
        agent_call(&self.f, &token, "tendly_report", report).await
    }
}

fn has_review(ticket: &Ticket) -> bool {
    ticket
        .acceptance
        .iter()
        .any(|condition| condition.check == AcceptanceCheck::Review)
}

#[tokio::test]
async fn a_ready_report_waiting_for_git_holds_no_other_ticket() {
    let ledger = Ledger::new().await;
    ledger.set(ledger.slow, |ticket| {
        // Named, so it is the person's to confirm even at a low tier.
        ticket.acceptance =
            serde_json::from_value(json!([{ "label": "Read", "kind": "person" }])).unwrap();
    });
    let result = ledger.during_git(ledger.report_ready(), || {}).await;
    assert_ne!(result["isError"], true, "{result}");
    assert_eq!(ledger.ticket(ledger.slow).stage, TicketStage::Review);
    ledger.f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_ready_report_does_not_move_a_ticket_that_changed_workers_meanwhile() {
    let ledger = Ledger::new().await;
    let next = super::conversation_tests::new_chat(&ledger.f).await;
    let result = ledger
        .during_git(ledger.report_ready(), || {
            ledger.set(ledger.slow, |ticket| ticket.session_id = Some(next));
        })
        .await;
    assert_ne!(result["isError"], true, "{result}");
    let after = ledger.ticket(ledger.slow);
    assert_eq!(after.stage, TicketStage::Running);
    assert_eq!(after.session_id, Some(next));
    ledger.f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_tier_waiting_for_git_is_set_on_the_ticket_as_it_is_by_then() {
    let ledger = Ledger::new().await;
    let raise = ledger.send("PUT", ledger.slow, "risk", json!({ "risk": "R2" }));
    let (code, view) = ledger
        .during_git(raise, || {
            // Read as a conclusion with no changes; it is code by now.
            ledger.set(ledger.slow, |ticket| {
                ticket.title = "Now code".into();
                ticket.deliverable = Deliverable::Code;
            });
        })
        .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    let after = ledger.ticket(ledger.slow);
    assert_eq!(after.tier(), RiskTier::R2);
    assert_eq!(after.title, "Now code");
    assert!(has_review(&after), "code at R2 keeps its cross-review");
    ledger.f.state.chats.shutdown().await;
}

#[tokio::test]
async fn an_override_waiting_for_git_does_not_accept_a_ticket_cancelled_meanwhile() {
    for cancelled in [false, true] {
        let ledger = Ledger::new().await;
        ledger.set(ledger.slow, |ticket| {
            ticket.stage = TicketStage::Review;
            ticket.acceptance.push(
                serde_json::from_value(json!({ "label": "Cross-review", "kind": "review" }))
                    .unwrap(),
            );
        });
        let body = json!({ "force": true, "reason": "Read by hand" });
        let force = ledger.send("POST", ledger.slow, "accept", body);
        let (code, view) = ledger
            .during_git(force, || {
                if cancelled {
                    ledger.set(ledger.slow, |ticket| ticket.stage = TicketStage::Cancelled);
                }
            })
            .await;
        let after = ledger.ticket(ledger.slow);
        if cancelled {
            assert_eq!(code, StatusCode::CONFLICT, "{view}");
            assert_eq!(after.stage, TicketStage::Cancelled);
        } else {
            assert_eq!(code, StatusCode::OK, "{view}");
            assert_eq!(after.stage, TicketStage::Delivered);
            let head = after
                .acceptance
                .iter()
                .find_map(|condition| condition.review_retry.as_ref()?.delivery_head.clone());
            assert!(head.is_some(), "its review goes on from what was delivered");
        }
        ledger.f.state.chats.shutdown().await;
    }
}

/// An endpoint that lists its models only once the test says so.
async fn slow_endpoint(
    f: &Fixture,
) -> (
    Value,
    tokio::sync::oneshot::Receiver<()>,
    std::sync::Arc<tokio::sync::Semaphore>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let go = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
    let (asked, reached) = tokio::sync::oneshot::channel();
    let gate = go.clone();
    tokio::spawn(async move {
        let mut asked = Some(asked);
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buffer = vec![0; 16 * 1024];
            let _ = socket.read(&mut buffer).await;
            if let Some(asked) = asked.take() {
                let _ = asked.send(());
            }
            let _open = gate.acquire().await.unwrap();
            let body = r#"{"data":[{"id":"listed-model"}]}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    let (code, profile) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({ "name": "Slow list", "provider": "codex", "endpoint_url": format!("http://{address}/v1"),
            "environment": { "FIXTURE_AUTH": { "kind": "literal", "value": "slow" } } }),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED, "{profile}");
    (profile, reached, go)
}

#[tokio::test]
async fn choosing_an_endpoint_that_lists_its_models_slowly_holds_no_other_ticket() {
    for cancelled in [false, true] {
        let ledger = Ledger::new().await;
        ledger.set(ledger.slow, |ticket| {
            ticket.stage = TicketStage::Queued;
            ticket.session_id = None;
        });
        let (profile, reached, go) = slow_endpoint(&ledger.f).await;
        let body =
            json!({ "provider": "codex", "endpoint_id": profile["id"], "model": "listed-model" });
        let choose = ledger.send("PUT", ledger.slow, "executor", body);
        tokio::pin!(choose);
        tokio::select! {
            answer = &mut choose => panic!("it asks the endpoint first: {answer:?}"),
            asked = tokio::time::timeout(PROMPT, reached) => asked.expect("it is asked").unwrap(),
        }
        ledger.accept_other().await;
        if cancelled {
            let (code, view) = ledger
                .send("POST", ledger.slow, "cancel", Value::Null)
                .await;
            assert_eq!(code, StatusCode::OK, "{view}");
        }
        go.add_permits(1);
        let (code, view) = choose.await;
        let after = ledger.ticket(ledger.slow);
        if cancelled {
            assert_eq!(code, StatusCode::CONFLICT, "{view}");
            assert_eq!(after.stage, TicketStage::Cancelled);
            assert_eq!(after.model, None);
        } else {
            assert_eq!(code, StatusCode::OK, "{view}");
            assert_eq!(after.model.as_deref(), Some("listed-model"));
        }
        ledger.f.state.chats.shutdown().await;
    }
}

#[tokio::test]
async fn a_ticket_planned_on_a_slow_endpoint_is_not_added_to_a_requirement_closed_meanwhile() {
    for closed in [false, true] {
        let ledger = Ledger::new().await;
        let (profile, reached, go) = slow_endpoint(&ledger.f).await;
        let mut added = ticket(&ledger.f, "NEW", &["OTHER"], "conclusion");
        added["endpoint_id"] = profile["id"].clone();
        added["model"] = json!("listed-model");
        let body =
            json!({ "action": "add", "requirement_id": ledger.requirement, "ticket": added });
        let add = agent_call(&ledger.f, &ledger.token, "tendly_ticket", body);
        tokio::pin!(add);
        tokio::select! {
            answer = &mut add => panic!("it asks the endpoint first: {answer}"),
            asked = tokio::time::timeout(PROMPT, reached) => asked.expect("it is asked").unwrap(),
        }
        ledger.accept_other().await;
        if closed {
            let path = format!(
                "/api/orchestrator/requirements/{}/cancel",
                ledger.requirement
            );
            let (code, view) = call(ledger.f.app(), "POST", &path, Value::Null).await;
            assert_eq!(code, StatusCode::OK, "{view}");
        }
        go.add_permits(1);
        let answer = add.await;
        let view = view_of(&ledger.f, &ledger.requirement).await;
        let new = view["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["key"] == "NEW");
        assert_eq!(answer["isError"] == true, closed, "{answer}");
        assert_eq!(new.is_some(), !closed);
        if let Some(new) = new {
            assert_eq!(new["stage"], "queued");
            assert_eq!(new["depends_on"], json!([ledger.other]));
        }
        ledger.f.state.chats.shutdown().await;
    }
}

#[tokio::test]
async fn an_acceptance_is_answered_while_its_command_runs_and_delivers_only_once_it_passed() {
    let ledger = Ledger::new().await;
    ledger.set(ledger.slow, |ticket| {
        ticket.stage = TicketStage::Review;
        ticket.acceptance = serde_json::from_value(json!([
            { "label": "Read", "kind": "person" },
            { "label": "Slow check", "kind": "command", "run": "while [ ! -e go-on ]; do sleep 0.02; done" }
        ]))
        .unwrap();
    });
    let accepted = ledger.send("POST", ledger.slow, "accept", Value::Null);
    let (code, view) = tokio::time::timeout(PROMPT, accepted)
        .await
        .expect("it is answered while the command runs");
    assert_eq!(code, StatusCode::OK, "{view}");
    let after = ledger.ticket(ledger.slow);
    assert_eq!(after.stage, TicketStage::Review);
    assert!(after.acceptance[0].met, "the person's word is kept");
    let shown = view["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["key"] == "SLOW")
        .unwrap();
    assert_eq!(shown["acceptance"][1]["status"], "running", "{shown}");
    // Only its check is left: it is not counted as waiting for the person...
    let before = ledger.waiting().await;
    ledger.set(ledger.slow, |ticket| ticket.acceptance[0].met = false);
    // ...and it is again as soon as a confirmation of theirs is open.
    assert_eq!(ledger.waiting().await, before + 1);
    ledger.set(ledger.slow, |ticket| ticket.acceptance[0].met = true);
    ledger.accept_other().await;
    fs::write(ledger.f.path.join("repo/go-on"), "").unwrap();
    tokio::time::timeout(PROMPT, async {
        while ledger.ticket(ledger.slow).stage != TicketStage::Delivered {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("it is delivered once the command passed");
    ledger.f.state.chats.shutdown().await;
}
