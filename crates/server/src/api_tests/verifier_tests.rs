//! The reviewer: a session on another client that reviews a ticket's diff.

use super::agent_roles_tests::agent_call;
use super::conversation_tests::{chat_fixture, codex_profile, new_chat, wait_event};
use super::orchestrator_tests::{git, reserve_balance, token_of, view_of};
use super::*;

/// A command whose work fails, saying why.
#[cfg(not(windows))]
const REAL_FAILURE: &str = "echo 'assertion failed: left == right' >&2; exit 3";
#[cfg(windows)]
const REAL_FAILURE: &str = "[Console]::Error.WriteLine('assertion failed: left == right'); exit 3";

pub(super) async fn claude_profile(f: &Fixture) -> Uuid {
    let (status, profile) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({ "name": "Claude", "provider": "claude_code", "model": "fixture-review-model", "environment": {"FIXTURE_AUTH": {"kind": "literal", "value": "test"}} }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{profile}");
    profile["id"].as_str().unwrap().parse().unwrap()
}

/// A Codex brain with a plan of one Codex ticket, approved and started, and
/// its worker's first turn done. Returns the brain, requirement, ticket and
/// worker, and the worker's worktree.
pub(super) async fn started(
    f: &Fixture,
    acceptance: Value,
) -> (Uuid, String, String, Uuid, PathBuf) {
    started_with(f, acceptance, false).await
}

/// As `started`, with dispatch paused just before the worker reports ready
/// when `pause_before_ready` says so.
async fn started_with(
    f: &Fixture,
    acceptance: Value,
    pause_before_ready: bool,
) -> (Uuid, String, String, Uuid, PathBuf) {
    codex_profile(f).await;
    claude_profile(f).await;
    let review = acceptance
        .as_array()
        .unwrap()
        .iter()
        .any(|condition| condition["kind"] == "review");
    let repo = f.path.join("repo");
    git(&repo, &["checkout", "-qb", "main"]);
    std::fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "start"]);

    let brain = new_chat(f).await;
    call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{brain}/role"),
        json!({ "role": "brain" }),
    )
    .await;
    call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    let token = token_of(f, brain);
    let planned = tool_text(
        &agent_call(
            f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan", "title": "Verified", "goal": "Checked by a verifier",
                "tickets": [{ "key": "A", "title": "Change", "task": "Add feature.txt", "provider": "codex",
                              "endpoint_id": f.endpoint("codex"), "deliverable": "code", "review": review, "acceptance": acceptance }],
            }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let ticket = planned["tickets"][0]["id"].as_str().unwrap().to_owned();
    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let worktree = PathBuf::from(
        f.state
            .store
            .get_session(worker)
            .unwrap()
            .unwrap()
            .checkout_path
            .unwrap(),
    );
    wait_event(f, worker, "turn", Some("completed")).await;
    // The worker's work: one commit on its branch.
    std::fs::write(worktree.join("feature.txt"), "feature").unwrap();
    git(&worktree, &["add", "feature.txt"]);
    git(&worktree, &["commit", "-q", "-m", "Add feature"]);
    if pause_before_ready {
        super::orchestrator_tests::set_paused(f, true).await;
    }
    let reported = agent_call(
        f,
        &token_of(f, worker),
        "tendly_report",
        json!({ "state": "ready", "summary": "Feature added" }),
    )
    .await;
    assert_eq!(reported["isError"], false, "{reported}");
    (brain, requirement, ticket, worker, worktree)
}

async fn until(f: &Fixture, requirement: &str, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let view = view_of(f, requirement).await;
        if done(&view) {
            return view;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("the ledger did not get there: {view}");
        }
        crate::scheduler::pass(&f.state).await;
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

pub(super) fn said_to(f: &Fixture, session: Uuid, needle: &str) -> bool {
    f.state
        .store
        .conversation(session)
        .unwrap()
        .events
        .iter()
        .any(|e| e["role"] == "user" && e["text"].as_str().is_some_and(|t| t.contains(needle)))
}

pub(super) async fn told(f: &Fixture, session: Uuid, needles: &[&str]) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let all = f
                .state
                .store
                .conversation(session)
                .unwrap()
                .events
                .iter()
                .any(|e| {
                    e["role"] == "user"
                        && e["text"]
                            .as_str()
                            .is_some_and(|t| needles.iter().all(|n| t.contains(n)))
                });
            if all {
                return;
            }
            crate::scheduler::pass(&f.state).await;
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{session} was not told {needles:?}"));
}

fn error_text(result: &Value) -> String {
    assert_eq!(result["isError"], true, "{result}");
    result["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_owned()
}

pub(super) fn review_rounds(f: &Fixture, reviewer: Uuid) -> Vec<Uuid> {
    f.state
        .store
        .conversation(reviewer)
        .unwrap()
        .events
        .iter()
        .filter(|event| event["role"] == "user")
        .filter_map(|event| {
            let (_, round) = event["text"]
                .as_str()?
                .rsplit_once("set review_round to ")?;
            Some(round.trim_end_matches('.').parse().unwrap())
        })
        .collect()
}

pub(super) async fn pass_review(f: &Fixture, reviewer: Uuid, round: Uuid, summary: &str) -> Value {
    agent_call(
        f,
        &token_of(f, reviewer),
        "tendly_verdict",
        json!({"condition": 0, "verdict": "pass", "review_round": round, "summary": summary}),
    )
    .await
}

#[tokio::test]
async fn paused_dispatch_starts_no_reviewer_until_resumed() {
    let f = chat_fixture();
    let (_, requirement, _, _, _) = started_with(
        &f,
        json!([{ "label": "Peer review", "kind": "review" }]),
        true,
    )
    .await;
    for _ in 0..3 {
        crate::scheduler::pass(&f.state).await;
        crate::verifier::retry_reviews(&f.state).await.unwrap();
    }
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "review", "{view}");
    assert!(
        view["tickets"][0]["reviewer"]["session_id"].is_null(),
        "{view}"
    );
    assert!(
        f.state
            .store
            .list_sessions(None)
            .unwrap()
            .iter()
            .all(|session| f.state.store.session_role(session.id).unwrap()
                != Some(tendly_domain::AgentRole::Reviewer)),
        "no reviewer session while paused"
    );
    // Resumed, the review recorded while paused is dispatched as usual.
    super::orchestrator_tests::set_paused(&f, false).await;
    until(&f, &requirement, |v| {
        v["tickets"][0]["reviewer"]["session_id"].is_string()
    })
    .await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_review_runs_on_another_client_and_a_failed_command_goes_to_the_brain() {
    let f = chat_fixture();
    let (brain, requirement, ticket, worker, worktree) = started(
        &f,
        json!([
            { "label": "Peer review", "kind": "review" },
            { "label": "Unit tests", "kind": "command", "run": REAL_FAILURE },
        ]),
    )
    .await;

    // A reviewer starts on another client, with read-only tools. A failed
    // command goes straight to the brain with what it printed.
    let view = until(&f, &requirement, |v| {
        let entry = &v["tickets"][0];
        entry["reviewer"]["session_id"].is_string() && entry["acceptance"][1]["status"] == "failed"
    })
    .await;
    // No triage session: the worker's only child is its reviewer.
    assert!(
        f.state
            .store
            .agent_children(worker)
            .unwrap()
            .iter()
            .all(|child| f.state.store.session_role(*child).unwrap()
                != Some(tendly_domain::AgentRole::Verifier))
    );
    let reviewer: Uuid = view["tickets"][0]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let session = f.state.store.get_session(reviewer).unwrap().unwrap();
    assert_eq!(session.provider, ProviderKind::ClaudeCode);
    assert_eq!(view["tickets"][0]["reviewer"]["endpoint"], "Claude");
    assert_eq!(
        view["tickets"][0]["reviewer"]["model"],
        "fixture-review-model"
    );
    assert_eq!(
        session
            .endpoint_snapshot
            .as_ref()
            .unwrap()
            .effort
            .as_deref(),
        Some("low")
    );
    assert_eq!(
        session.checkout_path.as_deref(),
        worktree.to_str(),
        "it works in the worker's worktree"
    );
    assert_eq!(
        f.state.store.session_role(reviewer).unwrap(),
        Some(tendly_domain::AgentRole::Reviewer)
    );
    assert_eq!(f.state.store.agent_parent(reviewer).unwrap(), Some(worker));
    let policy = crate::preferences::worker_policy(&f.state, &session)
        .await
        .unwrap();
    assert_eq!(
        policy,
        Some(crate::preferences::WorkerPolicy::Trusted),
        "a reviewer runs with the same permissions as a worker"
    );
    let spec = crate::launch::prepare(&f.state, &session).await.unwrap();
    assert!(crate::conversations::chat_init(&spec, &session, policy).full_trust);
    assert_eq!(view["tickets"][0]["acceptance"][0]["status"], "running");
    told(
        &f,
        reviewer,
        &["Review ticket A", "tendly_review_diff", "Add feature.txt"],
    )
    .await;
    let review_token = token_of(&f, reviewer);
    let round = review_rounds(&f, reviewer)[0];
    // A baseline branch can advance after the worker pushes. The review
    // still compares against the commit recorded before the worker started.
    let head = crate::workspace_io::valid_rev(&worktree, "HEAD")
        .await
        .unwrap();
    git(&worktree, &["update-ref", "refs/heads/main", &head]);
    let patch = tool_text(&agent_call(&f, &review_token, "tendly_review_diff", json!({})).await);
    assert!(patch["diff"].as_str().unwrap().contains("+feature"));
    told(&f, brain, &["Unit tests", "assertion failed"]).await;
    wait_event(&f, brain, "turn", Some("completed")).await;

    // A worker gives no verdict, and a reviewer judges only the review.
    let refused = agent_call(
        &f,
        &token_of(&f, worker),
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "pass", "summary": "fine" }),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    let refused = agent_call(
        &f,
        &review_token,
        "tendly_verdict",
        json!({ "condition": 1, "verdict": "pass", "review_round": round, "summary": "it passes for me" }),
    )
    .await;
    assert!(
        error_text(&refused).contains("only judge a review condition"),
        "{refused}"
    );
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["acceptance"][1]["met"], false);
    assert_eq!(view["tickets"][0]["acceptance"][1]["status"], "failed");

    // With no worker left to repair it, a blocking verdict goes to the brain.
    f.state.chats.stop(worker).await.unwrap();
    // Blocking: the condition fails with the issues, and the brain and the
    // person hear of it.
    let blocking = agent_call(
        &f,
        &review_token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "blocking", "review_round": round, "summary": "Missing a test",
                "issues": ["feature.txt:1 has no test"] }),
    )
    .await;
    assert_eq!(blocking["isError"], false, "{blocking}");
    let view = view_of(&f, &requirement).await;
    let review = &view["tickets"][0]["acceptance"][0];
    assert_eq!(review["status"], "failed", "{review}");
    assert_eq!(review["judged_by"], "verifier");
    assert_eq!(review["verifier"]["verdict"], "blocking");
    assert_eq!(review["verifier"]["issues"][0], "feature.txt:1 has no test");
    assert_eq!(review["verifier"]["session_id"], json!(reviewer));
    told(
        &f,
        brain,
        &[
            "Peer review",
            "Verifier: blocking: Missing a test",
            "feature.txt:1 has no test",
        ],
    )
    .await;
    wait_event(&f, brain, "turn", Some("completed")).await;

    // A blocking verdict lists its issues.
    let bare = agent_call(
        &f,
        &review_token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "blocking", "review_round": round, "summary": "no" }),
    )
    .await;
    assert!(error_text(&bare).contains("lists its issues"));

    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["acceptance"][1]["met"], false);
    assert_eq!(view["tickets"][0]["acceptance"][1]["judged_by"], "tendly");

    // The person keeps the last word: Accept anyway delivers it, by them.
    let (code, forced) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket}/accept"),
        json!({ "force": true, "report_id": view["tickets"][0]["delivery_report"]["id"] }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{forced}");
    assert_eq!(forced["tickets"][0]["stage"], "delivered");
    assert_eq!(forced["tickets"][0]["acceptance"][1]["judged_by"], "person");
    assert_eq!(forced["tickets"][0]["acceptance"][0]["judged_by"], "person");
    // A delivered ticket takes no more verdicts.
    let late = agent_call(
        &f,
        &review_token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "pass", "review_round": round, "summary": "again" }),
    )
    .await;
    assert!(error_text(&late).contains("no longer waiting"));
    f.state.chats.shutdown().await;
}

fn age_review_retry(f: &Fixture, id: Uuid) {
    let mut ticket = f.state.store.ticket(id).unwrap().unwrap();
    ticket.acceptance[0].checked_at = Some(chrono::Utc::now() - chrono::Duration::seconds(31));
    f.state.store.update_ticket(&ticket).unwrap();
}

#[tokio::test]
async fn unavailable_review_waits_and_retries_when_a_slot_opens() {
    let f = chat_fixture();
    // Only the worker’s own client and a Claude endpoint below the reserve.
    let repo = f.path.join("repo");
    codex_profile(&f).await;
    let claude = claude_profile(&f).await;
    reserve_balance(&f, f.endpoint("codex"), 95.0, 0);
    reserve_balance(&f, claude, 19.0, 0);
    git(&repo, &["checkout", "-qb", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "start"]);
    let brain = new_chat(&f).await;
    call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{brain}/role"),
        json!({ "role": "brain" }),
    )
    .await;
    call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    let token = token_of(&f, brain);
    let planned = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({ "action": "plan", "title": "Solo",
                    "tickets": [{ "key": "A", "title": "Change", "task": "Do", "provider": "codex",
                                  "endpoint_id": f.endpoint("codex"), "deliverable": "code", "acceptance": [] }] }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, worker, "turn", Some("completed")).await;
    agent_call(
        &f,
        &token_of(&f, worker),
        "tendly_report",
        json!({ "state": "ready", "summary": "Done" }),
    )
    .await;
    let view = view_of(&f, &requirement).await;
    let review = &view["tickets"][0]["acceptance"][0];
    assert_eq!(review["kind"], "review");
    assert_eq!(review["label"], "Cross-review");
    assert_eq!(review["status"], "pending");
    assert_eq!(review["met"], false);
    let output = review["output"].as_str().unwrap();
    assert!(output.contains("the worker uses this endpoint"), "{output}");
    assert!(output.contains("Claude (Claude Code)"), "{output}");
    assert!(output.contains("19%"), "{output}");
    assert_eq!(view["tickets"][0]["stage"], "review");
    assert!(view["tickets"][0]["reviewer"].is_null());

    // An alternate Codex endpoint has unknown quota and is eligible as a fallback.
    let (status, fallback) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name":"Alternate Codex","provider":"codex","model":"fixture-alt",
            "environment":{"FIXTURE_AUTH":{"kind":"literal","value":"test"}}}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{fallback}");

    let mut holders = Vec::new();
    let load = crate::conversations::chat_load(&f.state);
    for _ in load.running..load.limit {
        let runtime = Arc::new(conversations::ChatRuntime::for_test());
        let supervisor = tokio::spawn(std::future::pending::<()>());
        let abort = supervisor.abort_handle();
        runtime.supervised_by(supervisor);
        f.state
            .chats
            .register_for_test(Uuid::new_v4(), runtime.clone());
        holders.push((runtime, abort));
    }
    let id = view["tickets"][0]["id"].as_str().unwrap().parse().unwrap();
    // Upgraded servers also reclaim a legacy skip on a still-open ticket.
    let mut old = f.state.store.ticket(id).unwrap().unwrap();
    old.acceptance[0].met = true;
    old.acceptance[0].status = tendly_domain::AcceptanceStatus::Skipped;
    old.acceptance[0].output = Some("Skipped: no eligible reviewer endpoint".into());
    f.state.store.update_ticket(&old).unwrap();
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let review = &view["tickets"][0]["acceptance"][0];
    assert_eq!(review["status"], "pending");
    assert_eq!(review["met"], false);
    assert!(
        review["output"]
            .as_str()
            .unwrap()
            .contains("native chat slots are full")
    );
    assert!(view["tickets"][0]["reviewer"].is_null());

    for (runtime, abort) in holders {
        runtime.retire();
        abort.abort();
    }
    // The scheduler honors the delay, then starts a review without a ready re-report.
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert!(view["tickets"][0]["reviewer"].is_null());
    age_review_retry(&f, id);
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(
        view["tickets"][0]["reviewer"]["endpoint"],
        "Alternate Codex"
    );
    assert_eq!(view["tickets"][0]["acceptance"][0]["status"], "running");
    assert_eq!(view["tickets"][0]["acceptance"][0]["met"], false);
    assert_eq!(view["tickets"][0]["stage"], "review");
    // If the selected endpoint accepts startup but fails its first model request,
    // leave a reason and retry on the now-eligible cross-client endpoint.
    let reviewer = view["tickets"][0]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    fail_review_turn(&f, reviewer, "model_not_found").await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let review = &view["tickets"][0]["acceptance"][0];
    assert_eq!(review["status"], "pending");
    assert_eq!(review["met"], false);
    assert!(
        review["output"]
            .as_str()
            .unwrap()
            .contains("model_not_found")
    );
    reserve_balance(&f, claude, 20.0, 0);
    age_review_retry(&f, id);
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["reviewer"]["endpoint"], "Claude");
    assert_eq!(view["tickets"][0]["acceptance"][0]["status"], "running");

    f.state.chats.shutdown().await;
}

pub(super) async fn wait_reviewer_idle(f: &Fixture, reviewer: Uuid) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !f.state.chats.get(reviewer).is_some_and(|chat| chat.idle()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

async fn fail_review_turn(f: &Fixture, reviewer: Uuid, error: &str) {
    wait_event(f, reviewer, "turn", Some("completed")).await;
    wait_reviewer_idle(f, reviewer).await;
    conversations::persist(&f.state, reviewer, json!({"type":"error","message":error}))
        .await
        .unwrap();
    conversations::persist(
        &f.state,
        reviewer,
        json!({"type":"turn","id":"model-error","status":"failed"}),
    )
    .await
    .unwrap();
}

async fn held_review(f: &Fixture) -> (Uuid, String, Uuid, Uuid) {
    let (brain, requirement, ticket, worker, _) = started(
        f,
        json!([{ "label": "Peer review SIMULATE_REVIEW_HOLD", "kind": "review" }]),
    )
    .await;
    let view = view_of(f, &requirement).await;
    let reviewer = view["tickets"][0]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(f, reviewer, "approval", None).await;
    (brain, ticket, worker, reviewer)
}

async fn release_held_review(f: &Fixture, reviewer: Uuid, decision: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !f
            .state
            .chats
            .get(reviewer)
            .is_some_and(|chat| chat.activity() == "waiting_for_approval")
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let (status, reply) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{reviewer}/conversation/approval"),
        json!({"request_id": "fixture-approval", "decision": decision}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{reply}");
    wait_reviewer_idle(f, reviewer).await;
}

async fn request_follow_up(f: &Fixture, ticket: &str) {
    let (status, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket}/recheck"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
}

async fn busy_review_failure(recheck: bool) {
    use tendly_domain::{AcceptanceStatus, ReviewFailureKind};
    let f = chat_fixture();
    let (brain, ticket, worker, reviewer) = held_review(&f).await;
    let id = ticket.parse().unwrap();
    let endpoint = f.state.store.get_session(reviewer).unwrap().unwrap();
    let endpoint = endpoint.endpoint_profile_id.unwrap();
    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "brain_window_ms": 0 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let before = f.state.store.ticket(id).unwrap().unwrap();
    assert_eq!(before.acceptance[0].status, AcceptanceStatus::Running);
    if recheck {
        request_follow_up(&f, &ticket).await;
    } else {
        let result = agent_call(
            &f,
            &token_of(&f, worker),
            "tendly_report",
            json!({ "state": "ready", "summary": "Ready again" }),
        )
        .await;
        assert_eq!(result["isError"], false, "{result}");
    }
    crate::verifier::retry_reviews(&f.state).await.unwrap();
    let queued = f.state.store.ticket(id).unwrap().unwrap();
    assert_eq!(queued.acceptance[0].status, AcceptanceStatus::Running);
    assert_eq!(
        queued.acceptance[0].checked_at,
        before.acceptance[0].checked_at
    );
    assert_eq!(queued.acceptance[0].output, before.acceptance[0].output);
    assert!(
        queued.acceptance[0]
            .review_retry
            .as_ref()
            .unwrap()
            .requested
    );
    assert_eq!(f.state.store.agent_children(worker).unwrap(), [reviewer]);

    let alternative = f.endpoint("claude_code");
    release_held_review(&f, reviewer, "decline").await;
    crate::verifier::retry_reviews(&f.state).await.unwrap();
    let current = f.state.store.ticket(id).unwrap().unwrap();
    let condition = &current.acceptance[0];
    let retry = condition.review_retry.as_ref().unwrap();
    let failed = &retry.endpoints[&endpoint];
    assert_eq!(failed.failures, 1);
    assert!(failed.retry_at.unwrap() > chrono::Utc::now());
    assert!(failed.notified.contains(&ReviewFailureKind::Model));
    assert!(!retry.requested);
    assert_eq!(condition.status, AcceptanceStatus::Running);
    let children = f.state.store.agent_children(worker).unwrap();
    assert_eq!(children.len(), 2);
    let next = f.state.store.get_session(children[1]).unwrap().unwrap();
    assert_eq!(next.endpoint_profile_id, Some(alternative));
    told(
        &f,
        brain,
        &["Peer review", "model_not_found in active round"],
    )
    .await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn busy_recheck_keeps_the_active_rounds_failure() {
    busy_review_failure(true).await;
}

#[tokio::test]
async fn busy_ready_keeps_the_active_rounds_failure() {
    busy_review_failure(false).await;
}

#[tokio::test]
async fn a_fast_verdict_waits_for_started_and_consumes_a_requested_review_once() {
    use crate::verifier::test_dispatch::{BEFORE_STARTED, WAITING};
    use tendly_domain::{AcceptanceStatus, TicketStage, Verdict};
    use tokio::sync::Notify;

    let f = chat_fixture();
    let (_, ticket, worker, reviewer) = held_review(&f).await;
    let id = ticket.parse().unwrap();
    let first = review_rounds(&f, reviewer)[0];
    request_follow_up(&f, &ticket).await;
    let result = pass_review(&f, reviewer, first, "First round passed").await;
    assert_eq!(result["isError"], false, "{result}");
    let passed = f.state.store.ticket(id).unwrap().unwrap();
    assert_eq!(passed.stage, TicketStage::Review);
    let condition = &passed.acceptance[0];
    assert_eq!(condition.verifier.as_ref().unwrap().verdict, Verdict::Pass);
    assert!(!condition.met);
    assert!(condition.review_retry.as_ref().unwrap().requested);
    release_held_review(&f, reviewer, "accept").await;

    let second = tokio::time::timeout(Duration::from_secs(10), async {
        let sent = Arc::new(Notify::new());
        let resume = Arc::new(Notify::new());
        let dispatch = BEFORE_STARTED.scope(
            (sent.clone(), resume.clone()),
            crate::verifier::retry_reviews(&f.state),
        );
        tokio::pin!(dispatch);
        tokio::select! {
            _ = sent.notified() => {},
            result = &mut dispatch => panic!("dispatch returned before pausing: {result:?}"),
        }
        let rounds = review_rounds(&f, reviewer);
        assert_eq!(rounds.len(), 2);
        assert_ne!(rounds[1], first);
        let waiting = Arc::new(Notify::new());
        let verdict = WAITING.scope(
            waiting.clone(),
            pass_review(&f, reviewer, rounds[1], "Follow-up passed immediately"),
        );
        tokio::pin!(verdict);
        tokio::select! {
            _ = waiting.notified() => {},
            result = &mut verdict => panic!("verdict returned before Started: {result}"),
        }
        assert_eq!(
            f.state.store.ticket(id).unwrap().unwrap().acceptance,
            passed.acceptance
        );
        resume.notify_one();
        dispatch.await.unwrap();
        let next = f.state.store.ticket(id).unwrap().unwrap();
        assert_eq!(next.acceptance[0].status, AcceptanceStatus::Running);
        assert!(next.acceptance[0].checked_at > condition.checked_at);
        assert_eq!(next.acceptance[0].verifier, condition.verifier);
        assert!(!next.acceptance[0].review_retry.as_ref().unwrap().requested);

        let stale = pass_review(&f, reviewer, first, "Delayed first-round duplicate").await;
        assert!(error_text(&stale).contains("does not match the active review round"));
        assert_eq!(
            f.state.store.ticket(id).unwrap().unwrap().acceptance,
            next.acceptance
        );
        let result = verdict.await;
        assert_eq!(result["isError"], false, "{result}");
        rounds[1]
    })
    .await
    .unwrap();

    release_held_review(&f, reviewer, "accept").await;
    crate::verifier::retry_reviews(&f.state).await.unwrap();
    let settled = f.state.store.ticket(id).unwrap().unwrap();
    assert_eq!(settled.stage, TicketStage::Delivered);
    assert_eq!(settled.acceptance[0].status, AcceptanceStatus::Passed);
    assert_eq!(review_rounds(&f, reviewer), [first, second]);
    assert_eq!(f.state.store.agent_children(worker).unwrap(), [reviewer]);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_verdict_stalled_in_snapshot_does_not_hold_up_its_replacement_or_dispatch() {
    use crate::verifier::test_dispatch::SNAPSHOT;
    use tokio::sync::Notify;

    let f = chat_fixture();
    let (_, ticket, _, reviewer) = held_review(&f).await;
    let id = ticket.parse().unwrap();
    let first = review_rounds(&f, reviewer)[0];
    request_follow_up(&f, &ticket).await;

    let entered = Arc::new(Notify::new());
    let resume = Arc::new(Notify::new());
    let old = SNAPSHOT.scope(
        (entered.clone(), resume.clone()),
        pass_review(&f, reviewer, first, "Delayed duplicate"),
    );
    tokio::pin!(old);
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            _ = entered.notified() => {},
            result = &mut old => panic!("verdict returned before snapshot paused: {result}"),
        }
        let result = pass_review(&f, reviewer, first, "First round passed").await;
        assert_eq!(result["isError"], false, "{result}");
        release_held_review(&f, reviewer, "accept").await;
        crate::verifier::retry_reviews(&f.state).await.unwrap();
        assert_eq!(review_rounds(&f, reviewer).len(), 2);
    })
    .await
    .expect("a paused verdict must leave the dispatch lock free");

    let active = f.state.store.ticket(id).unwrap().unwrap();
    let second = review_rounds(&f, reviewer)[1];
    resume.notify_one();
    let result = old.await;
    assert!(
        error_text(&result).contains("does not match the active review round"),
        "{result}"
    );
    assert_eq!(
        f.state.store.ticket(id).unwrap().unwrap().acceptance,
        active.acceptance
    );

    // The same old round is now rejected before reaching the snapshot.
    let result = SNAPSHOT
        .scope(
            (Arc::new(Notify::new()), Arc::new(Notify::new())),
            pass_review(&f, reviewer, first, "Already stale on arrival"),
        )
        .await;
    assert!(
        error_text(&result).contains("does not match the active review round"),
        "{result}"
    );
    let result = pass_review(&f, reviewer, second, "Second round passed").await;
    assert_eq!(result["isError"], false, "{result}");
    release_held_review(&f, reviewer, "accept").await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn only_the_assigned_reviewer_can_submit_current_or_legacy_rounds() {
    use crate::{agent::Caller, verifier::test_dispatch::SNAPSHOT};
    use tendly_domain::{AgentRole, TicketStage};
    use tokio::sync::Notify;

    let f = chat_fixture();
    let (_, ticket, worker, reviewer) = held_review(&f).await;
    let id = ticket.parse().unwrap();
    let round = review_rounds(&f, reviewer)[0];
    let other = new_chat(&f).await;
    f.state
        .store
        .set_session_role(other, Some(AgentRole::Reviewer))
        .unwrap();
    f.state.store.set_agent_parent(other, worker).unwrap();

    let submit = |caller, round| {
        let mut args = json!({"condition": 0, "verdict": "pass", "summary": "Checked"});
        if let Some(round) = round {
            args["review_round"] = json!(round);
        }
        let state = &f.state;
        async move { crate::verifier::call(state, Caller::Session(caller), &args).await }
    };
    let mut current = f.state.store.ticket(id).unwrap().unwrap();
    for (caller, round) in [(other, Some(round)), (reviewer, None)] {
        let error = SNAPSHOT
            .scope(
                (Arc::new(Notify::new()), Arc::new(Notify::new())),
                submit(caller, round),
            )
            .await
            .unwrap_err();
        assert_eq!(error.status, StatusCode::CONFLICT, "{}", error.message);
        assert!(
            error
                .message
                .contains("does not match the active review round")
        );
    }
    assert_eq!(
        f.state.store.ticket(id).unwrap().unwrap().acceptance,
        current.acceptance
    );

    // Older rows have no persisted round, so the current session is the authority.
    current.acceptance[0].review_retry = None;
    f.state.store.update_ticket(&current).unwrap();
    let error = SNAPSHOT
        .scope(
            (Arc::new(Notify::new()), Arc::new(Notify::new())),
            submit(reviewer, None),
        )
        .await
        .unwrap_err();
    assert_eq!(error.status, StatusCode::CONFLICT, "{}", error.message);
    assert_eq!(
        f.state.store.ticket(id).unwrap().unwrap().acceptance,
        current.acceptance
    );
    f.state.store.set_session_role(other, None).unwrap();
    let result = submit(reviewer, None).await.unwrap();
    assert_eq!(result["recorded"], "pass");
    assert_eq!(
        f.state.store.ticket(id).unwrap().unwrap().stage,
        TicketStage::Delivered
    );

    release_held_review(&f, reviewer, "accept").await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_requested_review_survives_reopening_sqlite_and_is_consumed_once() {
    use tendly_domain::{AcceptanceStatus, TicketStage};

    let mut f = chat_fixture();
    let database = f.path.join("requested-review.sqlite");
    f.state.store = Arc::new(Store::open(&database).unwrap());
    let (_, ticket, worker, reviewer) = held_review(&f).await;
    let id = ticket.parse().unwrap();
    request_follow_up(&f, &ticket).await;
    let first = review_rounds(&f, reviewer)[0];
    let result = pass_review(&f, reviewer, first, "Passed with a follow-up pending").await;
    assert_eq!(result["isError"], false, "{result}");
    f.reopen_chat_store(&database).await;
    let reopened = f.state.store.ticket(id).unwrap().unwrap();
    assert_eq!(reopened.acceptance[0].status, AcceptanceStatus::Pending);
    assert!(
        reopened.acceptance[0]
            .review_retry
            .as_ref()
            .unwrap()
            .requested
    );

    crate::verifier::retry_reviews(&f.state).await.unwrap();
    let running = f.state.store.ticket(id).unwrap().unwrap();
    let condition = &running.acceptance[0];
    let retry = condition.review_retry.as_ref().unwrap();
    assert_eq!(condition.status, AcceptanceStatus::Running);
    assert!(!retry.requested);
    let round = retry.round.unwrap();
    assert_ne!(round.id, first);
    assert_ne!(round.reviewer, reviewer);
    assert_eq!(review_rounds(&f, round.reviewer), [round.id]);
    wait_event(&f, round.reviewer, "approval", None).await;
    let result = pass_review(&f, round.reviewer, round.id, "Passed after reopening").await;
    assert_eq!(result["isError"], false, "{result}");
    release_held_review(&f, round.reviewer, "accept").await;
    crate::verifier::retry_reviews(&f.state).await.unwrap();
    let settled = f.state.store.ticket(id).unwrap().unwrap();
    assert_eq!(settled.stage, TicketStage::Delivered);
    assert_eq!(review_rounds(&f, round.reviewer), [round.id]);
    assert_eq!(
        f.state.store.agent_children(worker).unwrap(),
        [reviewer, round.reviewer]
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn review_backoff_survives_reopening_sqlite_and_recheck_clears_it() {
    let mut f = chat_fixture();
    let database = f.path.join("review-retry.sqlite");
    f.state.store = Arc::new(Store::open(&database).unwrap());
    let (_, requirement, ticket, worker, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let id = ticket.parse().unwrap();
    let view = view_of(&f, &requirement).await;
    let reviewer = view["tickets"][0]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    fail_review_turn(&f, reviewer, "model_not_found").await;
    crate::verifier::retry_reviews(&f.state).await.unwrap();
    let row = f.state.store.ticket(id).unwrap().unwrap();
    let retry = row.acceptance[0].review_retry.as_ref().unwrap();
    let (&endpoint, failed) = retry.endpoints.first_key_value().unwrap();
    assert_eq!(failed.failures, 1);
    assert!(failed.retry_at.unwrap() > chrono::Utc::now());

    f.reopen_chat_store(&database).await;
    let reopened = f.state.store.ticket(id).unwrap().unwrap();
    assert_eq!(reopened.acceptance[0].review_retry.as_ref(), Some(retry));
    age_review_retry(&f, id);
    crate::verifier::retry_reviews(&f.state).await.unwrap();
    assert_eq!(f.state.store.agent_children(worker).unwrap(), [reviewer]);

    // With the shared cooldown elapsed, a manual recheck clears the ticket budget.
    f.state.store.clear_endpoint_outcomes(endpoint).unwrap();
    let (status, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket}/recheck"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["tickets"][0]["acceptance"][0]["status"], "running");
    let row = f.state.store.ticket(id).unwrap().unwrap();
    let cleared = &row.acceptance[0].review_retry.as_ref().unwrap().endpoints[&endpoint];
    assert_eq!(cleared.failures, 0);
    assert_eq!(cleared.retry_at, None);
    assert_eq!(cleared.notified, failed.notified);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn failed_reviewer_backs_off_then_stays_pending_and_notifies_once_per_error_class() {
    use tendly_domain::{AcceptanceStatus, ReviewFailureKind};
    let f = chat_fixture();
    let (brain, requirement, ticket, worker, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let id = ticket.parse().unwrap();
    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "brain_window_ms": 0 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let endpoint = f
        .state
        .store
        .list_endpoint_profiles()
        .unwrap()
        .into_iter()
        .find(|profile| profile.name == "Claude")
        .unwrap()
        .id;

    for (attempt, delay) in [Some(30), Some(60), Some(120), None]
        .into_iter()
        .enumerate()
    {
        let view = view_of(&f, &requirement).await;
        let reviewer = view["tickets"][0]["reviewer"]["session_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(view["tickets"][0]["acceptance"][0]["status"], "running");
        // Request IDs change across retries, but the failure class does not.
        fail_review_turn(
            &f,
            reviewer,
            &format!("model_not_found (request {attempt})"),
        )
        .await;
        crate::scheduler::pass(&f.state).await;
        let mut row = f.state.store.ticket(id).unwrap().unwrap();
        let condition = &mut row.acceptance[0];
        assert_eq!(condition.status, AcceptanceStatus::Pending);
        assert!(!condition.met);
        let retry = condition.review_retry.as_mut().unwrap();
        let endpoint_retry = retry.endpoints.get_mut(&endpoint).unwrap();
        assert_eq!(usize::from(endpoint_retry.failures), attempt + 1);
        assert_eq!(
            endpoint_retry.notified.iter().copied().collect::<Vec<_>>(),
            [ReviewFailureKind::Model]
        );
        assert_eq!(
            endpoint_retry
                .retry_at
                .map(|at| (at - condition.checked_at.unwrap()).num_seconds()),
            delay,
        );
        assert_eq!(retry.paused, delay.is_none());

        if attempt == 0 {
            told(&f, brain, &["Peer review", "model_not_found"]).await;
        }

        // The usual pending-review age is elapsed, but endpoint backoff
        // still applies. Aging both deadlines lets the next attempt run.
        condition.checked_at = Some(chrono::Utc::now() - chrono::TimeDelta::seconds(31));
        f.state.store.update_ticket(&row).unwrap();
        crate::scheduler::pass(&f.state).await;
        assert_eq!(
            f.state.store.agent_children(worker).unwrap().len(),
            attempt + 1
        );
        if delay.is_some() {
            row.acceptance[0]
                .review_retry
                .as_mut()
                .unwrap()
                .endpoints
                .get_mut(&endpoint)
                .unwrap()
                .retry_at = Some(chrono::Utc::now() - chrono::TimeDelta::seconds(1));
            f.state.store.update_ticket(&row).unwrap();
            f.state.store.clear_endpoint_outcomes(endpoint).unwrap();
            crate::scheduler::pass(&f.state).await;
        }
    }
    let paused = f.state.store.ticket(id).unwrap().unwrap();
    let reason = paused.acceptance[0].output.as_deref().unwrap();
    assert!(
        reason.contains("automatic retry limit") && reason.contains("model_not_found"),
        "{reason}"
    );
    assert_eq!(paused.stage, tendly_domain::TicketStage::Review);
    crate::scheduler::pass(&f.state).await;
    assert_eq!(
        f.state.store.ticket(id).unwrap().unwrap().acceptance,
        paused.acceptance
    );
    let notices = f
        .state
        .store
        .conversation(brain)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| {
            event["role"] == "user"
                && event["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("model_not_found"))
        })
        .count();
    assert_eq!(notices, 1);
    f.state.store.clear_endpoint_outcomes(endpoint).unwrap();
    let (status, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket}/recheck"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["tickets"][0]["acceptance"][0]["status"], "running");
    assert_eq!(f.state.store.agent_children(worker).unwrap().len(), 5);
    f.state.chats.shutdown().await;
}

/// A reviewer that ends its turns without ever giving a verdict is reminded
/// once; if it still gives none, the round counts as failed (with why) and the
/// review is run again on another endpoint, not left "under review" for good.
#[tokio::test]
async fn a_reviewer_that_never_gives_a_verdict_is_reminded_once_then_replaced() {
    use tendly_domain::AcceptanceStatus;
    let f = chat_fixture();
    f.state
        .unreported_escalation
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let (_, _, ticket, worker, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let id = ticket.parse().unwrap();
    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "brain_window_ms": 0 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reviewer = f.state.store.agent_children(worker).unwrap()[0];
    let endpoint = f
        .state
        .store
        .get_session(reviewer)
        .unwrap()
        .unwrap()
        .endpoint_profile_id
        .unwrap();
    // The fixture's turn ends with no verdict: the first look asks for one.
    wait_event(&f, reviewer, "turn", Some("completed")).await;
    wait_reviewer_idle(&f, reviewer).await;
    crate::verifier::retry_reviews(&f.state).await.unwrap();
    let reminders = |f: &Fixture| {
        f.state
            .store
            .conversation(reviewer)
            .unwrap()
            .events
            .iter()
            .filter(|e| {
                e["role"] == "user"
                    && e["text"]
                        .as_str()
                        .is_some_and(|t| t.starts_with(crate::verifier::VERDICT_REMINDER))
            })
            .count()
    };
    assert_eq!(reminders(&f), 1);
    assert_eq!(
        f.state.store.ticket(id).unwrap().unwrap().acceptance[0].status,
        AcceptanceStatus::Running
    );
    // The reminder's turn ends without a verdict too.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let completed = f
                .state
                .store
                .conversation(reviewer)
                .unwrap()
                .events
                .iter()
                .filter(|e| e["type"] == "turn" && e["status"] == "completed")
                .count();
            if completed >= 2 && f.state.chats.get(reviewer).is_some_and(|c| c.idle()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the reminder's turn ends");
    crate::verifier::retry_reviews(&f.state).await.unwrap();
    assert_eq!(reminders(&f), 1, "asked once");
    let current = f.state.store.ticket(id).unwrap().unwrap();
    let retry = current.acceptance[0].review_retry.as_ref().unwrap();
    let failed = &retry.endpoints[&endpoint];
    assert_eq!(failed.failures, 1);
    assert!(failed.last_error.contains("复审员未提交结论"), "{failed:?}");
    assert_eq!(current.acceptance[0].status, AcceptanceStatus::Pending);
    // After the usual retry delay it is reviewed again, by a new reviewer.
    let mut row = current.clone();
    row.acceptance[0].checked_at = Some(chrono::Utc::now() - chrono::TimeDelta::seconds(31));
    row.acceptance[0]
        .review_retry
        .as_mut()
        .unwrap()
        .endpoints
        .get_mut(&endpoint)
        .unwrap()
        .retry_at = Some(chrono::Utc::now() - chrono::TimeDelta::seconds(1));
    f.state.store.update_ticket(&row).unwrap();
    f.state.store.clear_endpoint_outcomes(endpoint).unwrap();
    crate::scheduler::pass(&f.state).await;
    let children = f.state.store.agent_children(worker).unwrap();
    assert_eq!(children.len(), 2);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn refreshed_zero_reserve_prevents_launch_and_reuse_of_a_reviewer() {
    let f = chat_fixture();
    let (_, requirement, ticket, worker, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let view = view_of(&f, &requirement).await;
    let reviewer = view["tickets"][0]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_reviewer_idle(&f, reviewer).await;
    let endpoint = f
        .state
        .store
        .get_session(reviewer)
        .unwrap()
        .unwrap()
        .endpoint_profile_id
        .unwrap();
    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "quota_reserve_percent": 0 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let recheck = format!("/api/orchestrator/tickets/{ticket}/recheck");

    // With room, a recheck uses the same live reviewer.
    let (status, view) = call(f.app(), "POST", &recheck, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(
        view["tickets"][0]["reviewer"]["session_id"],
        json!(reviewer)
    );
    let prompts = || {
        f.state
            .store
            .conversation(reviewer)
            .unwrap()
            .events
            .into_iter()
            .filter(|event| {
                event["role"] == "user"
                    && !event["text"]
                        .as_str()
                        .is_some_and(|t| t.starts_with(crate::verifier::VERDICT_REMINDER))
            })
            .count()
    };
    assert_eq!(prompts(), 2);
    wait_reviewer_idle(&f, reviewer).await;

    // First a live reviewer that would be reused, then a stopped one that
    // would be launched again. A money balance has no reserve to read.
    let unit = json!({"kind":"percentage"});
    for reuse in [true, false] {
        let stale = chrono::Utc::now() - chrono::TimeDelta::seconds(601);
        f.state
            .store
            .set_endpoint_balance(
                endpoint,
                &json!({
                    "config": {"unit":unit, "query_url":"https://example.invalid/balance",
                        "auth":{"kind":"none"}, "script":"return {value:0};"},
                    "reading": {"unit":unit, "value":"25", "checked_at":stale}
                })
                .to_string(),
            )
            .unwrap();
        let (status, view) = call(f.app(), "POST", &recheck, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        let review = &view["tickets"][0]["acceptance"][0];
        assert_eq!(review["status"], "pending", "{review}");
        assert!(
            review["output"]
                .as_str()
                .unwrap()
                .contains("Its balance is used up")
        );
        assert_eq!(
            crate::balances::last_value(&f.state, endpoint)
                .await
                .unwrap(),
            Some(0.0)
        );
        assert_eq!(prompts(), 2);
        assert_eq!(f.state.store.agent_children(worker).unwrap(), [reviewer]);

        // Apply the same check to the launch path on the next iteration.
        if reuse {
            f.state.chats.stop(reviewer).await.unwrap();
        }
    }
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn legacy_no_endpoint_failure_is_retried_with_its_blocking_verdict_intact() {
    let f = chat_fixture();
    let (_, requirement, ticket, _, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let view = view_of(&f, &requirement).await;
    let reviewer = view["tickets"][0]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, reviewer, "turn", Some("completed")).await;
    let verdict = agent_call(
        &f,
        &token_of(&f, reviewer),
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "blocking", "review_round": review_rounds(&f, reviewer)[0], "summary": "Missing coverage",
                "issues": ["feature.txt:1 needs a test"] }),
    )
    .await;
    assert_eq!(verdict["isError"], false, "{verdict}");
    let id = ticket.parse().unwrap();
    let mut old = f.state.store.ticket(id).unwrap().unwrap();
    let note = old.acceptance[0].verifier.clone().unwrap();
    // A real blocking result waits for a recheck. Only the historical
    // no-endpoint marker puts an old Failed row back into automatic dispatch.
    crate::scheduler::pass(&f.state).await;
    assert_eq!(
        f.state.store.ticket(id).unwrap().unwrap().acceptance,
        old.acceptance
    );

    old.acceptance[0].output = Some("Skipped: no eligible reviewer endpoint".into());
    f.state.store.update_ticket(&old).unwrap();
    crate::scheduler::pass(&f.state).await;
    let retried = f.state.store.ticket(id).unwrap().unwrap();
    assert_eq!(retried.stage, tendly_domain::TicketStage::Review);
    assert_eq!(
        retried.acceptance[0].status,
        tendly_domain::AcceptanceStatus::Running
    );
    assert!(!retried.acceptance[0].met);
    assert_eq!(retried.acceptance[0].verifier.as_ref(), Some(&note));
    f.state.chats.shutdown().await;
}

async fn check_manual_override_auth(route: &str, mut body: Value) {
    const DEPLOYMENT: &str = "deployment-token-for-review-override-tests";
    let mut f = chat_fixture();
    let (_, requirement, ticket, worker, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let view = view_of(&f, &requirement).await;
    body["report_id"] = view["tickets"][0]["delivery_report"]["id"].clone();
    f.state.security =
        security::Security::for_test("127.0.0.1:8787".parse().unwrap(), Some(DEPLOYMENT));
    let worker_token = token_of(&f, worker);
    let path = format!("/api/orchestrator/tickets/{ticket}/{route}");

    let (status, result) = agent_request(
        f.app(),
        "POST",
        &path,
        Some(&worker_token),
        Some("web"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{result}");
    let unchanged = f
        .state
        .store
        .ticket(ticket.parse().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(unchanged.stage, tendly_domain::TicketStage::Review);
    assert!(!unchanged.acceptance[0].met);

    let (status, result) =
        agent_request(f.app(), "POST", &path, Some(DEPLOYMENT), Some("web"), body).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["tickets"][0]["stage"], "delivered");
    assert_eq!(result["tickets"][0]["acceptance"][0]["manual"], true);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn session_token_cannot_manually_tick_a_review_under_deployment_auth() {
    check_manual_override_auth("acceptance/0", json!({ "met": true })).await;
}

#[tokio::test]
async fn session_token_cannot_force_accept_a_review_under_deployment_auth() {
    check_manual_override_auth("accept", json!({ "force": true })).await;
}

#[tokio::test]
async fn plans_default_to_cross_review_and_respect_ticket_and_preference_opt_outs() {
    let f = chat_fixture();
    codex_profile(&f).await;
    let brain = new_chat(&f).await;
    call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{brain}/role"),
        json!({"role": "brain"}),
    )
    .await;
    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = token_of(&f, brain);
    let ticket = |key| {
        json!({
            "key": key, "title": key, "task": "Do it",
            "provider": "codex", "endpoint_id": f.endpoint("codex")
        })
    };
    let plan = |tickets| json!({"action": "plan", "title": "Review defaults", "tickets": tickets});
    let mut disabled = ticket("disabled");
    disabled["review"] = json!(false);
    let mut file = ticket("file");
    file["deliverable"] = json!("file");
    let mut explicit = ticket("explicit");
    explicit["acceptance"] = json!([{"label": "Peer review", "kind": "review"}]);
    let result = agent_call(
        &f,
        &token,
        "tendly_ticket",
        plan(vec![ticket("default"), disabled, file, explicit]),
    )
    .await;
    let result = tool_text(&result);
    let view = view_of(&f, result["requirement_id"].as_str().unwrap()).await;
    let acceptance = |index: usize| &view["tickets"][index]["acceptance"];
    assert_eq!(acceptance(0)[1]["kind"], "review");
    assert_eq!(acceptance(1).as_array().unwrap().len(), 1);
    assert_eq!(acceptance(2).as_array().unwrap().len(), 1);
    assert_eq!(acceptance(3).as_array().unwrap().len(), 1);
    assert_eq!(acceptance(3)[0]["label"], "Peer review");

    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/preferences",
        json!({"cross_review": false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let result =
        tool_text(&agent_call(&f, &token, "tendly_ticket", plan(vec![ticket("off")])).await);
    let view = view_of(&f, result["requirement_id"].as_str().unwrap()).await;
    assert_eq!(
        view["tickets"][0]["acceptance"].as_array().unwrap().len(),
        1
    );
    f.state.chats.shutdown().await;
}

pub(super) async fn current_reviewer(f: &Fixture, requirement: &str) -> Uuid {
    let view = view_of(f, requirement).await;
    view["tickets"][0]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

pub(super) async fn block_review(f: &Fixture, reviewer: Uuid, round: Uuid, issue: &str) -> Value {
    agent_call(
        f,
        &token_of(f, reviewer),
        "tendly_verdict",
        json!({
            "condition": 0, "review_round": round, "verdict": "blocking",
            "summary": issue, "issues": [issue], "suggestions": ["Optional cleanup"],
        }),
    )
    .await
}

pub(super) async fn worker_review_report(f: &Fixture, worker: Uuid, state: &str, summary: &str) {
    let result = agent_call(f, &token_of(f, worker), "tendly_report", json!({
        "state": state, "summary": summary,
        "question": if state == "waiting" { json!("Can we keep the original behavior?") } else { Value::Null },
    })).await;
    assert_eq!(result["isError"], false, "{result}");
}

fn repair_brain_messages(f: &Fixture, brain: Uuid, text: &str) -> usize {
    f.state
        .store
        .conversation(brain)
        .unwrap()
        .events
        .iter()
        .filter(|event| {
            event["role"] == "user"
                && event["text"]
                    .as_str()
                    .is_some_and(|body| body.contains(text))
        })
        .count()
}

#[tokio::test]
async fn automatic_repair_rechecks_the_increment_and_escalates_once_at_the_default_limit() {
    let f = chat_fixture();
    let (brain, requirement, ticket, worker, worktree) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let id = ticket.parse().unwrap();
    let reviewer = current_reviewer(&f, &requirement).await;
    wait_event(&f, reviewer, "turn", Some("completed")).await;

    for round in 0..3 {
        let review_id = review_rounds(&f, reviewer)[round];
        let issue = format!("fixture blocker {}", round + 1);
        let verdict = block_review(&f, reviewer, review_id, &issue).await;
        assert_eq!(verdict["isError"], false, "{verdict}");
        let stored = f.state.store.ticket(id).unwrap().unwrap();
        let retry = stored.acceptance[0].review_retry.as_ref().unwrap();
        assert_eq!(retry.rounds.len(), round + 1);
        assert!(retry.reviewed_head.is_some());
        assert_eq!(retry.rounds[round].suggestions, ["Optional cleanup"]);
        if round == 2 {
            assert!(retry.repair_message.is_none());
            assert!(retry.repair_stopped.as_deref().unwrap().contains("limit"));
            break;
        }
        assert_eq!(usize::from(retry.repair_attempts), round + 1);
        told(&f, worker, &["Fix only these items", &issue]).await;
        wait_event(&f, worker, "turn", Some("completed")).await;
        assert!(!said_to(&f, brain, &issue));

        std::fs::write(worktree.join("feature.txt"), format!("repair {round}\n")).unwrap();
        git(&worktree, &["add", "feature.txt"]);
        git(&worktree, &["commit", "-qm", "Repair"]);
        worker_review_report(&f, worker, "ready", "repair handoff").await;
        told(
            &f,
            reviewer,
            &[
                &issue,
                "incremental diff",
                "full diff (omit condition) is for reference only",
                "data-loss",
            ],
        )
        .await;
        assert_eq!(current_reviewer(&f, &requirement).await, reviewer);
        // A repair handoff is Tendly's to recheck: it never wakes the brain.
        crate::scheduler::pass(&f.state).await;
        assert!(!said_to(&f, brain, "repair handoff"));
        let diff = tool_text(
            &agent_call(
                &f,
                &token_of(&f, reviewer),
                "tendly_review_diff",
                json!({"condition": 0}),
            )
            .await,
        );
        assert!(
            diff["diff"]
                .as_str()
                .unwrap()
                .contains(&format!("+repair {round}"))
        );
        wait_event(&f, reviewer, "turn", Some("completed")).await;
    }
    told(
        &f,
        brain,
        &[
            "automatic review repair limit",
            "fixture blocker 1",
            "fixture blocker 2",
            "fixture blocker 3",
        ],
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    assert_eq!(
        repair_brain_messages(&f, brain, "automatic review repair limit"),
        1
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_worker_declining_automatic_repair_escalates_once_with_its_reason() {
    let f = chat_fixture();
    let (brain, requirement, ticket, worker, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let reviewer = current_reviewer(&f, &requirement).await;
    wait_event(&f, reviewer, "turn", Some("completed")).await;
    let verdict = block_review(
        &f,
        reviewer,
        review_rounds(&f, reviewer)[0],
        "fixture disagreement",
    )
    .await;
    assert_eq!(verdict["isError"], false, "{verdict}");
    told(&f, worker, &["Fix only these items"]).await;
    wait_event(&f, worker, "turn", Some("completed")).await;
    worker_review_report(
        &f,
        worker,
        "waiting",
        "The current format is required for compatibility.",
    )
    .await;
    told(
        &f,
        brain,
        &[
            "worker declined",
            "fixture disagreement",
            "required for compatibility",
        ],
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    assert_eq!(repair_brain_messages(&f, brain, "worker declined"), 1);
    // The waiting report is folded into the escalation, not sent again.
    assert_eq!(
        repair_brain_messages(&f, brain, "Can we keep the original behavior?"),
        1
    );
    let stored = f
        .state
        .store
        .ticket(ticket.parse().unwrap())
        .unwrap()
        .unwrap();
    assert!(
        stored.acceptance[0]
            .review_retry
            .as_ref()
            .unwrap()
            .repair_stopped
            .is_some()
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn force_accept_preserves_active_and_pending_reviews_and_drafts_a_follow_up() {
    for paused in [false, true] {
        let f = chat_fixture();
        let (brain, requirement, ticket, worker, _) = started_with(
            &f,
            json!([{ "label": "Peer review", "kind": "review" }]),
            paused,
        )
        .await;
        let id: Uuid = ticket.parse().unwrap();
        let view = view_of(&f, &requirement).await;
        let report_id = view["tickets"][0]["delivery_report"]["id"].clone();
        let reviewer = if paused {
            None
        } else {
            Some(current_reviewer(&f, &requirement).await)
        };
        let (status, accepted) = call(
            f.app(),
            "POST",
            &format!("/api/orchestrator/tickets/{ticket}/accept"),
            json!({"report_id": report_id}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{accepted}");
        assert_eq!(accepted["tickets"][0]["stage"], "review");
        assert_eq!(accepted["tickets"][0]["review_report_confirmed"], true);
        let (status, delivered) = call(
            f.app(),
            "POST",
            &format!("/api/orchestrator/tickets/{ticket}/accept"),
            json!({"force": true, "report_id": report_id}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{delivered}");
        assert_eq!(delivered["tickets"][0]["stage"], "delivered");
        assert_eq!(delivered["tickets"][0]["acceptance"][0]["manual"], true);
        let pin = delivered["tickets"][0]["acceptance"][0]["review_retry"]["delivery_head"].clone();
        assert_eq!(pin.as_str().map(str::len), Some(40), "{delivered}");
        if paused {
            super::orchestrator_tests::set_paused(&f, false).await;
            crate::scheduler::pass(&f.state).await;
        }
        let active = current_reviewer(&f, &requirement).await;
        assert!(reviewer.is_none_or(|reviewer| reviewer == active));
        wait_event(&f, active, "turn", Some("completed")).await;
        let round = review_rounds(&f, active)[0];
        let verdict = block_review(&f, active, round, "Fixture post-delivery blocker").await;
        assert_eq!(verdict["isError"], false, "{verdict}");
        let duplicate = block_review(&f, active, round, "Fixture post-delivery blocker").await;
        assert_eq!(duplicate["isError"], true, "{duplicate}");
        told(
            &f,
            brain,
            &["Follow-up fix draft", "Fixture post-delivery blocker"],
        )
        .await;
        let view = view_of(&f, &requirement).await;
        assert_eq!(view["tickets"].as_array().unwrap().len(), 2);
        assert_eq!(view["tickets"][0]["stage"], "delivered");
        assert_eq!(view["tickets"][0]["acceptance"][0]["met"], true);
        assert_eq!(view["tickets"][0]["acceptance"][0]["judged_by"], "person");
        assert_eq!(view["tickets"][1]["stage"], "draft");
        assert_eq!(view["tickets"][1]["kind"], "fix");
        assert_eq!(view["tickets"][1]["follow_up_to"], json!(id));
        assert_eq!(view["tickets"][1]["base"], pin);
        assert!(!said_to(&f, worker, "Fix only these items"));
        assert_eq!(repair_brain_messages(&f, brain, "Follow-up fix draft"), 1);
        f.state.chats.shutdown().await;
    }
}

#[tokio::test]
async fn a_recently_failed_gemini_reviewer_yields_to_a_healthy_claude_endpoint() {
    let f = chat_fixture();
    let (_, requirement, _, _, _) = started_with(
        &f,
        json!([{ "label": "Peer review", "kind": "review" }]),
        true,
    )
    .await;
    let (status, gemini) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name":"Gemini","provider":"gemini","environment":{"FIXTURE_AUTH":{"kind":"literal","value":"test"}}}),
    ).await;
    assert_eq!(status, StatusCode::CREATED, "{gemini}");
    let gemini_id = gemini["id"].as_str().unwrap().parse().unwrap();
    let claude = f
        .state
        .store
        .list_endpoint_profiles()
        .unwrap()
        .into_iter()
        .find(|profile| profile.provider == ProviderKind::ClaudeCode)
        .unwrap();
    f.state
        .store
        .record_endpoint_outcome(tendly_persistence::EndpointOutcome {
            endpoint: gemini_id,
            // The immediate cooldown has elapsed; history should still inform ordering.
            at: chrono::Utc::now().timestamp() - 120,
            failure: Some("The reviewer client stopped".into()),
            retry_at: None,
        })
        .unwrap();
    crate::endpoint_routing::record(&f.state, claude.id, None, None).await;
    super::orchestrator_tests::set_paused(&f, false).await;
    let view = until(&f, &requirement, |view| {
        view["tickets"][0]["reviewer"].is_object()
    })
    .await;
    assert_eq!(view["tickets"][0]["reviewer"]["provider"], "claude_code");
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_failed_review_names_its_session_and_endpoint_and_can_move_to_another_endpoint() {
    use tendly_domain::{AcceptanceStatus, ReviewFailureKind};
    let f = chat_fixture();
    let (brain, requirement, ticket, worker, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let id = ticket.parse().unwrap();
    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "brain_window_ms": 0 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, other) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({ "name": "Claude B", "provider": "claude_code", "model": "fixture-review-model", "environment": {"FIXTURE_AUTH": {"kind": "literal", "value": "test"}} }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other}");

    // Nothing has failed yet: there is nothing to move.
    let view = view_of(&f, &requirement).await;
    let acceptance = &view["tickets"][0]["acceptance"][0];
    assert_eq!(acceptance["status"], "running");
    let reviewer: Uuid = view["tickets"][0]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        acceptance["review_retry"]["round"]["reviewer"],
        reviewer.to_string(),
        "a review under way carries its reviewer session as a field"
    );
    let switch = format!("/api/orchestrator/tickets/{ticket}/review/switch-endpoint");
    let (status, _) = call(f.app(), "POST", &switch, Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let failed_on = f
        .state
        .store
        .get_session(reviewer)
        .unwrap()
        .unwrap()
        .endpoint_profile_id
        .unwrap();
    fail_review_turn(&f, reviewer, "request failed: HTTP 400 Bad Request").await;
    crate::scheduler::pass(&f.state).await;
    let row = f.state.store.ticket(id).unwrap().unwrap();
    let condition = &row.acceptance[0];
    assert_eq!(condition.status, AcceptanceStatus::Pending);
    let failure = condition
        .review_retry
        .as_ref()
        .and_then(|retry| retry.last_failure.as_ref())
        .expect("the failure is recorded as a field");
    assert_eq!(failure.session, Some(reviewer));
    assert_eq!(failure.endpoint, Some(failed_on));
    assert!(
        failure
            .endpoint_name
            .as_deref()
            .is_some_and(|name| name.starts_with("Claude"))
    );
    assert_eq!(failure.kind, ReviewFailureKind::Turn);
    assert!(failure.error.contains("HTTP 400"), "{}", failure.error);
    let view = view_of(&f, &requirement).await;
    assert_eq!(
        view["tickets"][0]["acceptance"][0]["review_retry"]["last_failure"]["session"],
        reviewer.to_string()
    );

    // Retry on another endpoint: the failed one is out, the review starts at once.
    let (status, view) = call(f.app(), "POST", &switch, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let view = until(&f, &requirement, |view| {
        view["tickets"][0]["acceptance"][0]["status"] == "running"
    })
    .await;
    let next: Uuid = view["tickets"][0]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(next, reviewer);
    let next_endpoint = f
        .state
        .store
        .get_session(next)
        .unwrap()
        .unwrap()
        .endpoint_profile_id
        .unwrap();
    assert_ne!(
        next_endpoint, failed_on,
        "the endpoint that failed is left out"
    );
    let row = f.state.store.ticket(id).unwrap().unwrap();
    let retry = row.acceptance[0].review_retry.as_ref().unwrap();
    assert!(
        retry.last_failure.is_none(),
        "a new round clears the failure"
    );
    assert!(retry.endpoints[&failed_on].failures >= 4);

    // The sidebar's toggle covers the reviewers too, each marked with its ticket and part.
    let (_, brains) = call(f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
    let marks = brains["brains"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["session"]["id"] == brain.to_string())
        .unwrap()["ticket_sessions"]
        .as_array()
        .unwrap()
        .clone();
    let role_of = |session: Uuid| {
        marks
            .iter()
            .find(|mark| mark["session_id"] == session.to_string())
            .map(|mark| (mark["role"].clone(), mark["ticket_key"].clone()))
    };
    assert_eq!(role_of(worker), Some((json!("worker"), json!("A"))));
    assert_eq!(role_of(reviewer), Some((json!("reviewer"), json!("A"))));
    assert_eq!(role_of(next), Some((json!("reviewer"), json!("A"))));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn integration_defers_r1_constituents_reviews_combined_diff_and_attributes_follow_up() {
    let f = chat_fixture();
    codex_profile(&f).await;
    claude_profile(&f).await;
    let repo = f.path.join("repo");
    git(&repo, &["checkout", "-qb", "main"]);
    std::fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-qm", "init"]);

    let brain = new_chat(&f).await;
    call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{brain}/role"),
        json!({ "role": "brain" }),
    )
    .await;
    call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    let token = token_of(&f, brain);
    let planned = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan",
                "title": "Unified integration review",
                "goal": "Review constituents together in I",
                "tickets": [
                    {
                        "key": "A",
                        "title": "Feature A",
                        "task": "Create a.txt",
                        "provider": "codex",
                        "endpoint_id": f.endpoint("codex"),
                        "deliverable": "code"
                    },
                    {
                        "key": "B",
                        "title": "Feature B",
                        "task": "Create b.txt",
                        "provider": "codex",
                        "endpoint_id": f.endpoint("codex"),
                        "deliverable": "code"
                    },
                    {
                        "key": "I",
                        "title": "Integrate A and B",
                        "task": "Combine A and B and verify",
                        "provider": "codex",
                        "endpoint_id": f.endpoint("codex"),
                        "deliverable": "code",
                        "integration": true,
                        "depends_on": ["A", "B"]
                    }
                ]
            }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let view = view_of(&f, &requirement).await;
    assert!(
        view["tickets"][0]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["kind"] != "review"),
        "R1 constituent A should skip standalone review: {view}"
    );
    assert!(
        view["tickets"][1]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["kind"] != "review"),
        "R1 constituent B should skip standalone review: {view}"
    );
    assert_eq!(view["tickets"][0]["review_deferred_to"]["key"], "I");
    assert_eq!(view["tickets"][1]["review_deferred_to"]["key"], "I");
    assert_eq!(view["tickets"][2]["integration"], true);
    assert!(
        view["tickets"][2]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "review"),
        "integration ticket I keeps cross-review"
    );

    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    let view = until(&f, &requirement, |v| {
        v["tickets"][0]["session_id"].is_string() && v["tickets"][1]["session_id"].is_string()
    })
    .await;
    let worker_a: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let worker_b: Uuid = view["tickets"][1]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, worker_a, "turn", Some("completed")).await;
    wait_event(&f, worker_b, "turn", Some("completed")).await;

    let wt_a = PathBuf::from(
        f.state
            .store
            .get_session(worker_a)
            .unwrap()
            .unwrap()
            .checkout_path
            .unwrap(),
    );
    std::fs::write(wt_a.join("a.txt"), "alpha\n").unwrap();
    git(&wt_a, &["add", "a.txt"]);
    git(&wt_a, &["commit", "-qm", "Implement A feature"]);

    let wt_b = PathBuf::from(
        f.state
            .store
            .get_session(worker_b)
            .unwrap()
            .unwrap()
            .checkout_path
            .unwrap(),
    );
    std::fs::write(wt_b.join("b.txt"), "beta\n").unwrap();
    git(&wt_b, &["add", "b.txt"]);
    git(&wt_b, &["commit", "-qm", "Implement B feature"]);

    for worker in [worker_a, worker_b] {
        let res = agent_call(
            &f,
            &token_of(&f, worker),
            "tendly_report",
            json!({ "state": "ready", "summary": "Done and checked locally" }),
        )
        .await;
        assert_eq!(res["isError"], false, "{res}");
    }

    // Both A and B deliver without any reviewer session, and I starts!
    let view = until(&f, &requirement, |v| {
        v["tickets"][0]["stage"] == "delivered"
            && v["tickets"][1]["stage"] == "delivered"
            && v["tickets"][2]["session_id"].is_string()
    })
    .await;
    assert!(view["tickets"][0]["reviewer"].is_null());
    assert!(view["tickets"][1]["reviewer"].is_null());

    let worker_i: Uuid = view["tickets"][2]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, worker_i, "turn", Some("completed")).await;
    let wt_i = PathBuf::from(
        f.state
            .store
            .get_session(worker_i)
            .unwrap()
            .unwrap()
            .checkout_path
            .unwrap(),
    );
    std::fs::write(wt_i.join("a.txt"), "alpha\n").unwrap();
    std::fs::write(wt_i.join("b.txt"), "beta\n").unwrap();
    git(&wt_i, &["add", "a.txt", "b.txt"]);
    git(&wt_i, &["commit", "-qm", "Integrate A and B"]);

    let ready_i = agent_call(
        &f,
        &token_of(&f, worker_i),
        "tendly_report",
        json!({ "state": "ready", "summary": "Integrated", "detail": "Ran cargo test -p tendly-domain: 11 passed" }),
    )
    .await;
    assert_eq!(ready_i["isError"], false, "{ready_i}");

    let view = until(&f, &requirement, |v| {
        v["tickets"][2]["reviewer"].is_object()
    })
    .await;
    let reviewer: Uuid = view["tickets"][2]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    told(
        &f,
        reviewer,
        &[
            "This is an integration ticket",
            "Constituent tickets:",
            "Implement A feature",
            "Implement B feature",
            "Ran cargo test -p tendly-domain: 11 passed",
            "do NOT re-run full test suites",
        ],
    )
    .await;

    let diff =
        tool_text(&agent_call(&f, &token_of(&f, reviewer), "tendly_review_diff", json!({})).await);
    let patch = diff["diff"].as_str().unwrap();
    assert!(
        patch.contains("+alpha") && patch.contains("+beta"),
        "{patch}"
    );

    // Force-accept I and submit a post-delivery blocker referencing a.txt -> follow-up attributes to A!
    let ticket_i_id = view["tickets"][2]["id"].as_str().unwrap();
    let report_id = view["tickets"][2]["delivery_report"]["id"].clone();
    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_i_id}/accept"),
        json!({ "force": true, "report_id": report_id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let round = review_rounds(&f, reviewer)[0];
    let verdict = agent_call(
        &f,
        &token_of(&f, reviewer),
        "tendly_verdict",
        json!({
            "condition": 1,
            "review_round": round,
            "verdict": "blocking",
            "summary": "Missing validation in a.txt",
            "issues": ["a.txt:1 missing validation"]
        }),
    )
    .await;
    assert_eq!(verdict["isError"], false, "{verdict}");
    let view = until(&f, &requirement, |v| {
        v["tickets"].as_array().unwrap().len() == 4
    })
    .await;
    let fix = &view["tickets"][3];
    assert_eq!(fix["kind"], "fix");
    assert_ne!(fix["integration"], true);
    assert!(
        fix["task"]
            .as_str()
            .unwrap()
            .contains("[A · Feature A] a.txt:1 missing validation"),
        "{fix}"
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn integration_keeps_cross_review_for_r2_r3_constituents_and_sensitive_paths() {
    let f = chat_fixture();
    codex_profile(&f).await;
    claude_profile(&f).await;
    let repo = f.path.join("repo");
    git(&repo, &["checkout", "-qb", "main"]);
    std::fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-qm", "init"]);

    let brain = new_chat(&f).await;
    let workspace = f.state.store.list_workspaces().unwrap()[0].id;
    f.state
        .store
        .set_sensitive_paths(workspace, &["migrations/".to_owned()])
        .unwrap();
    call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{brain}/role"),
        json!({ "role": "brain" }),
    )
    .await;
    call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    let token = token_of(&f, brain);
    let planned = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan",
                "title": "Mixed risk constituents",
                "tickets": [
                    {
                        "key": "A",
                        "title": "Sensitive auth change",
                        "task": "Change auth",
                        "provider": "codex",
                        "endpoint_id": f.endpoint("codex"),
                        "risk": "R2",
                        "risk_reason": "security"
                    },
                    {
                        "key": "B",
                        "title": "Maybe migration",
                        "task": "Write code",
                        "provider": "codex",
                        "endpoint_id": f.endpoint("codex"),
                        "risk": "R1"
                    },
                    {
                        "key": "I",
                        "title": "Integrate",
                        "task": "Integrate",
                        "provider": "codex",
                        "endpoint_id": f.endpoint("codex"),
                        "integration": true,
                        "depends_on": ["A", "B"]
                    }
                ]
            }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let view = view_of(&f, &requirement).await;
    assert!(
        view["tickets"][0]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "review"),
        "R2 constituent A must keep its own cross-review"
    );
    assert!(view["tickets"][0]["review_deferred_to"].is_null());
    assert!(
        view["tickets"][1]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["kind"] != "review"),
        "R1 constituent B starts without standalone cross-review"
    );
    assert_eq!(view["tickets"][1]["review_deferred_to"]["key"], "I");

    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    let view = until(&f, &requirement, |v| {
        v["tickets"][1]["session_id"].is_string()
    })
    .await;
    let worker_b: Uuid = view["tickets"][1]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, worker_b, "turn", Some("completed")).await;
    let wt_b = PathBuf::from(
        f.state
            .store
            .get_session(worker_b)
            .unwrap()
            .unwrap()
            .checkout_path
            .unwrap(),
    );
    std::fs::create_dir_all(wt_b.join("migrations")).unwrap();
    std::fs::write(wt_b.join("migrations/0099_test.sql"), "SELECT 1;\n").unwrap();
    git(&wt_b, &["add", "migrations/0099_test.sql"]);
    git(&wt_b, &["commit", "-qm", "Add migration"]);

    let res = agent_call(
        &f,
        &token_of(&f, worker_b),
        "tendly_report",
        json!({ "state": "ready", "summary": "Added migration" }),
    )
    .await;
    assert_eq!(res["isError"], false, "{res}");

    // Sensitive path raises B to R2, restores Cross-review, clears review_deferred_to, and dispatches reviewer!
    let view = until(&f, &requirement, |v| {
        v["tickets"][1]["reviewer"].is_object()
    })
    .await;
    assert_eq!(view["tickets"][1]["risk"]["tier"], "R2");
    assert!(view["tickets"][1]["review_deferred_to"].is_null());
    assert!(
        view["tickets"][1]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "review")
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn cancelling_integration_ticket_restores_constituent_review() {
    let f = chat_fixture();
    codex_profile(&f).await;
    let repo = f.path.join("repo");
    git(&repo, &["checkout", "-qb", "main"]);
    std::fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-qm", "init"]);

    let brain = new_chat(&f).await;
    call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{brain}/role"),
        json!({ "role": "brain" }),
    )
    .await;
    call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    let token = token_of(&f, brain);
    let planned = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan",
                "title": "Cancel integration",
                "tickets": [
                    {
                        "key": "A",
                        "title": "Code A",
                        "task": "Code A",
                        "provider": "codex",
                        "endpoint_id": f.endpoint("codex")
                    },
                    {
                        "key": "I",
                        "title": "Integrate",
                        "task": "Integrate",
                        "provider": "codex",
                        "endpoint_id": f.endpoint("codex"),
                        "integration": true,
                        "depends_on": ["A"]
                    }
                ]
            }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let int_id = planned["tickets"][1]["id"].as_str().unwrap();
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["review_deferred_to"]["key"], "I");
    assert!(
        view["tickets"][0]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["kind"] != "review")
    );

    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{int_id}/cancel"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let view = view_of(&f, &requirement).await;
    assert!(view["tickets"][0]["review_deferred_to"].is_null());
    assert!(
        view["tickets"][0]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "review"),
        "cancelling I restores Cross-review on A"
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn review_budget_warns_enforces_limit_and_accepts_limited_verdict() {
    let f = chat_fixture();
    let (status, saved) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "review_max_tool_calls": 5, "review_max_duration_secs": 60 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["review_max_tool_calls"], 5);
    assert_eq!(saved["review_max_duration_secs"], 60);

    let (_, requirement, _, _, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let view = until(&f, &requirement, |v| {
        v["tickets"][0]["reviewer"].is_object()
    })
    .await;
    let reviewer: Uuid = view["tickets"][0]["reviewer"]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, reviewer, "turn", Some("completed")).await;
    let runtime = f.state.chats.get(reviewer).unwrap();

    // 4 distinct tool calls -> 80% warning threshold reached.
    for i in 1..=4 {
        let id = format!("tool-{i}");
        crate::conversations::handle_event_for_test(
            &f.state,
            reviewer,
            &runtime,
            json!({ "type": "tool", "id": id, "name": "Read", "status": "running" }),
        )
        .await
        .unwrap();
        crate::conversations::handle_event_for_test(
            &f.state,
            reviewer,
            &runtime,
            json!({ "type": "tool", "id": id, "name": "Read", "status": "completed" }),
        )
        .await
        .unwrap();
    }
    told(
        &f,
        reviewer,
        &["Tendly review budget notice", "4/5 tool calls"],
    )
    .await;

    let view = view_of(&f, &requirement).await;
    let budget = &view["tickets"][0]["acceptance"][0]["review_retry"]["budget"];
    assert_eq!(budget["tool_calls"], 4);
    assert_eq!(budget["max_tool_calls"], 5);
    assert_eq!(budget["warning_sent"], true);
    assert_ne!(budget["limit_reached"], true);

    // 5th tool call -> hits limit and refuses further tendly_review_diff.
    crate::conversations::handle_event_for_test(
        &f.state,
        reviewer,
        &runtime,
        json!({ "type": "tool", "id": "tool-5", "name": "Grep", "status": "running" }),
    )
    .await
    .unwrap();
    told(
        &f,
        reviewer,
        &["Tendly review budget reached", "5/5 tool calls"],
    )
    .await;

    let review_token = token_of(&f, reviewer);
    let refused = agent_call(&f, &review_token, "tendly_review_diff", json!({})).await;
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(error_text(&refused).contains("budget reached"));

    // Submitting a limited verdict succeeds and persists limited, uncovered, and budget.
    let round = review_rounds(&f, reviewer)[0];
    let verdict = agent_call(
        &f,
        &review_token,
        "tendly_verdict",
        json!({
            "condition": 0,
            "review_round": round,
            "verdict": "pass",
            "summary": "Core diff checked; remaining callers skipped due to budget.",
            "limited": true,
            "uncovered": ["indirect callers in helper.rs"]
        }),
    )
    .await;
    assert_eq!(verdict["isError"], false, "{verdict}");

    let view = view_of(&f, &requirement).await;
    let acceptance = &view["tickets"][0]["acceptance"][0];
    assert_eq!(acceptance["status"], "passed");
    assert_eq!(acceptance["verifier"]["limited"], true);
    assert_eq!(
        acceptance["verifier"]["uncovered"],
        json!(["indirect callers in helper.rs"])
    );
    assert_eq!(acceptance["verifier"]["budget"]["tool_calls"], 5);
    assert_eq!(acceptance["verifier"]["budget"]["limit_reached"], true);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn review_duration_timeout_invokes_unsubmitted_verdict_hook() {
    let f = chat_fixture();
    let (status, saved) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "review_max_tool_calls": 30, "review_max_duration_secs": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    let (brain, requirement, _, _, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let view = until(&f, &requirement, |v| {
        v["tickets"][0]["acceptance"][0]["status"] == "failed"
    })
    .await;
    let acceptance = &view["tickets"][0]["acceptance"][0];
    assert!(
        acceptance["output"]
            .as_str()
            .unwrap()
            .contains("timed out without a verdict"),
        "{acceptance}"
    );
    assert_eq!(acceptance["review_retry"]["budget"]["timed_out"], true);
    told(
        &f,
        brain,
        &[
            "Peer review",
            "duration budget without submitting a verdict",
        ],
    )
    .await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn non_code_deliverables_without_commits_skip_code_cross_review() {
    let f = chat_fixture();
    codex_profile(&f).await;
    claude_profile(&f).await;
    let repo = f.path.join("repo");
    git(&repo, &["checkout", "-qb", "main"]);
    std::fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-qm", "init"]);

    let brain = new_chat(&f).await;
    call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{brain}/role"),
        json!({ "role": "brain" }),
    )
    .await;
    call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    let token = token_of(&f, brain);

    // DEPLOY (external, R2 by rule) and REL (release, R3) without code commits get NO Cross-review;
    // EXPLICIT_CONC (conclusion with explicit review condition & 0 commits) skips code cross-review on ready.
    let planned_res = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "plan",
            "title": "Deploy and release without code diff",
            "tickets": [
                {
                    "key": "DEPLOY",
                    "title": "Deploy to test instance and regress",
                    "task": "Restart test server and verify health",
                    "provider": "codex",
                    "endpoint_id": f.endpoint("codex"),
                    "deliverable": "external",
                    "acceptance": [{ "label": "Confirm deployment", "kind": "person" }]
                },
                {
                    "key": "REL",
                    "title": "Publish npm release",
                    "task": "Publish package and verify registry",
                    "provider": "codex",
                    "endpoint_id": f.endpoint("codex"),
                    "deliverable": "external",
                    "risk": "R3",
                    "risk_reason": "npm publish",
                    "acceptance": [{ "label": "Confirm release", "kind": "person" }]
                },
                {
                    "key": "CONC",
                    "title": "Read-only investigation",
                    "task": "Inspect logs only",
                    "provider": "codex",
                    "endpoint_id": f.endpoint("codex"),
                    "deliverable": "conclusion",
                    "isolated": true,
                    "acceptance": [{ "label": "Cross-review", "kind": "review" }]
                }
            ]
        }),
    )
    .await;
    assert_eq!(planned_res["isError"], false, "{planned_res}");
    let planned = tool_text(&planned_res);
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let initial = view_of(&f, &requirement).await;
    assert_eq!(initial["tickets"][0]["risk"]["tier"], "R2");
    assert!(
        initial["tickets"][0]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["kind"] != "review"),
        "external ticket should not auto-add Cross-review: {}",
        initial["tickets"][0]
    );
    assert_eq!(initial["tickets"][1]["risk"]["tier"], "R3");
    assert!(
        initial["tickets"][1]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["kind"] != "review"),
        "release ticket should not auto-add Cross-review: {}",
        initial["tickets"][1]
    );

    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    crate::scheduler::pass(&f.state).await;

    let view = view_of(&f, &requirement).await;
    let w_deploy: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let w_rel: Uuid = view["tickets"][1]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let w_conc: Uuid = view["tickets"][2]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    for worker in [w_deploy, w_rel, w_conc] {
        wait_event(&f, worker, "turn", Some("completed")).await;
        let res = agent_call(
            &f,
            &token_of(&f, worker),
            "tendly_report",
            json!({ "state": "ready", "summary": "Verified without code commits" }),
        )
        .await;
        assert_eq!(res["isError"], false, "{res}");
    }

    // CONC had an explicit review condition but 0 code commits -> skipped with reason and auto-delivered!
    let view = until(&f, &requirement, |v| {
        v["tickets"][2]["stage"] == "delivered"
            && v["tickets"][0]["stage"] == "review"
            && v["tickets"][1]["stage"] == "review"
    })
    .await;
    assert_eq!(view["tickets"][2]["acceptance"][0]["status"], "passed");
    assert_eq!(view["tickets"][2]["acceptance"][0]["judged_by"], "tendly");
    assert!(
        view["tickets"][2]["acceptance"][0]["output"]
            .as_str()
            .unwrap()
            .contains("no code commits relative to baseline"),
        "{}",
        view["tickets"][2]["acceptance"][0]
    );
    assert!(
        f.state.store.list_sessions(None).unwrap().iter().all(|s| f
            .state
            .store
            .session_role(s.id)
            .unwrap()
            != Some(tendly_domain::AgentRole::Reviewer)),
        "no reviewer session should be spawned for non-code tickets without commits"
    );

    // Person can accept DEPLOY (R2 external) and REL (R3 external) directly without any review condition.
    for index in [0, 1] {
        let ticket_id = view["tickets"][index]["id"].as_str().unwrap();
        let report_id = &view["tickets"][index]["delivery_report"]["id"];
        let (status, body) = call(
            f.app(),
            "POST",
            &format!("/api/orchestrator/tickets/{ticket_id}/accept"),
            json!({ "force": false, "report_id": report_id }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let after = view_of(&f, &requirement).await;
    assert_eq!(after["tickets"][0]["stage"], "delivered");
    assert_eq!(after["tickets"][1]["stage"], "delivered");
    f.state.chats.shutdown().await;
}
