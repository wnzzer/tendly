//! The verifier: a session on another client that reviews a ticket's diff
//! and triages its failed commands, and can never pass a command itself.

use super::agent_roles_tests::agent_call;
use super::conversation_tests::{chat_fixture, codex_profile, new_chat, wait_event};
use super::orchestrator_tests::{git, token_of, view_of};
use super::*;

/// A command that fails until `node_modules/.ready` exists, the way a
/// missing dependency install fails, and passes after.
#[cfg(not(windows))]
const NEEDS_INSTALL: &str = "test -f node_modules/.ready && echo deps-ready || (echo 'env-tool: command not found' >&2; exit 127)";
#[cfg(windows)]
const NEEDS_INSTALL: &str = "if (Test-Path node_modules/.ready) { 'deps-ready' } else { [Console]::Error.WriteLine('env-tool: command not found'); exit 127 }";
#[cfg(not(windows))]
const REAL_FAILURE: &str = "echo 'assertion failed: left == right' >&2; exit 3";
#[cfg(windows)]
const REAL_FAILURE: &str = "[Console]::Error.WriteLine('assertion failed: left == right'); exit 3";

async fn claude_profile(f: &Fixture) {
    let (status, profile) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({ "name": "Claude", "provider": "claude_code", "environment": {"FIXTURE_AUTH": {"kind": "literal", "value": "test"}} }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{profile}");
}

/// A Codex brain with a plan of one Codex ticket, approved and started, and
/// its worker's first turn done. Returns the brain, requirement, ticket and
/// worker, and the worker's worktree.
async fn started(f: &Fixture, acceptance: Value) -> (Uuid, String, String, Uuid, PathBuf) {
    codex_profile(f).await;
    claude_profile(f).await;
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
                              "endpoint_id": f.endpoint("codex"), "deliverable": "code", "acceptance": acceptance }],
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
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let view = view_of(f, requirement).await;
            if done(&view) {
                return view;
            }
            crate::scheduler::pass(&f.state).await;
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the ledger did not get there"))
}

fn said_to(f: &Fixture, session: Uuid, needle: &str) -> bool {
    f.state
        .store
        .conversation(session)
        .unwrap()
        .events
        .iter()
        .any(|e| e["role"] == "user" && e["text"].as_str().is_some_and(|t| t.contains(needle)))
}

async fn told(f: &Fixture, session: Uuid, needles: &[&str]) {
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

#[tokio::test]
async fn a_review_runs_on_another_client_and_a_command_is_never_the_verifiers_to_pass() {
    let f = chat_fixture();
    let (brain, requirement, ticket, worker, worktree) = started(
        &f,
        json!([
            { "label": "Peer review", "kind": "review" },
            { "label": "Unit tests", "kind": "command", "run": REAL_FAILURE },
        ]),
    )
    .await;

    // A verifier starts: another client than the worker's, in its worktree,
    // the worker's child, with the review job and then the triage job.
    let view = until(&f, &requirement, |v| {
        v["tickets"][0]["verifier_session_id"].is_string()
            && v["tickets"][0]["acceptance"][1]["status"] == "failed"
    })
    .await;
    let verifier: Uuid = view["tickets"][0]["verifier_session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let session = f.state.store.get_session(verifier).unwrap().unwrap();
    assert_eq!(session.provider, ProviderKind::ClaudeCode);
    assert_eq!(
        session.checkout_path.as_deref(),
        worktree.to_str(),
        "it works in the worker's worktree"
    );
    assert_eq!(
        f.state.store.session_role(verifier).unwrap(),
        Some(tendly_domain::AgentRole::Verifier)
    );
    assert_eq!(f.state.store.agent_parent(verifier).unwrap(), Some(worker));
    assert!(
        crate::preferences::trusted_worktree(&f.state, &session)
            .await
            .unwrap(),
        "the verifier inherits the isolated worker's launch policy"
    );
    assert_eq!(view["tickets"][0]["acceptance"][0]["status"], "running");
    told(
        &f,
        verifier,
        &["Review ticket A", "git diff main...HEAD", "Add feature.txt"],
    )
    .await;
    told(
        &f,
        verifier,
        &["Triage a failed command", "assertion failed"],
    )
    .await;
    let token = token_of(&f, verifier);

    // Its tools: tendly_verdict, and no worker or brain tool.
    let listed = agent_request(
        f.app(),
        "POST",
        "/api/agent/call",
        Some(&token),
        Some("agent"),
        json!({ "name": "tendly_report", "arguments": { "state": "ready", "summary": "x" } }),
    )
    .await
    .1;
    assert_eq!(listed["isError"], true, "{listed}");
    // Nor can a worker give a verdict.
    let refused = agent_call(
        &f,
        &token_of(&f, worker),
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "pass", "summary": "fine" }),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");

    // A command is never the verifier's to pass, nor to call blocking.
    for verdict in ["pass", "blocking"] {
        let refused = agent_call(
            &f,
            &token,
            "tendly_verdict",
            json!({ "condition": 1, "verdict": verdict, "summary": "it passes for me", "issues": ["x"] }),
        )
        .await;
        assert!(
            error_text(&refused).contains("Only Tendly decides whether a command passes"),
            "{refused}"
        );
    }
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["acceptance"][1]["met"], false);
    assert_eq!(view["tickets"][0]["acceptance"][1]["status"], "failed");

    // Blocking: the condition fails with the issues, and the brain and the
    // person hear of it.
    let blocking = agent_call(
        &f,
        &token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "blocking", "summary": "Missing a test",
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
    assert_eq!(review["verifier"]["session_id"], json!(verifier));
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
        &token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "blocking", "summary": "no" }),
    )
    .await;
    assert!(error_text(&bare).contains("lists its issues"));

    // A real failure goes to the brain with the verifier's analysis.
    let real = agent_call(
        &f,
        &token,
        "tendly_verdict",
        json!({ "condition": 1, "verdict": "real_failure",
                "summary": "The new code breaks the equality the test asserts" }),
    )
    .await;
    assert_eq!(real["isError"], false, "{real}");
    told(
        &f,
        brain,
        &[
            "Unit tests",
            "assertion failed",
            "Verifier: real_failure: The new code breaks",
        ],
    )
    .await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["acceptance"][1]["met"], false);
    assert_eq!(view["tickets"][0]["acceptance"][1]["judged_by"], "tendly");

    // Pass on a review meets it, judged by the verifier; the command still
    // holds the ticket in review.
    let pass = agent_call(
        &f,
        &token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "pass", "summary": "Test added; nothing blocks" }),
    )
    .await;
    assert_eq!(pass["isError"], false, "{pass}");
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["acceptance"][0]["met"], true);
    assert_eq!(view["tickets"][0]["acceptance"][0]["judged_by"], "verifier");
    assert_eq!(view["tickets"][0]["stage"], "review");

    // The person keeps the last word: Accept anyway delivers it, by them.
    let (code, forced) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket}/accept"),
        json!({ "force": true }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{forced}");
    assert_eq!(forced["tickets"][0]["stage"], "delivered");
    assert_eq!(forced["tickets"][0]["acceptance"][1]["judged_by"], "person");
    assert_eq!(
        forced["tickets"][0]["acceptance"][0]["judged_by"],
        "verifier"
    );
    // A delivered ticket takes no more verdicts.
    let late = agent_call(
        &f,
        &token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "pass", "summary": "again" }),
    )
    .await;
    assert!(error_text(&late).contains("no longer waiting"));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn an_environment_failure_is_triaged_fixed_and_rerun_until_its_exit_code_passes() {
    let f = chat_fixture();
    let (brain, requirement, _ticket, _worker, worktree) = started(
        &f,
        json!([{ "label": "Install and test", "kind": "command", "run": NEEDS_INSTALL }]),
    )
    .await;
    let view = until(&f, &requirement, |v| {
        v["tickets"][0]["verifier_session_id"].is_string()
            && v["tickets"][0]["acceptance"][0]["status"] == "failed"
    })
    .await;
    let verifier: Uuid = view["tickets"][0]["verifier_session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        view["tickets"][0]["acceptance"][0]["output"]
            .as_str()
            .is_some_and(|out| out.contains("code 127")),
        "{view}"
    );
    told(
        &f,
        verifier,
        &["Triage a failed command", "Reruns left this round: 2"],
    )
    .await;
    let token = token_of(&f, verifier);
    assert!(
        !said_to(&f, brain, "Install and test"),
        "the brain waits for the triage"
    );

    // An equivalent command only wraps the original.
    let wrapped = agent_call(
        &f,
        &token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "environment", "summary": "x",
                "command": format!("echo {NEEDS_INSTALL}") }),
    )
    .await;
    assert!(error_text(&wrapped).contains("not a wrapper Tendly accepts"));

    // Changing the code is refused.
    std::fs::write(worktree.join("feature.txt"), "changed by the verifier").unwrap();
    let changed = agent_call(
        &f,
        &token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "environment", "summary": "Dependencies were missing" }),
    )
    .await;
    assert!(error_text(&changed).contains("changed since this job"));
    git(&worktree, &["checkout", "--", "feature.txt"]);

    // A rerun before the environment is fixed fails again and comes back.
    let first = agent_call(
        &f,
        &token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "environment", "summary": "Looks like a flaky PATH" }),
    )
    .await;
    assert_eq!(first["isError"], false, "{first}");
    assert_eq!(tool_text(&first)["reruns_left"], 1);
    told(
        &f,
        verifier,
        &[
            "The rerun you asked for failed again",
            "Reruns left this round: 1",
        ],
    )
    .await;

    // Installing dependencies (ignored files only), then a rerun through a
    // recorded wrapper: Tendly runs it and its exit code meets the condition.
    std::fs::create_dir_all(worktree.join("node_modules")).unwrap();
    std::fs::write(worktree.join("node_modules/.ready"), "").unwrap();
    let command = format!("env CI=1 {NEEDS_INSTALL}");
    let second = agent_call(
        &f,
        &token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "environment", "summary": "Dependencies were not installed; installed them",
                "command": command }),
    )
    .await;
    #[cfg(not(windows))]
    {
        assert_eq!(second["isError"], false, "{second}");
        let view = until(&f, &requirement, |v| {
            v["tickets"][0]["stage"] == "delivered"
        })
        .await;
        let condition = &view["tickets"][0]["acceptance"][0];
        assert_eq!(condition["met"], true, "{condition}");
        assert_eq!(condition["judged_by"], "tendly", "the exit code decided");
        assert_eq!(condition["run_as"], json!(command));
        assert_eq!(condition["reruns"], 2);
        assert_eq!(condition["output"], "deps-ready");
        assert_eq!(condition["verifier"]["verdict"], "environment");
        // No more reruns: the round is spent.
        let spent = agent_call(
            &f,
            &token,
            "tendly_verdict",
            json!({ "condition": 0, "verdict": "environment", "summary": "again" }),
        )
        .await;
        assert_eq!(spent["isError"], true, "{spent}");
    }
    #[cfg(windows)]
    let _ = second;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn reruns_stop_after_two_and_environment_triage_stays_on_the_condition() {
    let f = chat_fixture();
    let (brain, requirement, _ticket, _worker, _worktree) = started(
        &f,
        json!([{ "label": "Install and test", "kind": "command", "run": NEEDS_INSTALL }]),
    )
    .await;
    let view = until(&f, &requirement, |v| {
        v["tickets"][0]["verifier_session_id"].is_string()
            && v["tickets"][0]["acceptance"][0]["status"] == "failed"
    })
    .await;
    let verifier: Uuid = view["tickets"][0]["verifier_session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    told(&f, verifier, &["Triage a failed command"]).await;
    let token = token_of(&f, verifier);
    told(&f, brain, &["Feature added"]).await;
    wait_event(&f, brain, "turn", Some("completed")).await;
    let mut settings = crate::scheduler::settings(&f.state);
    settings.brain_window_ms = 0;
    crate::scheduler::save_settings(&f.state, &settings)
        .await
        .unwrap();
    for round in 1..=2 {
        let rerun = agent_call(
            &f,
            &token,
            "tendly_verdict",
            json!({ "condition": 0, "verdict": "environment", "summary": "PATH lacks env-tool" }),
        )
        .await;
        assert_eq!(rerun["isError"], false, "{rerun}");
        until(&f, &requirement, |v| {
            v["tickets"][0]["acceptance"][0]["status"] == "failed"
                && v["tickets"][0]["acceptance"][0]["reruns"] == round
        })
        .await;
    }
    crate::scheduler::pass(&f.state).await;
    assert!(
        !f.state
            .store
            .conversation(brain)
            .unwrap()
            .events
            .iter()
            .any(|event| {
                event["role"] == "user"
                    && event["text"]
                        .as_str()
                        .is_some_and(|text| text.contains("PATH lacks env-tool"))
            })
    );
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "review");
    assert_eq!(view["tickets"][0]["acceptance"][0]["met"], false);
    assert_eq!(
        view["tickets"][0]["acceptance"][0]["verifier"]["verdict"],
        "environment"
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn with_no_other_client_the_person_and_brain_are_told() {
    let f = chat_fixture();
    // Only Codex, the worker's own client.
    let repo = f.path.join("repo");
    codex_profile(&f).await;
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
                                  "endpoint_id": f.endpoint("codex"), "deliverable": "code", "acceptance": [{ "label": "Peer review", "kind": "review" }] }] }),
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
    let mut events = f.state.activity.subscribe();
    agent_call(
        &f,
        &token_of(&f, worker),
        "tendly_report",
        json!({ "state": "ready", "summary": "Done" }),
    )
    .await;
    assert!(
        events.try_recv().is_err(),
        "ticket outcomes come from the ledger"
    );
    let (_, brains) = call(f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
    let notice = &brains["brains"][0]["ticket_notices"][0];
    assert_eq!(notice["key"], "A");
    assert_eq!(notice["requirement_title"], "Solo");
    assert_eq!(notice["acceptance_failed"], true);
    let view = view_of(&f, &requirement).await;
    let review = &view["tickets"][0]["acceptance"][0];
    assert_eq!(
        review["status"], "pending",
        "the person can still decide it"
    );
    assert!(
        review["output"]
            .as_str()
            .is_some_and(|out| out.contains("no client other than Codex")),
        "{review}"
    );
    assert!(view["tickets"][0]["verifier_session_id"].is_null());
    told(&f, brain, &["Peer review", "No verifier could take this"]).await;
    f.state.chats.shutdown().await;
}
