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

fn ticket(f: &Fixture, key: &str, depends_on: &[&str], deliverable: &str) -> Value {
    json!({ "key": key, "title": format!("Ticket {key}"), "task": "Do it", "provider": "codex",
            "endpoint_id": f.endpoint("codex"), "deliverable": deliverable, "depends_on": depends_on })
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
        json!([
            ticket(&f, "A", &["B"], "code"),
            ticket(&f, "B", &["A"], "code")
        ]),
        json!([ticket(&f, "A", &[], "code"), ticket(&f, "A", &[], "file")]),
        json!([ticket(&f, "A", &["Z"], "code")]),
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
                ticket(&f, "A", &[], "code"),
                ticket(&f, "B", &["A"], "code"),
                ticket(&f, "C", &["A"], "conclusion"),
                ticket(&f, "D", &["B", "C"], "file"),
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
    // A new client needs its own endpoint named: there is no default.
    let unnamed = agent_call(&f, &token, "tendly_ticket", json!({
        "action": "update", "ticket_id": id_of("C"), "changes": { "provider": "pi", "task": "Look into it" } })).await;
    assert_eq!(unnamed["isError"], true, "{unnamed}");
    assert!(
        unnamed.to_string().contains("names no endpoint_id"),
        "{unnamed}"
    );
    let changed = agent_call(&f, &token, "tendly_ticket", json!({
        "action": "update", "ticket_id": id_of("C"), "changes": { "provider": "pi", "endpoint_id": f.endpoint("pi"), "task": "Look into it" } })).await;
    assert_eq!(changed["isError"], false, "{changed}");

    // The person picks who runs a ticket before it starts: a client and one
    // of its endpoints, always named; an endpoint of another client is refused.
    let profile = json!(f.endpoint("claude_code"));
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
        json!({ "provider": "codex", "endpoint_id": profile }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "a Claude endpoint for Codex");
    let (code, view) = call(
        f.app(),
        "PUT",
        &executor(&id_of("D")),
        json!({ "provider": "claude_code", "endpoint_id": profile }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert_eq!(view["tickets"][3]["provider"], "claude_code");
    assert_eq!(view["tickets"][3]["endpoint_id"], profile);
    let (code, view) = call(
        f.app(),
        "PUT",
        &executor(&id_of("D")),
        json!({ "provider": "codex" }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "no default endpoint: {view}");
    let (code, view) = call(
        f.app(),
        "PUT",
        &executor(&id_of("D")),
        json!({ "provider": "codex", "endpoint_id": f.endpoint("codex") }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert_eq!(view["tickets"][3]["provider"], "codex");
    assert_eq!(
        view["tickets"][3]["endpoint_id"],
        json!(f.endpoint("codex"))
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
        "action": "plan", "title": "Small", "tickets": [ticket(&f, "A", &[], "external"), ticket(&f, "B", &[], "code")],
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
                "tickets": [ticket(&f, "A", &[], "code"), ticket(&f, "B", &["A"], "conclusion")],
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

    // Every ticket names its endpoint: one without is refused, saying so.
    let unnamed = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "add", "requirement_id": requirement,
                "ticket": { "key": "C", "title": "Docs", "task": "Write", "provider": "pi", "deliverable": "file" } }),
    )
    .await;
    assert_eq!(unnamed["isError"], true, "{unnamed}");
    assert!(
        unnamed.to_string().contains("names no endpoint_id"),
        "{unnamed}"
    );
    let pi = f.endpoint("pi");
    let added = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "add", "requirement_id": requirement,
                "ticket": { "key": "C", "title": "Docs", "task": "Write", "provider": "pi", "endpoint_id": pi, "deliverable": "file" } }),
    )
    .await;
    assert_eq!(added["isError"], false, "{added}");
    // Its endpoint then stops being usable: a blank home, nothing to sign in with.
    let mut profile = f.state.store.get_endpoint_profile(pi).unwrap().unwrap();
    profile.environment.clear();
    f.state.store.update_endpoint_profile(&profile).unwrap();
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
    assert_eq!(view["tickets"][2]["blocked"], Value::Null, "{view}");
    let (code, set) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 2 }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{set}");
    assert_eq!(set["paused"], false);
    // A ticket whose endpoint cannot run it is held, saying why, and never
    // started on it.
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][2]["stage"], "queued");
    assert_eq!(view["tickets"][2]["session_id"], Value::Null);
    assert!(
        view["tickets"][2]["blocked"]
            .as_str()
            .is_some_and(|why| why.contains("cannot be used") && why.contains("not configured")),
        "{view}"
    );
    // One planned before endpoints were required still reads, and is held
    // until someone chooses, not started on a default.
    let c: Uuid = view["tickets"][2]["id"].as_str().unwrap().parse().unwrap();
    let mut old = f.state.store.ticket(c).unwrap().unwrap();
    old.endpoint_id = None;
    f.state.store.update_ticket(&old).unwrap();
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][2]["stage"], "queued");
    assert_eq!(view["tickets"][2]["endpoint_id"], Value::Null);
    assert!(
        view["tickets"][2]["blocked"]
            .as_str()
            .is_some_and(|why| why.contains("No endpoint chosen")),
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
    assert_eq!(
        code,
        StatusCode::BAD_REQUEST,
        "no default endpoint: {brain}"
    );
    let (code, brain) = call(
        f.app(),
        "POST",
        "/api/orchestrator/brains",
        json!({ "workspace_id": workspace.id, "endpoint_profile_id": f.endpoint("claude_code") }),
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
        json!({ "workspace_id": workspace.id, "title": "  Docs  ", "endpoint_profile_id": f.endpoint("claude_code") }),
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

async fn wait_checks_settled(f: &Fixture, requirement: &str, ticket_index: usize) -> Value {
    let running = |view: &Value| {
        view["tickets"][ticket_index]["acceptance"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["status"] == "running")
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            // A view can read a check as running from the store just before
            // the runner saves its result and lets go, and then show it as
            // pending. Once one view shows nothing running, the runner has
            // saved, so a second read holds the final result.
            if !running(&view_of(f, requirement).await) {
                let view = view_of(f, requirement).await;
                if !running(&view) {
                    return view;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("ticket acceptance checks settled")
}

// Command checks run in the platform shell: PowerShell on Windows, sh elsewhere.
/// Writes `cmd-failed-tail` to stderr and exits 3.
#[cfg(not(windows))]
const FAILING_CHECK: &str = "echo cmd-failed-tail >&2; exit 3";
#[cfg(windows)]
const FAILING_CHECK: &str = "[Console]::Error.WriteLine('cmd-failed-tail'); exit 3";
/// Passes once `wt-done.txt` exists in the check's directory.
#[cfg(not(windows))]
const WT_DONE_CHECK: &str =
    "test -f wt-done.txt && echo wt-ok || (echo missing-wt-done >&2; exit 1)";
#[cfg(windows)]
const WT_DONE_CHECK: &str = "if (Test-Path wt-done.txt) { 'wt-ok' } else { [Console]::Error.WriteLine('missing-wt-done'); exit 1 }";

#[tokio::test]
async fn acceptance_checks_evaluate_command_file_escape_and_timeout() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (_, token) = brain_with_token(&f).await;
    let repo = f.path.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("present.txt"), "hello").unwrap();
    std::fs::write(
        repo.join("package.json"),
        r#"{"packageManager":"pnpm@10.30.3"}"#,
    )
    .unwrap();
    let outside = f.path.join("outside-secret.txt");
    std::fs::write(&outside, "secret").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, repo.join("escape-link.txt")).unwrap();

    // Configure a short check timeout (1s) to exercise command timeout handling.
    let (code, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "check_timeout_secs": 0 }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, set) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "check_timeout_secs": 1 }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{set}");
    assert_eq!(set["check_timeout_secs"], 1);

    let checks = vec![
        json!({ "label": "Cmd ok", "kind": "command", "run": "echo cmd-passed-tail" }),
        json!({ "label": "Cmd fail", "kind": "command", "run": FAILING_CHECK }),
        json!({ "label": "File ok", "kind": "file", "path": "present.txt" }),
        json!({ "label": "File missing", "kind": "file", "path": "missing.txt" }),
        json!({ "label": "File traversal", "kind": "file", "path": "../outside-secret.txt" }),
        json!({ "label": "File absolute", "kind": "file", "path": outside.to_str().unwrap() }),
        json!({ "label": "Cmd timeout", "kind": "command", "run": "sleep 5" }),
        #[cfg(unix)]
        json!({ "label": "File symlink escape", "kind": "file", "path": "escape-link.txt" }),
        #[cfg(unix)]
        json!({ "label": "Cmd not found", "kind": "command", "run": "unset -f command_not_found_handle 2>/dev/null; tendly-no-such-command-xyz" }),
        #[cfg(unix)]
        json!({
            "label": "Corepack shim",
            "kind": "command",
            "run": "case \":$PATH:\" in *corepack-shims:*) echo shim-on-path;; *) exit 1;; esac",
        }),
    ];

    let planned = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan",
                "title": "Check matrix",
                "tickets": [{
                    "key": "A",
                    "title": "Matrix",
                    "task": "Verify checks",
                    "provider": "codex",
                    "endpoint_id": f.endpoint("codex"),
                    "deliverable": "file",
                    "isolated": false,
                    "acceptance": checks,
                }],
            }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let ticket_a = planned["tickets"][0]["id"].as_str().unwrap().to_owned();

    // Draft requirements refuse recheck so unapproved commands never run.
    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_a}/recheck"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT);

    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    set_stage(&f, &json!(ticket_a), TicketStage::Review);

    // Recheck returns immediately while commands run in the background.
    let (code, immediate) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_a}/recheck"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{immediate}");
    assert_eq!(
        immediate["tickets"][0]["acceptance"][0]["status"],
        "running"
    );
    // A second concurrent recheck does not fail or double-spawn.
    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_a}/recheck"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);

    let view = wait_checks_settled(&f, &requirement, 0).await;
    let ac = view["tickets"][0]["acceptance"].as_array().unwrap();
    // 0: command exit 0
    assert_eq!(ac[0]["met"], true, "{ac:?}");
    assert_eq!(ac[0]["status"], "passed");
    assert!(
        ac[0]["output"]
            .as_str()
            .is_some_and(|out| out.contains("cmd-passed-tail")),
        "{ac:?}"
    );
    // 1: command exit 3
    assert_eq!(ac[1]["met"], false);
    assert_eq!(ac[1]["status"], "failed");
    assert!(
        ac[1]["output"]
            .as_str()
            .is_some_and(|out| out.contains("cmd-failed-tail") && out.contains("code 3")),
        "{ac:?}"
    );
    // 2: file exists
    assert_eq!(ac[2]["met"], true);
    assert_eq!(ac[2]["status"], "passed");
    // 3: file missing
    assert_eq!(ac[3]["met"], false);
    assert_eq!(ac[3]["status"], "failed");
    assert!(
        ac[3]["output"]
            .as_str()
            .is_some_and(|out| out.contains("not found") || out.contains("Not found")),
        "{ac:?}"
    );
    // 4: file traversal
    assert_eq!(ac[4]["met"], false);
    assert_eq!(ac[4]["status"], "failed");
    assert!(
        ac[4]["output"]
            .as_str()
            .is_some_and(|out| out.contains("escapes checkout")),
        "{ac:?}"
    );
    // 5: absolute path
    assert_eq!(ac[5]["met"], false);
    assert_eq!(ac[5]["status"], "failed");
    assert!(
        ac[5]["output"]
            .as_str()
            .is_some_and(|out| out.contains("escapes checkout")),
        "{ac:?}"
    );
    // 6: command timeout
    assert_eq!(ac[6]["met"], false);
    assert_eq!(ac[6]["status"], "failed");
    assert!(
        ac[6]["output"]
            .as_str()
            .is_some_and(|out| out.contains("Timed out")),
        "{ac:?}"
    );
    // 7: symlink escape (unix)
    #[cfg(unix)]
    {
        assert_eq!(ac[7]["met"], false);
        assert_eq!(ac[7]["status"], "failed");
        assert!(
            ac[7]["output"]
                .as_str()
                .is_some_and(|out| out.contains("escapes checkout")),
            "{ac:?}"
        );
        // 8: a missing command says the environment may lack it.
        assert_eq!(ac[8]["status"], "failed");
        assert!(
            ac[8]["output"]
                .as_str()
                .is_some_and(|out| out.contains("code 127")
                    && out.contains("Accept anyway")
                    && !out.contains("no job control")),
            "{ac:?}"
        );
        // 9: a project pinning pnpm through corepack finds the shim on PATH.
        assert_eq!(ac[9]["status"], "passed", "{ac:?}");
        assert_eq!(ac[9]["output"], "shim-on-path", "{ac:?}");
    }

    // Manual tick on a failed command records manual = true; unticking clears it.
    let (code, ticked) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_a}/acceptance/1"),
        json!({ "met": true }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{ticked}");
    assert_eq!(ticked["tickets"][0]["acceptance"][1]["met"], true);
    assert_eq!(ticked["tickets"][0]["acceptance"][1]["manual"], true);
    assert_eq!(ticked["tickets"][0]["acceptance"][1]["status"], "passed");

    // Force-accept overrides all remaining unmet checks as manual and delivers the ticket.
    let (code, forced) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_a}/accept"),
        json!({ "force": true }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{forced}");
    assert_eq!(forced["tickets"][0]["stage"], "delivered");
    let forced_ac = forced["tickets"][0]["acceptance"].as_array().unwrap();
    assert!(forced_ac.iter().all(|c| c["met"] == true));
    assert_eq!(
        forced_ac[0]["manual"], false,
        "already passed automatically"
    );
    assert_eq!(forced_ac[3]["manual"], true, "overridden missing file");
    assert_eq!(forced_ac[6]["manual"], true, "overridden timeout command");
}

#[tokio::test]
async fn ready_checks_run_in_worktree_notify_brain_on_failure_and_accept_wakes_downstream() {
    use super::conversation_tests::{chat_fixture, codex_profile, new_chat, wait_event};
    let f = chat_fixture();
    codex_profile(&f).await;
    let repo = f.path.join("repo");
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
            json!({
                "action": "plan",
                "title": "Auto checks end to end",
                "acceptance": [
                    { "label": "Req file", "kind": "file", "path": "req-output.txt" },
                    { "label": "Req cmd", "kind": "command", "run": "echo req-check-ok" },
                ],
                "tickets": [
                    {
                        "key": "A",
                        "title": "Build",
                        "task": "Produce artifact",
                        "provider": "codex",
                        "endpoint_id": f.endpoint("codex"),
                        "deliverable": "code",
                        "acceptance": [
                            { "label": "Artifact cmd", "kind": "command", "run": WT_DONE_CHECK },
                            { "label": "Artifact file", "kind": "file", "path": "wt-done.txt" },
                            { "label": "Peer review", "kind": "review" },
                            { "label": "Person signoff", "kind": "person" },
                        ],
                    },
                    {
                        "key": "B",
                        "title": "Followup",
                        "task": "Use artifact",
                        "provider": "codex",
                        "endpoint_id": f.endpoint("codex"),
                        "deliverable": "conclusion",
                        "depends_on": ["A"],
                    },
                ],
            }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let ticket_a = planned["tickets"][0]["id"].as_str().unwrap().to_owned();
    let ticket_b = planned["tickets"][1]["id"].as_str().unwrap().to_owned();

    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    crate::scheduler::pass(&f.state).await;

    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "running");
    assert_eq!(view["tickets"][1]["stage"], "queued");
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
            .expect("isolated worktree"),
    );

    // Worker reports ready BEFORE creating wt-done.txt -> command and file checks auto-run and fail.
    wait_event(&f, worker, "turn", Some("completed")).await;
    let worker_token = token_of(&f, worker);
    let reported = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        json!({ "state": "ready", "summary": "First attempt" }),
    )
    .await;
    assert_eq!(reported["isError"], false, "{reported}");
    let view = wait_checks_settled(&f, &requirement, 0).await;
    assert_eq!(view["tickets"][0]["stage"], "review");
    assert_eq!(view["tickets"][0]["acceptance"][0]["status"], "failed");
    assert_eq!(view["tickets"][0]["acceptance"][1]["status"], "failed");

    // The brain receives the failure notice with which check failed and the output tail.
    crate::scheduler::pass(&f.state).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let events = f.state.store.conversation(brain).unwrap().events;
            let saw_failure = events.iter().any(|e| {
                e["role"] == "user"
                    && e["text"].as_str().is_some_and(|text| {
                        text.contains("Acceptance check failed")
                            && (text.contains("Artifact file") || text.contains("Artifact cmd"))
                    })
            });
            if saw_failure {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("brain was told about failed acceptance checks");
    wait_event(&f, brain, "turn", Some("completed")).await;

    // Normal accept marks person met and re-evaluates unmet checks, but does NOT deliver while checks still fail.
    let (code, accepted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_a}/accept"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{accepted}");
    let view = wait_checks_settled(&f, &requirement, 0).await;
    assert_eq!(view["tickets"][0]["stage"], "review");
    assert_eq!(view["tickets"][0]["acceptance"][3]["met"], true);
    assert_eq!(view["tickets"][0]["acceptance"][0]["status"], "failed");

    // Create the file inside the worker's worktree (not the main repo root) and recheck.
    std::fs::write(worktree.join("wt-done.txt"), "done").unwrap();
    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_a}/recheck"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let view = wait_checks_settled(&f, &requirement, 0).await;
    assert_eq!(view["tickets"][0]["acceptance"][0]["met"], true);
    assert_eq!(view["tickets"][0]["acceptance"][0]["status"], "passed");
    assert_eq!(view["tickets"][0]["acceptance"][1]["met"], true);
    assert_eq!(view["tickets"][0]["acceptance"][1]["status"], "passed");
    // Still waiting for the review check.
    assert_eq!(view["tickets"][0]["stage"], "review");

    // Human manually marks the review check met -> ticket A delivers immediately and B starts.
    let (code, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_a}/acceptance/2"),
        json!({ "met": true }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert_eq!(view["tickets"][0]["acceptance"][2]["manual"], true);
    assert_eq!(view["tickets"][0]["stage"], "delivered");

    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][1]["stage"], "running", "{view}");

    // Deliver B; requirement-level file & command checks run in the workspace root and settle to done.
    std::fs::write(repo.join("req-output.txt"), "all good").unwrap();
    set_stage(&f, &json!(ticket_b), TicketStage::Review);
    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_b}/accept"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);

    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let view = view_of(&f, &requirement).await;
            if view["requirement"]["status"] == "done" {
                assert_eq!(view["requirement"]["acceptance"][0]["status"], "passed");
                assert_eq!(view["requirement"]["acceptance"][1]["status"], "passed");
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("requirement checks ran and settled requirement to done");

    f.state.chats.shutdown().await;
}
