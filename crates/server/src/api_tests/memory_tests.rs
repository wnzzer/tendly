//! What Tendly remembers reaches the worker that needs it, in its own scope
//! and within its byte budget, and nowhere else.

use super::agent_roles_tests::agent_call;
use super::conversation_tests::{chat_fixture, codex_profile, new_chat, wait_event};
use super::orchestrator_tests::{git, token_of, view_of};
use super::*;
use tendly_domain::WorkspaceId;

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

#[tokio::test]
async fn notes_reach_the_worker_of_their_workspace_and_workers_never_write() {
    let (f, _brain, token, workspace) = brain_fixture().await;
    for arguments in [
        json!({"action":"add","workspace_id":workspace,"content":"Jump host only answers on the office network"}),
        json!({"action":"add","content":"Reply in Chinese"}),
    ] {
        let saved = agent_call(&f, &token, "tendly_note", arguments).await;
        assert_eq!(saved["isError"], false, "{saved}");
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
        json!({"action":"add","workspace_id":other.id,"content":"Other repo knowledge only"}),
    )
    .await;
    assert_eq!(saved["isError"], false, "{saved}");
    // A note is one line and never a secret.
    for content in ["two\nlines", "token=ghp_abcdefghijklmnopqrstuv", "  "] {
        let refused = agent_call(
            &f,
            &token,
            "tendly_note",
            json!({"action":"add","content":content}),
        )
        .await;
        assert_eq!(refused["isError"], true, "{content}: {refused}");
    }

    let (_requirement, worker, first) = run_one(&f, &token, Some(workspace)).await;
    assert!(
        first.contains("- Jump host only answers on the office network"),
        "{first}"
    );
    assert!(first.contains("- Reply in Chinese"), "{first}");
    assert!(!first.contains("Other repo knowledge only"), "{first}");

    // The worker reads them, but writes none.
    let worker_token = token_of(&f, worker);
    let listed = agent_call(
        &f,
        &worker_token,
        "tendly_note",
        json!({"action":"list","workspace_id":workspace}),
    )
    .await;
    assert_eq!(listed["isError"], false, "{listed}");
    let refused = agent_call(
        &f,
        &worker_token,
        "tendly_note",
        json!({"action":"add","content":"Mine"}),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    let refused = agent_call(
        &f,
        &worker_token,
        "tendly_note",
        json!({"action":"list","workspace_id":other.id}),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
}

#[tokio::test]
async fn the_person_keeps_a_workspace_s_notes_and_sensitive_paths() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("one", f.path.join("repo").to_str().unwrap())
        .unwrap()
        .id;
    let notes = format!("/api/workspaces/{workspace}/notes");
    let (status, added) = call(
        f.app(),
        "POST",
        &notes,
        json!({"content":"Release from main"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{added}");
    let (_, listed) = call(f.app(), "GET", &notes, Value::Null).await;
    assert_eq!(listed["notes"][0]["content"], "Release from main");
    let (status, _) = call(
        f.app(),
        "POST",
        &notes,
        json!({"content":"password: hunter2hunter2"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let id = added["id"].as_str().unwrap();
    let (status, _) = call(f.app(), "DELETE", &format!("{notes}/{id}"), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let (_, listed) = call(f.app(), "GET", &notes, Value::Null).await;
    assert_eq!(listed["notes"], json!([]));

    let paths = format!("/api/workspaces/{workspace}/sensitive-paths");
    let (status, saved) = call(
        f.app(),
        "PUT",
        &paths,
        json!({"sensitive_paths":[" ./migrations/ ", "migrations/", "crates/**/auth.rs"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(
        saved["sensitive_paths"],
        json!(["migrations/", "crates/**/auth.rs"])
    );
    let (_, read) = call(f.app(), "GET", &paths, Value::Null).await;
    assert_eq!(read, saved);
    let (status, _) = call(
        f.app(),
        "PUT",
        &paths,
        json!({"sensitive_paths":["/etc/passwd"]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_worker_without_notes_gets_exactly_the_old_message() {
    let (f, _brain, token, _workspace) = brain_fixture().await;
    let (_requirement, _worker, first) = run_one(&f, &token, None).await;
    assert!(!first.contains("Remembered for this work"), "{first}");
    assert!(first.contains("Ticket A: Ticket A"), "{first}");
    assert!(
        first.contains("Report with tendly_report as you go"),
        "{first}"
    );
}
