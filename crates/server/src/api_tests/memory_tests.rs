//! What Tendly remembers about a workspace reaches the worker that needs it,
//! in its own scope and within its byte budget, and nowhere else.

use super::agent_roles_tests::agent_call;
use super::conversation_tests::{chat_fixture, codex_profile, new_chat, wait_event};
use super::orchestrator_tests::{git, token_of, view_of};
use super::*;
use tendly_domain::{WorkspaceBrief, WorkspaceId};

fn ticket(f: &Fixture, key: &str, depends_on: &[&str], deliverable: &str) -> Value {
    json!({ "key": key, "title": format!("Ticket {key}"), "task": "Do it", "provider": "codex",
            "endpoint_id": f.endpoint("codex"), "deliverable": deliverable, "depends_on": depends_on })
}

/// A brain with a running session, in a chat fixture whose repo has a commit.
async fn brain_fixture() -> (Fixture, Uuid, String, WorkspaceId) {
    let f = chat_fixture();
    codex_profile(&f).await;
    let repo = f.path.join("repo");
    git(&repo, &["checkout", "-qb", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "start"]);
    let brain = new_chat(&f).await;
    let workspace = f
        .state
        .store
        .get_session(brain)
        .unwrap()
        .unwrap()
        .workspace_id;
    let (status, _) = call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{brain}/role"),
        json!({"role":"brain"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, started) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let token = token_of(&f, brain);
    (f, brain, token, workspace)
}

/// Plan one code ticket, approve it, and hand back its worker's first message.
/// With several workspaces registered, the ticket names its own.
async fn run_one(
    f: &Fixture,
    token: &str,
    workspace: Option<WorkspaceId>,
) -> (String, Uuid, String) {
    let mut ticket = ticket(f, "A", &[], "code");
    if let Some(workspace) = workspace {
        ticket["workspace"] = json!(workspace);
    }
    let planned = tool_text(
        &agent_call(
            f,
            token,
            "tendly_ticket",
            json!({
                "action":"plan", "title":"Memory", "goal":"The worker knows the ground rules",
                "tickets":[ticket]
            }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    crate::scheduler::pass(&f.state).await;
    let view = view_of(f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{view}"))
        .parse()
        .unwrap();
    let events = wait_event(f, worker, "message", None).await;
    let first = events
        .iter()
        .find(|event| event["role"] == "user")
        .and_then(|event| event["text"].as_str())
        .unwrap_or_else(|| panic!("{events:?}"))
        .to_owned();
    (requirement, worker, first)
}

async fn put_brief(f: &Fixture, workspace: WorkspaceId, body: Value) -> (StatusCode, Value) {
    call(
        f.app(),
        "PUT",
        &format!("/api/workspaces/{workspace}/brief"),
        body,
    )
    .await
}

#[tokio::test]
async fn a_brief_is_scoped_audited_capped_and_injected_into_the_worker_message() {
    let (f, _brain, token, workspace) = brain_fixture().await;

    // The person writes it in the Tendly window, and every write is audited.
    let body = json!({
        "directories": "crates/, apps/web",
        "verify": "cargo test --workspace && pnpm check",
        "constraints": "Never switch branches in the main checkout.",
        "pitfalls": "pnpm needs corepack enable first."
    });
    let (status, saved) = put_brief(&f, workspace, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["updated_by"], "person");
    assert_eq!(saved["verify"], body["verify"]);
    let (status, revisions) = call(
        f.app(),
        "GET",
        &format!("/api/workspaces/{workspace}/brief/revisions"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revisions.as_array().unwrap().len(), 1);
    let (status, _) = put_brief(
        &f,
        workspace,
        json!({
            "directories": "crates/",
            "verify": "cargo test --workspace",
            "constraints": "Never switch branches in the main checkout.",
            "pitfalls": "pnpm needs corepack enable first."
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, revisions) = call(
        f.app(),
        "GET",
        &format!("/api/workspaces/{workspace}/brief/revisions"),
        Value::Null,
    )
    .await;
    assert_eq!(revisions.as_array().unwrap().len(), 2, "{revisions}");

    // The caps and the secret check are the person's side too.
    let too_long = "x".repeat(WorkspaceBrief::MAX_SECTION_BYTES + 1);
    let (status, _) = put_brief(
        &f,
        workspace,
        json!({"directories": too_long, "verify": "", "constraints": "", "pitfalls": ""}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = put_brief(
        &f,
        workspace,
        json!({"directories": "", "verify": "", "constraints": "",
                "pitfalls": "token=ghp_abcdefghijklmnopqrst"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a secret is never stored");

    // Another workspace's brief is not this one's.
    let other_dir = f.path.join("other");
    fs::create_dir(&other_dir).unwrap();
    let other = f
        .state
        .store
        .create_workspace("Other", other_dir.to_str().unwrap())
        .unwrap();
    let (status, _) = put_brief(
        &f,
        other.id,
        json!({"directories": "other-only", "verify": "", "constraints": "", "pitfalls": ""}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // The brain reads and maintains the same brief through its own tool.
    let read = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_brief",
            json!({"action":"get","workspace_id":workspace}),
        )
        .await,
    );
    assert_eq!(read["verify"], "cargo test --workspace");
    let updated = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_brief",
            json!({"action":"update","workspace_id":workspace,"pitfalls":"Jump host needs the office network."}),
        )
        .await,
    );
    assert_eq!(updated["pitfalls"], "Jump host needs the office network.");
    assert_eq!(
        updated["verify"], "cargo test --workspace",
        "parts not given are kept"
    );
    assert!(
        updated["updated_by"]
            .as_str()
            .unwrap()
            .starts_with("brain:")
    );

    let (_requirement, _worker, first) = run_one(&f, &token, Some(workspace)).await;
    assert!(
        first.contains("Workspace brief (kept by the person"),
        "{first}"
    );
    for phrase in [
        "cargo test --workspace",
        "Never switch branches in the main checkout.",
        "Jump host needs the office network.",
    ] {
        assert!(first.contains(phrase), "{phrase} missing from {first}");
    }
    assert!(!first.contains("other-only"), "{first}");
}

#[tokio::test]
async fn only_the_confirmed_decisions_that_apply_are_injected_and_workers_never_write() {
    let (f, _brain, token, workspace) = brain_fixture().await;
    let planned = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action":"plan", "title":"Decisions", "goal":"Inherit what the person decided",
                "tickets":[ticket(&f, "A", &[], "code"), ticket(&f, "B", &["A"], "conclusion")]
            }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    for (arguments, label) in [
        (
            json!({"action":"add","workspace_id":workspace,"requirement_id":requirement,
                   "kind":"decision","source":"person","content":"Use TSX for new panes",
                   "reason":"The person chose it"}),
            "decision",
        ),
        (
            json!({"action":"add","workspace_id":workspace,
                   "kind":"pitfall","source":"person",
                   "content":"Jump host only answers on the office network",
                   "reason":"It cost a morning once"}),
            "pitfall",
        ),
        (
            json!({"action":"add","kind":"preference","source":"person",
                   "content":"Reply in Chinese","reason":"The person's language"}),
            "global preference",
        ),
    ] {
        let saved = agent_call(&f, &token, "tendly_note", arguments).await;
        assert_eq!(saved["isError"], false, "{label}: {saved}");
    }
    // Another workspace's notes stay there.
    let other_dir = f.path.join("other");
    fs::create_dir(&other_dir).unwrap();
    let other = f
        .state
        .store
        .create_workspace("Other", other_dir.to_str().unwrap())
        .unwrap();
    let saved = agent_call(
        &f,
        &token,
        "tendly_note",
        json!({"action":"add","workspace_id":other.id,"kind":"pitfall",
                "source":"person","content":"Other repo knowledge only",
                "reason":"Its own"}),
    )
    .await;
    assert_eq!(saved["isError"], false, "{saved}");

    // An inference the brain made up is not the person's decision.
    let refused = agent_call(
        &f,
        &token,
        "tendly_note",
        json!({"action":"add","workspace_id":workspace,"kind":"decision",
                "source":"confirmed_inference","content":"Skip the migration",
                "reason":"Because it seemed simpler"}),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    let refused = agent_call(
        &f,
        &token,
        "tendly_note",
        json!({"action":"add","workspace_id":workspace,"kind":"preference",
                "source":"confirmed_inference","content":"Prefer dark mode",
                "reason":"Because it looked better"}),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    let refused = agent_call(
        &f,
        &token,
        "tendly_note",
        json!({"action":"add","workspace_id":workspace,"kind":"fact",
                "source":"person","content":"Deploy key is sk-ant-api03-abcdefghijklmnop",
                "reason":"Note the credential"}),
    )
    .await;
    assert_eq!(
        refused["isError"], true,
        "a secret is never stored: {refused}"
    );

    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let events = wait_event(&f, worker, "message", None).await;
    let first = events.iter().find(|event| event["role"] == "user").unwrap()["text"]
        .as_str()
        .unwrap();
    for phrase in [
        "Already decided or known for this work",
        "decision: Use TSX for new panes",
        "pitfall: Jump host only answers on the office network",
        "preference: Reply in Chinese",
    ] {
        assert!(first.contains(phrase), "{phrase} missing from {first}");
    }
    assert!(!first.contains("Other repo knowledge only"), "{first}");
    assert!(!first.contains("Skip the migration"), "{first}");
    assert!(!first.contains("Prefer dark mode"), "{first}");

    // A worker reads the notes it was pointed at, and can write none.
    let worker_token = token_of(&f, worker);
    let listed = agent_call(
        &f,
        &worker_token,
        "tendly_note",
        json!({"action":"list","workspace_id":workspace}),
    )
    .await;
    assert_eq!(listed["isError"], false, "{listed}");
    assert!(
        tool_text(&listed)
            .to_string()
            .contains("Use TSX for new panes")
    );
    let wrote = agent_call(
        &f,
        &worker_token,
        "tendly_note",
        json!({"action":"add","workspace_id":workspace,"kind":"fact","source":"person",
               "content":"Worker-added fact","reason":"Should not stick"}),
    )
    .await;
    assert_eq!(wrote["isError"], true, "{wrote}");
    assert!(
        wrote["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Only the coordinating session"),
        "{wrote}"
    );
}

#[tokio::test]
async fn a_worker_without_brief_or_notes_gets_exactly_the_old_message() {
    let (f, _brain, token, _workspace) = brain_fixture().await;
    let (_requirement, _worker, first) = run_one(&f, &token, None).await;
    assert!(!first.contains("Workspace brief"), "{first}");
    assert!(!first.contains("Already decided or known"), "{first}");
    assert!(first.contains("Ticket A: Ticket A"), "{first}");
    assert!(
        first.contains("Report with tendly_report as you go"),
        "{first}"
    );
}
