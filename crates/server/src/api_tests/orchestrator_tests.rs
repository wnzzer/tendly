//! The super agent's ledger: the brain plans with tendly_ticket, the person
//! approves and accepts, and how far the work is comes from the ledger.

use super::agent_roles_tests::{agent_call, running};
use super::*;
use tendly_domain::TicketStage;

async fn brain_with_token(f: &Fixture) -> (Session, String) {
    let workspace = f
        .state
        .store
        .create_workspace("ledger", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let brain = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "brain")
        .unwrap();
    let (code, _) = call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{}/role", brain.id),
        json!({ "role": "brain" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let token = running(f, &brain).await;
    (brain, token)
}

fn ticket(key: &str, depends_on: &[&str], deliverable: &str) -> Value {
    json!({ "key": key, "title": format!("Ticket {key}"), "task": "Do it", "provider": "codex",
            "deliverable": deliverable, "depends_on": depends_on })
}

/// Move a ticket as the scheduler will, until it exists.
fn set_stage(f: &Fixture, id: &Value, stage: TicketStage) {
    let id: uuid::Uuid = id.as_str().unwrap().parse().unwrap();
    let mut ticket = f.state.store.ticket(id).unwrap().unwrap();
    ticket.stage = stage;
    f.state.store.update_ticket(&ticket).unwrap();
}

#[tokio::test]
async fn a_plan_is_a_draft_until_approved_and_done_only_when_delivered_and_met() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, token) = brain_with_token(&f).await;

    // Refused: a cycle, a key named twice, an unknown dependency, no tickets.
    for tickets in [
        json!([ticket("A", &["B"], "code"), ticket("B", &["A"], "code")]),
        json!([ticket("A", &[], "code"), ticket("A", &[], "file")]),
        json!([ticket("A", &["Z"], "code")]),
        json!([]),
    ] {
        let refused = agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({ "action": "plan", "title": "Bad", "tickets": tickets }),
        )
        .await;
        assert_eq!(refused["isError"], true, "{tickets}");
    }

    let planned = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "plan", "title": "Onboarding", "goal": "Guide new writers",
            "acceptance": [{ "label": "Reads well", "kind": "person", "met": true }],
            "tickets": [
                ticket("A", &[], "code"),
                ticket("B", &["A"], "code"),
                ticket("C", &["A"], "conclusion"),
                ticket("D", &["B", "C"], "file"),
            ],
        }),
    )
    .await;
    assert_eq!(planned["isError"], false, "{planned}");
    let planned = tool_text(&planned);
    assert_eq!(planned["status"], "draft");
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let id_of = |key: &str| {
        planned["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["key"] == key)
            .unwrap()["id"]
            .clone()
    };

    let (code, view) = call(
        f.app(),
        "GET",
        &format!("/api/orchestrator/requirements/{requirement}"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    // The brain cannot mark its own conditions met.
    assert_eq!(view["requirement"]["acceptance"][0]["met"], false);
    assert_eq!(view["progress"]["stages"]["draft"], 4);
    assert_eq!(view["progress"]["critical_path"], json!(["A", "B", "D"]));
    assert_eq!(view["progress"]["off_path"], json!(["C"]));
    assert_eq!(view["tickets"][3]["depends_on_keys"], json!(["B", "C"]));
    assert_eq!(view["tickets"][0]["isolated"], true);
    assert_eq!(view["tickets"][2]["isolated"], false);

    // A ticket not yet started can change; a dependency loop cannot be made.
    let looped = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
        "action": "update", "ticket_id": id_of("A"), "changes": { "depends_on": ["D"] } }),
    )
    .await;
    assert_eq!(looped["isError"], true);
    let changed = agent_call(&f, &token, "tendly_ticket", json!({
        "action": "update", "ticket_id": id_of("C"), "changes": { "provider": "pi", "task": "Look into it" } })).await;
    assert_eq!(changed["isError"], false, "{changed}");

    // The person picks who runs a ticket before it starts: a client and one
    // of its endpoints, or its default; an endpoint of another client is refused.
    let (code, profile) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name":"Claude","provider":"claude_code"}),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED, "{profile}");
    let executor = |id: &Value| {
        format!(
            "/api/orchestrator/tickets/{}/executor",
            id.as_str().unwrap()
        )
    };
    let (code, _) = call(
        f.app(),
        "PUT",
        &executor(&id_of("D")),
        json!({ "provider": "codex", "endpoint_id": profile["id"] }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "a Claude endpoint for Codex");
    let (code, view) = call(
        f.app(),
        "PUT",
        &executor(&id_of("D")),
        json!({ "provider": "claude_code", "endpoint_id": profile["id"] }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert_eq!(view["tickets"][3]["provider"], "claude_code");
    assert_eq!(view["tickets"][3]["endpoint_id"], profile["id"]);
    let (code, view) = call(
        f.app(),
        "PUT",
        &executor(&id_of("D")),
        json!({ "provider": "codex" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert_eq!(view["tickets"][3]["provider"], "codex");
    assert_eq!(
        view["tickets"][3]["endpoint_id"],
        Value::Null,
        "its default"
    );

    let (code, listed) = call(
        f.app(),
        "GET",
        &format!(
            "/api/orchestrator/requirements?brain_session_id={}",
            brain.id
        ),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(listed["requirements"].as_array().unwrap().len(), 1);

    // The person approves the start: drafts are queued.
    let (code, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert_eq!(view["requirement"]["status"], "active");
    assert_eq!(view["progress"]["stages"]["queued"], 4);
    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT);

    // Only a ticket waiting for acceptance is accepted.
    let (code, _) = call(
        f.app(),
        "POST",
        &format!(
            "/api/orchestrator/tickets/{}/accept",
            id_of("A").as_str().unwrap()
        ),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT);
    // Started tickets are the worker's; the brain sends it a message instead.
    set_stage(&f, &id_of("A"), TicketStage::Review);
    let (code, _) = call(
        f.app(),
        "PUT",
        &executor(&id_of("A")),
        json!({ "provider": "pi" }),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT, "started: its executor stays");
    let started = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
        "action": "update", "ticket_id": id_of("A"), "changes": { "title": "x" } }),
    )
    .await;
    assert_eq!(started["isError"], true);

    for key in ["A", "B", "C", "D"] {
        set_stage(&f, &id_of(key), TicketStage::Review);
        let (code, view) = call(
            f.app(),
            "POST",
            &format!(
                "/api/orchestrator/tickets/{}/accept",
                id_of(key).as_str().unwrap()
            ),
            Value::Null,
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{view}");
    }
    let (_, view) = call(
        f.app(),
        "GET",
        &format!("/api/orchestrator/requirements/{requirement}"),
        Value::Null,
    )
    .await;
    assert_eq!(view["progress"]["delivered"], 4);
    assert_eq!(view["progress"]["estimate"], 1.0);
    assert_eq!(view["progress"]["critical_path"], json!([]));
    // Every ticket delivered, but a condition of the requirement is not met.
    assert_eq!(view["requirement"]["status"], "active");

    let (code, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/acceptance/0"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert_eq!(view["requirement"]["status"], "done");
    assert_eq!(
        view["progress"]["acceptance"]["met"],
        view["progress"]["acceptance"]["total"]
    );

    // The brain lists its own requirements; tasks stay out of the list.
    let listed =
        tool_text(&agent_call(&f, &token, "tendly_ticket", json!({ "action": "list" })).await);
    assert_eq!(listed["requirements"][0]["status"], "done");
    assert!(
        listed["requirements"][0]["tickets"][0]
            .get("task")
            .is_none()
    );
}

#[tokio::test]
async fn cancelling_leaves_delivered_work_and_closes_the_rest() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (_, token) = brain_with_token(&f).await;
    let planned = tool_text(&agent_call(&f, &token, "tendly_ticket", json!({
        "action": "plan", "title": "Small", "tickets": [ticket("A", &[], "external"), ticket("B", &[], "code")],
    })).await);
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let a = planned["tickets"][0]["id"].clone();
    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    set_stage(&f, &a, TicketStage::Delivered);

    // Only the brain that planned it can touch it through the tool.
    let other = f
        .state
        .store
        .create_session(
            f.state.store.list_workspaces().unwrap()[0].id,
            ProviderKind::Codex,
            "other brain",
        )
        .unwrap();
    call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{}/role", other.id),
        json!({ "role": "brain" }),
    )
    .await;
    let other_token = running(&f, &other).await;
    let refused = agent_call(
        &f,
        &other_token,
        "tendly_ticket",
        json!({ "action": "get", "requirement_id": requirement }),
    )
    .await;
    assert_eq!(refused["isError"], true);

    let cancelled = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "cancel", "requirement_id": requirement }),
    )
    .await;
    assert_eq!(cancelled["isError"], false, "{cancelled}");
    let (_, view) = call(
        f.app(),
        "GET",
        &format!("/api/orchestrator/requirements/{requirement}"),
        Value::Null,
    )
    .await;
    assert_eq!(view["requirement"]["status"], "cancelled");
    assert_eq!(view["tickets"][0]["stage"], "delivered");
    assert_eq!(view["tickets"][1]["stage"], "cancelled");
}

fn git(repo: &std::path::Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .args(args)
            .current_dir(repo)
            .status()
            .unwrap()
            .success()
    );
}

fn token_of(f: &Fixture, id: Uuid) -> String {
    let session = f.state.store.get_session(id).unwrap().unwrap();
    let cwd = session
        .checkout_path
        .clone()
        .map(PathBuf::from)
        .unwrap_or_else(|| f.path.join("repo"));
    launch::build(&f.state, &session, cwd).unwrap().env["TENDLY_AGENT_TOKEN"].clone()
}

async fn view_of(f: &Fixture, requirement: &str) -> Value {
    call(
        f.app(),
        "GET",
        &format!("/api/orchestrator/requirements/{requirement}"),
        Value::Null,
    )
    .await
    .1
}

#[tokio::test]
async fn the_scheduler_starts_workers_in_order_and_hands_their_reports_to_the_brain() {
    use super::conversation_tests::{chat_fixture, codex_profile, new_chat, wait_event};
    let f = chat_fixture();
    codex_profile(&f).await;
    let repo = f.path.join("repo");
    git(&repo, &["checkout", "-qb", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "start"]);

    // A Codex brain, given its role while stopped, then started.
    let brain = new_chat(&f).await;
    let (code, _) = call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{brain}/role"),
        json!({ "role": "brain" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let token = token_of(&f, brain);

    let (code, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 0 }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 1 }),
    )
    .await;
    assert_eq!(code, StatusCode::OK);

    let planned = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan", "title": "Fix", "goal": "It works",
                "tickets": [ticket("A", &[], "code"), ticket("B", &["A"], "conclusion")],
            }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    // A draft starts nothing.
    crate::scheduler::pass(&f.state).await;
    assert_eq!(
        view_of(&f, &requirement).await["progress"]["stages"]["draft"],
        2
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
    assert_eq!(view["tickets"][0]["stage"], "running", "{view}");
    // B waits for A to be delivered.
    assert_eq!(view["tickets"][1]["stage"], "queued");
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let session = f.state.store.get_session(worker).unwrap().unwrap();
    assert_eq!(
        f.state.store.session_role(worker).unwrap(),
        Some(tendly_domain::AgentRole::Worker)
    );
    assert_eq!(f.state.store.agent_parent(worker).unwrap(), Some(brain));
    assert!(
        session.checkout_path.is_some(),
        "a code ticket gets a worktree"
    );
    assert_eq!(
        view["tickets"][0]["checkout_path"].as_str(),
        session.checkout_path.as_deref(),
        "the person's view carries the worker's worktree"
    );
    assert_eq!(
        view["tickets"][0]["checkout_branch"].as_str(),
        session.checkout_branch.as_deref()
    );
    let brain_view = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({ "action": "get", "requirement_id": requirement }),
        )
        .await,
    );
    assert_eq!(
        brain_view["tickets"][0]["checkout_path"].as_str(),
        session.checkout_path.as_deref(),
        "tendly_ticket get carries the worker's worktree"
    );
    assert_eq!(session.checkout_base.as_deref(), Some("main"));
    assert_eq!(
        crate::preferences::initial_permission(&f.state, &session)
            .await
            .unwrap()
            .as_deref(),
        Some("danger"),
        "a worker in its own worktree runs without asking"
    );
    let events = wait_event(&f, worker, "message", None).await;
    assert!(
        events.iter().any(|e| e["role"] == "user"
            && e["text"]
                .as_str()
                .unwrap_or("")
                .starts_with("Ticket A: Ticket A")),
        "the worker is sent its ticket"
    );

    // Ready: the ticket waits for acceptance, and the brain is told.
    wait_event(&f, worker, "turn", Some("completed")).await;
    let worker_token = token_of(&f, worker);
    let reported = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        json!({ "state": "ready", "summary": "Fixed, tests pass" }),
    )
    .await;
    assert_eq!(reported["isError"], false, "{reported}");
    assert_eq!(
        view_of(&f, &requirement).await["tickets"][0]["stage"],
        "review"
    );
    crate::scheduler::pass(&f.state).await;
    let worktree_line = format!("  Worktree: {}", session.checkout_path.as_deref().unwrap());
    let told = |f: &Fixture| {
        f.state
            .store
            .conversation(brain)
            .unwrap()
            .events
            .iter()
            .filter(|e| {
                e["role"] == "user"
                    && e["text"].as_str().is_some_and(|text| {
                        text.contains("Fixed, tests pass") && text.contains(&worktree_line)
                    })
            })
            .count()
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while told(&f) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the brain is handed the report");
    wait_event(&f, brain, "turn", Some("completed")).await;
    crate::scheduler::pass(&f.state).await;
    assert_eq!(told(&f), 1, "a report is handed over once");

    // Accepted: A is delivered and B starts, in the workspace itself.
    let a = view["tickets"][0]["id"].as_str().unwrap().to_owned();
    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{a}/accept"),
        Value::Null,
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "delivered");
    assert_eq!(view["tickets"][1]["stage"], "running", "{view}");
    let second: Uuid = view["tickets"][1]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        f.state
            .store
            .get_session(second)
            .unwrap()
            .unwrap()
            .checkout_path
            .is_none()
    );
    assert_eq!(view["tickets"][1]["checkout_path"], Value::Null);

    // A ticket that cannot start says why and stays queued.
    let added = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "add", "requirement_id": requirement,
                "ticket": { "key": "C", "title": "Docs", "task": "Write", "provider": "pi", "deliverable": "file" } }),
    )
    .await;
    assert_eq!(added["isError"], false, "{added}");
    // Paused, the scheduler does not even try: no start, no error.
    let (code, set) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 2, "paused": true }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{set}");
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][2]["stage"], "queued");
    assert_eq!(view["tickets"][2]["start_error"], Value::Null, "{view}");
    let (code, set) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 2 }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{set}");
    assert_eq!(set["paused"], false);
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][2]["stage"], "queued");
    assert!(
        view["tickets"][2]["start_error"]
            .as_str()
            .is_some_and(|error| error.contains("no endpoint profile")),
        "{view}"
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_brain_is_made_listed_and_opened_in_its_own_pane() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("brains", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let (code, _) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name":"Claude","provider":"claude_code"}),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED);
    let (code, refused) = call(
        f.app(),
        "POST",
        "/api/orchestrator/brains",
        json!({ "workspace_id": workspace.id, "provider": "pi" }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{refused}");
    let (code, brain) = call(
        f.app(),
        "POST",
        "/api/orchestrator/brains",
        json!({ "workspace_id": workspace.id }),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED, "{brain}");
    assert_eq!(brain["provider"], "claude_code");
    assert_eq!(brain["interaction_mode"], "structured");
    let id: Uuid = brain["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        f.state.store.session_role(id).unwrap(),
        Some(tendly_domain::AgentRole::Brain)
    );
    let (_, listed) = call(f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
    assert_eq!(listed["brains"][0]["session"]["id"], brain["id"]);
    assert_eq!(listed["brains"][0]["running"], 0);
    // A second one, named, beside the first.
    let (code, second) = call(
        f.app(),
        "POST",
        "/api/orchestrator/brains",
        json!({ "workspace_id": workspace.id, "title": "  Docs  " }),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED, "{second}");
    assert_eq!(second["title"], "Docs");
    let (_, listed) = call(f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
    assert_eq!(listed["brains"].as_array().unwrap().len(), 2);

    let layout = |brain: Value| {
        json!({"layout":{"version":1,"root":{"type":"stack","kind":"stack","id":"s","panes":[
            {"type":"pane","id":"super","kind":"orchestrator","metadata":{"brain_session_id":brain}}
        ]}},"expected_revision":0})
    };
    let ordinary = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "plain")
        .unwrap();
    let (code, _) = call(
        f.app(),
        "PUT",
        "/api/canvas/layout",
        layout(json!(ordinary.id)),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "only a brain's pane");
    let (code, saved) = call(
        f.app(),
        "PUT",
        "/api/canvas/layout",
        layout(brain["id"].clone()),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{saved}");
}
