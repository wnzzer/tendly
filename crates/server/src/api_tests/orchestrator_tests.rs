//! The super agent's ledger: the brain plans with tendly_ticket, the person
//! approves and accepts, and how far the work is comes from the ledger.

use super::agent_roles_tests::{agent_call, running, tools_of};
use super::conversation_tests::wait_event;
use super::*;
use std::collections::HashMap;
use std::path::Path;
use tendly_domain::ReportState;
use tendly_domain::TicketStage;
use tendly_persistence::NewReport;

/// How long to wait for something that is sure to come. A wait ends as soon as it
/// comes, so this costs nothing when all is well. Passes of the scheduler take
/// turns across the tests that run together, and one pass can wait for seconds:
/// only a hang is given up on.
const PATIENCE: Duration = Duration::from_secs(60);

pub(super) async fn brain_with_token(f: &Fixture) -> (Session, String) {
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

pub(super) fn ticket(f: &Fixture, key: &str, depends_on: &[&str], deliverable: &str) -> Value {
    json!({ "key": key, "title": format!("Ticket {key}"), "task": "Do it", "provider": "codex",
            "endpoint_id": f.endpoint("codex"), "deliverable": deliverable, "depends_on": depends_on })
}

fn pinned_ticket(f: &Fixture, key: &str, deliverable: &str) -> Value {
    let mut plan = ticket(f, key, &[], deliverable);
    plan["fallback_endpoints"] = json!([]);
    plan
}

/// Move a ticket as the scheduler will, until it exists.
fn set_stage(f: &Fixture, id: &Value, stage: TicketStage) {
    let id: uuid::Uuid = id.as_str().unwrap().parse().unwrap();
    let mut ticket = f.state.store.ticket(id).unwrap().unwrap();
    ticket.stage = stage;
    f.state.store.update_ticket(&ticket).unwrap();
}

#[tokio::test]
async fn brain_queries_page_large_plans_and_fetch_selected_full_text() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, token) = brain_with_token(&f).await;
    let task = "完整任务\"\n".repeat(500);
    let output = "长输出\n".repeat(800);
    let mut inputs = Vec::new();
    for index in 0..11 {
        let mut input = ticket(&f, &format!("T{index}"), &[], "conclusion");
        input["task"] = json!(task);
        input["acceptance"] =
            json!([{ "kind": "command", "label": "Results confirmed", "run": "true" }]);
        inputs.push(input);
    }
    let planned = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "plan", "title": "Large plan", "tickets": inputs,
        }),
    )
    .await;
    assert_eq!(planned["isError"], false, "{planned}");
    let plan = tool_text(&planned);
    let id = &plan["tickets"][0]["id"];
    let store = &f.state.store;
    for row in plan["tickets"].as_array().unwrap() {
        let mut record = store
            .ticket(row["id"].as_str().unwrap().parse().unwrap())
            .unwrap()
            .unwrap();
        record.acceptance[0].output = Some(output.clone());
        record.acceptance[0].status = tendly_domain::AcceptanceStatus::Failed;
        record.acceptance[0].verifier = Some(tendly_domain::VerifierNote {
            suggestions: vec![],
            reviewed_head: None,
            limited: false,
            uncovered: vec![],
            budget: None,
            session_id: brain.id,
            verdict: tendly_domain::Verdict::RealFailure,
            summary: "A check failed".into(),
            issues: vec!["Check the result".into()],
            at: chrono::Utc::now(),
        });
        store.update_ticket(&record).unwrap();
    }
    let cancelled = &plan["tickets"][10]["id"];
    set_stage(&f, cancelled, TicketStage::Cancelled);

    let mut arguments = json!({ "action": "get", "requirement_id": plan["requirement_id"] });
    let mut seen = Vec::new();
    loop {
        let page = agent_call(&f, &token, "tendly_ticket", arguments).await;
        let raw = page["content"][0]["text"].as_str().unwrap();
        assert!(raw.len() <= 12_000, "page was {} bytes", raw.len());
        assert!(raw.contains("ticket_id") && raw.contains("acceptance_output"));
        let page = tool_text(&page);
        let tickets = page["tickets"].as_array().unwrap();
        assert!(!tickets.is_empty());
        assert_eq!(page["cancelled_count"], 1);
        for row in tickets {
            assert_eq!(row["task_chars"], task.chars().count());
            assert_eq!(row["task"].as_str().unwrap().chars().count(), 200);
            assert_eq!(row["acceptance"][0]["output_chars"], output.chars().count());
            assert_eq!(row["acceptance"][0]["status"], "failed");
            assert_eq!(row["acceptance"][0]["verifier"]["verdict"], "real_failure");
            seen.push(row["id"].clone());
        }
        if page["next"].is_null() {
            break;
        }
        assert_eq!(page["next"]["offset"], seen.len());
        arguments = page["next"].clone();
    }
    assert_eq!(seen.len(), 10);
    assert!(!seen.contains(cancelled));

    let worker = store
        .create_session(brain.workspace_id, ProviderKind::Codex, "Worker")
        .unwrap();
    store.set_agent_parent(worker.id, brain.id).unwrap();
    let mut record = store
        .ticket(id.as_str().unwrap().parse().unwrap())
        .unwrap()
        .unwrap();
    record.session_id = Some(worker.id);
    store.update_ticket(&record).unwrap();
    store
        .add_report(
            worker.id,
            tendly_persistence::NewReport {
                state: tendly_domain::ReportState::Progress,
                summary: "Review underway\nSecond line",
                detail: Some(&output),
                question: None,
            },
        )
        .unwrap();
    let listed =
        tool_text(&agent_call(&f, &token, "tendly_ticket", json!({ "action": "list" })).await);
    assert_eq!(listed["requirements"][0]["cancelled_count"], 1);
    assert_eq!(
        listed["requirements"][0]["tickets"][0]["last_report"]["summary"],
        "Review underway"
    );

    let full = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "get", "ticket_id": id, "fields": ["task", "acceptance_output", "report"],
            }),
        )
        .await,
    );
    assert_eq!(full["ticket_id"], *id);
    assert_eq!(full["task"], task);
    assert_eq!(full["acceptance_output"][0]["output"], output);
    assert_eq!(full["report"]["detail"], output);

    let chunk = "回答回答回答";
    let reply = chunk.repeat(1_001);
    for index in 0..1_001 {
        store.append_conversation_event(worker.id, json!({
            "type": "message", "id": "reply", "role": "assistant", "text": chunk, "delta": index > 0,
        })).unwrap();
    }
    let result = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_session",
            json!({ "action": "result", "id": id }),
        )
        .await,
    );
    assert_eq!(result["id"], json!(worker.id));
    assert_eq!(result["ticket_id"], *id);
    assert_eq!(result["last_reply_chars"], reply.chars().count());
    assert!(result["last_reply"].as_str().unwrap().starts_with('…'));
    let full = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_session",
            result["last_reply_full"].clone(),
        )
        .await,
    );
    assert_eq!(full["last_reply"], reply);
}

#[tokio::test]
async fn a_plan_is_a_draft_until_approved_and_done_only_when_delivered_and_met() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, token) = brain_with_token(&f).await;

    // This ledger test moves tickets straight to Review without launching a worker.
    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/preferences",
        json!({"cross_review": false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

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
    assert_eq!(listed["requirements"], json!([]));
    assert_eq!(listed["done_count"], 1);
    let listed = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({ "action": "list", "include_done": true }),
        )
        .await,
    );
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

/// The panel's brief list (PERF-UI): long text cut, a finished requirement
/// without its per-ticket lookups, and the full list and page unchanged.
#[tokio::test]
async fn the_brief_list_cuts_long_text_and_skips_finished_lookups() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, token) = brain_with_token(&f).await;
    let long = "长任务文本 ".repeat(400);
    let mut a = ticket(&f, "A", &[], "external");
    a["task"] = json!(long);
    let finished = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan", "title": "Finished", "tickets": [a, ticket(&f, "B", &[], "code")],
            }),
        )
        .await,
    );
    let finished_id = finished["requirement_id"].as_str().unwrap().to_owned();
    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{finished_id}/approve"),
        Value::Null,
    )
    .await;
    set_stage(&f, &finished["tickets"][0]["id"], TicketStage::Delivered);
    let cancelled = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "cancel", "requirement_id": finished_id }),
    )
    .await;
    assert_eq!(cancelled["isError"], false, "{cancelled}");
    let mut c = ticket(&f, "C", &[], "external");
    c["task"] = json!(long);
    let draft = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan", "title": "Draft", "tickets": [c],
            }),
        )
        .await,
    );
    let draft_id = draft["requirement_id"].as_str().unwrap().to_owned();

    let list = |brief: bool| {
        let app = f.app();
        let path = format!(
            "/api/orchestrator/requirements?brain_session_id={}{}",
            brain.id,
            if brief { "&brief=true" } else { "" }
        );
        async move { call(app, "GET", &path, Value::Null).await }
    };
    let (code, brief) = list(true).await;
    assert_eq!(code, StatusCode::OK);
    let views = brief["requirements"].as_array().unwrap();
    let of = |id: &str| {
        views
            .iter()
            .find(|view| view["requirement"]["id"] == id)
            .unwrap()
    };
    for view in views {
        assert_eq!(view["brief"], true);
    }
    // Finished: the ledger and each worker's state, no reports or notes.
    let done = of(&finished_id);
    assert_eq!(done["requirement"]["status"], "cancelled");
    assert_eq!(done["tickets"][0]["stage"], "delivered");
    assert_eq!(done["tickets"][0]["approvals"], json!([]));
    assert!(
        done["tickets"][0].get("last_report").is_none(),
        "{}",
        done["tickets"][0]
    );
    assert!(done["tickets"][0]["task"].as_str().unwrap().ends_with('…'));
    assert!(done["progress"].is_object());
    // Under way (a draft): the person's view, its task cut.
    let open = of(&draft_id);
    assert!(open["tickets"][0].get("fallback_options").is_some());
    assert!(open["tickets"][0]["task"].as_str().unwrap().chars().count() <= 201);
    assert!(open["tickets"][0].get("progress_note").is_none());

    // The full list and a requirement's page are as they were.
    let (_, full) = list(false).await;
    let full_draft = full["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|view| view["requirement"]["id"] == draft_id.as_str())
        .unwrap();
    assert!(full_draft.get("brief").is_none());
    let whole = |task: &Value| task.as_str().unwrap().trim() == long.trim();
    assert!(whole(&full_draft["tickets"][0]["task"]));
    let page = view_of(&f, &finished_id).await;
    assert!(page.get("brief").is_none());
    assert!(whole(&page["tickets"][0]["task"]));
    assert!(page["tickets"][0].get("fallback_options").is_some());
}

/// The panel keeps what it has drawn when a poll's text is the same, so an
/// unchanged requirement must be written the same way every time.
#[tokio::test]
async fn the_brief_list_writes_an_unchanged_requirement_the_same_way() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, token) = brain_with_token(&f).await;
    let planned = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan", "title": "Mixed",
                "tickets": (0..5).map(|n| ticket(&f, &format!("T{n}"), &[], "external")).collect::<Vec<_>>(),
            }),
        )
        .await,
    );
    for (index, stage) in [
        TicketStage::Review,
        TicketStage::Delivered,
        TicketStage::Running,
        TicketStage::Queued,
    ]
    .into_iter()
    .enumerate()
    {
        set_stage(&f, &planned["tickets"][index]["id"], stage);
    }
    let path = format!(
        "/api/orchestrator/requirements?brain_session_id={}&brief=true",
        brain.id
    );
    let (_, first) = call(f.app(), "GET", &path, Value::Null).await;
    let stages: Vec<&String> = first["requirements"][0]["progress"]["stages"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(
        stages,
        ["delivered", "draft", "queued", "review", "running"]
    );
    let (_, second) = call(f.app(), "GET", &path, Value::Null).await;
    assert_eq!(first.to_string(), second.to_string());
}

pub(super) fn git(repo: &std::path::Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .args(args)
            .current_dir(repo)
            .status()
            .unwrap()
            .success()
    );
}

pub(super) fn token_of(f: &Fixture, id: Uuid) -> String {
    let session = f.state.store.get_session(id).unwrap().unwrap();
    let cwd = session
        .checkout_path
        .clone()
        .map(PathBuf::from)
        .unwrap_or_else(|| f.path.join("repo"));
    launch::build(&f.state, &session, cwd).unwrap().env["TENDLY_AGENT_TOKEN"].clone()
}

pub(super) async fn view_of(f: &Fixture, requirement: &str) -> Value {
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

    let mut first = ticket(&f, "A", &[], "code");
    first["review"] = json!(false);
    assert_eq!(
        call(
            f.app(),
            "PUT",
            "/api/preferences",
            json!({"auto_deliver_low_risk": false})
        )
        .await
        .0,
        StatusCode::OK
    );
    let planned = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan", "title": "Fix", "goal": "It works",
                "tickets": [first, ticket(&f, "B", &["A"], "conclusion")],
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
        crate::preferences::worker_policy(&f.state, &session)
            .await
            .unwrap(),
        Some(crate::preferences::WorkerPolicy::Trusted),
        "a worker runs without asking"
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
        json!({ "state": "ready", "summary": "Fixed, tests pass", "detail": "Use the confirmed interface v2." }),
    )
    .await;
    assert_eq!(reported["isError"], false, "{reported}");
    let review = view_of(&f, &requirement).await;
    assert_eq!(review["tickets"][0]["stage"], "review");
    let accepted_report = &review["tickets"][0]["delivery_report"]["id"];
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
    tokio::time::timeout(PATIENCE, async {
        while told(&f) == 0 {
            crate::scheduler::pass(&f.state).await;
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
        json!({ "report_id": accepted_report }),
    )
    .await;
    // A follow-up report must not replace the handoff the person accepted.
    let follow_up = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        json!({ "state": "ready", "summary": "Unaccepted follow-up", "detail": "Try interface v3." }),
    )
    .await;
    assert_eq!(follow_up["isError"], false, "{follow_up}");
    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{a}/acceptance/0"),
        json!({ "met": true }),
    )
    .await;
    assert!(status.is_success(), "{body}");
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

    let events = wait_event(&f, second, "message", None).await;
    let prompt = events
        .iter()
        .find(|event| event["role"] == "user")
        .and_then(|event| event["text"].as_str())
        .expect("B receives its task");
    assert!(
        prompt.contains(&format!("A Ticket A (ticket {a})")),
        "{prompt}"
    );
    assert!(prompt.contains("Fixed, tests pass"), "{prompt}");
    assert!(
        prompt.contains("Use the confirmed interface v2."),
        "{prompt}"
    );
    assert!(!prompt.contains("Try interface v3."), "{prompt}");
    assert_eq!(
        view["tickets"][0]["delivery_report"]["summary"],
        "Fixed, tests pass"
    );
    assert_eq!(
        view["tickets"][0]["delivery_report"]["id"],
        tool_text(&reported)["recorded"]
    );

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
    // The settings say which slots are taken, as the scheduler counts them:
    // B runs on its endpoint; queued C takes none.
    let (_, settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    let view = view_of(&f, &requirement).await;
    let b = &view["tickets"][1];
    assert_eq!(b["stage"], "running", "{view}");
    assert_eq!(settings["slots_in_use"]["total"], 1, "{settings}");
    // ...and names them, so the panel can say which workers hold a slot.
    let holders = settings["slots_in_use"]["tickets"].as_array().unwrap();
    assert_eq!(holders.len(), 1, "{settings}");
    assert_eq!(holders[0]["id"], b["id"], "{settings}");
    assert_eq!(holders[0]["key"], b["key"], "{settings}");
    assert_eq!(holders[0]["endpoint_id"], b["endpoint_id"], "{settings}");
    assert_eq!(
        settings["slots_in_use"]["by_endpoint"][b["endpoint_id"].as_str().unwrap()],
        1,
        "{settings}"
    );
    assert_eq!(
        settings["slots_in_use"]["by_endpoint"]
            .as_object()
            .unwrap()
            .len(),
        1,
        "{settings}"
    );
    // Once the ticket is in review its worker holds a slot only while it
    // repairs or answers (slot_tests); this one is idle, and the scheduler
    // and the panel both leave it out.
    let b_id: Uuid = b["id"].as_str().unwrap().parse().unwrap();
    let running_b = f.state.store.ticket(b_id).unwrap().unwrap();
    let mut in_review = running_b.clone();
    in_review.stage = TicketStage::Review;
    f.state.store.update_ticket(&in_review).unwrap();
    let (_, settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    assert_eq!(settings["slots_in_use"]["total"], 0, "{settings}");
    assert_eq!(settings["slots_in_use"]["tickets"], json!([]), "{settings}");
    f.state.store.update_ticket(&running_b).unwrap();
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
async fn every_agent_client_can_be_the_brain() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    for provider in ["gemini", "pi"] {
        let (code, brain) = call(
            f.app(),
            "POST",
            "/api/orchestrator/brains",
            json!({ "provider": provider, "endpoint_profile_id": f.endpoint(provider) }),
        )
        .await;
        assert_eq!(code, StatusCode::CREATED, "{brain}");
        assert_eq!(brain["provider"], provider);
        assert_eq!(brain["interaction_mode"], "structured");
        let id: Uuid = brain["id"].as_str().unwrap().parse().unwrap();
        assert_eq!(
            f.state.store.session_role(id).unwrap(),
            Some(tendly_domain::AgentRole::Brain)
        );
    }
    let (code, refused) = call(
        f.app(),
        "POST",
        "/api/orchestrator/brains",
        json!({ "provider": "terminal" }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{refused}");
}

#[tokio::test]
async fn a_brain_is_made_listed_and_opened_in_its_own_pane() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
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
        json!({ "provider": "pi" }),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{refused}");
    let (code, brain) = call(f.app(), "POST", "/api/orchestrator/brains", json!({})).await;
    assert_eq!(
        code,
        StatusCode::BAD_REQUEST,
        "no default endpoint: {brain}"
    );
    let (code, brain) = call(
        f.app(),
        "POST",
        "/api/orchestrator/brains",
        json!({ "endpoint_profile_id": f.endpoint("claude_code") }),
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
    assert!(f.state.store.list_workspaces().unwrap().is_empty());
    let record = f.state.store.get_session(id).unwrap().unwrap();
    let directory = crate::checkouts::session_cwd(&f.state, &record)
        .await
        .unwrap();
    assert_eq!(
        directory.parent().unwrap(),
        dunce::canonicalize(f.state.state_dir.join("brains")).unwrap()
    );
    let (_, listed) = call(f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
    assert_eq!(listed["brains"][0]["session"]["id"], brain["id"]);
    assert_eq!(listed["brains"][0]["running"], 0);
    // A second one, named, beside the first.
    let (code, second) = call(
        f.app(),
        "POST",
        "/api/orchestrator/brains",
        json!({ "title": "  Docs  ", "endpoint_profile_id": f.endpoint("claude_code") }),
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
    let workspace = f
        .state
        .store
        .create_workspace("repo", f.path.join("repo").to_str().unwrap())
        .unwrap();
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
    tokio::time::timeout(PATIENCE, async {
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
            "label": "No corepack shim",
            "kind": "command",
            "run": "case \":$PATH:\" in *corepack-shims:*) exit 1;; *) echo no-shim;; esac",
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
        // 9: no tool-specific PATH patch: a pinned pnpm gets no corepack
        // shim; a missing tool is the verifier's to triage.
        assert_eq!(ac[9]["status"], "passed", "{ac:?}");
        assert_eq!(ac[9]["output"], "no-shim", "{ac:?}");
        // Tendly decided each of them, by exit code or file.
        assert!(ac.iter().all(|c| c["judged_by"] == "tendly"), "{ac:?}");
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
    assert_eq!(ticked["tickets"][0]["acceptance"][1]["judged_by"], "person");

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
    tokio::time::timeout(PATIENCE, async {
        loop {
            crate::scheduler::pass(&f.state).await;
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
        json!({ "report_id": view["tickets"][0]["delivery_report"]["id"] }),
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
    // Passing the automated checks still leaves the unavailable review open.
    assert_eq!(view["tickets"][0]["acceptance"][2]["status"], "pending");
    assert_eq!(view["tickets"][0]["acceptance"][2]["met"], false);
    assert_eq!(view["tickets"][0]["stage"], "review");
    crate::scheduler::pass(&f.state).await;
    assert_eq!(
        view_of(&f, &requirement).await["tickets"][1]["stage"],
        "queued"
    );

    let (code, accepted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_a}/acceptance/2"),
        json!({"met": true, "report_id": view["tickets"][0]["delivery_report"]["id"]}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["tickets"][0]["stage"], "delivered");
    assert_eq!(accepted["tickets"][0]["acceptance"][2]["manual"], true);
    assert_eq!(
        accepted["tickets"][0]["delivery_report"]["summary"],
        "First attempt"
    );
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

    tokio::time::timeout(PATIENCE, async {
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
    wait_told(&f, brain, "all tickets delivered and acceptance complete").await;

    f.state.chats.shutdown().await;
}

/// A running Codex brain whose workers start on the first Codex endpoint,
/// with a second Codex endpoint to move them to.
pub(super) async fn stall_fixture() -> (Fixture, Uuid, String, Value, Value) {
    use super::conversation_tests::{chat_fixture, codex_profile, new_chat};
    let f = chat_fixture();
    let first = codex_profile(&f).await;
    let (code, second) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name":"Codex spare","provider":"codex","environment":{"FIXTURE_AUTH":{"kind":"literal","value":"spare"}}}),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED, "{second}");
    let repo = f.path.join("repo");
    git(&repo, &["checkout", "-qb", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "start"]);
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
    (f, brain, token, first, second)
}

/// Plan and approve one requirement; its id and its tickets' ids by key.
pub(super) async fn approved(
    f: &Fixture,
    token: &str,
    tickets: Value,
) -> (String, HashMap<String, String>) {
    let planned = tool_text(
        &agent_call(
            f,
            token,
            "tendly_ticket",
            json!({ "action": "plan", "title": "Work", "tickets": tickets }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let ids = planned["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["key"].as_str().unwrap().to_owned(),
                t["id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    (requirement, ids)
}

#[tokio::test]
async fn stale_ready_reports_are_rejected_by_acceptance_and_the_brain_tool() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, token) = brain_with_token(&f).await;
    let (requirement, ids) =
        approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let id = &ids["A"];
    let mut entry = f.state.store.ticket(id.parse().unwrap()).unwrap().unwrap();
    let worker = f
        .state
        .store
        .create_session(brain.workspace_id, ProviderKind::Codex, "Worker")
        .unwrap();
    entry.stage = TicketStage::Review;
    entry.session_id = Some(worker.id);
    f.state.store.update_ticket(&entry).unwrap();
    let add_ready = |summary: &str| {
        f.state
            .store
            .add_report(
                worker.id,
                NewReport {
                    state: ReportState::Ready,
                    summary,
                    detail: None,
                    question: None,
                },
            )
            .unwrap()
            .id
    };
    let old = add_ready("v2");
    let review = view_of(&f, &requirement).await;
    assert_eq!(review["tickets"][0]["delivery_report"]["id"], old);
    let read = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({"action": "get", "ticket_id": id, "fields": ["delivery_report"]}),
    )
    .await;
    assert_eq!(tool_text(&read)["delivery_report"]["id"], old);
    let latest = add_ready("v3");

    for (url, input) in [
        ("accept", Value::Null),
        ("accept", json!({ "report_id": old })),
        ("accept", json!({ "report_id": old, "force": true })),
        ("acceptance/0", json!({ "report_id": old, "met": true })),
    ] {
        let (code, body) = call(
            f.app(),
            "POST",
            &format!("/api/orchestrator/tickets/{id}/{url}"),
            input,
        )
        .await;
        assert_eq!(code, StatusCode::CONFLICT, "{body}");
        assert!(
            body["error"].as_str().unwrap().contains("Refresh"),
            "{body}"
        );
    }
    let after = view_of(&f, &requirement).await;
    assert_eq!(after["tickets"][0]["stage"], "review");
    assert_eq!(after["tickets"][0]["acceptance"][0]["met"], false);

    let brain_accept =
        |report_id| json!({ "action": "accept", "ticket_id": id, "report_id": report_id });
    let blocked = agent_call(&f, &token, "tendly_ticket", brain_accept(latest)).await;
    assert_eq!(blocked["isError"], true, "{blocked}");
    entry.acceptance[0].met = true;
    f.state.store.update_ticket(&entry).unwrap();
    let stale = agent_call(&f, &token, "tendly_ticket", brain_accept(old)).await;
    assert_eq!(stale["isError"], true, "{stale}");
    assert!(stale.to_string().contains("Refresh"), "{stale}");
    let delivered = agent_call(&f, &token, "tendly_ticket", brain_accept(latest)).await;
    assert_eq!(tool_text(&delivered)["report_id"], latest);
    add_ready("v4");
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "delivered");
    assert_eq!(view["tickets"][0]["delivery_report"]["id"], latest);
}

async fn process_ready(f: &Fixture, worker: Uuid) {
    let ticket = {
        let (_change, paths) = crate::scheduler::lock_ready(&f.state, worker)
            .await
            .unwrap();
        crate::scheduler::ready_transition(&f.state, worker, &paths)
            .await
            .unwrap()
    };
    crate::scheduler::reported(&f.state, worker, ReportState::Ready, ticket)
        .await
        .unwrap();
}

#[cfg(not(windows))]
#[tokio::test]
async fn automatic_delivery_rechecks_when_a_new_ready_report_arrives_mid_command() {
    let (f, _, token, _, _) = stall_fixture().await;
    let mut plan = ticket(&f, "A", &[], "conclusion");
    plan["acceptance"] = json!([{
        "label": "Check the current version",
        "kind": "command",
        "run": "if [ ! -e started-v2 ]; then
                    touch started-v2
                    while [ ! -e release-v2 ]; do sleep 0.02; done
                    echo obsolete-result
                else
                    touch started-v3
                    while [ ! -e release-v3 ]; do sleep 0.02; done
                    echo current-result
                fi",
    }]);
    let (requirement, ids) = approved(&f, &token, json!([plan])).await;
    let ticket_id: Uuid = ids["A"].parse().unwrap();
    crate::scheduler::pass(&f.state).await;
    let store = &f.state.store;
    let worker = store
        .ticket(ticket_id)
        .unwrap()
        .unwrap()
        .session_id
        .unwrap();
    let cwd = f.path.join("repo");
    let ready = |summary| {
        store
            .add_report(
                worker,
                NewReport {
                    state: ReportState::Ready,
                    summary,
                    detail: None,
                    question: None,
                },
            )
            .unwrap()
            .id
    };
    let wait_for_check = |name| {
        let marker = cwd.join(name);
        async move {
            tokio::time::timeout(PATIENCE, async {
                while !marker.exists() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the command ran");
        }
    };

    ready("v2");
    process_ready(&f, worker).await;
    wait_for_check("started-v2").await;

    let v3 = ready("v3");
    process_ready(&f, worker).await;
    assert!(
        !cwd.join("started-v3").exists(),
        "only one command round may run"
    );
    std::fs::write(cwd.join("release-v2"), "").unwrap();
    wait_for_check("started-v3").await;

    let entry = store.ticket(ticket_id).unwrap().unwrap();
    assert_eq!(entry.stage, TicketStage::Review);
    assert!(!entry.acceptance[0].met);
    assert!(entry.acceptance[0].output.is_none());
    assert!(store.delivery_report(ticket_id).unwrap().is_none());

    std::fs::write(cwd.join("release-v3"), "").unwrap();
    let view = wait_checks_settled(&f, &requirement, 0).await;
    assert_eq!(view["tickets"][0]["stage"], "delivered");
    assert_eq!(view["tickets"][0]["delivery_report"]["id"], v3);
    assert_eq!(
        view["tickets"][0]["acceptance"][0]["output"],
        "current-result"
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn large_dependency_handoffs_fit_launch_and_restart_and_legacy_reports_are_missing() {
    let (f, brain, token, _, spare) = stall_fixture().await;
    assert_eq!(
        call(
            f.app(),
            "PUT",
            "/api/preferences",
            json!({"auto_deliver_low_risk": false})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (requirement, ids) = approved(
        &f,
        &token,
        json!([
            ticket(&f, "A", &[], "conclusion"),
            ticket(&f, "B", &[], "conclusion"),
            ticket(&f, "LEGACY", &[], "conclusion"),
            ticket(&f, "DOWNSTREAM", &["A", "B", "LEGACY"], "conclusion"),
        ]),
    )
    .await;

    // A migrated delivery has no pinned ID, even if its ledger contains a ready
    // report and a later edit to the acceptance conditions changed updated_at.
    let store = &f.state.store;
    let workspace = store.get_session(brain).unwrap().unwrap().workspace_id;
    let legacy_worker = store
        .create_session(workspace, ProviderKind::Codex, "Legacy worker")
        .unwrap();
    store
        .add_report(
            legacy_worker.id,
            NewReport {
                state: ReportState::Ready,
                summary: "Unaccepted historical follow-up",
                detail: None,
                question: None,
            },
        )
        .unwrap();
    let legacy_id = ids["LEGACY"].parse().unwrap();
    let mut legacy = store.ticket(legacy_id).unwrap().unwrap();
    legacy.session_id = Some(legacy_worker.id);
    legacy.stage = TicketStage::Delivered;
    store.update_ticket(&legacy).unwrap();
    let (code, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{legacy_id}/acceptance/0"),
        json!({ "met": true }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert!(view["tickets"][2]["delivery_report"].is_null());

    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    for (index, (key, character)) in [("A", "甲"), ("B", "乙")].iter().enumerate() {
        let worker = view["tickets"][index]["session_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        wait_event(&f, worker, "turn", Some("completed")).await;
        let result = agent_call(
            &f,
            &token_of(&f, worker),
            "tendly_report",
            json!({ "state": "ready", "summary": format!("Accepted output {key}"),
                    "detail": format!("\0{}", character.repeat(19_999)) }),
        )
        .await;
        assert_eq!(result["isError"], false, "{result}");
        let review = view_of(&f, &requirement).await;
        let (code, view) = call(
            f.app(),
            "POST",
            &format!("/api/orchestrator/tickets/{}/accept", ids[*key]),
            json!({ "report_id": review["tickets"][index]["delivery_report"]["id"] }),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{view}");
    }

    crate::scheduler::pass(&f.state).await;
    let mut view = view_of(&f, &requirement).await;
    for restarting in [false, true] {
        if restarting {
            let (code, restarted) = call(
                f.app(),
                "POST",
                &format!("/api/orchestrator/tickets/{}/restart", ids["DOWNSTREAM"]),
                json!({ "endpoint_id": spare["id"] }),
            )
            .await;
            assert_eq!(code, StatusCode::OK, "{restarted}");
            view = restarted;
        }
        let worker = view["tickets"][3]["session_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let events = wait_event(&f, worker, "message", None).await;
        let prompt = events
            .iter()
            .find(|event| event["role"] == "user")
            .and_then(|event| event["text"].as_str())
            .expect("the downstream worker receives its first message");
        assert!(prompt.len() <= crate::conversations::MAX_MESSAGE_BYTES);
        assert!(prompt.contains("Ticket DOWNSTREAM") && prompt.contains("\nDo it\n"));
        assert!(prompt.contains("This ticket has no authorized push targets."));
        assert_eq!(
            prompt.contains("Begin with git status, git log and git diff"),
            restarting
        );
        assert!(prompt.contains("Accepted output A") && prompt.contains("Accepted output B"));
        assert!(prompt.contains(&format!("(ticket {legacy_id})\n  Delivery report missing")));
        assert!(!prompt.contains("Unaccepted historical follow-up"));
        assert_eq!(
            prompt.matches("bytes omitted. Ask the coordinator").count(),
            2
        );
        let a = prompt.matches('甲').count();
        let b = prompt.matches('乙').count();
        assert!(
            a > 4_000 && a.abs_diff(b) <= 1,
            "unequal previews: {a}, {b}"
        );
        wait_event(&f, worker, "turn", Some("completed")).await;
    }
    f.state.chats.shutdown().await;
}

/// Prints what the acceptance command's `CARGO_TARGET_DIR` is.
#[cfg(unix)]
const PRINT_TARGET: &str = "printenv CARGO_TARGET_DIR || echo target-unset";

/// The output of the first ticket's command condition, once it has run. The
/// cross-review a code ticket also gets is left running.
#[cfg(unix)]
async fn command_output(f: &Fixture, requirement: &str) -> String {
    tokio::time::timeout(PATIENCE, async {
        loop {
            let view = view_of(f, requirement).await;
            let condition = &view["tickets"][0]["acceptance"][0];
            if condition["status"] == "passed" {
                return condition["output"].as_str().unwrap_or_default().to_owned();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the command check ran")
}

#[cfg(unix)]
#[tokio::test]
async fn check_target_of_acceptance_commands_is_the_isolated_checkouts_own() {
    use super::conversation_tests::wait_event;
    let (f, brain, token, _, _) = stall_fixture().await;
    let planned = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "plan",
                "title": "Build where the worker builds",
                "tickets": [{
                    "key": "A",
                    "title": "Build",
                    "task": "Build it",
                    "provider": "codex",
                    "endpoint_id": f.endpoint("codex"),
                    "deliverable": "code",
                    "acceptance": [{ "label": "Target", "kind": "command", "run": PRINT_TARGET }],
                }],
            }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let ticket: Uuid = planned["tickets"][0]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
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
    let session = f.state.store.get_session(worker).unwrap().unwrap();
    assert!(session.checkout_base.is_some());
    let target = PathBuf::from(session.checkout_path.unwrap()).join("target");
    let reported = agent_call(
        &f,
        &token_of(&f, worker),
        "tendly_report",
        json!({ "state": "ready", "summary": "Built" }),
    )
    .await;
    assert_eq!(reported["isError"], false, "{reported}");
    assert_eq!(
        command_output(&f, &requirement).await,
        target.to_string_lossy()
    );

    // What the session says about the variable wins, set or unset.
    // It can only be edited while the session is stopped.
    let (code, stopped) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{worker}/stop"),
        json!({}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{stopped}");
    for (value, expected) in [
        (
            json!({"kind":"literal","value":"custom-target"}),
            "custom-target",
        ),
        (json!({"kind":"unset"}), "target-unset"),
    ] {
        let (code, saved) = call(
            f.app(),
            "PATCH",
            &format!("/api/sessions/{worker}/environment"),
            json!({"environment":{"CARGO_TARGET_DIR":value}}),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{saved}");
        let (code, checked) = call(
            f.app(),
            "POST",
            &format!("/api/orchestrator/tickets/{ticket}/recheck"),
            Value::Null,
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{checked}");
        let output = command_output(&f, &requirement).await;
        assert!(output.starts_with(expected), "{output}");
    }

    // Outside an isolated checkout nothing changes: no session, or one that
    // works in the workspace directory.
    let mut record = f.state.store.ticket(ticket).unwrap().unwrap();
    for session in [None, Some(brain)] {
        record.session_id = session;
        let context = crate::orchestrator::ticket_check_context(&f.state, &record)
            .await
            .unwrap();
        assert!(!context.env.contains_key("CARGO_TARGET_DIR"));
        assert!(
            !context
                .env_remove
                .iter()
                .any(|key| key == "CARGO_TARGET_DIR")
        );
    }
}

/// A Tendly that an acceptance command starts must not open this one's state.
/// What the command prints tells only where the tests run with the variable set.
#[cfg(unix)]
#[tokio::test]
async fn acceptance_commands_are_not_given_this_servers_state_directory() {
    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, ids) = approved(
        &f,
        &token,
        json!([{
            "key": "A",
            "title": "Look",
            "task": "Look",
            "provider": "codex",
            "endpoint_id": f.endpoint("codex"),
            "acceptance": [{
                "label": "State",
                "kind": "command",
                "run": "printenv TENDLY_STATE_DIR || echo state-unset",
            }],
        }]),
    )
    .await;
    let ticket: Uuid = ids["A"].parse().unwrap();
    let mut record = f.state.store.ticket(ticket).unwrap().unwrap();
    for session in [None, Some(brain)] {
        record.session_id = session;
        let context = crate::orchestrator::ticket_check_context(&f.state, &record)
            .await
            .unwrap();
        assert!(!context.env.contains_key("TENDLY_STATE_DIR"));
        assert!(
            context
                .env_remove
                .iter()
                .any(|key| key == "TENDLY_STATE_DIR")
        );
    }

    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    super::conversation_tests::wait_event(&f, worker, "turn", Some("completed")).await;
    let reported = agent_call(
        &f,
        &token_of(&f, worker),
        "tendly_report",
        json!({ "state": "ready", "summary": "Looked" }),
    )
    .await;
    assert_eq!(reported["isError"], false, "{reported}");
    assert_eq!(command_output(&f, &requirement).await, "state-unset");
}

/// A local origin with an existing test branch that is one commit ahead of main.
fn ticket_origin(f: &Fixture) -> PathBuf {
    let repo = f.path.join("repo");
    let origin = f.path.join("origin.git");
    git(&f.path, &["init", "--bare", origin.to_str().unwrap()]);
    git(&origin, &["config", "user.name", "Tendly test"]);
    git(&origin, &["config", "user.email", "test@tendly.invalid"]);
    git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&repo, &["switch", "-c", "test"]);
    git(&repo, &["commit", "--allow-empty", "-m", "test baseline"]);
    git(&repo, &["push", "origin", "test", "main:other"]);
    git(&repo, &["switch", "main"]);
    git(&repo, &["update-ref", "-d", "refs/remotes/origin/test"]);
    origin
}

fn revision(repo: &std::path::Path, name: &str) -> String {
    let output = Command::new("git")
        .args(["rev-parse", "--verify", name])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn run_git_ok(repo: &std::path::Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap()
        .status
        .success()
}

fn rejected_push(repo: &std::path::Path, args: &[&str], reason: &str) {
    let output = Command::new("git")
        .arg("push")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && error.contains(reason),
        "{error}"
    );
}

/// A full commit ID names the same commit for ever, so one the repository has
/// needs no remote. Anything that can move, or is not here, still does.
#[tokio::test]
async fn an_isolated_ticket_starts_offline_only_from_a_commit_it_has() {
    let (f, _, token, _, _) = stall_fixture().await;
    let repo = f.path.join("repo");
    let origin = ticket_origin(&f);
    let commit = revision(&repo, "test");
    git(&repo, &["tag", "-a", "v1", "-m", "v1", &commit]);
    let tag_object = revision(&repo, "v1");
    git(&repo, &["fetch", "origin"]);
    std::fs::rename(&origin, f.path.join("unreachable.git")).unwrap();

    let refused = [
        "test".to_owned(),
        "origin/test".to_owned(),
        "v1".to_owned(),
        commit[..12].to_owned(),
        tag_object,
        "1".repeat(40),
        "1".repeat(64),
    ];
    let mut tickets = vec![ticket(&f, "commit", &[], "code")];
    tickets[0]["base"] = json!(commit.to_uppercase());
    for (index, base) in refused.iter().enumerate() {
        let mut entry = ticket(&f, &format!("refused-{index}"), &[], "code");
        entry["base"] = json!(base);
        tickets.push(entry);
    }
    let (requirement, _) = approved(&f, &token, json!(tickets)).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let started = &view["tickets"][0];
    let worktree = started["checkout_path"].as_str();
    let worktree = PathBuf::from(worktree.unwrap_or_else(|| panic!("{started}")));
    assert_eq!(revision(&worktree, "HEAD"), commit);
    for (index, base) in refused.iter().enumerate() {
        let held = &view["tickets"][index + 1];
        assert_eq!(held["stage"], "queued", "{base}");
        assert!(
            held["blocked"]
                .as_str()
                .is_some_and(|reason| reason.contains("Could not fetch ticket base")),
            "{base}: {held}"
        );
    }
    f.state.chats.shutdown().await;
}

/// A tag can be moved on the remote, and a fetch leaves the one here where it
/// was. The ticket starts from where the remote's points now, and the
/// repository's own tag is not touched.
#[tokio::test]
async fn an_isolated_ticket_starts_from_where_the_remote_points_a_tag_now() {
    let (f, _, token, _, _) = stall_fixture().await;
    let repo = f.path.join("repo");
    let origin = ticket_origin(&f);
    let old = revision(&repo, "main");
    let new = revision(&repo, "test");
    for tag in ["latest", "nested/latest", "both", "mine"] {
        git(&repo, &["tag", tag, &old]);
    }
    git(&repo, &["tag", "-a", "signed", "-m", "signed", &old]);
    git(&repo, &["branch", "both", &old]);
    let kept = revision(&repo, "signed");
    for tag in ["latest", "nested/latest", "both"] {
        git(&origin, &["tag", tag, &new]);
    }
    // Work no branch has, so no fetch of the branches brings its tag along.
    git(&origin, &["tag", "-a", "signed", "-m", "moved", &new]);
    let aside = Command::new("git")
        .args([
            "-c",
            "user.name=Tendly",
            "-c",
            "user.email=tendly@example.invalid",
        ])
        .args([
            "commit-tree",
            "-p",
            &new,
            "-m",
            "aside",
            "refs/heads/test^{tree}",
        ])
        .current_dir(&origin)
        .output()
        .unwrap();
    assert!(aside.status.success(), "{aside:?}");
    let aside = String::from_utf8(aside.stdout).unwrap().trim().to_owned();
    git(&origin, &["tag", "elsewhere", &aside]);
    let tags = |repo: &std::path::Path| {
        let output = Command::new("git")
            .args(["for-each-ref", "refs/tags", "refs/tendly"])
            .current_dir(repo)
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let before = tags(&repo);

    let wanted = [
        ("latest", &new),
        ("refs/tags/latest", &new),
        ("nested/latest", &new),
        ("signed", &new),
        // Git reads a name both have as the tag.
        ("both", &new),
        ("refs/heads/both", &old),
        ("elsewhere", &aside),
        // The remote has no such tag.
        ("mine", &old),
    ];
    let tickets: Vec<Value> = wanted
        .iter()
        .enumerate()
        .map(|(index, (base, _))| {
            let mut entry = ticket(&f, &format!("tag-{index}"), &[], "code");
            entry["base"] = json!(base);
            entry
        })
        .collect();
    let (requirement, _) = approved(&f, &token, json!(tickets)).await;
    let view = view_of(&f, &requirement).await;
    for (index, (base, commit)) in wanted.iter().enumerate() {
        let id = view["tickets"][index]["id"].as_str().unwrap();
        let ticket = f.state.store.ticket(id.parse().unwrap()).unwrap().unwrap();
        let made = crate::ticket_git::prepare(&f.state, &ticket)
            .await
            .unwrap_or_else(|error| panic!("{base}: {}", error.message))
            .unwrap();
        let (recorded, start) = made.base.unwrap();
        assert_eq!(&start, *commit, "{base}");
        if *base != "refs/heads/both" {
            // What is reviewed is told from the recorded base.
            assert_eq!(
                revision(&repo, &format!("{recorded}^{{commit}}")),
                **commit,
                "{base}"
            );
        }
    }
    // Once its commit is here, Git's own fetch brings a new tag along.
    let after: String = tags(&repo)
        .split_inclusive('\n')
        .filter(|line| !line.ends_with("/elsewhere\n"))
        .collect();
    assert_eq!(after, before, "the repository's tags are as they were");
    assert_eq!(revision(&repo, "signed"), kept);

    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let started = &view["tickets"][0];
    let worktree = started["checkout_path"].as_str();
    let worktree = PathBuf::from(worktree.unwrap_or_else(|| panic!("{started}")));
    assert_eq!(revision(&worktree, "HEAD"), new);
    f.state.chats.shutdown().await;
}

/// Git can be set to delete the tags a remote does not have, and then also
/// refuses one that moved there. Starting a ticket is no request for either.
async fn a_ticket_starts_and_leaves_the_tags_here(setting: &str) {
    let (f, _, _, _, _) = stall_fixture().await;
    let repo = f.path.join("repo");
    let origin = ticket_origin(&f);
    // Every remote is fetched, not only the one that has the tag.
    git(&repo, &["remote", "add", "other", origin.to_str().unwrap()]);
    let old = revision(&repo, "main");
    let new = revision(&repo, "test");
    for tag in ["local-only", "moved"] {
        git(&repo, &["tag", tag, &old]);
    }
    git(&origin, &["tag", "moved", &new]);
    git(&repo, &["config", setting, "true"]);
    for (base, commit) in [("local-only", &old), ("moved", &new)] {
        let start = crate::ticket_git::fetch_base(&repo, base)
            .await
            .unwrap_or_else(|error| panic!("{setting}, {base}: {}", error.message));
        assert_eq!(&start, commit, "{setting}, {base}");
        for tag in ["local-only", "moved"] {
            assert_eq!(revision(&repo, tag), old, "{setting}, {base}: {tag}");
        }
    }
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn an_isolated_ticket_leaves_local_tags_where_every_fetch_prunes_them() {
    a_ticket_starts_and_leaves_the_tags_here("fetch.pruneTags").await;
}

#[tokio::test]
async fn an_isolated_ticket_leaves_local_tags_where_a_remote_prunes_them() {
    a_ticket_starts_and_leaves_the_tags_here("remote.origin.pruneTags").await;
    a_ticket_starts_and_leaves_the_tags_here("remote.other.pruneTags").await;
}

#[tokio::test]
async fn isolated_ticket_fetches_its_base_and_allows_only_authorized_fast_forward_pushes() {
    let (f, _, token, _, _) = stall_fixture().await;
    let repo = f.path.join("repo");
    let origin = ticket_origin(&f);
    let base = revision(&origin, "refs/heads/test");
    let other = revision(&origin, "refs/heads/other");

    std::fs::write(repo.join("fix.txt"), "a fix for test").unwrap();
    git(&repo, &["add", "fix.txt"]);
    git(&repo, &["commit", "-m", "fix on main"]);
    let fix = revision(&repo, "HEAD");

    let mut pick = ticket(&f, "pick", &[], "code");
    pick["base"] = json!("origin/test");
    pick["push_to"] = json!(["test"]);
    let mut missing = ticket(&f, "missing", &[], "code");
    missing["base"] = json!("origin/does-not-exist");
    let (requirement, _) = approved(&f, &token, json!([missing, pick])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let missing = &view["tickets"][0];
    assert_eq!(missing["stage"], "queued");
    assert_eq!(missing["session_id"], Value::Null);
    assert!(
        missing["blocked"].as_str().is_some_and(|reason| {
            reason.contains("origin/does-not-exist") && reason.contains("after fetch")
        }),
        "{view}"
    );
    let pick = &view["tickets"][1];
    assert_eq!(pick["base"], "origin/test");
    assert_eq!(pick["push_to"], json!(["test"]));
    let worktree = PathBuf::from(pick["checkout_path"].as_str().unwrap());
    assert_eq!(revision(&worktree, "HEAD"), base);
    assert_eq!(revision(&repo, "HEAD"), fix);
    git(&worktree, &["cherry-pick", &fix]);
    let picked = revision(&worktree, "HEAD");
    assert_eq!(revision(&worktree, "HEAD^"), base);

    // A push with any unauthorized update is rejected as a whole.
    rejected_push(
        &worktree,
        &["origin", "HEAD:test", "HEAD:other"],
        "unauthorized branch",
    );
    assert_eq!(revision(&origin, "refs/heads/test"), base);
    git(&worktree, &["push", "origin", "HEAD:test"]);
    assert_eq!(revision(&origin, "refs/heads/test"), picked);
    rejected_push(
        &worktree,
        &["--force", "origin", "HEAD^:test"],
        "only fast-forward",
    );
    rejected_push(&worktree, &["origin", ":test"], "deletion is forbidden");
    assert_eq!(revision(&origin, "refs/heads/test"), picked);
    assert_eq!(revision(&origin, "refs/heads/other"), other);

    // The policy belongs to the ticket worktree. The main checkout's hook path
    // still lets its owner push an unrelated branch.
    git(&repo, &["push", "origin", "HEAD:other"]);
    assert_eq!(revision(&origin, "refs/heads/other"), fix);
}

#[tokio::test]
async fn isolated_ticket_may_create_only_the_authorized_new_tag() {
    let (f, _, token, _, _) = stall_fixture().await;
    let repo = f.path.join("repo");
    let origin = ticket_origin(&f);
    let base = revision(&origin, "refs/heads/test");
    // The remote already has v0.0.9; the main checkout may push anything.
    git(&repo, &["tag", "v0.0.9"]);
    git(&repo, &["push", "origin", "v0.0.9"]);
    let taken = revision(&origin, "refs/tags/v0.0.9");

    let mut release = ticket(&f, "release", &[], "code");
    release["base"] = json!("origin/test");
    release["push_to"] = json!(["test", "refs/tags/v0.1.0", "refs/tags/v0.0.9"]);
    let (requirement, _) = approved(&f, &token, json!([release])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let release = &view["tickets"][0];
    assert_eq!(
        release["push_to"],
        json!(["test", "refs/tags/v0.1.0", "refs/tags/v0.0.9"])
    );
    // A tag push publishes, so the ticket is never below R3.
    assert_eq!(release["risk"]["tier"], "R3", "{release}");
    let worktree = PathBuf::from(release["checkout_path"].as_str().unwrap());
    git(
        &worktree,
        &["commit", "--allow-empty", "-m", "release commit"],
    );
    let head = revision(&worktree, "HEAD");

    // An unauthorized tag is refused, with advice on what to do.
    git(&worktree, &["tag", "v0.1.1"]);
    rejected_push(
        &worktree,
        &["origin", "v0.1.1"],
        "unauthorized tag refs/tags/v0.1.1",
    );
    rejected_push(&worktree, &["origin", "v0.1.1"], "push protection");
    rejected_push(&worktree, &["origin", "v0.1.1"], "main repository");
    rejected_push(&worktree, &["origin", "v0.1.1"], "refs/tags/<name>");
    // A tag is refused as a whole with the authorized one next to it.
    git(&worktree, &["tag", "v0.1.0"]);
    rejected_push(
        &worktree,
        &["origin", "v0.1.0", "v0.1.1"],
        "unauthorized tag",
    );
    rejected_push(&worktree, &["origin", "--tags"], "unauthorized tag");
    assert!(
        !run_git_ok(&origin, &["rev-parse", "--verify", "refs/tags/v0.1.0"]),
        "nothing was created"
    );

    // The authorized new tag can be created, once.
    git(&worktree, &["push", "origin", "v0.1.0"]);
    assert_eq!(revision(&origin, "refs/tags/v0.1.0"), head);
    // The remote's tag cannot be moved, by plain or forced push, or deleted.
    git(&worktree, &["tag", "-f", "v0.1.0", "HEAD^"]);
    rejected_push(&worktree, &["origin", "v0.1.0"], "already exists");
    rejected_push(
        &worktree,
        &["--force", "origin", "v0.1.0"],
        "already exists",
    );
    rejected_push(&worktree, &["origin", "+v0.1.0"], "already exists");
    rejected_push(
        &worktree,
        &["origin", ":refs/tags/v0.1.0"],
        "tag deletion is forbidden",
    );
    assert_eq!(revision(&origin, "refs/tags/v0.1.0"), head);
    // Authorizing a name does not let the worker take over a tag the remote has.
    git(&worktree, &["tag", "-f", "v0.0.9", "HEAD"]);
    rejected_push(&worktree, &["origin", "v0.0.9"], "already exists");
    rejected_push(
        &worktree,
        &["--force", "origin", "v0.0.9"],
        "already exists",
    );
    rejected_push(
        &worktree,
        &["origin", ":refs/tags/v0.0.9"],
        "tag deletion is forbidden",
    );
    assert_eq!(revision(&origin, "refs/tags/v0.0.9"), taken);
    // A tag name cannot be used as a branch, nor a branch name as a tag.
    rejected_push(
        &worktree,
        &["origin", "HEAD:refs/heads/v0.1.0"],
        "unauthorized branch",
    );
    rejected_push(
        &worktree,
        &["origin", "HEAD:refs/tags/test"],
        "unauthorized tag",
    );

    // Branch fast-forwards behave as before.
    git(&worktree, &["push", "origin", "HEAD:test"]);
    assert_eq!(revision(&origin, "refs/heads/test"), head);
    assert_ne!(base, head);
    rejected_push(
        &worktree,
        &["--force", "origin", "HEAD^:test"],
        "only fast-forward",
    );
    rejected_push(
        &worktree,
        &["origin", ":test"],
        "branch deletion is forbidden",
    );
    assert_eq!(revision(&origin, "refs/heads/test"), head);
}

#[tokio::test]
async fn ticket_without_push_targets_names_the_way_out() {
    let (f, _, token, _, _) = stall_fixture().await;
    ticket_origin(&f);
    let mut plain = ticket(&f, "plain", &[], "code");
    plain["base"] = json!("origin/test");
    let (requirement, _) = approved(&f, &token, json!([plain])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worktree = PathBuf::from(view["tickets"][0]["checkout_path"].as_str().unwrap());
    git(&worktree, &["tag", "v9.9.9"]);
    rejected_push(&worktree, &["origin", "v9.9.9"], "no push targets");
    rejected_push(&worktree, &["origin", "v9.9.9"], "push protection");
    rejected_push(&worktree, &["origin", "v9.9.9"], "main repository");
}

#[tokio::test]
async fn push_to_tags_must_name_one_exact_tag() {
    let (f, _, token, _, _) = stall_fixture().await;
    let (requirement, _) =
        approved(&f, &token, json!([ticket(&f, "first", &[], "conclusion")])).await;
    for bad in [
        "refs/tags/",
        "refs/tags/v*",
        "refs/tags/v0.?",
        "refs/tags/v[0-9]",
        "refs/tags/-v1",
        "refs/tags/has space",
        "refs/tags/bad..name",
        "refs/heads/test",
        "refs/remotes/origin/x",
    ] {
        let mut input = ticket(&f, "second", &["first"], "code");
        input["push_to"] = json!([bad]);
        let added = agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({ "action": "add", "requirement_id": requirement, "ticket": input }),
        )
        .await;
        assert_eq!(added["isError"], true, "{bad}: {added}");
    }
    let mut input = ticket(&f, "second", &["first"], "code");
    input["push_to"] = json!(["refs/tags/v0.1.153"]);
    let added = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "add", "requirement_id": requirement, "ticket": input }),
    )
    .await;
    assert_eq!(added["isError"], false, "{added}");
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][1]["push_to"], json!(["refs/tags/v0.1.153"]));
}

#[tokio::test]
async fn a_release_ticket_can_be_added_and_planned() {
    let (f, _, token, _, _) = stall_fixture().await;
    let (requirement, _) =
        approved(&f, &token, json!([ticket(&f, "first", &[], "conclusion")])).await;
    let release = |key: &str, depends_on: &[&str]| {
        let mut input = ticket(&f, key, depends_on, "release");
        input["isolated"] = json!(true);
        input["base"] = json!("feature");
        input["push_to"] = json!(["feature"]);
        input["risk"] = json!("R3");
        input["scope"] = json!(["src/"]);
        input
    };
    // A scope alone is no trouble; a release is one with or without it.
    let mut scoped = ticket(&f, "scoped", &[], "external");
    scoped["scope"] = json!(["src/"]);
    for input in [
        scoped,
        ticket(&f, "bare", &[], "release"),
        release("full", &["first"]),
    ] {
        let added = agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({ "action": "add", "requirement_id": requirement, "ticket": input }),
        )
        .await;
        assert_eq!(added["isError"], false, "{}: {added}", input["key"]);
    }
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][3]["deliverable"], "release");
    assert_eq!(view["tickets"][3]["scope"], json!(["src/"]));

    let (planned, _) = approved(&f, &token, json!([release("A", &[])])).await;
    let view = view_of(&f, &planned).await;
    assert_eq!(view["tickets"][0]["deliverable"], "release");
}

#[tokio::test]
async fn a_ticket_the_database_refuses_says_which_rule_refused_it() {
    let mut f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let database = f.path.join("narrow.sqlite");
    f.state.store = Arc::new(Store::open(&database).unwrap());
    let (_, token) = brain_with_token(&f).await;
    let (requirement, _) = approved(&f, &token, json!([ticket(&f, "A", &[], "code")])).await;
    // A table that lags behind the deliverables the server knows.
    let conn = rusqlite::Connection::open(&database).unwrap();
    let schema: i64 = conn
        .query_row("PRAGMA schema_version", [], |row| row.get(0))
        .unwrap();
    conn.execute_batch(&format!(
        "PRAGMA writable_schema=ON;
         UPDATE sqlite_schema SET sql=replace(sql, ', ''external''', '')
         WHERE type='table' AND name='tickets';
         PRAGMA schema_version={};
         PRAGMA writable_schema=OFF;",
        schema + 1
    ))
    .unwrap();
    drop(conn);
    let added = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "add", "requirement_id": requirement,
                "ticket": ticket(&f, "B", &[], "external") }),
    )
    .await;
    assert_eq!(added["isError"], true, "{added}");
    let said = added.to_string();
    assert!(
        said.contains("The database refused this change: CHECK constraint failed: deliverable"),
        "{said}"
    );
    assert!(!said.contains("see server logs"), "{said}");
}

#[tokio::test]
async fn tickets_can_add_and_update_branch_options_before_start() {
    let (f, _, token, _, _) = stall_fixture().await;
    let (requirement, _) =
        approved(&f, &token, json!([ticket(&f, "first", &[], "conclusion")])).await;
    let mut input = ticket(&f, "second", &["first"], "code");
    input["base"] = json!("feature");
    input["push_to"] = json!(["feature"]);
    let added = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "add", "requirement_id": requirement, "ticket": input }),
    )
    .await;
    assert_eq!(added["isError"], false, "{added}");
    let added = view_of(&f, &requirement).await;
    let added = &added["tickets"][1];
    assert_eq!(added["base"], "feature");
    assert_eq!(added["push_to"], json!(["feature"]));
    let changed = agent_call(
        &f, &token, "tendly_ticket",
        json!({ "action": "update", "ticket_id": added["id"], "changes": { "base": "", "push_to": [] } }),
    ).await;
    assert_eq!(changed["isError"], false, "{changed}");
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][1]["base"], Value::Null);
    assert_eq!(view["tickets"][1]["push_to"], json!([]));
}

/// The requirement's view once ticket `index` is held up.
async fn wait_stalled(f: &Fixture, requirement: &str, index: usize) -> Value {
    tokio::time::timeout(PATIENCE, async {
        loop {
            crate::scheduler::pass(&f.state).await;
            let view = view_of(f, requirement).await;
            if !view["tickets"][index]["stall"].is_null() {
                return view;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the ticket is held up")
}

fn brain_told(f: &Fixture, brain: Uuid, words: &str) -> bool {
    f.state
        .store
        .conversation(brain)
        .unwrap()
        .events
        .iter()
        .any(|e| e["role"] == "user" && e["text"].as_str().is_some_and(|t| t.contains(words)))
}

async fn wait_told(f: &Fixture, brain: Uuid, words: &str) {
    tokio::time::timeout(PATIENCE, async {
        while !brain_told(f, brain, words) {
            crate::scheduler::pass(&f.state).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the brain is told {words:?}"));
}

pub(super) async fn wait_for_worker_idle(f: &Fixture, worker: Uuid) {
    // The terminal event is persisted before the runtime becomes idle.
    tokio::time::timeout(PATIENCE, async {
        while crate::agent_sessions::activity(&f.state, worker) != "idle" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("worker {worker} becomes idle"));
}

pub(super) async fn wait_for_message_delivery(f: &Fixture, message: Uuid) {
    let reference = tendly_domain::Ref::uuid(tendly_domain::RefKind::Message, message);
    tokio::time::timeout(PATIENCE, async {
        loop {
            let status = f.state.store.message_status(&reference).unwrap().unwrap();
            match status["delivery"].as_str() {
                Some("delivered") => return,
                Some("queued" | "parked") => {}
                _ => panic!("message {message} could not be delivered: {status}"),
            }
            crate::conversations::drain_agent_queue(&f.state).await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("message {message} is delivered"));
}

pub(super) async fn set_brain_window(f: &Fixture, ms: u64) {
    let (code, result) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "brain_window_ms": ms }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{result}");
}

async fn inbox_fixture() -> (Fixture, Uuid, Vec<String>) {
    use super::conversation_tests::wait_event;
    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, _) = approved(
        &f,
        &token,
        json!([
            ticket(&f, "A", &[], "conclusion"),
            ticket(&f, "B", &[], "conclusion")
        ]),
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let mut tokens = Vec::new();
    for ticket in view["tickets"].as_array().unwrap() {
        let worker = ticket["session_id"].as_str().unwrap().parse().unwrap();
        wait_event(&f, worker, "turn", Some("completed")).await;
        tokens.push(token_of(&f, worker));
    }
    (f, brain, tokens)
}

pub(super) async fn inbox_report(f: &Fixture, token: &str, state: &str, summary: &str) {
    let report = agent_call(
        f,
        token,
        "tendly_report",
        json!({ "state": state, "summary": summary }),
    )
    .await;
    assert_eq!(report["isError"], false, "{report}");
}

pub(super) fn inbox_messages(f: &Fixture, brain: Uuid) -> Vec<String> {
    f.state
        .store
        .conversation(brain)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| event["role"] == "user")
        .filter_map(|event| event["text"].as_str().map(str::to_owned))
        .filter(|text| text.starts_with("Tendly:"))
        .collect()
}

#[tokio::test]
async fn progress_stays_in_the_ledger_until_ready_and_only_the_latest_line_is_attached() {
    let (f, brain, workers) = inbox_fixture().await;
    set_brain_window(&f, 0).await;
    inbox_report(&f, &workers[0], "progress", "Old progress").await;
    inbox_report(&f, &workers[0], "progress", "Latest progress\nsecond line").await;
    inbox_report(&f, &workers[1], "progress", "Other ticket progress").await;
    crate::scheduler::pass(&f.state).await;
    assert!(inbox_messages(&f, brain).is_empty());
    assert_eq!(f.state.store.pending_reports(brain, 10).unwrap().len(), 3);

    inbox_report(&f, &workers[0], "ready", "Ready for review").await;
    crate::scheduler::pass(&f.state).await;
    let messages = inbox_messages(&f, brain);
    assert_eq!(messages.len(), 1, "{messages:?}");
    let message = &messages[0];
    assert!(message.contains("Ready for review"), "{message}");
    assert!(message.contains("Latest progress second line"), "{message}");
    assert!(message.contains("Other ticket progress"), "{message}");
    assert!(!message.contains("Old progress"), "{message}");

    inbox_report(&f, &workers[1], "waiting", "Waiting for external work").await;
    inbox_report(&f, &workers[1], "no_action", "Nothing else to do").await;
    let question = agent_call(
        &f,
        &workers[1],
        "tendly_report",
        json!({ "state": "waiting", "summary": "Needs input", "question": "Which branch should I use?" }),
    )
    .await;
    assert_eq!(question["isError"], false, "{question}");
    wait_told(&f, brain, "Which branch should I use?").await;
    let messages = inbox_messages(&f, brain);
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(!messages[1].contains("Recent progress"));
    assert!(!messages[1].contains("Waiting for external work"));
    assert!(!messages[1].contains("Nothing else to do"));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn events_queued_during_a_brain_turn_send_together_at_turn_end() {
    use super::conversation_tests::wait_event;
    let (f, brain, workers) = inbox_fixture().await;
    set_brain_window(&f, 60_000).await;
    crate::conversations::say(&f.state, brain, "APPROVAL".into())
        .await
        .unwrap();
    wait_event(&f, brain, "approval", None).await;
    inbox_report(&f, &workers[0], "ready", "First decision").await;
    crate::scheduler::pass(&f.state).await;
    inbox_report(&f, &workers[1], "blocked", "Second decision").await;
    crate::scheduler::pass(&f.state).await;
    assert!(inbox_messages(&f, brain).is_empty());

    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/conversation/approval"),
        json!({ "request_id": "fixture-approval", "decision": "accept" }),
    )
    .await;
    assert!(code.is_success());
    wait_event(&f, brain, "turn", Some("completed")).await;
    crate::scheduler::pass(&f.state).await;
    let messages = inbox_messages(&f, brain);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("First decision"));
    assert!(messages[0].contains("Second decision"));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_report_from_a_worker_replaced_by_a_restart_still_reaches_the_brain() {
    use super::conversation_tests::wait_event;
    let (f, brain, token, _, second) = stall_fixture().await;
    let (requirement, ids) =
        approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let old: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, old, "turn", Some("completed")).await;
    inbox_report(
        &f,
        &token_of(&f, old),
        "blocked",
        "Stuck before the restart",
    )
    .await;

    // Hold delivery while the worker is replaced, so the blocked report is
    // still waiting when its session stops owning the ticket.
    let archive = format!("/api/sessions/{brain}/archive");
    let (code, _) = call(
        f.app(),
        "PATCH",
        &archive,
        json!({ "archived": true, "ticket_action": "continue" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let (code, restarted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{}/restart", ids["A"]),
        json!({ "endpoint_id": second["id"] }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{restarted}");
    let new: Uuid = restarted["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(new, old);
    wait_event(&f, new, "turn", Some("completed")).await;
    inbox_report(
        &f,
        &token_of(&f, new),
        "ready",
        "Finished after the restart",
    )
    .await;

    let (code, _) = call(f.app(), "PATCH", &archive, json!({ "archived": false })).await;
    assert_eq!(code, StatusCode::OK);
    wait_told(&f, brain, "Stuck before the restart").await;
    let messages = inbox_messages(&f, brain);
    assert_eq!(messages.len(), 1, "{messages:?}");
    for words in [
        "Stuck before the restart",
        "Finished after the restart",
        "From an earlier worker",
    ] {
        assert!(messages[0].contains(words), "{words:?}: {}", messages[0]);
    }
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_failed_worker_launch_reaches_the_brain() {
    let (f, brain, token, _, _) = stall_fixture().await;
    set_brain_window(&f, 0).await;
    let mut planned = ticket(&f, "A", &[], "code");
    planned["base"] = json!("unavailable-branch");
    let (requirement, _) = approved(&f, &token, json!([planned])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "queued");
    assert!(view["tickets"][0]["base_error"].is_string(), "{view}");
    let messages = inbox_messages(&f, brain);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("worker launch failed"));
    assert!(messages[0].contains("unavailable-branch"));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn retrying_a_queued_ticket_lifts_its_wait_and_only_queued_tickets_retry() {
    let (f, _brain, token, _, _) = stall_fixture().await;
    let mut planned = ticket(&f, "A", &[], "code");
    planned["base"] = json!("unavailable-branch");
    let (requirement, ids) = approved(&f, &token, json!([planned])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert!(view["tickets"][0]["base_error"].is_string(), "{view}");

    let url = format!("/api/orchestrator/tickets/{}/retry", ids["A"]);
    for _ in 0..2 {
        let (code, body) = call(f.app(), "POST", &url, json!({})).await;
        assert_eq!(code, StatusCode::OK, "{body}");
        // The reason stays on screen until the next attempt says otherwise.
        assert_eq!(body["tickets"][0]["stage"], "queued", "{body}");
        assert!(body["tickets"][0]["base_error"].is_string(), "{body}");
    }
    // The next pass tries again at once, and fails on the same base.
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert!(view["tickets"][0]["base_error"].is_string(), "{view}");

    // A ticket that is not waiting to start has nothing to retry.
    set_stage(&f, &json!(ids["A"]), TicketStage::Cancelled);
    let (code, body) = call(f.app(), "POST", &url, json!({})).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    let missing = format!("/api/orchestrator/tickets/{}/retry", Uuid::new_v4());
    let (code, _) = call(f.app(), "POST", &missing, json!({})).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn ready_reports_inside_the_idle_window_send_together() {
    use crate::scheduler::pass_with_delivery_clock;
    let (f, brain, workers) = inbox_fixture().await;
    assert_eq!(crate::scheduler::settings(&f.state).brain_window_ms, 5_000);
    set_brain_window(&f, 3_000).await;
    inbox_report(&f, &workers[0], "ready", "First ready").await;
    // Waiting for other tests' scheduler passes can take the whole window.
    let first = f.state.store.brain_inbox(brain).unwrap()[0]
        .report
        .created_at;
    let next = pass_with_delivery_clock(&f.state, || first + chrono::Duration::seconds(1)).await;
    assert_eq!(next, Duration::from_secs(2));
    assert!(inbox_messages(&f, brain).is_empty());
    inbox_report(&f, &workers[1], "ready", "Second ready").await;

    pass_with_delivery_clock(&f.state, || first + chrono::Duration::seconds(3)).await;
    let messages = inbox_messages(&f, brain);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(messages[0].contains("First ready"), "{messages:?}");
    assert!(messages[0].contains("Second ready"), "{messages:?}");
    f.state.chats.shutdown().await;
}

/// A worker that ends its turns without ever calling tendly_report: reminded
/// once (with its last reply), then held up as unreported, the brain woken
/// with that reply, and the person adopts it as the delivery report.
#[tokio::test]
async fn a_worker_that_never_reports_is_reminded_then_held_up_and_its_reply_can_be_adopted() {
    let (f, brain, token, _, _) = stall_fixture().await;
    f.state
        .unreported_escalation
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let mut plan = ticket(&f, "A", &[], "conclusion");
    plan["fallback_endpoints"] = json!([]);
    let (requirement, _) = approved(&f, &token, json!([plan])).await;

    let view = wait_stalled(&f, &requirement, 0).await;
    let a = &view["tickets"][0];
    assert_eq!(a["stage"], "running", "{a}");
    assert_eq!(a["stall"]["kind"], "unreported", "{a}");
    assert!(
        a["stall"]["reason"].as_str().unwrap().contains("未汇报"),
        "{a}"
    );
    assert_eq!(a["last_report"]["state"], "blocked");
    let worker: Uuid = a["session_id"].as_str().unwrap().parse().unwrap();
    // It was reminded once, then its next turn ended silent again.
    let events = f.state.store.conversation(worker).unwrap().events;
    let reminders = events
        .iter()
        .filter(|e| {
            e["role"] == "user"
                && e["text"]
                    .as_str()
                    .is_some_and(|t| t.starts_with(crate::agent_roles::REMINDER))
        })
        .count();
    assert_eq!(reminders, 1, "{events:?}");
    wait_told(&f, brain, "tendly_report").await;
    assert!(brain_told(&f, brain, "adopt_report"));

    // The person adopts its last reply: a ready report, the stall is gone.
    let id = a["id"].as_str().unwrap().to_owned();
    let (status, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{id}/adopt-report"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let a = &view["tickets"][0];
    assert!(a["stall"].is_null(), "{a}");
    assert_eq!(a["last_report"]["state"], "ready", "{a}");
    assert_ne!(a["stage"], "running", "{a}");
    // Nothing left to adopt.
    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{id}/adopt-report"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_worker_out_of_quota_holds_up_its_ticket_and_endpoint_and_a_restart_goes_on_in_its_worktree()
 {
    use super::conversation_tests::wait_event;
    let (f, brain, token, first, second) = stall_fixture().await;
    let first_id: Uuid = first["id"].as_str().unwrap().parse().unwrap();
    let second_id = second["id"].as_str().unwrap().to_owned();
    let mut quota = ticket(&f, "A", &[], "code");
    quota["fallback_endpoints"] = json!([]);
    quota["task"] = json!("SIMULATE_QUOTA then do it");
    ticket_origin(&f);
    quota["base"] = json!("origin/test");
    quota["push_to"] = json!(["test"]);
    let (requirement, ids) = approved(&f, &token, json!([quota])).await;

    // The client answers its turn with Antigravity's quota message: the
    // ticket is held up, with why and when it resets.
    let view = wait_stalled(&f, &requirement, 0).await;
    let a = &view["tickets"][0];
    assert_eq!(a["stage"], "running", "{a}");
    assert_eq!(a["stall"]["kind"], "quota");
    let reason = a["stall"]["reason"].as_str().unwrap().to_owned();
    assert!(
        reason.contains("额度用尽") && reason.contains("3h51m"),
        "{reason}"
    );
    assert!(a["stall"]["resets_at"].is_string());
    assert_eq!(a["last_report"]["state"], "blocked");
    assert_eq!(a["last_report"]["summary"], reason.as_str());
    let old: Uuid = a["session_id"].as_str().unwrap().parse().unwrap();
    assert!(
        !f.state
            .store
            .last_worker_turn(old)
            .unwrap()
            .unwrap()
            .reminded,
        "a worker out of quota is not asked to report"
    );

    // It waits for the person, and the brain is told.
    let (_, brains) = call(f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
    let entry = brains["brains"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["session"]["id"] == brain.to_string())
        .unwrap()
        .clone();
    assert_eq!(entry["waiting"], 1, "{entry}");
    assert_eq!(entry["ticket_notices"][0]["stall"], "quota");
    assert_eq!(
        entry["running"], 0,
        "an endpoint hold leaves no running ticket"
    );
    wait_told(&f, brain, &reason).await;
    assert!(brain_told(&f, brain, "tendly_ticket restart"));

    // The endpoint gets no new ticket until it resets.
    let (_, holds) = call(
        f.app(),
        "GET",
        "/api/orchestrator/endpoint-holds",
        Value::Null,
    )
    .await;
    let held = holds["holds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|hold| hold["endpoint_id"] == first["id"])
        .cloned()
        .expect("the endpoint is held");
    assert_eq!(held["kind"], "quota");
    let added = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "add", "requirement_id": requirement, "ticket": pinned_ticket(&f, "B", "conclusion") }),
    )
    .await;
    assert_eq!(added["isError"], false, "{added}");
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][1]["stage"], "queued", "{view}");
    assert_eq!(
        view["tickets"][1]["held_endpoint"]["endpoint_id"],
        first["id"]
    );
    let listed =
        tool_text(&agent_call(&f, &token, "tendly_ticket", json!({ "action": "list" })).await);
    assert_eq!(
        listed["held_endpoints"]
            .as_array()
            .and_then(|holds| holds.iter().find(|hold| hold["endpoint_id"] == first["id"]))
            .map(|hold| &hold["kind"]),
        Some(&json!("quota")),
        "{listed}"
    );

    // A started ticket cannot be edited, but it can go on elsewhere.
    let refused = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "update", "ticket_id": ids["A"], "changes": { "endpoint_id": second_id } }),
    )
    .await;
    assert_eq!(refused["isError"], true);
    let worktree = f.state.store.get_session(old).unwrap().unwrap();
    // The next worker is not out of quota.
    let a_id: Uuid = ids["A"].parse().unwrap();
    let mut record = f.state.store.ticket(a_id).unwrap().unwrap();
    record.task = "Do it".into();
    f.state.store.update_ticket(&record).unwrap();
    let (code, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{}/restart", ids["A"]),
        json!({ "endpoint_id": second_id }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    let a = &view["tickets"][0];
    let new: Uuid = a["session_id"].as_str().unwrap().parse().unwrap();
    assert_ne!(new, old);
    for (id, expected, link, neighbor) in [
        (ids["A"].clone(), new, "previous_session_id", old),
        (old.to_string(), old, "next_session_id", new),
    ] {
        let result = tool_text(
            &agent_call(
                &f,
                &token,
                "tendly_session",
                json!({ "action": "result", "id": id }),
            )
            .await,
        );
        assert_eq!(result["id"], json!(expected));
        assert_eq!(result["ticket_id"], ids["A"]);
        assert_eq!(result["requirement_id"], json!(requirement));
        assert_eq!(result["current_session_id"], json!(new));
        assert_eq!(result[link], json!(neighbor));
    }
    assert_eq!(a["permission_mode"], "full_trust");
    assert!(
        wait_event(&f, new, "settings", None)
            .await
            .iter()
            .any(|e| e["permission_mode"] == "danger")
    );
    assert_eq!(a["stage"], "running");
    assert_eq!(a["stall"], Value::Null);
    assert_eq!(a["endpoint_id"], second["id"]);
    assert_eq!(a["base"], "origin/test");
    assert_eq!(a["push_to"], json!(["test"]));
    assert_eq!(a["restarts"][0]["from_session_id"], old.to_string());
    assert_eq!(a["restarts"][0]["from_endpoint_id"], first["id"]);
    assert_eq!(a["restarts"][0]["to_endpoint_id"], second["id"]);
    assert_eq!(a["restarts"][0]["by"], "person");
    assert_eq!(a["restarts"][0]["reason"], reason.as_str());
    let session = f.state.store.get_session(new).unwrap().unwrap();
    assert_eq!(
        session.checkout_path, worktree.checkout_path,
        "the same worktree"
    );
    assert_eq!(session.checkout_branch, worktree.checkout_branch);
    assert_eq!(session.checkout_base, worktree.checkout_base);
    assert_eq!(
        session
            .endpoint_profile_id
            .map(|id| id.to_string())
            .as_deref(),
        second["id"].as_str()
    );
    assert_eq!(
        f.state.store.session_role(new).unwrap(),
        Some(tendly_domain::AgentRole::Worker)
    );
    assert!(
        f.state.store.get_session(old).unwrap().is_some(),
        "the old worker is kept"
    );
    let events = wait_event(&f, new, "turn", Some("completed")).await;
    assert!(
        events.iter().any(|e| e["role"] == "user"
            && e["text"]
                .as_str()
                .is_some_and(|t| t.starts_with("Ticket A: Ticket A")
                    && t.contains("take over")
                    && t.contains("git status")
                    && t.contains("Authorized push targets on origin: test"))),
        "the new worker is told to pick up where the last stopped"
    );
    // The brain's sessions include the replaced worker.
    let (_, brains) = call(f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
    let workers = brains["brains"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["session"]["id"] == brain.to_string())
        .unwrap()["worker_session_ids"]
        .clone();
    assert!(
        workers
            .as_array()
            .unwrap()
            .contains(&json!(old.to_string()))
    );
    // A draft or queued ticket is not restarted.
    let (code, _) = call(
        f.app(),
        "POST",
        &format!(
            "/api/orchestrator/tickets/{}/restart",
            view["tickets"][1]["id"].as_str().unwrap()
        ),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT);

    // When the person confirms that the endpoint recovered, it gets tickets again.
    let (code, released) = call(
        f.app(),
        "DELETE",
        &format!("/api/orchestrator/endpoint-holds/{first_id}"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(released["released"], true);
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][1]["stage"], "running", "{view}");
    assert!(crate::stall::held(first_id).is_none());
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_failed_turn_or_a_client_that_exits_holds_up_the_ticket_but_not_the_endpoint() {
    let (f, brain, token, first, _) = stall_fixture().await;
    let first_id: Uuid = first["id"].as_str().unwrap().parse().unwrap();
    let mut failing = ticket(&f, "A", &[], "conclusion");
    failing["task"] = json!("SIMULATE_FAIL");
    let mut exiting = ticket(&f, "B", &[], "conclusion");
    exiting["task"] = json!("SIMULATE_EXIT");
    let (requirement, ids) = approved(&f, &token, json!([failing, exiting])).await;
    let view = wait_stalled(&f, &requirement, 0).await;
    let a = &view["tickets"][0];
    assert_eq!(a["stall"]["kind"], "failed", "{a}");
    assert!(
        a["stall"]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("回合失败") && r.contains("The model crashed")),
        "{a}"
    );
    assert_eq!(a["last_report"]["state"], "blocked");
    let view = wait_stalled(&f, &requirement, 1).await;
    let b = &view["tickets"][1];
    assert_eq!(b["stall"]["kind"], "exited", "{b}");
    assert!(
        crate::stall::held(first_id).is_none(),
        "a failure is not the endpoint's"
    );
    let a_reason = view["tickets"][0]["stall"]["reason"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_told(&f, brain, &a_reason).await;

    // A report from the worker says it is at work again.
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let reported = agent_call(
        &f,
        &token_of(&f, worker),
        "tendly_report",
        json!({ "state": "progress", "summary": "Back at it" }),
    )
    .await;
    assert_eq!(reported["isError"], false, "{reported}");
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stall"], Value::Null);

    // The brain restarts the one whose client exited, on the same endpoint.
    let b_id: Uuid = ids["B"].parse().unwrap();
    let mut record = f.state.store.ticket(b_id).unwrap().unwrap();
    record.task = "Do it".into();
    f.state.store.update_ticket(&record).unwrap();
    let restarted = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "restart", "ticket_id": ids["B"] }),
    )
    .await;
    assert_eq!(restarted["isError"], false, "{restarted}");
    let restarted = tool_text(&restarted);
    assert_ne!(restarted["session_id"], b["session_id"]);
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][1]["restarts"][0]["by"], "brain");
    assert_eq!(view["tickets"][1]["stall"], Value::Null);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn cancelling_stops_the_worker_frees_its_slot_and_keeps_its_worktree() {
    use super::conversation_tests::wait_event;
    let (f, _brain, token, _, _) = stall_fixture().await;
    let (code, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 1 }),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let (requirement, ids) = approved(
        &f,
        &token,
        json!([
            ticket(&f, "A", &[], "code"),
            ticket(&f, "B", &[], "conclusion")
        ]),
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "running", "{view}");
    assert_eq!(view["tickets"][1]["stage"], "queued", "one slot: B waits");
    let a: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let worktree = f.state.store.get_session(a).unwrap().unwrap();
    let path = std::path::PathBuf::from(worktree.checkout_path.clone().expect("a worktree"));
    let branch = worktree.checkout_branch.clone().expect("a branch");
    // Work not yet committed, that the cancel must not lose.
    std::fs::write(path.join("half-done.txt"), "draft").unwrap();

    // A is mid-turn, waiting on an approval, when it is cancelled.
    wait_event(&f, a, "turn", Some("completed")).await;
    let message = Uuid::new_v4();
    let (code, receipt) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{a}/conversation/message"),
        json!({ "id": message, "content": "APPROVAL" }),
    )
    .await;
    assert_eq!(code, StatusCode::ACCEPTED, "{receipt}");
    wait_for_message_delivery(&f, message).await;
    wait_event(&f, a, "approval", None).await;
    assert_eq!(
        crate::agent_sessions::activity(&f.state, a),
        "waiting_for_approval"
    );

    let cancelled = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "cancel", "ticket_id": ids["A"] }),
    )
    .await;
    assert_eq!(cancelled["isError"], false, "{cancelled}");
    let cancelled = tool_text(&cancelled);
    let worker = &cancelled["worker"];
    assert_eq!(worker["was_running"], true, "{cancelled}");
    assert_eq!(worker["checkout_path"], path.to_str().unwrap());
    assert!(
        worker["note"]
            .as_str()
            .is_some_and(|n| n.contains("Worker stopped") && n.contains(path.to_str().unwrap())),
        "{worker}"
    );

    // The worker is stopped, its approval withdrawn, its session kept.
    assert!(!crate::agent::live(&f.state, a));
    assert_eq!(crate::agent_sessions::activity(&f.state, a), "stopped");
    let record = f.state.store.get_session(a).unwrap().expect("session kept");
    assert!(matches!(
        record.status,
        tendly_domain::SessionStatus::Stopped
    ));
    let events = f.state.store.conversation(a).unwrap().events;
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "approval_resolved" && e["id"] == "fixture-approval"),
        "the approval is withdrawn"
    );
    // Its worktree, branch and uncommitted work stay.
    assert!(path.join("half-done.txt").is_file());
    let branches = std::process::Command::new("git")
        .args(["branch", "--list", &branch])
        .current_dir(f.path.join("repo"))
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&branches.stdout).contains(&branch));

    // Its slot is free: B starts.
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "cancelled", "{view}");
    assert_eq!(view["tickets"][0]["activity"], "stopped");
    assert_eq!(view["tickets"][0]["checkout_path"], path.to_str().unwrap());
    assert_eq!(view["tickets"][1]["stage"], "running", "{view}");
    let b: Uuid = view["tickets"][1]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(crate::agent::live(&f.state, b));

    // The person cancels the whole requirement: B's worker stops too.
    let (code, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/cancel"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    // A reminder queued when B finished a turn can reach the message handler
    // after cancellation. It must leave B stopped.
    crate::conversations::say_if_running(&f.state, b, "Please report your progress".into())
        .await
        .unwrap();
    assert!(!crate::agent::live(&f.state, b));
    assert_eq!(view["tickets"][1]["stage"], "cancelled");
    assert_eq!(view["tickets"][1]["activity"], "stopped");
    assert!(matches!(
        f.state.store.get_session(b).unwrap().unwrap().status,
        tendly_domain::SessionStatus::Stopped
    ));

    // An explicit human follow-up can reopen the conversation without
    // reopening the cancelled ticket or scheduling another worker.
    let follow_up = Uuid::new_v4();
    let (code, receipt) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{a}/conversation/message"),
        json!({ "id": follow_up, "content": "Where is the unfinished work?" }),
    )
    .await;
    assert_eq!(code, StatusCode::ACCEPTED, "{receipt}");
    assert_eq!(receipt["target_ref"], json!({"kind":"session","id":a}));
    wait_for_message_delivery(&f, follow_up).await;
    assert_eq!(
        view_of(&f, &requirement).await["tickets"][0]["stage"],
        "cancelled"
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_global_brain_dispatches_to_two_repositories_and_checks_each_root() {
    use super::conversation_tests::chat_fixture;

    let mut f = chat_fixture();
    let other_repo = f.path.join("frontend");
    fs::create_dir(&other_repo).unwrap();
    f.state.roots = crate::host_roots::HostRoots::fixed(
        vec![dunce::canonicalize(&f.path).unwrap()],
        vec![dunce::canonicalize(&f.path).unwrap()],
    );
    git(&other_repo, &["init", "-q"]);
    git(&other_repo, &["config", "user.name", "Tendly test"]);
    git(
        &other_repo,
        &["config", "user.email", "test@tendly.invalid"],
    );
    let repo = f.path.join("repo");
    for (path, branch, file) in [
        (&repo, "backend-only", "backend.txt"),
        (&other_repo, "frontend-only", "frontend.txt"),
    ] {
        git(path, &["checkout", "-qb", branch]);
        fs::write(path.join(file), branch).unwrap();
        git(path, &["add", file]);
        git(path, &["commit", "-qm", branch]);
    }
    let backend = f
        .state
        .store
        .create_workspace("Backend", repo.to_str().unwrap())
        .unwrap();
    let (code, created) = call(
        f.app(),
        "POST",
        "/api/orchestrator/brains",
        json!({"provider":"codex", "endpoint_profile_id":f.endpoint("codex")}),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED, "{created}");
    let brain: Uuid = created["id"].as_str().unwrap().parse().unwrap();
    let (code, started) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{started}");
    let token = token_of(&f, brain);
    let status = tool_text(&agent_call(&f, &token, "tendly_status", json!({})).await);
    assert!(status["you"].get("workspace").is_none());
    assert!(status["you"]["session"].get("workspace_id").is_none());

    let (first, first_ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "code")])).await;
    assert_eq!(
        view_of(&f, &first).await["tickets"][0]["workspace_id"],
        json!(backend.id)
    );

    let frontend = f
        .state
        .store
        .create_workspace("Frontend", other_repo.to_str().unwrap())
        .unwrap();
    let refused = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action":"plan", "title":"Missing workspace", "tickets":[ticket(&f, "B", &[], "code")]
        }),
    )
    .await;
    let refusal = refused.to_string();
    assert!(
        refusal.contains("Available workspaces")
            && refusal.contains("Backend")
            && refusal.contains("Frontend"),
        "{refused}"
    );

    let mut b = ticket(&f, "B", &[&first_ids["A"]], "code");
    b["workspace"] = json!("Frontend");
    let planned = tool_text(&agent_call(&f, &token, "tendly_ticket", json!({
        "action":"plan", "title":"Across repositories", "tickets":[b],
        "acceptance":[
            {"kind":"command","label":"Frontend branch","run":"git rev-parse --verify refs/heads/frontend-only","workspace":"Frontend"},
            {"kind":"file","label":"Backend asset","path":"backend.txt","workspace":backend.id}
        ]
    })).await);
    let second = planned["requirement_id"].as_str().unwrap();
    let mut c = ticket(&f, "C", &["B"], "conclusion");
    c["workspace"] = json!(frontend.id);
    let added = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action":"add", "requirement_id":second, "ticket":c
            }),
        )
        .await,
    );
    let missing_update = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action":"update", "ticket_id":added["added"], "changes":{"title":"Updated"}
        }),
    )
    .await;
    assert!(
        missing_update.to_string().contains("Available workspaces"),
        "{missing_update}"
    );
    let updated = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action":"update", "ticket_id":added["added"], "changes":{"workspace":backend.id}
        }),
    )
    .await;
    assert_eq!(updated["isError"], false, "{updated}");
    assert_eq!(
        view_of(&f, second).await["tickets"][1]["workspace_id"],
        json!(backend.id)
    );
    let a_id: Uuid = first_ids["A"].parse().unwrap();
    let cycle = agent_call(&f, &token, "tendly_ticket", json!({
        "action":"update", "ticket_id":a_id, "changes":{"workspace":backend.id,"depends_on":[planned["tickets"][0]["id"]]}
    })).await;
    assert!(cycle.to_string().contains("cycle"), "{cycle}");
    let (code, body) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{second}/approve"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");

    crate::scheduler::pass(&f.state).await;
    let a = view_of(&f, &first).await["tickets"][0].clone();
    let worktree = |ticket: &Value| {
        let sid = ticket["session_id"].as_str().unwrap().parse().unwrap();
        let session = f.state.store.get_session(sid).unwrap().unwrap();
        PathBuf::from(session.checkout_path.unwrap())
    };
    let a_checkout = worktree(&a);
    assert_ne!(
        dunce::canonicalize(&a_checkout).unwrap(),
        dunce::canonicalize(&repo).unwrap()
    );
    assert!(a_checkout.join("backend.txt").is_file());
    assert!(!a_checkout.join("frontend.txt").exists());
    assert_eq!(view_of(&f, second).await["tickets"][0]["stage"], "queued");

    set_stage(&f, &json!(a_id), TicketStage::Delivered);
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, second).await;
    let b = &view["tickets"][0];
    assert_eq!(b["workspace_id"], json!(frontend.id));
    let b_checkout = worktree(b);
    assert_ne!(
        dunce::canonicalize(&b_checkout).unwrap(),
        dunce::canonicalize(&other_repo).unwrap()
    );
    assert!(b_checkout.join("frontend.txt").is_file());
    assert!(!b_checkout.join("backend.txt").exists());
    assert_eq!(view["tickets"][1]["stage"], "queued");

    set_stage(&f, &b["id"], TicketStage::Delivered);
    crate::scheduler::pass(&f.state).await;
    assert_eq!(view_of(&f, second).await["tickets"][1]["stage"], "running");
    set_stage(&f, &view["tickets"][1]["id"], TicketStage::Delivered);
    let (code, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{second}/recheck"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    tokio::time::timeout(PATIENCE, async {
        loop {
            let view = view_of(&f, second).await;
            let checks = &view["requirement"]["acceptance"];
            assert_ne!(checks[0]["status"], "failed", "{view}");
            assert_eq!(checks[1]["status"], "passed", "{view}");
            if checks[0]["status"] == "passed" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("requirement checks finish");
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn upgrading_keeps_legacy_brain_and_ticket_locations() {
    let mut f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let database = f.path.join("legacy.sqlite");
    f.state.store = Arc::new(Store::open(&database).unwrap());
    let (brain, token) = brain_with_token(&f).await;
    let (requirement, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "code")])).await;
    let rid: Uuid = requirement.parse().unwrap();
    let aid: Uuid = ids["A"].parse().unwrap();
    let mut legacy = f.state.store.requirement(rid).unwrap().unwrap();
    legacy.acceptance = serde_json::from_value(json!([
        {"label":"Legacy command","kind":"command","run":"git status"},
        {"label":"Person","kind":"person"}
    ]))
    .unwrap();
    f.state.store.update_requirement(&legacy).unwrap();

    // Recreate the v29 schema and reopen the original rows through migration.
    let conn = rusqlite::Connection::open(&database).unwrap();
    conn.execute_batch(
        "DROP TABLE notes; ALTER TABLE workspaces DROP COLUMN internal_brain; PRAGMA user_version=29;",
    )
    .unwrap();
    drop(conn);
    let upgraded = Store::open(&database).unwrap();
    assert_eq!(
        upgraded
            .get_session(brain.id)
            .unwrap()
            .unwrap()
            .workspace_id,
        brain.workspace_id
    );
    assert_eq!(
        upgraded.session_role(brain.id).unwrap(),
        Some(tendly_domain::AgentRole::Brain)
    );
    assert_eq!(
        upgraded.ticket(aid).unwrap().unwrap().workspace_id,
        brain.workspace_id
    );
    let checks = upgraded.requirement(rid).unwrap().unwrap().acceptance;
    assert_eq!(checks[0].workspace, Some(brain.workspace_id.to_string()));
    assert_eq!(checks[1].workspace, None);
}

#[tokio::test]
async fn scheduler_slot_settings_validate_limits_and_endpoint_ids() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (code, profile) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({ "name": "Small quota", "provider": "claude_code" }),
    )
    .await;
    assert!(code.is_success(), "{profile}");
    let id = profile["id"].as_str().unwrap();
    let unknown = uuid::Uuid::new_v4().to_string();
    for settings in [
        json!({"slots": 0}),
        json!({"slots": 33}),
        json!({"slots": 4, "account_soft_limit": 0}),
        json!({"slots": 4, "account_soft_limit": 33}),
        json!({"slots": 4, "per_endpoint": { (id): 0 }}),
        json!({"slots": 4, "per_endpoint": { (id): 33 }}),
        json!({"slots": 4, "per_endpoint": { (unknown): 1 }}),
    ] {
        let (code, _) = call(f.app(), "PUT", "/api/orchestrator/settings", settings).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
    }
    let settings = json!({"slots": 6, "per_endpoint": { (id): 2 }, "account_soft_limit": 3, "per_requirement": 5});
    let (code, _) = call(f.app(), "PUT", "/api/orchestrator/settings", settings).await;
    assert_eq!(code, StatusCode::OK);
    let (_, token) = brain_with_token(&f).await;
    let status = agent_call(&f, &token, "tendly_status", json!({})).await;
    let status: Value =
        serde_json::from_str(status["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(status["scheduler"]["slots"], 6);
    assert_eq!(status["scheduler"]["per_endpoint"][id], 2);
    assert_eq!(status["scheduler"]["account_soft_limit"], 3);
    assert_eq!(status["scheduler"]["per_requirement"], 5);
}

/// A ticket whose work is a file, a conclusion or something outside this
/// machine works where the brain works: no worktree of its own. Its client
/// still runs unattended -- otherwise a read-only `ps` would wait for a person
/// at the panel (permission-boundary.md).
#[tokio::test]
async fn a_worker_without_a_worktree_still_runs_fully_trusted() {
    use super::conversation_tests::wait_event;
    let (f, _brain, token, _, _) = stall_fixture().await;
    set_brain_window(&f, 60_000).await;
    let (requirement, _) =
        approved(&f, &token, json!([ticket(&f, "SHARED", &[], "conclusion")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let session = f.state.store.get_session(worker).unwrap().unwrap();
    assert!(
        session.checkout_path.is_none(),
        "a conclusion ticket works in the shared directory"
    );
    assert_eq!(view["tickets"][0]["permission_mode"], "full_trust");
    assert_eq!(
        crate::preferences::worker_policy(&f.state, &session)
            .await
            .unwrap(),
        Some(crate::preferences::WorkerPolicy::Trusted)
    );
    assert!(
        wait_event(&f, worker, "settings", None)
            .await
            .iter()
            .any(|event| event["permission_mode"] == "danger"),
        "the client is started in its unattended mode"
    );
}

#[tokio::test]
async fn an_accepted_worker_remains_visible_and_interruptible_in_a_new_turn() {
    use super::conversation_tests::wait_event;
    let (f, _, token, _, _) = stall_fixture().await;
    let (requirement, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "code")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, worker, "turn", Some("completed")).await;
    let worker_token = token_of(&f, worker);
    inbox_report(&f, &worker_token, "ready", "Ready for acceptance").await;
    let ticket_id = &ids["A"];
    let review = view_of(&f, &requirement).await;
    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_id}/accept"),
        json!({ "report_id": review["tickets"][0]["delivery_report"]["id"], "force": true }),
    )
    .await;
    assert!(status.is_success(), "{body}");
    assert_eq!(body["tickets"][0]["stage"], "delivered");
    // The ticket is closed to agent routing. Opening its worker in the UI
    // still lets the person send a message to that session.
    let (status, response) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{worker}/conversation/message"),
        json!({ "id": Uuid::new_v4(), "content": "WAIT" }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{response}");
    wait_until("the follow-up turn to start", || {
        crate::agent_sessions::activity(&f.state, worker) == "working"
    })
    .await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["requirement"]["status"], "done");
    assert_eq!(view["tickets"][0]["stage"], "delivered");
    assert_eq!(view["tickets"][0]["activity"], "working");

    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{worker}/conversation/interrupt"),
        json!({}),
    )
    .await;
    assert!(status.is_success(), "{body}");
    wait_event(&f, worker, "turn", Some("interrupted")).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "delivered");
    assert_eq!(view["tickets"][0]["activity"], "idle");
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn ticket_permission_is_reported_and_the_conversation_api_resumes_the_worker() {
    use super::conversation_tests::wait_event;
    let (f, brain, token, _, _) = stall_fixture().await;
    set_brain_window(&f, 60_000).await;
    let mut planned = ticket(&f, "AIR", &[], "code");
    planned["task"] = json!("SIMULATE_APPROVAL");
    let (requirement, _) = approved(&f, &token, json!([planned])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(view["tickets"][0]["permission_mode"], "full_trust");
    wait_event(&f, worker, "approval", None).await;

    let view = view_of(&f, &requirement).await;
    let ticket = &view["tickets"][0];
    assert_eq!(ticket["activity"], "waiting_for_approval");
    let approval = &ticket["approvals"][0];
    assert_eq!(approval["session_id"], worker.to_string());
    assert_eq!(approval["title"], "Fixture command approval");
    assert_eq!(approval["ref"]["kind"], "approval");
    let reference = serde_json::from_value::<tendly_domain::Ref>(approval["ref"].clone()).unwrap();
    let event = f.state.store.object_event(&reference).unwrap().unwrap();
    assert_eq!(event.kind, "approval");
    assert_eq!(event.refs.target_ref.id, ticket["id"].as_str().unwrap());
    assert!(event.refs.caused_by.is_some());
    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{worker}/conversation/approval"),
        json!({"request_id": approval["id"], "decision":"fabricated"}),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT);
    let (_, brains) = call(f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
    assert_eq!(brains["brains"][0]["waiting"], 1);
    assert_eq!(
        brains["brains"][0]["ticket_notices"][0]["approvals"][0],
        *approval
    );
    wait_told(
        &f,
        brain,
        "AIR needs human approval: Fixture command approval",
    )
    .await;

    let (code, result) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{worker}/conversation/approval"),
        json!({"request_id":approval["id"],"decision":"accept"}),
    )
    .await;
    assert!(code.is_success(), "{result}");
    let events = wait_event(&f, worker, "tool", Some("completed")).await;
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "tool" && e["text"] == "accept")
    );
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["approvals"], json!([]));
    assert_ne!(view["tickets"][0]["activity"], "waiting_for_approval");
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn ticket_model_and_effort_follow_the_endpoint_through_dispatch_and_restart() {
    let (f, _, token, first, second) = stall_fixture().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint_url = format!("http://{}", listener.local_addr().unwrap());
    let catalog = tokio::spawn(async move {
        let app = Router::new().route(
            "/v1/models",
            axum::routing::get(|| async {
                axum::Json(json!({ "data": [
                    { "id": "fast", "supportedReasoningEfforts": ["low"] },
                    { "id": "plain", "supportedReasoningEfforts": [] },
                    { "id": "strong", "supportedReasoningEfforts": ["low", "high"] },
                ] }))
            }),
        );
        axum::serve(listener, app).await.unwrap();
    });
    let configure = |id| {
        let mut profile = f.state.store.get_endpoint_profile(id).unwrap().unwrap();
        profile.endpoint_url = Some(endpoint_url.clone());
        profile.model = Some("fast".into());
        profile.effort = Some("low".into());
        f.state.store.update_endpoint_profile(&profile).unwrap();
    };
    let spare: Uuid = second["id"].as_str().unwrap().parse().unwrap();
    configure(spare);
    let first: Uuid = first["id"].as_str().unwrap().parse().unwrap();
    configure(first);
    let clients = [
        (
            "codex",
            first,
            "strong",
            "model_reasoning_effort=\"high\"",
            None,
        ),
        (
            "claude_code",
            f.endpoint("claude_code"),
            "strong",
            "--effort",
            Some("high"),
        ),
        (
            "gemini",
            f.endpoint("gemini"),
            "strong",
            "--effort",
            Some("high"),
        ),
        (
            "pi",
            f.endpoint("pi"),
            "tendly/strong",
            "--thinking",
            Some("high"),
        ),
    ];
    let mut tickets = Vec::new();
    for (provider, id, ..) in clients {
        configure(id);
        tickets.push(json!({
            "key": provider, "title": provider, "task": "Do it", "provider": provider,
            "endpoint_id": id, "deliverable": "conclusion", "model": "strong", "effort": "high",
        }));
    }
    let mut invalid = tickets[0].clone();
    invalid["model"] = json!("missing");
    let rejected = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "plan", "title": "Invalid model", "tickets": [invalid],
        }),
    )
    .await;
    assert_eq!(rejected["isError"], true, "{rejected}");
    let error = rejected.to_string();
    assert!(
        error.contains("Available models: fast, plain, strong"),
        "{error}"
    );

    let (requirement, ids) = approved(&f, &token, json!(tickets)).await;
    let codex = &ids["codex"];
    let update = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "update", "ticket_id": codex, "changes": { "model": "fast", "effort": "low" },
        }),
    )
    .await;
    assert_eq!(update["isError"], false, "{update}");
    let invalid = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "update", "ticket_id": codex, "changes": { "model": "missing" },
        }),
    )
    .await;
    assert_eq!(invalid["isError"], true, "{invalid}");
    let (status, _) = call(
        f.app(),
        "PUT",
        &format!("/api/orchestrator/tickets/{codex}/executor"),
        json!({
            "provider": "codex", "endpoint_id": first, "model": "strong", "effort": "high",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let added = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "add", "requirement_id": requirement, "ticket": {
                "key": "defaults", "title": "Defaults", "task": "Do it", "provider": "codex",
                "endpoint_id": spare, "deliverable": "conclusion",
            }
        }),
    )
    .await;
    assert_eq!(added["isError"], false, "{added}");

    // Supply catalogs on loopback for any other profiles listed by the brain.
    for profile in f.state.store.list_endpoint_profiles().unwrap() {
        if profile.endpoint_url.is_none() {
            configure(profile.id);
        }
    }
    let listed = agent_call(&f, &token, "tendly_list", json!({"what": "endpoints"})).await;
    assert_eq!(listed["isError"], false, "{listed}");
    let listed = tool_text(&listed);
    let entry = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == first.to_string())
        .unwrap();
    assert!(entry["models_fetched_at"].is_string());
    assert_eq!(entry["models"][2]["efforts"], json!(["low", "high"]));
    assert_eq!(entry["efforts"], json!(["low", "high"]));

    // Free a slot after inspecting each non-Codex worker.
    for (provider, _, model, effort_flag, effort_value) in clients {
        crate::scheduler::pass(&f.state).await;
        let ticket = f
            .state
            .store
            .ticket(ids[provider].parse().unwrap())
            .unwrap()
            .unwrap();
        let session = f
            .state
            .store
            .get_session(ticket.session_id.unwrap())
            .unwrap()
            .unwrap();
        let args = crate::launch::prepare(&f.state, &session)
            .await
            .unwrap()
            .args;
        assert!(
            args.windows(2).any(|pair| pair == ["--model", model]),
            "{args:?}"
        );
        if let Some(value) = effort_value {
            assert!(
                args.windows(2).any(|pair| pair == [effort_flag, value]),
                "{args:?}"
            );
        } else {
            assert!(args.iter().any(|arg| arg == effort_flag), "{args:?}");
        }
        if provider != "codex" {
            set_stage(&f, &json!(ticket.id), TicketStage::Delivered);
        }
    }
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let defaults = view["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["key"] == "defaults")
        .unwrap();
    assert_eq!(defaults["model"], Value::Null);
    assert_eq!(defaults["effort"], Value::Null);
    assert_eq!(defaults["effective_model"], "fast");
    assert_eq!(defaults["effective_effort"], "low");

    let (status, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{codex}/restart"),
        json!({
            "endpoint_id": spare, "model": "fast", "effort": "low",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let restarted = &view["tickets"][0];
    assert_eq!(restarted["model"], "fast");
    assert_eq!(restarted["effort"], "low");
    assert_eq!(restarted["effective_model"], "fast");
    assert_eq!(restarted["effective_effort"], "low");
    let restarted = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "restart", "ticket_id": codex, "model": "plain", "effort": "high" }),
    )
    .await;
    assert_eq!(restarted["isError"], false, "{restarted}");
    let view = view_of(&f, &requirement).await;
    let plain = &view["tickets"][0];
    assert_eq!(plain["model"], "plain");
    assert_eq!(plain["effort"], "high");
    assert_eq!(plain["effort_ignored"], true);
    assert_eq!(plain["effective_effort"], "low");

    let (status, view) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{codex}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let defaults = &view["tickets"][0];
    assert_eq!(defaults["model"], Value::Null);
    assert_eq!(defaults["effort"], Value::Null);
    assert_eq!(defaults["effective_model"], "fast");
    assert_eq!(defaults["effective_effort"], "low");
    f.state.chats.shutdown().await;
    catalog.abort();
}

/// Every way to ask for Fast on an API endpoint takes the same three answers:
/// offered, not stated (allowed, and marked), and listed without it (refused).
#[tokio::test]
async fn fast_on_an_api_endpoint_is_the_persons_to_choose_when_it_says_nothing() {
    let (f, _, token, first, second) = stall_fixture().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let catalog = tokio::spawn(async move {
        let app = Router::new().route(
            "/v1/models",
            axum::routing::get(|| async {
                axum::Json(json!({ "object": "list", "data": [
                    { "id": "offers", "serviceTiers": [{ "id": "priority", "name": "Fast" }] },
                    { "id": "silent", "object": "model" },
                    { "id": "without", "serviceTiers": [{ "id": "flex", "name": "Flex" }] },
                    { "id": "stranger", "serviceTiers": [{ "id": "priority", "name": "Fast" }] },
                    { "id": "quiet-stranger", "object": "model" },
                ] }))
            }),
        );
        axum::serve(listener, app).await.unwrap();
    });
    let [first, spare]: [Uuid; 2] =
        [first, second].map(|profile| profile["id"].as_str().unwrap().parse().unwrap());
    for id in [first, spare] {
        let mut profile = f.state.store.get_endpoint_profile(id).unwrap().unwrap();
        profile.endpoint_url = Some(endpoint_url.clone());
        profile.model = Some("silent".into());
        profile
            .model_aliases
            .insert("nickname".into(), "silent-2".into());
        profile
            .model_aliases
            .insert("disguise".into(), "private".into());
        f.state.store.update_endpoint_profile(&profile).unwrap();
    }
    // What Codex sends Fast for, whatever the endpoint has.
    let priority = json!([{ "id": "priority", "name": "Fast" }]);
    crate::model_catalog::remember_codex_list(
        &f.state,
        Some(json!({ "data": [
            { "id": "offers", "serviceTiers": priority },
            { "id": "silent", "serviceTiers": priority },
            { "id": "without", "serviceTiers": priority },
            { "id": "tierless", "serviceTiers": [] },
        ] })),
    );

    let (status, options) = call(
        f.app(),
        "GET",
        &format!("/api/endpoint-profiles/{first}/ticket-options"),
        json!(null),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{options}");
    for (id, offered, unstated, unknown) in [
        ("offers", true, false, false),
        ("silent", false, true, false),
        ("without", false, false, false),
        ("stranger", false, false, true),
        ("quiet-stranger", false, false, true),
    ] {
        let rows = options["models"].as_array().unwrap();
        let row = rows.iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(row["codex_fast"], offered, "{row}");
        assert_eq!(row["codex_fast_unstated"] == true, unstated, "{row}");
        assert_eq!(row["codex_fast_unknown"] == true, unknown, "{row}");
    }

    let spec = |key: &str, changes: Value| {
        let mut spec = json!({
            "key": key, "title": key, "task": "Do it", "provider": "codex",
            "endpoint_id": first, "deliverable": "conclusion",
        });
        for (name, value) in changes.as_object().unwrap() {
            spec[name] = value.clone();
        }
        spec
    };
    let refused = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "plan", "title": "Without",
            "tickets": [spec("W", json!({ "model": "without", "codex_fast": true }))] }),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(refused.to_string().contains("do not advertise Codex Fast"));
    for model in ["stranger", "quiet-stranger"] {
        let refused = agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({ "action": "plan", "title": "Unknown",
                "tickets": [spec("U", json!({ "model": model, "codex_fast": true }))] }),
        )
        .await;
        assert_eq!(refused["isError"], true, "{refused}");
        assert!(
            refused
                .to_string()
                .contains("Codex does not know this model")
        );
    }

    let (requirement, ids) = approved(
        &f,
        &token,
        json!([
            spec("QUIET", json!({ "codex_fast": true })),
            spec("OFFERS", json!({ "model": "offers", "codex_fast": true })),
            spec("PLAIN", json!({})),
        ]),
    )
    .await;
    let fast = |key: &str| {
        let id = ids[key].parse().unwrap();
        f.state.store.ticket(id).unwrap().unwrap().codex_fast
    };
    assert!(fast("QUIET") && fast("OFFERS"));
    assert!(!fast("PLAIN"), "Standard unless asked");

    let plain = &ids["PLAIN"];
    let update = async |changes: Value| {
        let arguments = json!({ "action": "update", "ticket_id": plain, "changes": changes });
        agent_call(&f, &token, "tendly_ticket", arguments).await["isError"] == false
    };
    assert!(update(json!({ "codex_fast": true })).await && fast("PLAIN"));
    assert!(update(json!({ "codex_fast": false })).await && !fast("PLAIN"));
    assert!(!update(json!({ "model": "without", "codex_fast": true })).await);
    assert!(!update(json!({ "model": "stranger", "codex_fast": true })).await);
    // Fast is not kept for a model it would not be sent for.
    assert!(update(json!({ "codex_fast": true })).await && fast("PLAIN"));
    assert!(update(json!({ "model": "stranger" })).await && !fast("PLAIN"));
    // Nor for one listed without it, and the answer says so.
    assert!(update(json!({ "model": "silent", "codex_fast": true })).await && fast("PLAIN"));
    let changes =
        json!({ "action": "update", "ticket_id": plain, "changes": { "model": "without" } });
    let answer = agent_call(&f, &token, "tendly_ticket", changes).await;
    assert!(answer.to_string().contains("codex_fast_note") && !fast("PLAIN"));
    assert!(update(json!({ "model": "silent" })).await && !fast("PLAIN"));
    // The ticket's own form.
    let (status, body) = call(
        f.app(),
        "PUT",
        &format!("/api/orchestrator/tickets/{plain}/executor"),
        json!({ "provider": "codex", "endpoint_id": first, "codex_fast": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(fast("PLAIN"));
    // Another endpoint starts at Standard again.
    let (status, body) = call(
        f.app(),
        "PUT",
        &format!("/api/orchestrator/tickets/{plain}/executor"),
        json!({ "provider": "codex", "endpoint_id": spare }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!fast("PLAIN"));

    crate::scheduler::pass(&f.state).await;
    let quiet = &ids["QUIET"];
    for (wanted, arguments) in [
        (false, json!({ "codex_fast": false })),
        (true, json!({ "codex_fast": true })),
    ] {
        let mut arguments = arguments;
        arguments["action"] = json!("restart");
        arguments["ticket_id"] = json!(quiet);
        let restarted = agent_call(&f, &token, "tendly_ticket", arguments).await;
        assert_eq!(restarted["isError"], false, "{restarted}");
        assert_eq!(fast("QUIET"), wanted);
    }
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["codex_fast"], true);
    // The coordinator sees no chat: a turn that was not Fast says why here.
    let worker: SessionId = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let unsent = async || {
        let mut found = Vec::new();
        for (tool, arguments) in [
            ("tendly_ticket", json!({ "action": "list" })),
            (
                "tendly_ticket",
                json!({ "action": "get", "ticket_id": quiet }),
            ),
            (
                "tendly_ticket",
                json!({ "action": "get", "ticket_id": quiet, "fields": ["details"] }),
            ),
            (
                "tendly_session",
                json!({ "action": "result", "id": worker }),
            ),
        ] {
            let answer = agent_call(&f, &token, tool, arguments).await;
            assert_eq!(answer["isError"], false, "{answer}");
            let text = answer.to_string();
            found.push(
                text.contains("codex_fast_unsent")
                    && text.contains("Codex does not know this model"),
            );
        }
        found
    };
    let note = |event: Value| {
        f.state
            .store
            .append_conversation_event(worker, event)
            .unwrap()
    };
    note(json!({ "type": "turn", "id": "a", "status": "running" }));
    assert_eq!(unsent().await, [false; 4]);
    note(json!({ "type": "error", "message": "Not sent",
        "codex_speed": { "sent": "standard", "reason": "unknown_model" } }));
    note(json!({ "type": "turn", "id": "a", "status": "completed" }));
    assert_eq!(unsent().await, [true; 4]);
    // Standard by choice needs no reason, and the next turn answers for itself.
    f.state.store.set_codex_fast(worker, false).unwrap();
    assert_eq!(unsent().await, [false; 4]);
    f.state.store.set_codex_fast(worker, true).unwrap();
    note(json!({ "type": "turn", "id": "b", "status": "running" }));
    assert_eq!(unsent().await, [false; 4]);
    f.state.chats.shutdown().await;

    // A chat that is not running, by its own control.
    for (model, supported, unstated, unknown) in [
        ("silent", true, true, false),
        ("offers", true, false, false),
        ("without", false, false, false),
        ("stranger", false, false, true),
        ("typed-by-hand", false, false, true),
        ("silent-typed-by-hand", true, true, false),
        ("tierless", false, false, false),
        // An alias goes by the model it stands for.
        ("nickname", true, true, false),
        ("disguise", false, false, true),
        // Codex's own list could not be had: it is said once the turn is sent.
        ("unjudged", true, true, false),
    ] {
        if model == "unjudged" {
            crate::model_catalog::remember_codex_list(&f.state, None);
        }
        let workspace = &f.state.store.list_workspaces().unwrap()[0];
        let (status, chat) = call(
            f.app(),
            "POST",
            &format!("/api/workspaces/{}/sessions", workspace.id),
            json!({ "title": "Chat", "provider": "codex", "endpoint_profile_id": first,
                "model": model, "interaction_mode": "structured" }),
        )
        .await;
        assert!(status.is_success(), "{chat}");
        let path = format!(
            "/api/sessions/{}/conversation/speed",
            chat["id"].as_str().unwrap()
        );
        let (_, speed) = call(f.app(), "GET", &path, json!(null)).await;
        assert_eq!(speed["supported"], supported, "{model}: {speed}");
        assert_eq!(speed["unstated"], unstated, "{model}: {speed}");
        assert_eq!(speed["unknown_model"], unknown, "{model}: {speed}");
        assert_eq!(speed["fast"], false, "{model}: {speed}");
        let choice = json!({ "fast": true,
            "configuration_revision": speed["configuration_revision"] });
        let (status, speed) = call(f.app(), "PUT", &path, choice).await;
        assert_eq!(status.is_success(), supported, "{model}: {speed}");
        let named = speed.to_string().contains("Codex does not know this model");
        assert_eq!(named, unknown, "{model}: {speed}");
    }
    catalog.abort();
}

/// An endpoint of one's own whose first answer waits for `held`, which runs
/// before it is given; the requests after it are answered at once.
async fn holding_list(
    held: impl FnOnce() -> futures_util::future::BoxFuture<'static, ()> + Send + 'static,
    early: Value,
    late: Value,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let held = Arc::new(std::sync::Mutex::new(Some(held)));
    let answer = move || {
        let (held, early, late) = (held.lock().unwrap().take(), early.clone(), late.clone());
        async move {
            let Some(held) = held else {
                return axum::Json(json!({ "data": [late] }));
            };
            held().await;
            axum::Json(json!({ "data": [early] }))
        }
    };
    let app = Router::new().route("/v1/models", axum::routing::get(answer));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, server)
}

/// The list a restart reads is held until another speed is saved with the
/// worker that is being replaced, so the order is always the same.
#[tokio::test]
async fn a_restart_keeps_the_fast_or_standard_saved_while_it_is_on_its_way() {
    // Whether it waits for quota, what the ticket had, what the restart asks
    // for, what is saved meanwhile, and what the ticket has in the end.
    for (queued, had, asked, saved, kept) in [
        (false, true, None, false, false),
        (true, true, None, false, false),
        (false, true, Some(true), false, false),
        (false, false, None, true, true),
        (true, false, None, true, true),
        (false, false, Some(false), true, false),
        (false, false, Some(true), true, true),
    ] {
        let case = format!("queued {queued}, had {had}, asked {asked:?}, saved {saved}");
        let (f, _, token, first, _) = stall_fixture().await;
        let row = json!({ "id": "silent", "object": "model" });
        let (url, plain) = holding_list(|| Box::pin(async {}), row.clone(), row.clone()).await;
        let endpoint: Uuid = first["id"].as_str().unwrap().parse().unwrap();
        let point_at = |url: String| {
            let store = &f.state.store;
            let mut profile = store.get_endpoint_profile(endpoint).unwrap().unwrap();
            profile.endpoint_url = Some(url);
            profile.model = Some("silent".into());
            store.update_endpoint_profile(&profile).unwrap();
        };
        point_at(url);
        let spec = json!({
            "key": "A", "title": "A", "task": "Do it", "provider": "codex",
            "endpoint_id": endpoint, "deliverable": "conclusion", "codex_fast": had,
        });
        let (_, ids) = approved(&f, &token, json!([spec])).await;
        crate::scheduler::pass(&f.state).await;
        let id = &ids["A"];
        let ticket = || f.state.store.ticket(id.parse().unwrap()).unwrap().unwrap();
        assert_eq!(ticket().codex_fast, had, "{case}");
        let worker = ticket().session_id.expect("a worker");
        let path = format!("/api/sessions/{worker}/conversation/speed");
        let (_, speed) = call(f.app(), "GET", &path, Value::Null).await;

        // The same endpoint at an address whose list is not read yet.
        let answered = Arc::new(std::sync::Mutex::new(None));
        let (app, state, seen) = (f.app(), f.state.clone(), answered.clone());
        let save = move || -> futures_util::future::BoxFuture<'static, ()> {
            Box::pin(async move {
                let code = if saved {
                    // The fixture's client has no Fast to choose by the route.
                    state.store.set_codex_fast(worker, true).unwrap();
                    StatusCode::OK
                } else {
                    let ticket = state.store.ticket_of_session(worker).unwrap().unwrap();
                    let choice = json!({ "fast": false, "ticket_id": ticket.id,
                        "configuration_revision": speed["configuration_revision"] });
                    call(app, "PUT", &path, choice).await.0
                };
                *seen.lock().unwrap() = Some(code);
            })
        };
        let (url, held) = holding_list(save, row.clone(), row).await;
        point_at(url);
        if queued {
            reserve_balance(&f, endpoint, 5.0, 0);
        }
        let restart = format!("/api/orchestrator/tickets/{id}/restart");
        let mut change = json!({});
        if let Some(asked) = asked {
            change["codex_fast"] = json!(asked);
        }
        let (code, view) = call(f.app(), "POST", &restart, change).await;
        assert_eq!(code, StatusCode::OK, "{case}: {view}");
        assert_eq!(*answered.lock().unwrap(), Some(StatusCode::OK), "{case}");
        assert_eq!(ticket().stage == TicketStage::Queued, queued, "{case}");
        assert_eq!(ticket().codex_fast, kept, "{case}");
        if queued {
            reserve_balance(&f, endpoint, 90.0, 0);
            crate::scheduler::pass(&f.state).await;
        }
        let next = ticket().session_id.unwrap();
        assert_ne!(next, worker, "{case}");
        assert_eq!(ticket().codex_fast, kept, "{case}");
        assert_eq!(f.state.store.codex_fast(next).unwrap(), kept, "{case}");
        f.state.chats.shutdown().await;
        plain.abort();
        held.abort();
    }
}

/// The first read of an endpoint's list is held until a later one has been
/// answered: what it says then is old, wherever it is used.
#[tokio::test]
async fn model_catalog_read_earlier_and_answered_later_does_not_replace_a_newer_one() {
    let (f, _, _, first, _) = stall_fixture().await;
    let (begun, begins) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let hold = move || -> futures_util::future::BoxFuture<'static, ()> {
        Box::pin(async move {
            begun.send(()).unwrap();
            released.await.unwrap();
        })
    };
    let (url, server) = holding_list(
        hold,
        json!({ "id": "one", "object": "model" }),
        json!({ "id": "one", "serviceTiers": [] }),
    )
    .await;
    let endpoint: Uuid = first["id"].as_str().unwrap().parse().unwrap();
    let mut profile = f
        .state
        .store
        .get_endpoint_profile(endpoint)
        .unwrap()
        .unwrap();
    profile.endpoint_url = Some(url);
    let early = tokio::spawn({
        let (state, profile) = (f.state.clone(), profile.clone());
        async move { crate::model_catalog::discover_cached(&state, &profile).await }
    });
    begins.await.unwrap();
    let silent = |list: &crate::model_catalog::ModelCatalog| list.models[0].codex_fast_unstated;
    let refreshed = crate::model_catalog::refresh(&f.state, &profile)
        .await
        .unwrap();
    assert!(!silent(&refreshed));
    release.send(()).unwrap();
    let early = early.await.unwrap().unwrap();
    let kept = crate::model_catalog::cached(&f.state, &profile).unwrap();
    assert!(!silent(&kept), "the older answer replaced the newer");
    assert!(!silent(&early), "whoever waited for it was given the older");
    f.state.chats.shutdown().await;
    server.abort();
}

pub(super) fn reserve_balance(f: &Fixture, id: Uuid, remaining: f64, age_seconds: i64) {
    let checked_at = chrono::Utc::now() - chrono::Duration::seconds(age_seconds);
    let balance = json!({
        "config": {
            "unit": {"kind":"percentage"},
            "query_url":"http://127.0.0.1:1/unavailable",
            "auth":{"kind":"none"},
            "script":"return 18;"
        },
        "reading":{"unit":{"kind":"percentage"},"value":remaining.to_string(),"checked_at":checked_at},
    });
    f.state
        .store
        .set_endpoint_balance(id, &balance.to_string())
        .unwrap();
}

#[tokio::test]
async fn quota_reserve_holds_dispatch_and_recovers_with_a_lower_reserve() {
    let (f, brain, token, _, _) = stall_fixture().await;
    let endpoint = f.endpoint("codex");
    reserve_balance(&f, endpoint, 18.0, 0);
    let (requirement, _) = approved(
        &f,
        &token,
        json!([pinned_ticket(&f, "RESERVE", "conclusion")]),
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "queued");
    assert_eq!(view["tickets"][0]["quota_reserve"]["below_reserve"], true);
    assert!(
        view["tickets"][0]["quota_reserve"]["message"]
            .as_str()
            .unwrap()
            .contains("18%")
    );

    let (code, settings) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({"slots":4,"quota_reserve_percent":15}),
    )
    .await;
    assert!(code.is_success(), "{settings}");
    assert_eq!(settings["quota_reserve_percent"], 15);
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "running");
    let worker = view["tickets"][0]["session_id"].clone();

    reserve_balance(&f, endpoint, 10.0, 0);
    wait_told(
        &f,
        brain,
        "Consider switching endpoints with tendly_ticket restart",
    )
    .await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["session_id"], worker);
    assert_eq!(view["tickets"][0]["stage"], "running");
    assert_eq!(view["tickets"][0]["quota_reserve"]["below_reserve"], true);
    assert!(crate::agent::live(
        &f.state,
        worker.as_str().unwrap().parse().unwrap()
    ));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn stale_reserve_is_refreshed_and_missing_figures_do_not_block_dispatch() {
    let (f, _, token, _, _) = stall_fixture().await;
    let endpoint = f.endpoint("codex");
    reserve_balance(&f, endpoint, 18.0, 601);
    let (requirement, _) = approved(
        &f,
        &token,
        json!([pinned_ticket(&f, "STALE", "conclusion")]),
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let (balance, _) = crate::balances::load(&f.state, endpoint).await.unwrap();
    assert!(balance.attempted_at.is_some());
    assert!(balance.error.is_some());
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "running");
    assert_eq!(view["tickets"][0]["quota_reserve"]["unknown"], true);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn restart_below_the_reserve_queues_then_resumes_in_the_original_checkout() {
    let (f, _, token, _, second) = stall_fixture().await;
    let endpoint: Uuid = second["id"].as_str().unwrap().parse().unwrap();
    let (requirement, ids) = approved(&f, &token, json!([ticket(&f, "MOVE", &[], "code")])).await;
    crate::scheduler::pass(&f.state).await;
    let started = &view_of(&f, &requirement).await["tickets"][0];
    assert_eq!(started["stage"], "running");
    assert!(started["checkout_path"].is_string());
    let old = started["session_id"].as_str().unwrap().parse().unwrap();
    wait_event(&f, old, "turn", Some("completed")).await;
    let report = agent_call(
        &f,
        &token_of(&f, old),
        "tendly_report",
        json!({"state":"progress","summary":"Plan settled","notes":{"current":"Continue after quota recovery"}}),
    )
    .await;
    assert_eq!(report["isError"], false, "{report}");
    reserve_balance(&f, endpoint, 18.0, 0);
    let reply = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_ticket",
            json!({
                "action": "restart", "ticket_id": ids["MOVE"], "endpoint_id": endpoint,
            }),
        )
        .await,
    );
    assert_eq!(reply["stage"], "queued");
    assert!(reply["warning"].as_str().unwrap().contains("18%"));
    crate::scheduler::pass(&f.state).await;
    let queued = &view_of(&f, &requirement).await["tickets"][0];
    assert_eq!(queued["stage"], "queued");
    assert_eq!(queued["session_id"], started["session_id"]);

    reserve_balance(&f, endpoint, 20.0, 0);
    crate::scheduler::pass(&f.state).await;
    let resumed = &view_of(&f, &requirement).await["tickets"][0];
    assert_eq!(resumed["stage"], "running");
    assert_ne!(resumed["session_id"], started["session_id"]);
    assert_eq!(resumed["checkout_path"], started["checkout_path"]);
    assert_eq!(resumed["endpoint_id"], endpoint.to_string());
    let new = resumed["session_id"].as_str().unwrap().parse().unwrap();
    let events = wait_event(&f, new, "message", None).await;
    assert!(events.iter().any(|event| {
        event["role"] == "user"
            && event["text"].as_str().is_some_and(|text| {
                text.contains("Continue after quota recovery") && text.contains("$ git status")
            })
    }));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn brain_renames_from_the_web_and_its_own_tool() {
    let (f, brain, token, _, _) = stall_fixture().await;
    let path = format!("/api/sessions/{brain}");
    let (status, updated) =
        call(f.app(), "PATCH", &path, json!({"title": "Web coordinator"})).await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["title"], "Web coordinator");
    let renamed = agent_call(
        &f,
        &token,
        "tendly_session",
        json!({"action": "rename", "title": "Project coordinator"}),
    )
    .await;
    assert_eq!(renamed["isError"], false, "{renamed}");
    let (_, listed) = call(f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
    assert_eq!(
        listed["brains"][0]["session"]["title"],
        "Project coordinator"
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn archived_brain_can_keep_workers_and_receive_pending_reports_after_restore() {
    use super::conversation_tests::wait_event;
    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, _) = approved(&f, &token, json!([ticket(&f, "A", &[], "code")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, worker, "turn", Some("completed")).await;
    let archive = format!("/api/sessions/{brain}/archive");
    let (status, _) = call(f.app(), "PATCH", &archive, json!({"archived": true})).await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, archived) = call(
        f.app(),
        "PATCH",
        &archive,
        json!({"archived": true, "ticket_action": "continue"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{archived}");
    assert!(archived["archived_at"].is_string());
    let (_, listed) = call(f.app(), "GET", "/api/orchestrator/brains", Value::Null).await;
    assert_eq!(listed["brains"], json!([]));
    assert_eq!(listed["archived_brain_ids"], json!([brain]));
    assert!(crate::agent::live(&f.state, worker));
    let reported = agent_call(
        &f,
        &token_of(&f, worker),
        "tendly_report",
        json!({"state": "ready", "summary": "Finished while archived"}),
    )
    .await;
    assert_eq!(reported["isError"], false, "{reported}");
    crate::scheduler::pass(&f.state).await;
    assert!(!f.state.store.pending_reports(brain, 10).unwrap().is_empty());
    assert_eq!(
        view_of(&f, &requirement).await["tickets"][0]["stage"],
        "review"
    );

    let (status, restored) = call(f.app(), "PATCH", &archive, json!({"archived": false})).await;
    assert_eq!(status, StatusCode::OK, "{restored}");
    assert!(restored["archived_at"].is_null());
    wait_told(&f, brain, "Finished while archived").await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn archiving_with_cancellation_stops_the_worker_and_cancels_queued_tickets() {
    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, _) = approved(
        &f,
        &token,
        json!([
            ticket(&f, "A", &[], "code"),
            ticket(&f, "B", &["A"], "code")
        ]),
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(view["tickets"][1]["stage"], "queued");
    let (status, impact) = call(
        f.app(),
        "GET",
        &format!("/api/orchestrator/brains/{brain}/impact"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{impact}");
    assert_eq!(impact["active_tickets"], 2);
    let (status, archived) = call(
        f.app(),
        "PATCH",
        &format!("/api/sessions/{brain}/archive"),
        json!({"archived": true, "ticket_action": "cancel"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{archived}");
    assert!(archived["archived_at"].is_string());
    assert!(!crate::agent::live(&f.state, worker));
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stage"], "cancelled");
    assert_eq!(view["tickets"][1]["stage"], "cancelled");
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn deleting_a_brain_stops_its_worker_and_keeps_the_dirty_worktree() {
    use super::conversation_tests::wait_event;
    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, _) = approved(&f, &token, json!([ticket(&f, "A", &[], "code")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, worker, "turn", Some("completed")).await;
    let checkout = std::path::Path::new(view["tickets"][0]["checkout_path"].as_str().unwrap());
    let branch = view["tickets"][0]["checkout_branch"].as_str().unwrap();
    let change = checkout.join("unfinished.txt");
    std::fs::write(&change, "uncommitted work").unwrap();
    let (_, impact) = call(
        f.app(),
        "GET",
        &format!("/api/orchestrator/brains/{brain}/impact"),
        Value::Null,
    )
    .await;
    assert_eq!(impact["worktree_paths"], 1);
    assert!(crate::agent::live(&f.state, worker));

    let (status, deleted) = call(
        f.app(),
        "DELETE",
        &format!("/api/sessions/{brain}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert!(f.state.store.get_session(brain).unwrap().is_none());
    assert!(!crate::agent::live(&f.state, worker));
    assert!(f.state.store.get_session(worker).unwrap().is_some());
    let requirement = requirement.parse().unwrap();
    assert!(f.state.store.requirement(requirement).unwrap().is_none());
    assert!(f.state.store.tickets_of(requirement).unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(change).unwrap(), "uncommitted work");
    git(
        checkout,
        &["show-ref", "--verify", &format!("refs/heads/{branch}")],
    );
    f.state.chats.shutdown().await;
}

async fn watchdog_worker(f: &Fixture, token: &str) -> (String, Uuid) {
    let mut work = ticket(f, "A", &[], "code");
    work["isolated"] = json!(true);
    work["scope"] = json!(["src"]);
    let (requirement, _) = approved(f, token, json!([work])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(f, &requirement).await;
    let worker = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    super::conversation_tests::wait_event(f, worker, "turn", Some("completed")).await;
    (requirement, worker)
}

#[tokio::test]
async fn watchdog_resumes_a_dangling_turn_once_then_marks_a_second_hang_blocked() {
    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, worker) = watchdog_worker(&f, &token).await;
    let report = agent_call(
        &f,
        &token_of(&f, worker),
        "tendly_report",
        json!({"state":"progress","summary":"Plan settled","notes":{"next":"Resume the existing implementation"}}),
    )
    .await;
    assert_eq!(report["isError"], false, "{report}");
    let checkout = f
        .state
        .store
        .get_session(worker)
        .unwrap()
        .unwrap()
        .checkout_path
        .unwrap();
    std::fs::write(Path::new(&checkout).join("resume-wip.txt"), "wip").unwrap();
    for attempt in 0..2 {
        tokio::time::timeout(PATIENCE, async {
            while crate::conversations::stop_if_idle(&f.state, worker)
                .await
                .is_err()
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        f.state
            .store
            .append_conversation_event(
                worker,
                json!({"type":"turn", "id": format!("dangling-{attempt}"), "status":"running"}),
            )
            .unwrap();
        crate::worker_watchdog::sweep(
            &f.state,
            chrono::Duration::zero(),
            chrono::Duration::zero(),
            3,
            50,
        )
        .await
        .unwrap();
        if attempt == 0 {
            crate::conversations::drain_agent_queue(&f.state).await;
            tokio::time::timeout(PATIENCE, async {
                while crate::agent_sessions::activity(&f.state, worker) != "idle" {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }
    }
    crate::worker_watchdog::sweep(
        &f.state,
        chrono::Duration::zero(),
        chrono::Duration::zero(),
        3,
        50,
    )
    .await
    .unwrap();
    let events = f.state.store.conversation(worker).unwrap().events;
    let resume = events
        .iter()
        .find_map(|event| {
            event["text"].as_str().filter(|text| {
                event["role"] == "user" && text.contains("Your turn was interrupted.")
            })
        })
        .unwrap();
    assert!(resume.contains("Resume the existing implementation"));
    assert!(resume.contains("?? resume-wip.txt"));
    assert_eq!(
        events
            .iter()
            .filter(|event| event["role"] == "user"
                && event["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("Your turn was interrupted.")))
            .count(),
        1
    );
    let view = view_of(&f, &requirement).await;
    assert_eq!(
        view["tickets"][0]["stall"]["reason"],
        "Worker blocked after automatic resume"
    );
    wait_told(&f, brain, "Worker blocked after automatic resume").await;
}

#[tokio::test]
async fn watchdog_does_not_reopen_a_worker_stopped_after_queuing_a_resume() {
    let (f, _, token, _, _) = stall_fixture().await;
    let (requirement, worker) = watchdog_worker(&f, &token).await;
    stop_idle(&f, worker).await;
    f.state
        .store
        .append_conversation_event(
            worker,
            json!({"type":"turn", "id":"dangling", "status":"running"}),
        )
        .unwrap();
    scan_watchdog_at(&f, chrono::Utc::now()).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(
        view["tickets"][0]["stall_recoveries"][0]["action"],
        "resume_interrupted"
    );
    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{worker}/stop"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    crate::conversations::drain_agent_queue(&f.state).await;
    crate::conversations::drain_agent_queue(&f.state).await;
    assert!(!crate::agent::live(&f.state, worker));
    f.state.chats.shutdown().await;
}

async fn scan_watchdog_at(f: &Fixture, now: chrono::DateTime<chrono::Utc>) {
    crate::worker_watchdog::sweep_at(
        &f.state,
        chrono::Duration::minutes(20),
        chrono::Duration::minutes(40),
        3,
        50,
        now,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn watchdog_restarts_a_silent_request_then_switches_and_blocks_only_once() {
    let (f, brain, token, first, second) = stall_fixture().await;
    let mut work = ticket(&f, "A", &[], "code");
    work["task"] = json!("SIMULATE_STALL_BEFORE_TURN");
    work["endpoint_id"] = first["id"].clone();
    work["isolated"] = json!(true);
    let (requirement, _) = approved(&f, &token, json!([work])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let original = &view["tickets"][0];
    let worker: Uuid = original["session_id"].as_str().unwrap().parse().unwrap();
    f.state
        .store
        .update_progress_note(
            worker,
            &tendly_persistence::ProgressUpdate {
                current: Some("Verified an unfinished change.".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .expect("the worker has a ticket");

    let now = chrono::Utc::now();
    scan_watchdog_at(&f, now + chrono::Duration::minutes(19)).await;
    let view = view_of(&f, &requirement).await;
    assert!(view["tickets"][0]["watchdog_warning"].is_null());
    scan_watchdog_at(&f, now + chrono::Duration::minutes(21)).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(
        view["tickets"][0]["watchdog_warning"],
        "Possibly stuck (no recent progress)"
    );
    assert_eq!(view["tickets"][0]["session_id"], worker.to_string());
    assert!(
        !f.state
            .store
            .brains_with_pending_decisions()
            .unwrap()
            .contains(&brain)
    );

    // The watchdog holds the ticket up; the scheduler restarts it, first on
    // its own endpoint, then on the next one.
    for (index, endpoint) in [&first, &second].into_iter().enumerate() {
        scan_watchdog_at(&f, chrono::Utc::now() + chrono::Duration::minutes(41)).await;
        crate::scheduler::pass(&f.state).await;
        let view = view_of(&f, &requirement).await;
        let current = &view["tickets"][0];
        assert_eq!(current["endpoint_id"], endpoint["id"], "{current}");
        assert_eq!(current["checkout_path"], original["checkout_path"]);
        assert_eq!(current["checkout_branch"], original["checkout_branch"]);
        assert_eq!(current["stall_recoveries"][index]["action"], "restart");
        assert_eq!(current["restarts"][index]["by"], "automatic");
        let current_worker: Uuid = current["session_id"].as_str().unwrap().parse().unwrap();
        assert_ne!(current_worker, worker);
        let events = f.state.store.conversation(current_worker).unwrap().events;
        assert!(events.iter().any(|event| {
            event["role"] == "user"
                && event["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("Verified an unfinished change."))
        }));
    }

    for _ in 0..2 {
        scan_watchdog_at(&f, chrono::Utc::now() + chrono::Duration::minutes(41)).await;
        crate::scheduler::pass(&f.state).await;
    }
    let view = view_of(&f, &requirement).await;
    let blocked = &view["tickets"][0];
    assert_eq!(blocked["stall"]["kind"], "no_progress");
    assert_eq!(blocked["stall_recoveries"].as_array().unwrap().len(), 2);
    let current_worker = blocked["session_id"].as_str().unwrap().parse().unwrap();
    assert!(!crate::agent::live(&f.state, current_worker));
    assert_eq!(
        f.state
            .store
            .reports(current_worker, 10)
            .unwrap()
            .iter()
            .filter(|report| report.state == ReportState::Blocked)
            .count(),
        1
    );
    wait_told(
        &f,
        brain,
        "Worker still has no progress after two automatic recovery attempts",
    )
    .await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn watchdog_leaves_a_streaming_tool_running_then_interrupts_and_continues_in_place() {
    let (f, _, token, _, _) = stall_fixture().await;
    let (requirement, worker) =
        start_stalled_fixture_worker(&f, &token, "SIMULATE_STALL_TOOL").await;
    wait_event(&f, worker, "tool", Some("running")).await;
    let now = chrono::Utc::now();
    f.state
        .store
        .append_conversation_event(
            worker,
            json!({
                "type":"tool", "id":"fixture-stalled-tool", "name":"Command", "status":"running",
                "text":"more output", "recorded_at": now + chrono::Duration::minutes(40),
            }),
        )
        .unwrap();
    scan_watchdog_at(&f, now + chrono::Duration::minutes(41)).await;
    let view = view_of(&f, &requirement).await;
    assert!(view["tickets"][0]["watchdog_warning"].is_null());
    assert!(view["tickets"][0]["stall_recoveries"].is_null());

    scan_watchdog_at(&f, now + chrono::Duration::minutes(81)).await;
    wait_event(&f, worker, "turn", Some("interrupted")).await;
    wait_for_worker_idle(&f, worker).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["session_id"], worker.to_string());
    assert_eq!(
        view["tickets"][0]["stall_recoveries"][0]["action"],
        "interrupt_tool"
    );
    let events = f.state.store.conversation(worker).unwrap().events;
    assert!(events.iter().any(|event| {
        event["role"] == "user"
            && event["text"]
                .as_str()
                .is_some_and(|text| text.contains("add a timeout, or reduce concurrency"))
    }));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn watchdog_waits_when_no_alternate_endpoint_is_eligible() {
    let (f, _, token, first, second) = stall_fixture().await;
    let mut work = ticket(&f, "A", &[], "code");
    work["task"] = json!("SIMULATE_STALL");
    work["endpoint_id"] = first["id"].clone();
    let (requirement, _) = approved(&f, &token, json!([work])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, worker, "turn", Some("running")).await;

    let expired = || chrono::Utc::now() + chrono::Duration::minutes(41);
    scan_watchdog_at(&f, expired()).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let restarted: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(restarted, worker);
    wait_event(&f, restarted, "turn", Some("running")).await;
    let spare = second["id"].as_str().unwrap().parse().unwrap();
    crate::stall::hold(
        spare,
        tendly_domain::StallKind::RateLimit,
        "fixture rate limit".into(),
        chrono::Utc::now() + chrono::Duration::hours(1),
    );
    // The second time it must move, and the only other endpoint is held: the
    // ticket stays held up, waiting for an eligible one.
    scan_watchdog_at(&f, expired()).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let ticket = &view["tickets"][0];
    assert_eq!(ticket["stall"]["kind"], "no_progress", "{ticket}");
    assert_eq!(ticket["session_id"], json!(restarted));
    assert_eq!(ticket["stall_recoveries"].as_array().unwrap().len(), 2);
    crate::stall::release(spare);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn watchdog_spares_an_approval_a_report_check_and_a_manually_stopped_worker() {
    let (f, _, token, _, _) = stall_fixture().await;
    let (requirement, worker) = start_stalled_fixture_worker(&f, &token, "SIMULATE_APPROVAL").await;
    wait_event(&f, worker, "approval", None).await;
    let expired = || chrono::Utc::now() + chrono::Duration::hours(2);
    scan_watchdog_at(&f, expired()).await;
    let view = view_of(&f, &requirement).await;
    assert!(view["tickets"][0]["stall_recoveries"].is_null());
    assert!(view["tickets"][0]["watchdog_warning"].is_null());

    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{worker}/conversation/interrupt"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    wait_event(&f, worker, "turn", Some("interrupted")).await;
    wait_for_worker_idle(&f, worker).await;
    let message = json!({
        "state":"waiting", "summary":"Waiting for a Git ref",
        "question":"Is the Git ref available?",
        "check":{"run":"git rev-parse refs/heads/for-watchdog-test","every_seconds":30,"timeout_minutes":10},
    });
    let token = token_of(&f, worker);
    let report = agent_call(&f, &token, "tendly_report", message).await;
    assert_ne!(report["isError"], true, "{report}");
    crate::conversations::say(&f.state, worker, "WAIT".into())
        .await
        .unwrap();
    scan_watchdog_at(&f, expired()).await;
    let view = view_of(&f, &requirement).await;
    assert_eq!(
        view["tickets"][0]["last_report"]["ask"]["check"]["status"],
        "watching"
    );
    assert!(view["tickets"][0]["stall_recoveries"].is_null());
    assert!(view["tickets"][0]["watchdog_warning"].is_null());

    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{worker}/stop"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // A later report must not make the stopped turn look recoverable.
    f.state
        .store
        .add_report(
            worker,
            NewReport {
                state: ReportState::Progress,
                summary: "Latest report",
                detail: None,
                question: None,
            },
        )
        .unwrap();
    scan_watchdog_at(&f, expired()).await;
    let view = view_of(&f, &requirement).await;
    assert!(!crate::agent::live(&f.state, worker));
    assert!(view["tickets"][0]["stall_recoveries"].is_null());
    assert!(view["tickets"][0]["watchdog_warning"].is_null());
    f.state.chats.shutdown().await;
}

async fn start_stalled_fixture_worker(f: &Fixture, token: &str, task: &str) -> (String, Uuid) {
    let mut work = ticket(f, "A", &[], "code");
    work["task"] = json!(task);
    let (requirement, _) = approved(f, token, json!([work])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(f, &requirement).await;
    let worker = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    (requirement, worker)
}

/// Pause or resume dispatch, as the drawer's menu does.
pub(super) async fn set_paused(f: &Fixture, paused: bool) {
    let mut settings = crate::scheduler::settings(&f.state);
    settings.paused = paused;
    crate::scheduler::save_settings(&f.state, &settings)
        .await
        .unwrap();
}

pub(super) async fn stop_idle(f: &Fixture, id: Uuid) {
    tokio::time::timeout(PATIENCE, async {
        while crate::conversations::stop_if_idle(&f.state, id)
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn paused_dispatch_starts_no_worker_resume_or_implied_brain_start_until_resumed() {
    let (f, brain, token, _, _) = stall_fixture().await;
    let (_, worker) = watchdog_worker(&f, &token).await;
    stop_idle(&f, worker).await;
    // As after a restart: the worker's last turn never finished.
    f.state
        .store
        .append_conversation_event(
            worker,
            json!({"type":"turn", "id": "dangling", "status":"running"}),
        )
        .unwrap();
    set_paused(&f, true).await;
    crate::worker_watchdog::sweep(
        &f.state,
        chrono::Duration::zero(),
        chrono::Duration::zero(),
        3,
        50,
    )
    .await
    .unwrap();
    for _ in 0..3 {
        crate::scheduler::pass(&f.state).await;
    }
    // A paused watchdog leaves the worker and its queue alone.
    assert!(!crate::agent::live(&f.state, worker));
    assert_eq!(crate::agent_sessions::activity(&f.state, worker), "stopped");
    let (code, queued) = call(
        f.app(),
        "GET",
        &format!("/api/sessions/{worker}/conversation/agent-queue"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{queued}");
    assert_eq!(queued, Value::Null);

    // Opening the stopped super agent's page implies a start: declined while
    // paused. The person's explicit start is not.
    stop_idle(&f, brain).await;
    let implied = format!("/api/sessions/{brain}/start?automatic=true");
    let (code, body) = call(f.app(), "POST", &implied, json!({})).await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("Dispatch is paused"), "{body}");
    assert!(!crate::agent::live(&f.state, brain));
    let (code, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/start"),
        json!({}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(crate::agent::live(&f.state, brain));
    // A session with no orchestration role is not dispatch: it still wakes.
    let plain = super::conversation_tests::new_chat(&f).await;
    stop_idle(&f, plain).await;
    let (code, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{plain}/start?automatic=true"),
        json!({}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(crate::agent::live(&f.state, plain));

    // Resumed, the next pass handles the queue as usual.
    set_paused(&f, false).await;
    crate::worker_watchdog::sweep(
        &f.state,
        chrono::Duration::zero(),
        chrono::Duration::zero(),
        3,
        50,
    )
    .await
    .unwrap();
    crate::scheduler::pass(&f.state).await;
    tokio::time::timeout(PATIENCE, async {
        while crate::agent_sessions::activity(&f.state, worker) != "idle" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let events = f.state.store.conversation(worker).unwrap().events;
    assert_eq!(
        events
            .iter()
            .filter(|event| event["role"] == "user"
                && event["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("Your turn was interrupted.")))
            .count(),
        1
    );
    let (_, queued) = call(
        f.app(),
        "GET",
        &format!("/api/sessions/{worker}/conversation/agent-queue"),
        Value::Null,
    )
    .await;
    assert_eq!(queued, Value::Null);
    stop_idle(&f, brain).await;
    let (code, body) = call(f.app(), "POST", &implied, json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(crate::agent::live(&f.state, brain));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn paused_dispatch_keeps_the_brain_from_starting_or_restarting_workers() {
    let (f, token, work, worker) = delivered_worker_fixture().await;
    assert!(!crate::agent::live(&f.state, worker));
    set_paused(&f, true).await;
    let message = json!({
        "action": "message", "session_id": worker, "text": "Legacy follow-up"
    });
    let refused = agent_call(&f, &token, "tendly_session", message.clone()).await;
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(
        refused.to_string().contains("Dispatch is paused"),
        "{refused}"
    );
    assert!(!crate::agent::live(&f.state, worker));
    let restart = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "restart", "ticket_id": work.id }),
    )
    .await;
    assert_eq!(restart["isError"], true, "{restart}");
    assert!(
        restart.to_string().contains("Dispatch is paused"),
        "{restart}"
    );
    assert_eq!(
        f.state.store.ticket(work.id).unwrap().unwrap().session_id,
        Some(worker)
    );

    set_paused(&f, false).await;
    let receipt = tool_text(&agent_call(&f, &token, "tendly_session", message).await);
    assert_eq!(receipt["delivery"], "delivered", "{receipt}");
    assert!(crate::agent::live(&f.state, worker));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn watchdog_reports_stale_progress_and_scope_drift_but_accepts_normal_progress() {
    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, worker) = watchdog_worker(&f, &token).await;
    let scan = |seconds| {
        crate::worker_watchdog::sweep(
            &f.state,
            chrono::Duration::seconds(seconds),
            chrono::Duration::hours(1),
            3,
            50,
        )
    };
    scan(1200).await.unwrap();
    let view = view_of(&f, &requirement).await;
    assert!(view["tickets"][0]["watchdog_warning"].is_null());
    assert!(view["tickets"][0]["last_progress_at"].is_string());

    scan(0).await.unwrap();
    let view = view_of(&f, &requirement).await;
    assert_eq!(
        view["tickets"][0]["watchdog_warning"],
        "Possibly stuck (no recent progress)"
    );
    let checkout = PathBuf::from(
        f.state
            .store
            .get_session(worker)
            .unwrap()
            .unwrap()
            .checkout_path
            .unwrap(),
    );
    std::fs::create_dir_all(checkout.join("src")).unwrap();
    std::fs::write(checkout.join("src/okay.rs"), "// progress").unwrap();
    scan(1200).await.unwrap();
    let view = view_of(&f, &requirement).await;
    assert!(view["tickets"][0]["watchdog_warning"].is_null());

    std::fs::write(checkout.join("outside.txt"), "outside scope").unwrap();
    scan(1200).await.unwrap();
    let view = view_of(&f, &requirement).await;
    assert_eq!(
        view["tickets"][0]["watchdog_warning"],
        "Possible scope drift"
    );
    wait_told(&f, brain, "outside.txt").await;
    assert!(crate::agent::live(&f.state, worker));
}

#[tokio::test]
async fn watchdog_ignores_files_brought_in_by_a_merge_but_still_reports_worker_drift() {
    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, worker) = watchdog_worker(&f, &token).await;
    let scan = || {
        crate::worker_watchdog::sweep(
            &f.state,
            chrono::Duration::seconds(1200),
            chrono::Duration::hours(1),
            3,
            50,
        )
    };
    let repo = f.path.join("repo");
    git(&repo, &["checkout", "-qb", "other-many-files"]);
    std::fs::create_dir_all(repo.join(".github/workflows")).unwrap();
    std::fs::write(repo.join(".github/workflows/check.yml"), "name: check\n").unwrap();
    std::fs::write(repo.join("Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::create_dir_all(repo.join("apps/web")).unwrap();
    for i in 0..20 {
        std::fs::write(repo.join(format!("apps/web/view_{i}.vue")), "<template/>\n").unwrap();
    }
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "many out-of-scope files"]);
    git(&repo, &["checkout", "-q", "main"]);

    let checkout = PathBuf::from(
        f.state
            .store
            .get_session(worker)
            .unwrap()
            .unwrap()
            .checkout_path
            .unwrap(),
    );
    std::fs::create_dir_all(checkout.join("src")).unwrap();
    std::fs::write(checkout.join("src/in_scope.rs"), "// in scope\n").unwrap();
    git(&checkout, &["add", "-A"]);
    git(&checkout, &["commit", "-qm", "worker in-scope change"]);
    git(&checkout, &["merge", "--no-edit", "other-many-files"]);

    scan().await.unwrap();
    let view = view_of(&f, &requirement).await;
    assert!(
        view["tickets"][0]["watchdog_warning"].is_null(),
        "merged branch files should not trigger scope drift: {view}"
    );

    std::fs::write(checkout.join("outside.txt"), "worker out-of-scope\n").unwrap();
    git(&checkout, &["add", "-A"]);
    git(&checkout, &["commit", "-qm", "worker out-of-scope change"]);
    scan().await.unwrap();
    let view = view_of(&f, &requirement).await;
    assert_eq!(
        view["tickets"][0]["watchdog_warning"],
        "Possible scope drift"
    );
    wait_told(&f, brain, "outside.txt").await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn brain_attachment_is_stored_previewed_and_sent_from_the_client_directory() {
    use super::conversation_tests::{chat_fixture, wait_event};

    let f = chat_fixture();
    let (status, brain) = call(
        f.app(),
        "POST",
        "/api/orchestrator/brains",
        json!({"provider":"codex", "endpoint_profile_id":f.endpoint("codex")}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{brain}");
    let id: Uuid = brain["id"].as_str().unwrap().parse().unwrap();
    let route = format!("/api/sessions/{id}/attachments");
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(1, 1, image::Rgb([255, 0, 0]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    let attachment_request = |method: &str, query: &str, bytes: Vec<u8>| {
        let request = Request::builder()
            .method(method)
            .uri(format!("{route}?{query}"))
            .header("host", "127.0.0.1:8787")
            .header("x-tendly-client", "web")
            .header("content-type", "application/octet-stream")
            .body(Body::from(bytes))
            .unwrap();
        f.app().oneshot(request)
    };
    let response = attachment_request("POST", "name=screenshot.png", png.clone())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let saved: Value = serde_json::from_slice(&bytes).unwrap();
    let relative = saved["path"].as_str().unwrap();
    let session = f.state.store.get_session(id).unwrap().unwrap();
    let cwd = crate::launch::prepare(&f.state, &session)
        .await
        .unwrap()
        .cwd;
    let absolute = cwd.join(relative);
    assert_eq!(
        cwd.parent(),
        Some(
            dunce::canonicalize(f.state.state_dir.join("brains"))
                .unwrap()
                .as_path()
        )
    );
    assert_eq!(
        std::path::Path::new(saved["absolute"].as_str().unwrap()),
        absolute.as_path()
    );
    assert_eq!(fs::read(&absolute).unwrap(), png);

    let response = attachment_request("GET", &format!("path={}", urlencoding(relative)), vec![])
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(
        to_bytes(response.into_body(), 1024 * 1024).await.unwrap(),
        png
    );

    fs::write(cwd.join("private.png"), &png).unwrap();
    for path in ["private.png", ".tendly-files/../private.png"] {
        let response = attachment_request("GET", &format!("path={}", urlencoding(path)), vec![])
            .await
            .unwrap();
        assert!(response.status().is_client_error());
    }
    let content = format!("Attached file in this working directory:\n- {relative}");
    assert_eq!(
        crate::workspace_io::session_message_images(&cwd, &content).collect::<Vec<_>>(),
        vec![(absolute, "image/png")]
    );
    let (status, receipt) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/message"),
        json!({"id":Uuid::new_v4(), "content":content}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{receipt}");
    let events = wait_event(&f, id, "turn", Some("completed")).await;
    assert!(
        events
            .iter()
            .any(|event| event["role"] == "user" && event["text"] == content)
    );
    f.state.chats.shutdown().await;
}

async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    tokio::time::timeout(PATIENCE, async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

#[tokio::test]
async fn a_ticket_reads_small_by_default_and_whole_only_when_asked() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (_brain, token) = brain_with_token(&f).await;
    // The longest task the ledger takes, in Chinese: three bytes a character.
    let task = "详细任务说明。".repeat(2_800);
    let output = "检查输出。".repeat(4_000);
    let planned = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "plan", "title": "One large ticket",
            "tickets": [{
                "key": "A", "title": "Ticket A", "task": task,
                "provider": "codex", "endpoint_id": f.endpoint("codex"),
                "deliverable": "conclusion",
                "acceptance": [{ "kind": "command", "label": "Results", "run": "true" }],
            }],
        }),
    )
    .await;
    assert_eq!(planned["isError"], false, "{planned}");
    let plan = tool_text(&planned);
    let requirement = plan["requirement_id"].clone();
    let ticket = plan["tickets"][0]["id"].clone();
    {
        let id = ticket.as_str().unwrap().parse().unwrap();
        let mut record = f.state.store.ticket(id).unwrap().unwrap();
        record.acceptance[0].output = Some(output.clone());
        f.state.store.update_ticket(&record).unwrap();
    }
    assert!(
        task.len() > agent::RESULT_BYTES,
        "the task alone is {} bytes",
        task.len()
    );

    let summary = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "get", "ticket_id": ticket }),
    )
    .await;
    // Timestamps are left out of the count: the clock's sub-second precision is
    // the platform's (microseconds on macOS, nanoseconds on Linux), and the four
    // in a read made it 12 bytes longer there than the budget allowed.
    let summary_bytes: usize = summary["content"][0]["text"]
        .as_str()
        .unwrap()
        .lines()
        .filter(|line| !line.contains("_at\":"))
        .map(|line| line.len() + 1)
        .sum();
    assert!(
        summary_bytes < 4_000,
        "a ticket read was {summary_bytes} bytes"
    );
    let row = tool_text(&summary);
    assert_eq!(row["tickets"][0]["key"], "A");
    assert_eq!(row["tickets"][0]["stage"], "draft");
    assert_eq!(row["tickets"][0]["task_chars"], task.chars().count());
    assert_eq!(
        row["tickets"][0]["task"].as_str().unwrap().chars().count(),
        200
    );
    assert_eq!(row["tickets"][0]["acceptance"][0]["status"], "pending");
    assert!(row["full_text"].as_str().unwrap().contains("fields"));

    let wide = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "get", "requirement_id": requirement }),
    )
    .await;
    let wide_bytes = wide["content"][0]["text"].as_str().unwrap().len();
    assert!(
        wide_bytes <= crate::orchestrator::QUERY_BUDGET,
        "a requirement read was {wide_bytes} bytes"
    );

    // Over the everyday cap, and exactly as it was written: what a caller
    // names in `fields` is never clipped.
    let full = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "get", "ticket_id": ticket, "fields": ["task", "acceptance_output"] }),
    )
    .await;
    let full_bytes = full["content"][0]["text"].as_str().unwrap().len();
    assert_eq!(full["isError"], false, "{}", full["content"][0]["text"]);
    let text = tool_text(&full);
    assert!(text.get("truncated").is_none(), "a full read was clipped");
    assert_eq!(text["task"], task);
    assert_eq!(text["acceptance_output"][0]["output"], output);
    assert!(full_bytes > task.len() + output.len());

    let details = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "get", "ticket_id": ticket, "fields": ["details"] }),
    )
    .await;
    let details_bytes = details["content"][0]["text"].as_str().unwrap().len();
    assert!(details_bytes > agent::RESULT_BYTES);
    assert!(tool_text(&details).get("truncated").is_none());

    println!(
        "tendly_ticket get: {summary_bytes} bytes for one ticket, {wide_bytes} bytes for its requirement, \
{full_bytes} bytes for the full task and acceptance output, {details_bytes} bytes for the whole record"
    );
}

/// Reading details is per brain: no field, page or filter reaches another
/// brain's ledger.
#[tokio::test]
async fn another_brains_requirement_is_not_readable_however_it_is_asked() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, token) = brain_with_token(&f).await;
    let planned = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "plan", "title": "Mine",
            "tickets": [{
                "key": "A", "title": "Ticket A", "task": "Do it",
                "provider": "codex", "endpoint_id": f.endpoint("codex"),
            }],
        }),
    )
    .await;
    let plan = tool_text(&planned);
    let requirement = plan["requirement_id"].clone();
    let ticket = plan["tickets"][0]["id"].clone();

    let other = f
        .state
        .store
        .create_session(brain.workspace_id, ProviderKind::ClaudeCode, "other brain")
        .unwrap();
    let (code, _) = call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{}/role", other.id),
        json!({ "role": "brain" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let other_token = running(&f, &other).await;

    for arguments in [
        json!({ "action": "get", "requirement_id": requirement }),
        json!({ "action": "get", "ticket_id": ticket }),
        json!({ "action": "get", "ticket_id": ticket, "fields": ["task"] }),
        json!({ "action": "get", "ticket_id": ticket, "fields": ["details"] }),
    ] {
        let refused = agent_call(&f, &other_token, "tendly_ticket", arguments.clone()).await;
        assert_eq!(refused["isError"], true, "{arguments}: {refused}");
        assert!(
            refused["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Requirement not found"),
            "{arguments}: {refused}"
        );
    }
    let listed = tool_text(
        &agent_call(
            &f,
            &other_token,
            "tendly_ticket",
            json!({ "action": "list" }),
        )
        .await,
    );
    assert_eq!(listed["requirements"], json!([]));

    // The brain that planned it still reads it, in both shapes.
    for arguments in [
        json!({ "action": "get", "requirement_id": requirement }),
        json!({ "action": "get", "ticket_id": ticket, "fields": ["task"] }),
    ] {
        let read = agent_call(&f, &token, "tendly_ticket", arguments.clone()).await;
        assert_eq!(read["isError"], false, "{arguments}: {read}");
    }
}

/// The native-chat count follows the workers the scheduler starts and stops:
/// each running worker is one, a cancelled ticket's worker is none, and the
/// brain the person stops is none either. Read through the same call the limit
/// check and the scheduling view use.
#[tokio::test]
async fn a_cancelled_ticket_frees_the_native_chat_place_its_worker_held() {
    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, ids) = approved(
        &f,
        &token,
        json!([
            ticket(&f, "A", &[], "conclusion"),
            ticket(&f, "B", &["A"], "conclusion")
        ]),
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
    let before = crate::conversations::chat_load(&f.state);
    assert_eq!(before.running, 2, "the brain and its worker: {before:?}");
    assert_eq!(before.activity.values().sum::<usize>(), before.running);

    let cancelled = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({ "action": "cancel", "ticket_id": ids["A"] }),
    )
    .await;
    assert_eq!(cancelled["isError"], false, "{cancelled}");
    let after = crate::conversations::chat_load(&f.state);
    assert_eq!(after.running, 1, "only the brain is left: {after:?}");
    assert!(!crate::agent::live(&f.state, worker));

    // The scheduling view the panel reads says the same number.
    let (code, settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{settings}");
    assert_eq!(settings["native_chats"]["running"], after.running);

    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/stop"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(crate::conversations::chat_load(&f.state).running, 0);
}

/// A restart replaces a worker: the old session's place is released before the
/// new one takes a place of its own, so a restart never counts twice.
#[tokio::test]
async fn restarting_a_ticket_frees_the_old_workers_place() {
    let (f, brain, token, _, second) = stall_fixture().await;
    let (requirement, ids) =
        approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let old: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, old, "turn", Some("completed")).await;
    assert_eq!(crate::conversations::chat_load(&f.state).running, 2);

    let (code, restarted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{}/restart", ids["A"]),
        json!({ "endpoint_id": second["id"] }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{restarted}");
    let new: Uuid = restarted["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(new, old);
    wait_event(&f, new, "turn", Some("completed")).await;
    let load = crate::conversations::chat_load(&f.state);
    assert_eq!(load.running, 2, "the brain and the new worker: {load:?}");
    assert!(crate::agent::live(&f.state, brain));
    assert!(!crate::agent::live(&f.state, old));
    assert!(crate::agent::live(&f.state, new));
    f.state.chats.shutdown().await;
    assert_eq!(crate::conversations::chat_load(&f.state).running, 0);
}

/// Tokens come only from what the clients reported, summed over every worker
/// session the ticket has had and the reviewers they started, and a worker
/// that reports nothing is named.
#[tokio::test]
async fn a_tickets_tokens_sum_every_worker_session_and_name_the_unmeasured_ones() {
    use super::conversation_tests::wait_event;
    let (f, brain, token, _, second) = stall_fixture().await;
    let (requirement, ids) =
        approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let old: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, old, "turn", Some("completed")).await;
    let usage_path = format!("/api/orchestrator/usage?brain_session_id={brain}");
    let tokens = |body: &Value| body["tickets"][&ids["A"]].clone();
    let (code, before) = call(f.app(), "GET", &usage_path, Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{before}");
    let base_old = tokens(&before);

    for event in [
        json!({"type":"usage","turn":{"input":1000,"output":200,"cached":400}}),
        // A context reading is not a turn's cost.
        json!({"type":"usage","input_tokens":777,"context_tokens":777}),
    ] {
        f.state.store.append_conversation_event(old, event).unwrap();
    }
    let (code, restarted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{}/restart", ids["A"]),
        json!({ "endpoint_id": second["id"] }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{restarted}");
    let new: Uuid = restarted["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(new, old);
    wait_event(&f, new, "turn", Some("completed")).await;
    f.state
        .store
        .append_conversation_event(
            new,
            json!({"type":"usage","turn":{"input":30,"output":4,"cached":0}}),
        )
        .unwrap();
    let (_, after_restart) = call(f.app(), "GET", &usage_path, Value::Null).await;
    let summed = tokens(&after_restart);
    assert_eq!(summed["sessions"], 2, "{summed}");
    assert_eq!(summed["available"], true);
    // The old worker's 1000/200 and the new one's 30/4, whatever else the
    // fixture's own client reported before them.
    let fixture_input = base_old["input"].as_u64().unwrap_or(0);
    let fixture_output = base_old["output"].as_u64().unwrap_or(0);
    assert!(
        summed["input"].as_u64().unwrap() >= 1030 + fixture_input,
        "{summed}"
    );
    assert!(
        summed["output"].as_u64().unwrap() >= 204 + fixture_output,
        "{summed}"
    );
    assert_eq!(
        summed["total"].as_u64().unwrap(),
        summed["input"].as_u64().unwrap() + summed["output"].as_u64().unwrap()
    );

    // A terminal-mode worker in its history is named, not guessed at.
    let workspace = f
        .state
        .store
        .get_session(old)
        .unwrap()
        .unwrap()
        .workspace_id;
    let terminal = f
        .state
        .store
        .create_session(workspace, ProviderKind::Codex, "terminal worker")
        .unwrap();
    let mut record = f
        .state
        .store
        .ticket(ids["A"].parse().unwrap())
        .unwrap()
        .unwrap();
    let mut restart = record.restarts[0].clone();
    restart.from_session_id = Some(terminal.id);
    record.restarts.push(restart);
    f.state.store.update_ticket(&record).unwrap();
    let (_, mixed) = call(f.app(), "GET", &usage_path, Value::Null).await;
    let mixed = tokens(&mixed);
    assert_eq!(mixed["sessions"], 3, "{mixed}");
    assert_eq!(mixed["input"], summed["input"], "unmeasured adds nothing");
    let unmeasured = mixed["unmeasured"].as_array().unwrap();
    assert!(
        unmeasured.iter().any(
            |u| u["session_id"] == terminal.id.to_string() && u["reason"] == "terminal_session"
        ),
        "{mixed}"
    );
    assert!(mixed.get("today").is_none(), "asked for no day: {mixed}");

    // Asked from the start of a day, every report this test stored is in it;
    // asked from an hour ahead, none is, and nothing is guessed either way.
    let day = |since: chrono::DateTime<chrono::Utc>| {
        format!(
            "{usage_path}&since={}",
            since
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                .replace('+', "%2B")
        )
    };
    let start = chrono::Utc::now() - chrono::Duration::hours(1);
    let (code, today) = call(f.app(), "GET", &day(start), Value::Null).await;
    assert_eq!(code, StatusCode::OK, "{today}");
    let today = tokens(&today)["today"].clone();
    assert_eq!(today["available"], true, "{today}");
    assert_eq!(today["input"], summed["input"], "{today}");
    assert_eq!(today["total"], summed["total"], "{today}");
    assert_eq!(today["undated"], 0, "{today}");
    let ahead = chrono::Utc::now() + chrono::Duration::hours(1);
    let (_, later) = call(f.app(), "GET", &day(ahead), Value::Null).await;
    assert_eq!(tokens(&later)["today"]["total"], 0, "{later}");
    let (code, bad) = call(
        f.app(),
        "GET",
        &format!("{usage_path}&since=yesterday"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{bad}");

    // A reviewer the worker started is part of what the ticket cost, and its
    // share is said apart; a session of any other role under it is not.
    let reviewer = f
        .state
        .store
        .create_session(workspace, ProviderKind::ClaudeCode, "reviewer")
        .unwrap();
    let helper = f
        .state
        .store
        .create_session(workspace, ProviderKind::ClaudeCode, "helper")
        .unwrap();
    for (child, role) in [
        (reviewer.id, Some(tendly_domain::AgentRole::Reviewer)),
        (helper.id, None),
    ] {
        f.state.store.set_agent_parent(child, new).unwrap();
        f.state.store.set_session_role(child, role).unwrap();
        f.state
            .store
            .append_conversation_event(
                child,
                json!({"type":"usage","turn":{"input":5000,"output":60,"cached":4000}}),
            )
            .unwrap();
    }
    let (_, reviewed) = call(f.app(), "GET", &usage_path, Value::Null).await;
    let reviewed = tokens(&reviewed);
    assert_eq!(reviewed["sessions"], 4, "{reviewed}");
    assert_eq!(
        reviewed["input"].as_u64().unwrap(),
        mixed["input"].as_u64().unwrap() + 5000,
        "{reviewed}"
    );
    assert_eq!(
        reviewed["output"].as_u64().unwrap(),
        mixed["output"].as_u64().unwrap() + 60,
        "{reviewed}"
    );
    assert_eq!(
        reviewed["review"],
        json!({"input":5000,"output":60,"cached":4000,"total":5060,"sessions":1}),
        "{reviewed}"
    );
}

#[tokio::test]
async fn brain_message_by_session_id_keeps_legacy_receipt_links() {
    use tendly_domain::{AgentRole, Ref, RefKind, Restart};

    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, ids) =
        approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let ticket_id: Uuid = ids["A"].parse().unwrap();
    let store = &f.state.store;
    let mut work = store.ticket(ticket_id).unwrap().unwrap();
    let old = store
        .create_session(work.workspace_id, ProviderKind::Codex, "Previous worker")
        .unwrap()
        .id;
    let current = super::conversation_tests::new_chat(&f).await;
    for id in [old, current] {
        store.set_agent_parent(id, brain).unwrap();
        store.set_session_role(id, Some(AgentRole::Worker)).unwrap();
    }
    work.stage = TicketStage::Running;
    work.session_id = Some(old);
    store.update_ticket(&work).unwrap();
    work.session_id = Some(current);
    work.restarts.push(Restart {
        from_session_id: Some(old),
        from_provider: ProviderKind::Codex,
        from_endpoint_id: None,
        to_session_id: current,
        to_provider: ProviderKind::Codex,
        to_endpoint_id: None,
        by: "person".into(),
        reason: None,
        at: chrono::Utc::now(),
    });
    store.update_ticket(&work).unwrap();

    let ticket_ref = Ref::uuid(RefKind::Ticket, ticket_id);
    let parked = tool_text(&agent_call(&f, &token, "tendly_session", json!({
        "action": "message", "target_ref": Ref::uuid(RefKind::Session, current), "text": "Park this"
    })).await);
    assert_eq!(parked["delivery"], "parked");
    assert!(!crate::agent::live(&f.state, current));

    for (id, recipient, target, delivery, link, neighbor) in [
        (
            ticket_id,
            current,
            ticket_ref.clone(),
            "delivered",
            "previous_session_id",
            old,
        ),
        (
            current,
            current,
            ticket_ref,
            "delivered",
            "previous_session_id",
            old,
        ),
        (
            old,
            old,
            Ref::uuid(RefKind::Session, old),
            "closed",
            "next_session_id",
            current,
        ),
    ] {
        let message_id = Uuid::new_v4();
        let receipt = tool_text(&agent_call(&f, &token, "tendly_session", json!({
            "action": "message", "session_id": id, "text": "Follow up", "message_id": message_id
        })).await);
        assert_eq!(receipt["id"], json!(recipient), "{receipt}");
        assert_eq!(receipt["message_id"], json!(message_id));
        assert_eq!(receipt["ticket_id"], json!(ticket_id));
        assert_eq!(receipt["requirement_id"], json!(requirement));
        assert_eq!(receipt["current_session_id"], json!(current));
        assert_eq!(receipt[link], json!(neighbor));
        assert_eq!(receipt["refs"]["target_ref"], json!(target));
        assert_eq!(
            receipt["refs"]["source_ref"],
            json!(Ref::uuid(RefKind::Session, brain))
        );
        assert_eq!(
            receipt["session_ref"],
            json!(Ref::uuid(RefKind::Session, recipient))
        );
        assert_eq!(receipt["delivery"], delivery);
        if delivery == "delivered" {
            assert!(crate::agent::live(&f.state, current));
            wait_for_worker_idle(&f, current).await;
            f.state.chats.stop(current).await.unwrap();
            assert!(!crate::agent::live(&f.state, current));
        }
    }
    f.state.chats.shutdown().await;
}

async fn delivered_worker_fixture() -> (Fixture, String, tendly_domain::Ticket, Uuid) {
    use tendly_domain::AgentRole;

    let (f, brain, token, _, _) = stall_fixture().await;
    let (_, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let ticket_id: Uuid = ids["A"].parse().unwrap();
    let worker = super::conversation_tests::new_chat(&f).await;
    let store = &f.state.store;
    store.set_agent_parent(worker, brain).unwrap();
    store
        .set_session_role(worker, Some(AgentRole::Worker))
        .unwrap();
    let mut work = store.ticket(ticket_id).unwrap().unwrap();
    work.session_id = Some(worker);
    work.stage = TicketStage::Review;
    store.update_ticket(&work).unwrap();
    work.stage = TicketStage::Delivered;
    store.update_ticket(&work).unwrap();
    (f, token, work, worker)
}

#[tokio::test]
async fn brain_message_after_delivery_resumes_worker_only_by_legacy_session_id() {
    use tendly_domain::{Ref, RefKind};

    let (f, token, work, worker) = delivered_worker_fixture().await;
    assert!(!crate::agent::live(&f.state, worker));

    let ticket_ref = Ref::uuid(RefKind::Ticket, work.id);
    let session_ref = Ref::uuid(RefKind::Session, worker);
    for target_ref in [&ticket_ref, &session_ref] {
        let receipt = tool_text(
            &agent_call(
                &f,
                &token,
                "tendly_session",
                json!({
                    "action": "message", "target_ref": target_ref, "text": "Explicit follow-up"
                }),
            )
            .await,
        );
        assert_eq!(receipt["target_ref"], json!(target_ref), "{receipt}");
        assert_eq!(receipt["session_ref"], json!(session_ref), "{receipt}");
        assert_eq!(receipt["delivery"], "closed", "{receipt}");
        assert_eq!(receipt["sent"], false, "{receipt}");
        assert!(!crate::agent::live(&f.state, worker));
    }

    let invalid = agent_call(
        &f,
        &token,
        "tendly_session",
        json!({
            "action": "message", "session_id": worker, "text": "Legacy follow-up",
            "message_id": "invalid"
        }),
    )
    .await;
    assert_eq!(invalid["isError"], true, "{invalid}");
    assert!(
        invalid.to_string().contains("Invalid message_id"),
        "{invalid}"
    );
    assert!(!crate::agent::live(&f.state, worker));

    let message_id = Uuid::new_v4();
    let receipt = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_session",
            json!({
                "action": "message", "session_id": worker, "text": "Legacy follow-up",
                "message_id": message_id
            }),
        )
        .await,
    );
    assert_eq!(receipt["delivery"], "delivered", "{receipt}");
    assert_eq!(receipt["sent"], true, "{receipt}");
    assert_eq!(receipt["id"], json!(worker), "{receipt}");
    assert_eq!(receipt["message_id"], json!(message_id), "{receipt}");
    assert_eq!(receipt["ticket_id"], json!(work.id), "{receipt}");
    assert_eq!(receipt["ticket_ref"], json!(ticket_ref), "{receipt}");
    assert_eq!(
        receipt["requirement_id"],
        json!(work.requirement_id),
        "{receipt}"
    );
    assert_eq!(receipt["current_session_id"], json!(worker), "{receipt}");
    assert!(crate::agent::live(&f.state, worker));
    wait_for_worker_idle(&f, worker).await;
    assert_eq!(
        f.state.store.ticket(work.id).unwrap().unwrap().stage,
        TicketStage::Delivered
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn brain_message_after_delivery_queues_once_while_the_worker_is_busy() {
    use tendly_domain::{Ref, RefKind};

    let (f, token, work, worker) = delivered_worker_fixture().await;
    crate::conversations::say(&f.state, worker, "WAIT".into())
        .await
        .unwrap();
    wait_event(&f, worker, "turn", Some("running")).await;

    let message_id = Uuid::new_v4();
    let args = json!({
        "action": "message", "session_id": worker, "text": "After the busy turn",
        "message_id": message_id
    });
    let mut receipt = tool_text(&agent_call(&f, &token, "tendly_session", args.clone()).await);
    assert_eq!(receipt["delivery"], "queued", "{receipt}");
    assert_eq!(receipt["sent"], false, "{receipt}");
    assert_eq!(receipt["id"], json!(worker), "{receipt}");
    assert_eq!(receipt["message_id"], json!(message_id), "{receipt}");
    assert_eq!(receipt["ticket_id"], json!(work.id), "{receipt}");
    receipt["duplicate"] = json!(true);
    assert_eq!(
        tool_text(&agent_call(&f, &token, "tendly_session", args.clone()).await),
        receipt
    );
    let mut changed = args.clone();
    changed["text"] = json!("Different follow-up");
    let conflict = agent_call(&f, &token, "tendly_session", changed).await;
    assert_eq!(conflict["isError"], true, "{conflict}");
    assert!(conflict.to_string().contains("already used"), "{conflict}");

    let conflict = agent_call(
        &f,
        &token,
        "tendly_session",
        json!({
            "action": "message", "target_ref": Ref::uuid(RefKind::Ticket, work.id),
            "text": args["text"], "message_id": message_id
        }),
    )
    .await;
    assert_eq!(conflict["isError"], true, "{conflict}");
    assert!(conflict.to_string().contains("already used"), "{conflict}");

    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{worker}/conversation/interrupt"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_for_message_delivery(&f, message_id).await;
    wait_event(&f, worker, "turn", Some("completed")).await;
    wait_for_worker_idle(&f, worker).await;
    assert_eq!(
        tool_text(&agent_call(&f, &token, "tendly_session", args).await),
        receipt
    );
    crate::conversations::drain_agent_queue(&f.state).await;
    let events = f.state.store.conversation(worker).unwrap().events;
    let messages: Vec<_> = events
        .iter()
        .filter(|event| event["role"] == "user" && event["refs"]["source_ref"]["kind"] == "session")
        .collect();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert_eq!(messages[0]["id"], json!(message_id), "{messages:?}");
    assert_eq!(
        f.state.store.ticket(work.id).unwrap().unwrap().stage,
        TicketStage::Delivered
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn brain_message_does_not_resume_cancelled_or_detached_workers() {
    use tendly_domain::{Ref, RefKind};

    for stage in [TicketStage::Cancelled, TicketStage::Delivered] {
        let (f, token, mut work, worker) = delivered_worker_fixture().await;
        crate::conversations::say(&f.state, worker, "WAIT".into())
            .await
            .unwrap();
        wait_event(&f, worker, "turn", Some("running")).await;

        let message_id = Uuid::new_v4();
        let queued = tool_text(
            &agent_call(
                &f,
                &token,
                "tendly_session",
                json!({
                    "action": "message", "session_id": worker, "text": "Queued before change",
                    "message_id": message_id
                }),
            )
            .await,
        );
        assert_eq!(queued["delivery"], "queued", "{queued}");
        work.stage = stage;
        if stage == TicketStage::Delivered {
            work.session_id = Some(super::conversation_tests::new_chat(&f).await);
        }
        f.state.store.update_ticket(&work).unwrap();
        f.state.chats.stop(worker).await.unwrap();
        crate::conversations::drain_agent_queue(&f.state).await;
        let status = f
            .state
            .store
            .message_status(&Ref::uuid(RefKind::Message, message_id))
            .unwrap()
            .unwrap();
        assert_eq!(status["delivery"], "closed", "{stage:?}: {status}");

        let receipt = tool_text(
            &agent_call(
                &f,
                &token,
                "tendly_session",
                json!({
                    "action": "message", "session_id": worker, "text": "After the change"
                }),
            )
            .await,
        );
        assert_eq!(receipt["delivery"], "closed", "{stage:?}: {receipt}");
        assert!(!crate::agent::live(&f.state, worker), "{stage:?}");
        f.state.chats.shutdown().await;
    }
}

#[tokio::test]
async fn brain_message_by_target_ref_keeps_message_id_and_replays_a_parked_receipt() {
    use tendly_domain::{Ref, RefKind};

    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, token) = brain_with_token(&f).await;
    let (_, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let target = Ref::uuid(RefKind::Ticket, ids["A"].parse::<Uuid>().unwrap());
    let message_id = Uuid::new_v4();
    let args = json!({
        "action": "message", "target_ref": target, "text": "Queue before dispatch", "message_id": message_id
    });
    let response = agent_call(&f, &token, "tendly_session", args.clone()).await;
    let mut receipt = tool_text(&response);
    assert_eq!(receipt["id"], json!(message_id), "{receipt}");
    assert_eq!(receipt["message_id"], json!(message_id));
    assert_eq!(receipt["refs"]["target_ref"], json!(target));
    assert_eq!(
        receipt["refs"]["source_ref"],
        json!(Ref::uuid(RefKind::Session, brain.id))
    );
    assert_eq!(receipt["session_ref"], Value::Null);
    assert_eq!(receipt["delivery"], "parked");
    assert!(receipt.get("ticket_id").is_none());
    let replay = tool_text(&agent_call(&f, &token, "tendly_session", args).await);
    receipt["duplicate"] = json!(true);
    assert_eq!(replay, receipt);
}

#[tokio::test]
async fn ticket_messages_acknowledge_busy_steering_and_follow_a_replacement_once() {
    use super::conversation_tests::wait_event;
    use tendly_domain::{Ref, RefKind};

    let (f, brain, token, _, next_endpoint) = stall_fixture().await;
    let (requirement, ids) =
        approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let ticket_id: Uuid = ids["A"].parse().unwrap();
    let target = Ref::uuid(RefKind::Ticket, ticket_id);
    let parked_id = Uuid::new_v4();
    let (status, parked) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/conversation/message"),
        json!({"id":parked_id,"target_ref":target,"content":"Input before the worker starts"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{parked}");
    assert_eq!(parked["delivery"], "parked");
    assert_eq!(parked["session_ref"], Value::Null);
    crate::scheduler::pass(&f.state).await;
    let old = f
        .state
        .store
        .ticket(ticket_id)
        .unwrap()
        .unwrap()
        .session_id
        .unwrap();
    wait_event(&f, old, "turn", Some("completed")).await;
    wait_for_message_delivery(&f, parked_id).await;
    let parked_id = parked_id.to_string();
    assert!(
        f.state
            .store
            .conversation(old)
            .unwrap()
            .events
            .iter()
            .any(|event| event["id"] == parked_id)
    );
    wait_for_worker_idle(&f, old).await;
    crate::conversations::say(&f.state, old, "WAIT".into())
        .await
        .unwrap();

    let message_id = Uuid::new_v4();
    let body = json!({"id": message_id, "content": "Continue with the new input"});
    let path = format!("/api/sessions/{old}/conversation/message");
    let (status, queued) = call(f.app(), "POST", &path, body.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{queued}");
    assert_eq!(queued["delivery"], "queued");
    assert_eq!(queued["target_ref"], json!(target));
    assert_eq!(queued["refs"]["source_ref"], json!(Ref::person()));
    assert_eq!(queued["refs"]["supersedes"], Value::Null);

    let pinned_id = Uuid::new_v4();
    let old_ref = Ref::uuid(RefKind::Session, old);
    let pinned = json!({"id":pinned_id,"content":"For this worker only","target_ref":old_ref});
    let (status, receipt) = call(f.app(), "POST", &path, pinned.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{receipt}");
    assert_eq!(receipt["delivery"], "queued");
    assert_eq!(receipt["target_ref"], json!(old_ref));

    let mcp_pinned_id = Uuid::new_v4();
    let receipt = tool_text(&agent_call(&f, &token, "tendly_session", json!({
        "action":"message", "target_ref":old_ref, "message_id":mcp_pinned_id, "text":"Pinned through MCP"
    })).await);
    assert_eq!(receipt["delivery"], "queued", "{receipt}");
    assert_eq!(receipt["target_ref"], json!(old_ref));

    let steered = tool_text(&agent_call(&f, &token, "tendly_session", json!({
        "action": "message", "target_ref":target.to_string(), "mode":"steer", "text":"While you work",
    })).await);
    assert_eq!(steered["delivery"], "steered", "{steered}");
    assert_eq!(
        steered["refs"]["source_ref"],
        json!(Ref::uuid(RefKind::Session, brain))
    );

    let (status, restarted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_id}/restart"),
        json!({"endpoint_id":next_endpoint["id"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{restarted}");
    let next = f
        .state
        .store
        .ticket(ticket_id)
        .unwrap()
        .unwrap()
        .session_id
        .unwrap();
    assert_ne!(next, old);
    wait_event(&f, next, "turn", Some("completed")).await;
    wait_for_worker_idle(&f, next).await;

    let (status, replay) = call(f.app(), "POST", &path, body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{replay}");
    assert_eq!(replay["message_id"], json!(message_id));
    assert_eq!(replay["duplicate"], true);
    let (status, replay) = call(f.app(), "POST", &path, pinned).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{replay}");
    assert_eq!(replay["duplicate"], true);
    assert_eq!(replay["target_ref"], json!(old_ref));
    let (_, closed) = call(
        f.app(),
        "POST",
        &path,
        json!({"id":Uuid::new_v4(),"content":"Stale session"}),
    )
    .await;
    assert_eq!(closed["delivery"], "closed");
    for _ in 0..2 {
        crate::scheduler::pass(&f.state).await;
    }
    let received = f.state.store.conversation(next).unwrap().events;
    for id in [pinned_id, mcp_pinned_id] {
        let reference = Ref::uuid(RefKind::Message, id);
        let status = f.state.store.message_status(&reference).unwrap().unwrap();
        assert_eq!(status["delivery"], "closed");
        assert!(!received.iter().any(|event| event["id"] == id.to_string()));
    }
    let id = message_id.to_string();
    assert_eq!(
        received
            .iter()
            .filter(|event| event["role"] == "user" && event["id"] == id)
            .count(),
        1
    );
    assert!(
        !f.state
            .store
            .conversation(old)
            .unwrap()
            .events
            .iter()
            .any(|event| event["id"] == id)
    );
    let message = Ref::uuid(RefKind::Message, message_id);
    let (status, detail) = call(
        f.app(),
        "GET",
        &format!("/api/orchestrator/brains/{brain}/objects/{message}?detail=true"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["message"]["delivery"], "delivered");
    assert_eq!(
        detail["message"]["replaces_session"],
        json!(Ref::uuid(RefKind::Session, old))
    );
    assert_eq!(
        detail["message"]["session_ref"],
        json!(Ref::uuid(RefKind::Session, next))
    );
    assert_eq!(detail["object"]["requirement_ref"]["id"], requirement);

    let (other, other_token) = brain_with_token(&f).await;
    let (status, _) = call(
        f.app(),
        "GET",
        &format!(
            "/api/orchestrator/brains/{}/objects/{message}?detail=true",
            other.id
        ),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{}/conversation/message", other.id),
        json!({"id":Uuid::new_v4(), "target_ref":target, "content":"Out-of-scope target"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let refused = agent_call(
        &f,
        &other_token,
        "tendly_session",
        json!({
            "action":"message", "target_ref":target, "text":"A different brain may not route here"
        }),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    f.state.chats.shutdown().await;
}

/// A message the person sent to a ticket by mistake can be taken back while
/// Tendly still holds it, and then never reaches the worker; one the worker
/// already has stays delivered (docs/super-agent.md, 投递提示规则).
#[tokio::test]
async fn the_person_withdraws_a_parked_ticket_message_before_the_worker_starts() {
    use super::conversation_tests::wait_event;
    use tendly_domain::{Ref, RefKind};

    let (f, brain, token, _, _) = stall_fixture().await;
    let (_, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let ticket_id: Uuid = ids["A"].parse().unwrap();
    let target = Ref::uuid(RefKind::Ticket, ticket_id);
    let send = |id: Uuid, content: &str| {
        let (app, body) = (
            f.app(),
            json!({"id": id, "target_ref": target, "content": content}),
        );
        let path = format!("/api/sessions/{brain}/conversation/message");
        async move { call(app, "POST", &path, body).await }
    };
    let wrong = Uuid::new_v4();
    let (status, parked) = send(wrong, "A new question meant for the brain").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{parked}");
    assert_eq!(parked["delivery"], "parked");
    let recent = format!("/api/orchestrator/brains/{brain}/recent-refs");
    let (_, listed) = call(f.app(), "GET", &recent, Value::Null).await;
    assert_eq!(listed["refs"][0]["ref"], json!(target), "{listed}");

    let withdraw = |brain: Uuid, id: Uuid| {
        let (app, path) = (
            f.app(),
            format!("/api/orchestrator/brains/{brain}/messages/{id}/withdraw"),
        );
        async move { call(app, "POST", &path, Value::Null).await }
    };
    // Another brain cannot reach this ledger's messages.
    let (other, _) = brain_with_token(&f).await;
    let (status, _) = withdraw(other.id, wrong).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, taken) = withdraw(brain, wrong).await;
    assert_eq!(status, StatusCode::OK, "{taken}");
    assert_eq!(taken["withdrawn"], true);
    assert_eq!(taken["delivery"], "withdrawn");
    let reference = Ref::uuid(RefKind::Message, wrong);
    let stored = f.state.store.message_status(&reference).unwrap().unwrap();
    assert_eq!(stored["delivery"], "closed", "{stored}");
    assert_eq!(stored["reason"], "Withdrawn by the person");
    // Asking again says the same.
    let (_, again) = withdraw(brain, wrong).await;
    assert_eq!(again["withdrawn"], true);
    // A withdrawn message no longer makes its ticket "recently addressed".
    let (_, listed) = call(f.app(), "GET", &recent, Value::Null).await;
    assert_eq!(listed["refs"], json!([]), "{listed}");
    let kept = Uuid::new_v4();
    let (status, _) = send(kept, "Meant for the worker").await;
    assert_eq!(status, StatusCode::ACCEPTED);

    // The worker starts and reads only the message that was kept.
    crate::scheduler::pass(&f.state).await;
    let worker = f
        .state
        .store
        .ticket(ticket_id)
        .unwrap()
        .unwrap()
        .session_id
        .unwrap();
    wait_event(&f, worker, "turn", Some("completed")).await;
    wait_for_message_delivery(&f, kept).await;
    let events = f.state.store.conversation(worker).unwrap().events;
    assert!(events.iter().any(|event| event["id"] == kept.to_string()));
    assert!(!events.iter().any(|event| event["id"] == wrong.to_string()));
    let stored = f.state.store.message_status(&reference).unwrap().unwrap();
    assert_eq!(stored["delivery"], "closed", "{stored}");

    // Delivered is delivered: it is not pretended back.
    let (status, late) = withdraw(brain, kept).await;
    assert_eq!(status, StatusCode::OK, "{late}");
    assert_eq!(late["withdrawn"], false);
    assert_eq!(late["delivery"], "delivered");

    // A message the brain itself sent is not the person's to withdraw.
    let from_brain = Uuid::new_v4();
    tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_session",
            json!({"action": "message", "target_ref": target, "text": "From the brain", "message_id": from_brain}),
        )
        .await,
    );
    let (status, _) = withdraw(brain, from_brain).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    f.state.chats.shutdown().await;
}

/// A message to a ticket is asked after in the chat it was written in: the
/// ledger answers for it, and an ID given up there reaches no ticket.
#[tokio::test]
async fn conversations_settle_a_ticket_message_by_its_id() {
    use tendly_domain::{Ref, RefKind};

    let (f, brain, token, _, _) = stall_fixture().await;
    let (_, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let target = Ref::uuid(RefKind::Ticket, ids["A"].parse().unwrap());
    let messages = format!("/api/sessions/{brain}/conversation/message");
    let send = |id: Uuid| {
        let body = json!({"id": id, "target_ref": target, "content": "For the ticket"});
        call(f.app(), "POST", &messages, body)
    };
    let (parked, lost) = (Uuid::new_v4(), Uuid::new_v4());
    assert_eq!(send(parked).await.0, StatusCode::ACCEPTED);
    let release = async |id: Uuid| {
        let path = format!("{messages}/{id}/release");
        call(f.app(), "POST", &path, Value::Null).await.1
    };
    let found = release(parked).await;
    assert_eq!(found["state"], "arrived", "{found}");
    assert_eq!(found["delivery"], "parked");
    assert_eq!(send(parked).await.1["duplicate"], true);

    let withdraw = format!("/api/orchestrator/brains/{brain}/messages/{parked}/withdraw");
    call(f.app(), "POST", &withdraw, Value::Null).await;
    let found = release(parked).await;
    assert_eq!(found["state"], "closed", "{found}");
    assert_eq!(found["reason"], "Withdrawn by the person");

    assert_eq!(release(lost).await["state"], "absent");
    let (status, refused) = send(lost).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let reference = Ref::uuid(RefKind::Message, lost);
    assert!(f.state.store.message_status(&reference).unwrap().is_none());
    f.state.chats.shutdown().await;
}

/// The ledger answers for a message only in the chat it was written in or is
/// for. Anywhere else its ID is one nobody knows.
#[tokio::test]
async fn conversations_answer_only_for_their_own_messages() {
    use tendly_domain::{Ref, RefKind};

    let (f, brain, token, _, _) = stall_fixture().await;
    let (_, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let target = Ref::uuid(RefKind::Ticket, ids["A"].parse().unwrap());
    let ask = async |chat: Uuid, id: Uuid| {
        let path = format!("/api/sessions/{chat}/conversation/message/{id}");
        let (_, read) = call(f.app(), "GET", &path, Value::Null).await;
        let (_, released) = call(f.app(), "POST", &format!("{path}/release"), Value::Null).await;
        assert_eq!(read, released);
        read
    };
    let messages = format!("/api/sessions/{brain}/conversation/message");
    let (to_ticket, to_brain, from_brain) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    for body in [
        json!({"id": to_ticket, "target_ref": target, "content": "For the ticket"}),
        json!({"id": to_brain, "content": "For the brain"}),
    ] {
        let (status, receipt) = call(f.app(), "POST", &messages, body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{receipt}");
    }
    let sent = agent_call(
        &f,
        &token,
        "tendly_session",
        json!({"action": "message", "target_ref": target, "text": "From the brain", "message_id": from_brain}),
    )
    .await;
    assert_eq!(tool_text(&sent)["message_id"], json!(from_brain));

    let plain = super::conversation_tests::new_chat(&f).await;
    let (other, _) = brain_with_token(&f).await;
    for id in [to_ticket, to_brain, from_brain] {
        assert_eq!(ask(brain, id).await["state"], "arrived");
        for stranger in [plain, other.id] {
            let found = ask(stranger, id).await;
            assert_eq!(found["state"], "absent", "{found}");
            assert!(found["delivery"].is_null() && found["reason"].is_null());
        }
    }

    // The ticket's worker has the two that are for it, still held or not.
    let mut entry = f.state.store.ticket(target.uuid_id().unwrap()).unwrap();
    let entry = entry.as_mut().unwrap();
    let worker = match entry.session_id {
        Some(worker) => worker,
        None => {
            let worker = super::conversation_tests::new_chat(&f).await;
            entry.stage = TicketStage::Running;
            entry.session_id = Some(worker);
            f.state.store.update_ticket(entry).unwrap();
            worker
        }
    };
    assert_eq!(ask(worker, to_ticket).await["state"], "arrived");
    assert_eq!(ask(worker, from_brain).await["state"], "arrived");
    assert_eq!(ask(worker, to_brain).await["state"], "absent");

    // Handed off, the chat it was written in still knows it.
    f.state.store.hand_off_brain(brain, other.id).unwrap();
    for id in [to_ticket, to_brain, from_brain] {
        assert_eq!(ask(brain, id).await["state"], "arrived");
    }
    f.state.chats.shutdown().await;
}

/// After a handoff, what is written in the successor's chat is its own: the
/// predecessor knows only what was sent before.
#[tokio::test]
async fn a_handed_off_brain_does_not_know_its_successors_messages() {
    use tendly_domain::{Ref, RefKind};

    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, ids) =
        approved(&f, &token, json!([ticket(&f, "OLD", &[], "conclusion")])).await;
    let old_ticket = Ref::uuid(RefKind::Ticket, ids["OLD"].parse().unwrap());
    let requirement = Ref::uuid(RefKind::Requirement, requirement.parse().unwrap());
    let write = async |chat: Uuid, target: &Ref| {
        let id = Uuid::new_v4();
        let path = format!("/api/sessions/{chat}/conversation/message");
        let body = json!({"id": id, "target_ref": target, "content": "Written here"});
        let (status, receipt) = call(f.app(), "POST", &path, body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{receipt}");
        id
    };
    let ask = async |chat: Uuid, id: Uuid| {
        let path = format!("/api/sessions/{chat}/conversation/message/{id}");
        let (_, read) = call(f.app(), "GET", &path, Value::Null).await;
        let (_, released) = call(f.app(), "POST", &format!("{path}/release"), Value::Null).await;
        assert_eq!(read, released);
        read["state"].as_str().unwrap().to_owned()
    };
    let before = [
        write(brain, &old_ticket).await,
        write(brain, &requirement).await,
    ];

    let (next, next_token) = brain_with_token(&f).await;
    f.state.store.hand_off_brain(brain, next.id).unwrap();
    let (_, ids) = approved(
        &f,
        &next_token,
        json!([ticket(&f, "NEW", &[], "conclusion")]),
    )
    .await;
    let new_ticket = Ref::uuid(RefKind::Ticket, ids["NEW"].parse().unwrap());
    let after = [
        write(next.id, &new_ticket).await,
        write(next.id, &old_ticket).await,
        write(next.id, &requirement).await,
    ];

    // Handed on once more, the last one knows them all.
    let (last, _) = brain_with_token(&f).await;
    f.state.store.hand_off_brain(next.id, last.id).unwrap();
    for id in before {
        for chat in [brain, next.id, last.id] {
            assert_eq!(ask(chat, id).await, "arrived");
        }
    }
    for id in after {
        assert_eq!(ask(brain, id).await, "absent");
        for chat in [next.id, last.id] {
            assert_eq!(ask(chat, id).await, "arrived");
        }
    }
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn recent_refs_list_the_objects_the_person_last_addressed_from_the_brain() {
    use tendly_domain::{Ref, RefKind};

    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, token) = brain_with_token(&f).await;
    let (requirement, ids) = approved(
        &f,
        &token,
        json!([
            ticket(&f, "A", &[], "conclusion"),
            ticket(&f, "B", &[], "conclusion"),
            ticket(&f, "C", &[], "conclusion")
        ]),
    )
    .await;
    let path = format!("/api/orchestrator/brains/{}/recent-refs", brain.id);
    let (status, empty) = call(f.app(), "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["refs"], json!([]));

    let a = Ref::uuid(RefKind::Ticket, ids["A"].parse().unwrap());
    let b = Ref::uuid(RefKind::Ticket, ids["B"].parse().unwrap());
    let c = Ref::uuid(RefKind::Ticket, ids["C"].parse().unwrap());
    let r = Ref::uuid(RefKind::Requirement, requirement.parse().unwrap());
    for target in [&c, &a, &r, &b, &a] {
        let (status, receipt) = call(
            f.app(),
            "POST",
            &format!("/api/sessions/{}/conversation/message", brain.id),
            json!({"id": Uuid::new_v4(), "target_ref": target, "content": "note"}),
        )
        .await;
        assert!(status.is_success(), "{receipt}");
    }
    let (status, recent) = call(f.app(), "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{recent}");
    let refs: Vec<Value> = recent["refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["ref"].clone())
        .collect();
    // Newest first, each object once, at most three; C fell off the end.
    assert_eq!(refs, vec![json!(a), json!(b), json!(r)], "{recent}");
    assert_eq!(recent["refs"][0]["name"], "A · Ticket A");
    assert!(recent["refs"][0]["state"].is_string());

    // Another brain sees none of them.
    let (other, _) = brain_with_token(&f).await;
    let (_, foreign) = call(
        f.app(),
        "GET",
        &format!("/api/orchestrator/brains/{}/recent-refs", other.id),
        Value::Null,
    )
    .await;
    assert_eq!(foreign["refs"], json!([]));
}

#[tokio::test]
async fn a_person_references_tickets_without_changing_the_recipient() {
    use tendly_domain::{Ref, RefKind};

    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, token) = brain_with_token(&f).await;
    let (requirement, ids) = approved(
        &f,
        &token,
        json!([
            ticket(&f, "A", &[], "conclusion"),
            ticket(&f, "B", &[], "conclusion")
        ]),
    )
    .await;
    let a = Ref::uuid(RefKind::Ticket, ids["A"].parse().unwrap());
    let b = Ref::uuid(RefKind::Ticket, ids["B"].parse().unwrap());
    let r = Ref::uuid(RefKind::Requirement, requirement.parse().unwrap());
    let path = format!("/api/sessions/{}/conversation/message", brain.id);

    // The client's names count for nothing: the snapshot comes from the ledger.
    let id = Uuid::new_v4();
    let (status, receipt) = call(
        f.app(),
        "POST",
        &path,
        json!({"id": id, "content": "Write the doc A needs", "mentions": [a, r, a]}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{receipt}");
    // Still addressed to the brain itself.
    assert_eq!(
        receipt["target_ref"],
        json!(Ref::uuid(RefKind::Session, brain.id))
    );
    let event = f
        .state
        .store
        .object_event(&Ref::uuid(RefKind::Message, id))
        .unwrap()
        .unwrap();
    let mentions = event.payload["mentions"].as_array().expect("mentions");
    assert_eq!(mentions.len(), 2, "each object once: {}", event.payload);
    assert_eq!(mentions[0]["ref"], json!(a));
    assert_eq!(mentions[0]["key"], "A");
    assert_eq!(mentions[0]["title"], "Ticket A");
    assert!(mentions[0]["state"].is_string());
    assert_eq!(mentions[0]["requirement_ref"], json!(r));
    assert_eq!(mentions[1]["ref"], json!(r));
    assert!(mentions[1].get("key").is_none());

    // At most four, only tickets and requirements, only this brain's.
    let (status, _) = call(
        f.app(),
        "POST",
        &path,
        json!({"id": Uuid::new_v4(), "content": "x", "mentions": [a, b, r,
            Ref::uuid(RefKind::Ticket, Uuid::new_v4()), Ref::uuid(RefKind::Ticket, Uuid::new_v4())]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(
        f.app(),
        "POST",
        &path,
        json!({"id": Uuid::new_v4(), "content": "x",
            "mentions": [Ref::uuid(RefKind::Session, brain.id)]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (other, _) = brain_with_token(&f).await;
    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{}/conversation/message", other.id),
        json!({"id": Uuid::new_v4(), "content": "x", "mentions": [a]}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_question_offers_replies_a_command_and_a_check_that_answers_it_when_done() {
    let (f, brain, token, _, _) = stall_fixture().await;
    set_brain_window(&f, 0).await;
    let (requirement, _) = approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    super::conversation_tests::wait_event(&f, worker, "turn", Some("completed")).await;
    let worker_token = token_of(&f, worker);
    let ask = |extras: Value| {
        let mut arguments = json!({
            "state": "waiting", "summary": "Needs the tag pushed",
            "question": "Push the tag, then tell me"
        });
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extras.as_object().unwrap().clone());
        arguments
    };

    // Extras go only with a question, and a check is held to reading.
    let refused = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        json!({ "state": "progress", "summary": "x", "options": ["A"] }),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    let refused = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        ask(json!({ "check": { "run": "git push origin v9" } })),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");

    let check =
        json!({ "run": "git rev-parse --verify refs/tags/answer-ux-v9", "every_seconds": 30 });
    let first = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        ask(json!({
            "options": ["Done", "Skip"],
            "command": "git push origin refs/tags/answer-ux-v9",
            "check": check,
        })),
    )
    .await;
    assert_eq!(first["isError"], false, "{first}");
    wait_told(&f, brain, "Replies offered: Done / Skip").await;
    assert!(brain_told(&f, brain, "no answer is needed for that"));
    let view = view_of(&f, &requirement).await;
    let shown = &view["tickets"][0]["last_report"]["ask"];
    assert_eq!(shown["options"], json!(["Done", "Skip"]), "{view}");
    assert_eq!(shown["command"], "git push origin refs/tags/answer-ux-v9");
    assert_eq!(shown["check"]["status"], "watching");

    // Not done yet: it runs once and waits for its next turn.
    crate::report_asks::sweep(&f.state).await.unwrap();
    let view = view_of(&f, &requirement).await;
    let shown = &view["tickets"][0]["last_report"]["ask"];
    assert_eq!(shown["check"]["status"], "watching", "{shown}");
    assert_eq!(shown["check"]["runs"], 1, "{shown}");
    assert!(shown["answer"].is_null());

    // A newer question stops the old check; the tag now exists, so its own check answers it.
    git(&f.path.join("repo"), &["tag", "answer-ux-v9"]);
    let second = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        ask(json!({ "check": check })),
    )
    .await;
    assert_eq!(second["isError"], false, "{second}");
    crate::report_asks::sweep(&f.state).await.unwrap();
    let view = view_of(&f, &requirement).await;
    let shown = &view["tickets"][0]["last_report"]["ask"];
    assert_eq!(shown["check"]["status"], "met", "{shown}");
    assert_eq!(shown["answer"]["by"], "auto", "{shown}");
    let told = |words: &str| {
        f.state
            .store
            .conversation(worker)
            .unwrap()
            .events
            .iter()
            .any(|event| {
                event["role"] == "user"
                    && event["text"]
                        .as_str()
                        .is_some_and(|text| text.contains(words))
            })
    };
    tokio::time::timeout(PATIENCE, async {
        while !told("Tendly detected it automatically") {
            crate::conversations::drain_agent_queue(&f.state).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the worker is told the work is done");
    wait_for_worker_idle(&f, worker).await;

    // A plain question the brain answers shows that the brain answered it.
    let third = agent_call(&f, &worker_token, "tendly_report",
        json!({ "state": "waiting", "summary": "Pick", "question": "A or B?", "options": ["A", "B"] })).await;
    assert_eq!(third["isError"], false, "{third}");
    let receipt = tool_text(
        &agent_call(
            &f,
            &token,
            "tendly_session",
            json!({ "action": "message", "session_id": worker, "text": "A, as the person said" }),
        )
        .await,
    );
    assert!(receipt["delivery"].is_string(), "{receipt}");
    let view = view_of(&f, &requirement).await;
    let answer = &view["tickets"][0]["last_report"]["ask"]["answer"];
    assert_eq!(answer["by"], "brain", "{view}");
    assert_eq!(answer["text"], "A, as the person said");
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_workers_progress_note_and_worktree_reach_the_worker_that_replaces_it() {
    let (f, _brain, token, _first, spare) = stall_fixture().await;
    let (requirement, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "code")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let old: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, old, "turn", Some("completed")).await;
    let old_token = token_of(&f, old);
    let old_checkout = f
        .state
        .store
        .get_session(old)
        .unwrap()
        .unwrap()
        .checkout_path
        .expect("an isolated worker has a worktree");
    // Work that is on disk but not committed: the next worker must be shown it.
    std::fs::write(Path::new(&old_checkout).join("half-done.txt"), "wip").unwrap();

    // The tool offers the note, and a report may carry it.
    let tools = tools_of(&f, &old_token).await;
    let report_tool = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "tendly_report")
        .unwrap();
    assert!(
        report_tool["inputSchema"]["properties"]["notes"]["properties"]["uncommitted"].is_object()
    );
    let first = agent_call(
        &f,
        &old_token,
        "tendly_report",
        json!({ "state": "progress", "summary": "Read the code", "notes": {
            "done": "Read crates/server/src/scheduler.rs; the plan is a new table",
            "current": "Writing half-done.txt",
            "next": "Wire it into restart",
            "findings": "Decision: keep the note in Tendly state, not in the worktree",
        }}),
    )
    .await;
    assert_eq!(first["isError"], false, "{first}");
    assert_eq!(tool_text(&first)["notes_revision"], 1);
    // A field left out keeps its text; an empty one clears it.
    let second = agent_call(
        &f,
        &old_token,
        "tendly_report",
        json!({ "state": "progress", "summary": "Started writing", "notes": {
            "current": "Wiring restart", "uncommitted": "half-done.txt: placeholder, not working", "next": "" }}),
    )
    .await;
    assert_eq!(tool_text(&second)["notes_revision"], 2, "{second}");
    let ticket_id: Uuid = ids["A"].parse().unwrap();
    let note = f.state.store.progress_note(ticket_id).unwrap().unwrap();
    assert_eq!(
        note.done,
        "Read crates/server/src/scheduler.rs; the plan is a new table"
    );
    assert_eq!(note.current, "Wiring restart");
    assert_eq!(note.next, "");
    assert_eq!(note.session_id, Some(old));
    let view = view_of(&f, &requirement).await;
    assert_eq!(
        view["tickets"][0]["progress_note"]["current"],
        "Wiring restart"
    );
    assert_eq!(view["tickets"][0]["progress_note"]["revision"], 2);

    // Bad notes are refused whole, and do not touch the stored note or add a report.
    let reports = f.state.store.reports(old, 50).unwrap().len();
    for notes in [
        json!({ "plan": "x" }),
        json!({}),
        json!({ "done": 3 }),
        json!({ "done": "x".repeat(crate::progress_notes::FIELD_LIMIT + 1) }),
        json!({ "done": "token sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789" }),
    ] {
        let refused = agent_call(
            &f,
            &old_token,
            "tendly_report",
            json!({ "state": "progress", "summary": "x", "notes": notes }),
        )
        .await;
        assert_eq!(refused["isError"], true, "{refused}");
    }
    assert_eq!(f.state.store.reports(old, 50).unwrap().len(), reports);
    assert_eq!(
        f.state
            .store
            .progress_note(ticket_id)
            .unwrap()
            .unwrap()
            .revision,
        2
    );

    // A restart on another endpoint: the new worker's first message carries the note,
    // the worktree as it stands, and the instruction to take over and not rewrite.
    let (code, restarted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{}/restart", ids["A"]),
        json!({ "endpoint_id": spare["id"] }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{restarted}");
    let new: Uuid = restarted["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(new, old);
    assert_eq!(
        f.state
            .store
            .get_session(new)
            .unwrap()
            .unwrap()
            .checkout_path
            .as_deref(),
        Some(old_checkout.as_str()),
        "the same worktree"
    );
    let events = wait_event(&f, new, "message", None).await;
    let prompt = events
        .iter()
        .find(|event| event["role"] == "user")
        .and_then(|event| event["text"].as_str())
        .expect("the new worker receives its first message");
    assert!(prompt.len() <= crate::conversations::MAX_MESSAGE_BYTES);
    for expected in [
        "Handoff from the earlier worker",
        "Read crates/server/src/scheduler.rs; the plan is a new table",
        "Wiring restart",
        "Decision: keep the note in Tendly state",
        "half-done.txt: placeholder, not working",
        "$ git status --short --branch",
        "?? half-done.txt",
        "Do not redo or rewrite work that is already in the worktree",
    ] {
        assert!(
            prompt.contains(expected),
            "missing {expected:?} in {prompt}"
        );
    }
    assert!(!prompt.contains("\nNext:"), "a cleared field is not listed");
    // The replaced worker can no longer write the ticket's note.
    let late = agent_call(
        &f,
        &old_token,
        "tendly_report",
        json!({ "state": "progress", "summary": "late", "notes": { "done": "stale" } }),
    )
    .await;
    assert_eq!(late["isError"], true, "{late}");
    assert_eq!(
        f.state
            .store
            .progress_note(ticket_id)
            .unwrap()
            .unwrap()
            .done,
        "Read crates/server/src/scheduler.rs; the plan is a new table"
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn risk_tiers_gate_automatic_delivery_and_manual_overrides() {
    let (f, _, token, _, _) = stall_fixture().await;
    let mut r1 = ticket(&f, "R1", &[], "file");
    r1["acceptance"] = json!([{"kind": "file", "label": "Artifact", "path": "artifact.txt"}]);
    std::fs::write(f.path.join("repo/artifact.txt"), "verified").unwrap();
    let mut r2 = ticket(&f, "R2", &[], "external");
    r2["risk"] = json!("R0");
    r2["acceptance"] =
        json!([{"kind": "file", "label": "Read-back", "path": "missing-readback.txt"}]);
    let mut r3 = ticket(&f, "R3", &[], "conclusion");
    r3["risk"] = json!("R3");
    let mut hold = ticket(&f, "HOLD", &[], "conclusion");
    hold["acceptance"] = json!([{"kind": "person", "label": "Look at the screenshot"}]);
    let (req, ids) = approved(
        &f,
        &token,
        json!([ticket(&f, "R0", &[], "conclusion"), r1, r2, r3, hold]),
    )
    .await;
    let view = view_of(&f, &req).await;
    assert_eq!(view["requirement"]["risk"]["tier"], "R3");
    assert_eq!(view["tickets"][2]["risk"]["source"], "rule");
    assert_eq!(view["tickets"][2]["risk"]["tier"], "R2");

    let r2 = &ids["R2"];
    let lower = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "update", "ticket_id": r2, "changes": {"risk": "R1"}
        }),
    )
    .await;
    assert_eq!(lower["isError"], true, "{lower}");
    let risk_url = format!("/api/orchestrator/tickets/{r2}/risk");
    assert_eq!(
        call(f.app(), "PUT", &risk_url, json!({"risk": "R1"}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (status, lowered) = call(
        f.app(),
        "PUT",
        &risk_url,
        json!({
            "risk": "R1", "reason": "Sandbox operation"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{lowered}");
    let change = lowered["tickets"][2]["risk"]["history"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(change["by"], "person");
    assert_eq!(change["from"], "R2");
    assert_eq!(change["reason"], "Sandbox operation");
    let edit = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({
            "action": "update", "ticket_id": r2,
            "changes": {"title": "Updated sandbox operation", "deliverable": "external"}
        }),
    )
    .await;
    assert_eq!(edit["isError"], false, "{edit}");
    assert_eq!(view_of(&f, &req).await["tickets"][2]["risk"]["tier"], "R1");
    assert_eq!(
        call(f.app(), "PUT", &risk_url, json!({"risk": "R2"}))
            .await
            .0,
        StatusCode::OK
    );

    for key in ["R0", "R1", "R2", "R3", "HOLD"] {
        set_stage(&f, &json!(ids[key]), TicketStage::Review);
        if key != "R1" {
            crate::orchestrator::evaluate_ticket(&f.state, ids[key].parse().unwrap(), false)
                .await
                .unwrap();
        }
    }
    crate::orchestrator::evaluate_ticket(&f.state, ids["R1"].parse().unwrap(), false)
        .await
        .unwrap();
    let view = view_of(&f, &req).await;
    for index in [0, 1] {
        assert_eq!(view["tickets"][index]["stage"], "delivered");
    }
    for index in [2, 3, 4] {
        assert_eq!(view["tickets"][index]["stage"], "review");
    }
    let accept_url = |key: &str| format!("/api/orchestrator/tickets/{}/accept", ids[key]);
    assert_eq!(
        call(f.app(), "POST", &accept_url("R2"), json!({"force": true}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (status, partial) = call(
        f.app(),
        "POST",
        &accept_url("R2"),
        json!({
            "force": true, "reason": "Read-back checked manually"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{partial}");
    assert_eq!(partial["requirement"]["partially_accepted"], true);
    assert_eq!(
        partial["requirement"]["overrides"][0]["reason"],
        "Read-back checked manually"
    );

    assert_eq!(
        call(
            f.app(),
            "POST",
            &accept_url("R3"),
            json!({
                "force": true, "reason": "Regression rollback"
            })
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let emergency = format!("/api/orchestrator/requirements/{req}/emergency-release");
    assert_eq!(
        call(
            f.app(),
            "POST",
            &emergency,
            json!({"reason": "Regression rollback"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (status, released) = call(
        f.app(),
        "POST",
        &emergency,
        json!({
            "reason": "Regression rollback", "confirmed": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{released}");
    assert_eq!(released["tickets"][3]["stage"], "delivered");
    assert_eq!(released["tickets"][3]["forced"]["emergency"], true);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_restart_without_a_note_still_shows_the_worktree_and_a_huge_note_is_cut_to_its_budget() {
    let (f, _brain, token, _first, spare) = stall_fixture().await;
    let mut big = ticket(&f, "A", &[], "code");
    big["task"] = json!("x".repeat(9_000));
    let (requirement, ids) = approved(&f, &token, json!([big])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let old: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, old, "turn", Some("completed")).await;

    // No note was ever written: the first message says so and still has the git state.
    let (code, restarted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{}/restart", ids["A"]),
        json!({ "endpoint_id": spare["id"] }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{restarted}");
    let middle: Uuid = restarted["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let events = wait_event(&f, middle, "message", None).await;
    let prompt = events
        .iter()
        .find(|event| event["role"] == "user")
        .and_then(|event| event["text"].as_str())
        .unwrap();
    assert!(prompt.contains("It left no progress note"), "{prompt}");
    assert!(prompt.contains("$ git status --short --branch"));
    wait_event(&f, middle, "turn", Some("completed")).await;

    // Five full fields are more than the handoff may take: each is cut, and the message fits.
    let middle_token = token_of(&f, middle);
    let field = |character: &str| character.repeat(crate::progress_notes::FIELD_LIMIT);
    let result = agent_call(
        &f,
        &middle_token,
        "tendly_report",
        json!({ "state": "progress", "summary": "Lots to say", "notes": {
            "done": field("甲"), "current": field("乙"), "next": field("丙"),
            "findings": field("丁"), "uncommitted": field("戊") }}),
    )
    .await;
    assert_eq!(result["isError"], false, "{result}");
    let (code, restarted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{}/restart", ids["A"]),
        json!({ "endpoint_id": spare["id"] }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{restarted}");
    let last: Uuid = restarted["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let events = wait_event(&f, last, "message", None).await;
    let prompt = events
        .iter()
        .find(|event| event["role"] == "user")
        .and_then(|event| event["text"].as_str())
        .unwrap();
    assert!(
        prompt.len() <= crate::conversations::MAX_MESSAGE_BYTES,
        "{}",
        prompt.len()
    );
    assert!(prompt.contains("bytes cut]"));
    for character in ['甲', '乙', '丙', '丁', '戊'] {
        assert!(prompt.contains(character), "{character} was dropped");
    }
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn disabling_auto_delivery_during_review_adds_a_person_condition() {
    let (f, _, token, _, _) = stall_fixture().await;
    let mut artifact = ticket(&f, "A", &[], "file");
    artifact["acceptance"] = json!([{"kind": "file", "label": "Artifact", "path": "artifact.txt"}]);
    std::fs::write(f.path.join("repo/artifact.txt"), "verified").unwrap();
    let (_, ids) = approved(&f, &token, json!([artifact])).await;
    let id = ids["A"].parse().unwrap();
    set_stage(&f, &json!(ids["A"]), TicketStage::Review);
    let store = &f.state.store;
    assert_eq!(store.ticket(id).unwrap().unwrap().acceptance.len(), 1);
    assert_eq!(
        call(
            f.app(),
            "PUT",
            "/api/preferences",
            json!({"auto_deliver_low_risk": false})
        )
        .await
        .0,
        StatusCode::OK
    );
    crate::orchestrator::evaluate_ticket(&f.state, id, false)
        .await
        .unwrap();
    let updated = store.ticket(id).unwrap().unwrap();
    assert_eq!(updated.stage, TicketStage::Review);
    assert!(updated.acceptance[0].met);
    assert_eq!(
        updated.acceptance[1].check,
        tendly_domain::AcceptanceCheck::Person
    );
    assert!(!updated.acceptance[1].met);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn native_worker_four_obeys_only_configured_slot_limits() {
    let (mut f, _, token, _, _) = stall_fixture().await;
    let (source, _) = f.native_source(ProviderKind::Codex, vec![]);
    let (code, profile) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles/import-native",
        json!({"source_id":source, "name":"Codex Plus", "confirmed_shared_config":true}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{profile}");
    let id = profile["id"].as_str().unwrap();
    let tickets = ["A", "B", "C", "D"].map(|key| {
        let mut plan = pinned_ticket(&f, key, "conclusion");
        plan["endpoint_id"] = json!(id);
        plan
    });
    let (requirement, _) = approved(&f, &token, json!(tickets)).await;
    let path = "/api/orchestrator/settings";
    for (settings, kind) in [
        (json!({"slots":3}), "global_slots"),
        (json!({"slots":16,"per_requirement":3}), "requirement_slots"),
        (
            json!({"slots":16,"per_endpoint":{(id):3}}),
            "endpoint_slots",
        ),
        (
            json!({"slots":16,"per_endpoint":{(id):10},"account_soft_limit":3}),
            "account_slots",
        ),
    ] {
        let (code, saved) = call(f.app(), "PUT", path, settings).await;
        assert_eq!(code, StatusCode::OK, "{saved}");
        crate::scheduler::pass(&f.state).await;
        let view = view_of(&f, &requirement).await;
        let last = &view["tickets"][3];
        assert_eq!(last["stage"], "queued", "{last}");
        let wait = &last["waiting_for"];
        assert_eq!(wait["kind"], kind, "{last}");
        assert_eq!(wait["used"], 3);
        assert_eq!(wait["limit"], 3);
    }
    let (_, settings) = call(f.app(), "GET", path, Value::Null).await;
    let load = settings["endpoint_load"]
        .as_array()
        .unwrap()
        .iter()
        .find(|load| load["id"] == id)
        .unwrap();
    assert_eq!(load["soft_limit"], 10);
    assert_eq!(load["account_limit"], 3);
    assert_eq!(load["account_running"], 3);

    // Clearing the account limit wakes the queue without freeing any worker.
    let (code, saved) = call(
        f.app(),
        "PUT",
        path,
        json!({"slots":16,"per_endpoint":{(id):10},"account_soft_limit":null}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{saved}");
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let last = &view["tickets"][3];
    assert_eq!(last["stage"], "running", "{last}");
    assert!(last["waiting_for"].is_null());
    let (_, settings) = call(f.app(), "GET", path, Value::Null).await;
    assert_eq!(settings["account_soft_limit"], Value::Null);
    assert_eq!(settings["slots_in_use"]["by_endpoint"][id], 4);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn account_slots_count_other_profiles_of_the_same_sign_in_only_when_configured() {
    let (mut f, _, token, _, _) = stall_fixture().await;
    let (source, _) = f.native_source(ProviderKind::Codex, vec![]);
    let (_, profile) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles/import-native",
        json!({"source_id":source, "name":"Codex Plus", "confirmed_shared_config":true}),
    )
    .await;
    let id: Uuid = profile["id"].as_str().unwrap().parse().unwrap();
    let mut plan = pinned_ticket(&f, "D", "conclusion");
    plan["endpoint_id"] = json!(id);
    let (_, ids) = approved(&f, &token, json!([plan])).await;
    let queued = f
        .state
        .store
        .ticket(ids["D"].parse().unwrap())
        .unwrap()
        .unwrap();
    let mut pool = crate::endpoint_routing::Pool::load(&f.state).await.unwrap();
    // Model two profiles sharing one sign-in without creating duplicate native imports.
    let mut alias = pool.profiles.iter().find(|p| p.id == id).unwrap().clone();
    alias.id = Uuid::new_v4();
    // A reviewer on the account counts like a worker.
    for (endpoint, work) in [
        (id, crate::slots::Work::Worker),
        (id, crate::slots::Work::Review),
        (alias.id, crate::slots::Work::Worker),
    ] {
        let mut running = queued.clone();
        running.id = Uuid::new_v4();
        running.stage = TicketStage::Running;
        running.endpoint_id = Some(endpoint);
        pool.running.push(crate::slots::Holder::new(
            &running,
            work,
            running.endpoint_id,
        ));
    }
    pool.profiles.push(alias);
    let settings = crate::scheduler::settings(&f.state);
    assert_eq!(settings.account_soft_limit, None);
    let preferred = HashMap::new();
    let select = |limits| {
        crate::endpoint_routing::select(&f.state, &queued, limits, &pool, &preferred, None)
    };
    assert_eq!(select(&settings).await.unwrap().profile.unwrap().id, id);
    let limited = crate::scheduler::Settings {
        account_soft_limit: Some(3),
        ..Default::default()
    };
    let wait = select(&limited).await.unwrap().waiting.unwrap();
    assert_eq!(wait.kind, "account_slots");
    assert_eq!(wait.used, Some(3));
    assert!(wait.reason.contains("account_soft_limit"));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn dispatch_uses_ordered_fallbacks_when_the_primary_reaches_its_worker_limit() {
    let (f, _, token, primary, spare) = stall_fixture().await;
    let (status, last) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name":"Last resort","provider":"codex","environment":{"FIXTURE_AUTH":{"kind":"literal","value":"third"}}}),
    ).await;
    assert_eq!(status, StatusCode::CREATED, "{last}");
    let primary_id = primary["id"].as_str().unwrap();
    let spare_id = spare["id"].as_str().unwrap();
    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({"slots":4,"per_endpoint":{(primary_id):1,(spare_id):1}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut preferred = ticket(&f, "SPREAD", &[], "conclusion");
    preferred["fallback_endpoints"] = json!([spare["id"], last["id"]]);
    preferred["providers"] = json!(["codex"]);
    let (requirement, _) = approved(
        &f,
        &token,
        json!([
            pinned_ticket(&f, "PRIMARY", "conclusion"),
            preferred,
            pinned_ticket(&f, "WAIT", "conclusion")
        ]),
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let tickets = view["tickets"].as_array().unwrap();
    assert_eq!(tickets[0]["endpoint_id"], primary["id"]);
    assert_eq!(tickets[1]["endpoint_id"], spare["id"]);
    assert_eq!(tickets[1]["dispatch_switch"]["endpoint_id"], spare["id"]);
    assert_eq!(tickets[1]["fallback_options"][0]["id"], last["id"]);
    assert_eq!(tickets[2]["stage"], "queued");
    // A full endpoint is a place in the queue, not a failure: no `blocked`,
    // no start error, and the reason names what it waits for.
    assert_eq!(tickets[2]["blocked"], Value::Null, "{view}");
    assert_eq!(tickets[2]["start_error"], Value::Null, "{view}");
    let waiting_for = &tickets[2]["waiting_for"];
    assert_eq!(waiting_for["kind"], "endpoint_slots", "{view}");
    assert_eq!(waiting_for["position"], 1, "{view}");
    assert!(
        waiting_for["reason"]
            .as_str()
            .unwrap()
            .contains("concurrency is full"),
        "{view}"
    );
    assert_eq!(waiting_for["limit"].as_u64(), waiting_for["used"].as_u64());
    // The ticket that runs, or one that is not queued, waits for nothing.
    assert_eq!(tickets[0]["waiting_for"], Value::Null, "{view}");
    let (_, settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    let load = settings["endpoint_load"]
        .as_array()
        .unwrap()
        .iter()
        .find(|load| load["id"] == spare["id"])
        .unwrap();
    assert_eq!(load["running"], 1);
    assert_eq!(load["soft_limit"], 1);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_restart_whose_worktree_cannot_be_handed_on_says_so_and_still_carries_the_note() {
    let (f, _brain, token, _first, spare) = stall_fixture().await;
    let (requirement, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "code")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let old: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, old, "turn", Some("completed")).await;
    let result = agent_call(
        &f,
        &token_of(&f, old),
        "tendly_report",
        json!({ "state": "progress", "summary": "Mapped it", "notes": {
            "findings": "The restart code is in orchestrator.rs; edit continuation there" }}),
    )
    .await;
    assert_eq!(result["isError"], false, "{result}");
    let old_checkout = f
        .state
        .store
        .get_session(old)
        .unwrap()
        .unwrap()
        .checkout_path;

    // The worker's session record goes away (archived, then deleted), taking the
    // ticket's link to its worktree with it.
    f.state.chats.stop(old).await.unwrap();
    f.state.store.set_session_archived(old, true).unwrap();
    let (code, body) = call(
        f.app(),
        "DELETE",
        &format!("/api/sessions/{old}"),
        json!(null),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT, "{body}");
    // Simulate an older Tendly installation that allowed the deletion.
    assert!(f.state.store.delete_session(old).unwrap());
    let (code, restarted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{}/restart", ids["A"]),
        json!({ "endpoint_id": spare["id"] }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{restarted}");
    let new: Uuid = restarted["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let session = f.state.store.get_session(new).unwrap().unwrap();
    assert_ne!(session.checkout_path, old_checkout, "a new worktree");
    let events = wait_event(&f, new, "message", None).await;
    let prompt = events
        .iter()
        .find(|event| event["role"] == "user")
        .and_then(|event| event["text"].as_str())
        .unwrap();
    assert!(
        prompt.contains("uncommitted changes are NOT here"),
        "{prompt}"
    );
    assert!(!prompt.contains("Its work, if any, is in this directory"));
    assert!(prompt.contains("edit continuation there"));
    // Its worktree is not the new worker's, so no git summary is claimed for it.
    assert!(!prompt.contains("$ git status"), "{prompt}");
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn ready_commit_touching_sensitive_paths_raises_the_tier_before_delivery() {
    let (f, brain, token, _, _) = stall_fixture().await;
    let (_, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let id = ids["A"].parse().unwrap();
    let store = &f.state.store;
    let workspace = store.get_session(brain).unwrap().unwrap().workspace_id;
    let repo = f.path.join("repo");
    let base = String::from_utf8(
        std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&repo)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    std::fs::create_dir_all(repo.join("migrations")).unwrap();
    std::fs::write(repo.join("migrations/new.sql"), "SELECT 1;").unwrap();
    git(&repo, &["add", "migrations/new.sql"]);
    git(&repo, &["commit", "-qm", "Sensitive change"]);
    store
        .set_sensitive_paths(workspace, &["migrations/".to_owned()])
        .unwrap();
    let worker = store
        .create_session(workspace, ProviderKind::Codex, "Worker")
        .unwrap();
    let mut entry = store.ticket(id).unwrap().unwrap();
    entry.stage = TicketStage::Running;
    entry.session_id = Some(worker.id);
    entry.review_base = Some(base);
    entry.risk_record = None;
    store.update_ticket(&entry).unwrap();
    assert_eq!(entry.tier(), tendly_domain::RiskTier::R0);
    store
        .add_report(
            worker.id,
            NewReport {
                state: ReportState::Ready,
                summary: "Committed the change",
                detail: None,
                question: None,
            },
        )
        .unwrap();
    process_ready(&f, worker.id).await;
    let updated = store.ticket(id).unwrap().unwrap();
    assert_eq!(updated.stage, TicketStage::Review);
    assert_eq!(updated.tier(), tendly_domain::RiskTier::R2);
    assert_eq!(updated.risk().paths, ["migrations/new.sql"]);
    assert!(
        updated
            .acceptance
            .iter()
            .any(|c| c.check == tendly_domain::AcceptanceCheck::Review)
    );
    let mut lowered = updated;
    let mut risk = lowered.risk();
    risk.set_by_person(
        tendly_domain::RiskTier::R1,
        Some("Sandbox fixture".into()),
        chrono::Utc::now(),
    )
    .unwrap();
    lowered.risk_record = Some(risk);
    let paths = crate::orchestrator::ready_paths(&f.state, &lowered).await;
    crate::orchestrator::prepare_ready_ticket(&f.state, &mut lowered, paths.as_deref())
        .await
        .unwrap();
    assert_eq!(lowered.tier(), tendly_domain::RiskTier::R1);
    let mut risk = lowered.risk();
    risk.set_by_person(
        tendly_domain::RiskTier::R0,
        Some("Read-only sandbox fixture".into()),
        chrono::Utc::now(),
    )
    .unwrap();
    lowered.risk_record = Some(risk);
    let paths = crate::orchestrator::ready_paths(&f.state, &lowered).await;
    crate::orchestrator::prepare_ready_ticket(&f.state, &mut lowered, paths.as_deref())
        .await
        .unwrap();
    assert_eq!(lowered.tier(), tendly_domain::RiskTier::R0);
    std::fs::write(repo.join("migrations/another.sql"), "SELECT 2;").unwrap();
    git(&repo, &["add", "migrations/another.sql"]);
    git(&repo, &["commit", "-qm", "Another sensitive change"]);
    let paths = crate::orchestrator::ready_paths(&f.state, &lowered).await;
    crate::orchestrator::prepare_ready_ticket(&f.state, &mut lowered, paths.as_deref())
        .await
        .unwrap();
    assert_eq!(lowered.tier(), tendly_domain::RiskTier::R2);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_reported_rate_limit_replaces_the_worker_in_its_worktree_without_waking_the_brain() {
    let (f, brain, token, primary, spare) = stall_fixture().await;
    let mut planned = ticket(&f, "SWITCH", &[], "code");
    planned["fallback_endpoints"] = json!([spare["id"]]);
    let (requirement, _) = approved(&f, &token, json!([planned])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let original = &view["tickets"][0];
    let old = original["session_id"].as_str().unwrap().parse().unwrap();
    // The turn ended without a report, so the worker is asked for one, and that
    // second turn has to be over too: ending after the rate limit is reported,
    // it would show that the worker works again.
    super::idle_stop_tests::quiet(&f, old).await;
    let turns = f.state.store.conversation(old).unwrap().events;
    let completed = |event: &&Value| event["type"] == "turn" && event["status"] == "completed";
    assert_eq!(turns.iter().filter(completed).count(), 2);
    let checkout = original["checkout_path"].as_str().unwrap();
    std::fs::write(
        std::path::Path::new(checkout).join("unfinished.txt"),
        "unfinished",
    )
    .unwrap();
    let worker_token = token_of(&f, old);
    let spare_id = spare["id"].as_str().unwrap().parse().unwrap();
    crate::endpoint_routing::record(
        &f.state,
        spare_id,
        Some("Reviewer client stopped".into()),
        None,
    )
    .await;
    let report = agent_call(
        &f, &worker_token, "tendly_report",
        json!({"state":"blocked", "summary":"The endpoint rejected requests", "endpoint_failure":"rate_limit"}),
    ).await;
    assert_eq!(report["isError"], false, "{report}");
    crate::scheduler::pass(&f.state).await;
    let waiting = view_of(&f, &requirement).await;
    assert_eq!(waiting["tickets"][0]["session_id"], original["session_id"]);
    assert_eq!(waiting["tickets"][0]["stall"]["pending_failover"], true);
    assert!(
        waiting["tickets"][0]["blocked"]
            .as_str()
            .unwrap()
            .contains("Reviewer client stopped")
    );
    assert!(
        f.state
            .store
            .brains_with_pending_decisions()
            .unwrap()
            .is_empty()
    );
    f.state.store.clear_endpoint_outcomes(spare_id).unwrap();
    tokio::time::timeout(PATIENCE, async {
        loop {
            crate::scheduler::pass(&f.state).await;
            let view = view_of(&f, &requirement).await;
            let moved = &view["tickets"][0];
            if moved["endpoint_id"] == spare["id"] {
                assert_ne!(moved["session_id"], original["session_id"]);
                assert_eq!(moved["checkout_path"], original["checkout_path"]);
                assert_eq!(moved["checkout_branch"], original["checkout_branch"]);
                assert_eq!(moved["restarts"][0]["by"], "automatic");
                assert_eq!(moved["restarts"][0]["from_endpoint_id"], primary["id"]);
                assert!(
                    moved["restarts"][0]["reason"]
                        .as_str()
                        .unwrap()
                        .contains("限流")
                );
                assert_eq!(moved["stall"], Value::Null);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(std::path::Path::new(checkout).join("unfinished.txt")).unwrap(),
        "unfinished"
    );
    assert!(
        f.state
            .store
            .brains_with_pending_decisions()
            .unwrap()
            .is_empty()
    );
    assert!(!brain_told(&f, brain, "限流"));
    let (_, settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    let load = settings["endpoint_load"]
        .as_array()
        .unwrap()
        .iter()
        .find(|load| load["id"] == primary["id"])
        .unwrap();
    assert!(load["last_failure"].as_str().unwrap().contains("限流"));
    assert!(load["cooldown"].is_string());
    let (status, _) = call(
        f.app(),
        "DELETE",
        &format!(
            "/api/orchestrator/endpoint-holds/{}",
            primary["id"].as_str().unwrap()
        ),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    crate::scheduler::pass(&f.state).await;
    assert_eq!(
        view_of(&f, &requirement).await["tickets"][0]["endpoint_id"],
        spare["id"]
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn settings_written_by_an_earlier_version_keep_what_still_applies() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    std::fs::write(
        f.state.state_dir.join("orchestrator.json"),
        json!({
            "slots": 7,
            "account_soft_limit": 2,
            "endpoint_reserve_percent": {},
            "endpoint_reserve_amount": {},
            "watchdog_auto_recovery": false,
            "watchdog_warning_secs": 60,
            "watchdog_recovery_secs": 120,
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(crate::scheduler::settings(&f.state).slots, 7);
    let (status, settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["slots"], 7);
    assert_eq!(settings["account_soft_limit"], 2);
    assert!(settings.get("watchdog_auto_recovery").is_none());
}

#[tokio::test]
async fn restart_reconciliation_marks_missing_running_and_waiting_workers_stalled_and_keeps_checks_watching()
 {
    let (f, brain, token, _, _) = stall_fixture().await;
    set_brain_window(&f, 0).await;
    let (requirement, ids) = approved(
        &f,
        &token,
        json!([
            ticket(&f, "A", &[], "code"),
            ticket(&f, "B", &[], "conclusion"),
        ]),
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let a_worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let b_worker: Uuid = view["tickets"][1]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, a_worker, "turn", Some("completed")).await;
    wait_event(&f, b_worker, "turn", Some("completed")).await;
    wait_for_worker_idle(&f, a_worker).await;
    wait_for_worker_idle(&f, b_worker).await;

    // B asks a question with an automatic check; A finished a turn and is idle.
    let b_token = token_of(&f, b_worker);
    let ask = agent_call(
        &f,
        &b_token,
        "tendly_report",
        json!({
            "state": "waiting",
            "summary": "Waiting for tag push",
            "question": "Push tag v0.1.152",
            "command": "git push origin refs/tags/v0.1.152",
            "check": { "run": "git rev-parse --verify refs/tags/worker-gone-reconcile", "every_seconds": 30 },
        }),
    )
    .await;
    assert_eq!(ask["isError"], false, "{ask}");

    // Simulate Tendly restarting: stop the live chat runtimes without clearing the DB,
    // then run persistence restart reconciliation and stall startup reconciliation.
    f.state.chats.shutdown().await;
    f.state.store.reconcile_after_restart().unwrap();
    crate::stall::reconcile_after_restart(&f.state)
        .await
        .unwrap();

    let view = view_of(&f, &requirement).await;
    for (idx, key) in [(0, "A"), (1, "B")] {
        let entry = &view["tickets"][idx];
        assert_eq!(entry["stage"], "running", "{key}: {entry}");
        assert_eq!(entry["stall"]["kind"], "exited", "{key}: {entry}");
        assert!(
            entry["stall"]["reason"]
                .as_str()
                .is_some_and(|r| r.contains("进程已退出")),
            "{key}: {entry}"
        );
    }
    // B's automatic check remains watching despite the Tendly-authored stall report.
    let b_id: Uuid = ids["B"].parse().unwrap();
    let b_reports = f.state.store.reports(b_worker, 10).unwrap();
    let ask_report_id = b_reports
        .iter()
        .find(|report| report.state == ReportState::Waiting)
        .unwrap()
        .id;
    let ask_row = f.state.store.report_ask(ask_report_id).unwrap().unwrap();
    assert_eq!(ask_row.check.unwrap().status, "watching");
    assert_eq!(
        f.state
            .store
            .latest_worker_authored_report_id(b_worker)
            .unwrap(),
        Some(ask_report_id)
    );
    assert!(
        !f.state
            .store
            .brains_with_pending_decisions()
            .unwrap()
            .is_empty(),
        "brain must be woken for exited workers (ticket {b_id})"
    );
    // Restarting the brain delivers the batched blocked notifications.
    let (status, opened) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/conversation/open"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    wait_told(&f, brain, "进程已退出").await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn periodic_stall_sweep_catches_gone_worker_and_manual_restart_preserves_checkout_handoff_and_parked_messages()
 {
    let (f, brain, token, _, _) = stall_fixture().await;
    set_brain_window(&f, 0).await;
    let (requirement, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "code")])).await;
    let ticket_id: Uuid = ids["A"].parse().unwrap();
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let old_worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let checkout_path = view["tickets"][0]["checkout_path"]
        .as_str()
        .unwrap()
        .to_owned();
    let checkout_branch = view["tickets"][0]["checkout_branch"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_event(&f, old_worker, "turn", Some("completed")).await;
    wait_for_worker_idle(&f, old_worker).await;

    // Worker records a progress note and leaves an uncommitted file before dying.
    let worker_token = token_of(&f, old_worker);
    let noted = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        json!({
            "state": "progress",
            "summary": "Halfway done",
            "notes": { "done": "Analyzed stall sweep", "next": "Finish patch" }
        }),
    )
    .await;
    assert_eq!(noted["isError"], false, "{noted}");
    std::fs::write(Path::new(&checkout_path).join("wip-handoff.txt"), "keep me").unwrap();

    // Stop the worker unexpectedly (process killed / exited without stop_reason).
    stop_idle(&f, old_worker).await;
    crate::stall::sweep(&f.state).await.unwrap();
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stall"]["kind"], "exited", "{view}");
    wait_told(&f, brain, "进程已退出").await;

    // A message parked for the ticket before restart is delivered once restarted.
    let parked_id = Uuid::new_v4();
    let target = tendly_domain::Ref::uuid(tendly_domain::RefKind::Ticket, ticket_id);
    let (status, parked) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/conversation/message"),
        json!({"id": parked_id, "target_ref": target, "content": "Parked before manual restart"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{parked}");
    assert_eq!(parked["delivery"], "parked", "{parked}");

    // One-click restart (empty JSON body, matching tendly_ticket restart defaults).
    let (status, restarted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_id}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{restarted}");
    let new_ticket = &restarted["tickets"][0];
    let new_worker: Uuid = new_ticket["session_id"].as_str().unwrap().parse().unwrap();
    assert_ne!(new_worker, old_worker);
    assert_eq!(new_ticket["stall"], Value::Null);
    assert_eq!(new_ticket["checkout_path"], checkout_path);
    assert_eq!(new_ticket["checkout_branch"], checkout_branch);
    assert_eq!(new_ticket["restarts"][0]["by"], "person");

    wait_event(&f, new_worker, "turn", Some("completed")).await;
    wait_for_message_delivery(&f, parked_id).await;
    let events = f.state.store.conversation(new_worker).unwrap().events;
    let first_prompt = events
        .iter()
        .find(|e| e["role"] == "user")
        .and_then(|e| e["text"].as_str())
        .unwrap();
    assert!(
        first_prompt.contains("Analyzed stall sweep"),
        "{first_prompt}"
    );
    assert!(first_prompt.contains("Finish patch"), "{first_prompt}");
    assert!(first_prompt.contains("wip-handoff.txt"), "{first_prompt}");
    assert!(
        events
            .iter()
            .any(|e| e["role"] == "user" && e["id"] == parked_id.to_string()),
        "parked message should be delivered to the restarted worker"
    );
    f.state.chats.shutdown().await;
}

/// Put an open review on a delivered ticket, as one going on after delivery.
fn review_after_delivery(f: &Fixture, id: &str) {
    use tendly_domain::{Acceptance, AcceptanceCheck, AcceptanceStatus, ReviewRetry};
    let id: uuid::Uuid = id.parse().unwrap();
    let mut ticket = f.state.store.ticket(id).unwrap().unwrap();
    ticket.stage = TicketStage::Delivered;
    ticket.acceptance.push(Acceptance {
        check: AcceptanceCheck::Review,
        met: true,
        status: AcceptanceStatus::Running,
        review_retry: Some(ReviewRetry {
            post_delivery: true,
            requested: true,
            ..Default::default()
        }),
        ..Acceptance::person("Cross-review")
    });
    f.state.store.update_ticket(&ticket).unwrap();
}

#[tokio::test]
async fn the_person_settles_finished_tickets_and_ends_reviews_after_delivery() {
    let (f, _, token, _, _) = stall_fixture().await;
    let held = |key: &str, risk: &str| {
        let mut plan = ticket(&f, key, &[], "conclusion");
        plan["risk"] = json!(risk);
        plan["acceptance"] = json!([
            {"kind": "person", "label": "Look at it"},
            {"kind": "file", "label": "Artifact", "path": "missing.txt"}
        ]);
        plan
    };
    let (req, ids) = approved(
        &f,
        &token,
        json!([
            held("LOW", "R1"),
            held("REL", "R3"),
            ticket(&f, "OLD", &[], "conclusion")
        ]),
    )
    .await;
    for key in ["LOW", "REL"] {
        set_stage(&f, &json!(ids[key]), TicketStage::Review);
    }
    review_after_delivery(&f, &ids["OLD"]);
    let view = view_of(&f, &req).await;
    assert_eq!(view["tickets"][0]["settle"]["action"], "settle");
    assert_eq!(view["tickets"][0]["settle"]["confirm"], false);
    assert_eq!(view["tickets"][1]["settle"]["confirm"], true);
    assert_eq!(view["tickets"][2]["settle"]["action"], "end_review");

    // R1: one click, unmet file check overridden and kept on record.
    let settle = |key: &str| format!("/api/orchestrator/tickets/{}/settle", ids[key]);
    let (status, low) = call(f.app(), "POST", &settle("LOW"), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{low}");
    assert_eq!(low["tickets"][0]["stage"], "delivered");
    assert_eq!(low["tickets"][0]["forced"]["settled_by"], "person");
    assert_eq!(low["tickets"][0]["forced"]["unmet"], json!(["Artifact"]));
    assert_eq!(low["tickets"][0]["settle"], Value::Null);

    // R3: a reason and a confirmation, from the row; not an emergency.
    assert_eq!(
        call(f.app(), "POST", &settle("REL"), json!({"confirmed": true}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            f.app(),
            "POST",
            &settle("REL"),
            json!({"reason": "Published"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (status, rel) = call(
        f.app(),
        "POST",
        &settle("REL"),
        json!({"reason": "v0.1.152 published", "confirmed": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rel}");
    assert_eq!(rel["tickets"][1]["stage"], "delivered");
    assert_eq!(rel["tickets"][1]["forced"]["emergency"], false);
    assert_eq!(rel["tickets"][1]["forced"]["reason"], "v0.1.152 published");
    assert_eq!(rel["requirement"]["partially_accepted"], true);

    // A delivered ticket's review going on after delivery: ended, in a batch.
    let (status, ended) = call(
        f.app(),
        "POST",
        "/api/orchestrator/tickets/end-review",
        json!({"ticket_ids": [ids["OLD"], ids["LOW"]]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ended}");
    assert_eq!(ended["ended"][0]["key"], "OLD");
    assert_eq!(ended["skipped"][0]["key"], "LOW");
    let view = view_of(&f, &req).await;
    let review = &view["tickets"][2]["acceptance"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()["review_retry"];
    assert_eq!(review["ended"]["by"], "person");
    assert_eq!(review["post_delivery"], false);
    assert_eq!(view["tickets"][2]["settle"], Value::Null);
    let id: uuid::Uuid = ids["OLD"].parse().unwrap();
    let stored = f.state.store.ticket(id).unwrap().unwrap();
    assert!(!crate::verifier::review_endable(&stored));
    // Every ticket settled: the requirement is done.
    assert_eq!(view["requirement"]["status"], "done");
    assert_eq!(
        call(f.app(), "POST", &settle("OLD"), Value::Null).await.0,
        StatusCode::CONFLICT
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn automatic_check_succeeding_after_worker_exit_restarts_a_worker_or_wakes_the_brain_when_paused()
 {
    let (f, brain, token, _, _) = stall_fixture().await;
    set_brain_window(&f, 0).await;
    let (requirement, _) = approved(&f, &token, json!([ticket(&f, "A", &[], "code")])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let old_worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let checkout_path = view["tickets"][0]["checkout_path"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_event(&f, old_worker, "turn", Some("completed")).await;
    wait_for_worker_idle(&f, old_worker).await;

    let worker_token = token_of(&f, old_worker);
    let ask = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        json!({
            "state": "waiting",
            "summary": "Waiting for tag",
            "question": "Push tag v0.1.152",
            "check": { "run": "git rev-parse --verify refs/tags/check-restart-v1", "every_seconds": 30 },
            "notes": { "done": "Built release", "next": "Verify release after tag" }
        }),
    )
    .await;
    assert_eq!(ask["isError"], false, "{ask}");

    // Worker exits and stall::sweep marks the ticket exited.
    stop_idle(&f, old_worker).await;
    crate::stall::sweep(&f.state).await.unwrap();
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["stall"]["kind"], "exited", "{view}");

    // Check succeeds while worker is gone: auto-restarts a worker and delivers the auto answer.
    git(&f.path.join("repo"), &["tag", "check-restart-v1"]);
    crate::report_asks::sweep(&f.state).await.unwrap();

    let view = view_of(&f, &requirement).await;
    let t = &view["tickets"][0];
    let new_worker: Uuid = t["session_id"].as_str().unwrap().parse().unwrap();
    assert_ne!(new_worker, old_worker);
    assert_eq!(t["stall"], Value::Null, "{t}");
    assert_eq!(t["checkout_path"], checkout_path);
    assert_eq!(t["restarts"][0]["by"], "scheduler");
    wait_event(&f, new_worker, "turn", Some("completed")).await;
    tokio::time::timeout(PATIENCE, async {
        loop {
            crate::conversations::drain_agent_queue(&f.state).await;
            let events = f.state.store.conversation(new_worker).unwrap().events;
            if events.iter().any(|event| {
                event["role"] == "user"
                    && event["text"]
                        .as_str()
                        .is_some_and(|text| text.contains("Tendly detected it automatically"))
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("restarted worker receives the automatic check completion message");

    // When the check succeeds with no eligible endpoint (or paused), the brain is woken instead.
    wait_for_worker_idle(&f, new_worker).await;
    let new_token = token_of(&f, new_worker);
    let ask2 = agent_call(
        &f,
        &new_token,
        "tendly_report",
        json!({
            "state": "waiting",
            "summary": "Waiting for second tag",
            "question": "Push tag v0.1.153",
            "check": { "run": "git rev-parse --verify refs/tags/check-restart-v2", "every_seconds": 30 },
        }),
    )
    .await;
    assert_eq!(ask2["isError"], false, "{ask2}");
    stop_idle(&f, new_worker).await;
    git(&f.path.join("repo"), &["tag", "check-restart-v2"]);
    for profile in f.state.store.list_endpoint_profiles().unwrap() {
        crate::stall::hold(
            profile.id,
            tendly_domain::StallKind::Quota,
            "All endpoints held".into(),
            chrono::Utc::now() + chrono::Duration::minutes(30),
        );
    }
    crate::report_asks::sweep(&f.state).await.unwrap();
    let after = view_of(&f, &requirement).await;
    assert_eq!(
        after["tickets"][0]["session_id"],
        json!(new_worker.to_string())
    );
    crate::scheduler::pass(&f.state).await;
    wait_told(&f, brain, "automatic check").await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn person_reply_to_waiting_ticket_with_gone_worker_parks_without_marking_answered_until_restarted()
 {
    let (f, _, token, _, _) = stall_fixture().await;
    let (requirement, ids) =
        approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let ticket_id: Uuid = ids["A"].parse().unwrap();
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let old_worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_event(&f, old_worker, "turn", Some("completed")).await;
    wait_for_worker_idle(&f, old_worker).await;

    let worker_token = token_of(&f, old_worker);
    let ask = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        json!({
            "state": "waiting",
            "summary": "Waiting for confirmation",
            "question": "Did you push the tag?",
            "options": ["Done"]
        }),
    )
    .await;
    assert_eq!(ask["isError"], false, "{ask}");

    // Worker dies before the user sends their reply.
    stop_idle(&f, old_worker).await;
    let reply_id = Uuid::new_v4();
    let target = tendly_domain::Ref::uuid(tendly_domain::RefKind::Ticket, ticket_id);
    let (status, receipt) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{old_worker}/conversation/message"),
        json!({ "id": reply_id, "target_ref": target, "content": "Done" }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{receipt}");
    assert_eq!(receipt["delivery"], "parked", "{receipt}");
    assert_eq!(receipt["sent"], false, "{receipt}");

    // The question MUST NOT be marked answered while parked on a dead worker.
    let view = view_of(&f, &requirement).await;
    assert!(
        view["tickets"][0]["last_report"]["ask"]["answer"].is_null(),
        "parked reply must not mark question answered: {view}"
    );

    // Clicking "Restart and deliver" restarts the ticket and delivers the parked reply.
    let (status, restarted) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{ticket_id}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{restarted}");
    let new_worker: Uuid = restarted["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(new_worker, old_worker);
    wait_event(&f, new_worker, "turn", Some("completed")).await;
    wait_for_message_delivery(&f, reply_id).await;
    assert!(
        f.state
            .store
            .conversation(new_worker)
            .unwrap()
            .events
            .iter()
            .any(|event| event["role"] == "user" && event["id"] == reply_id.to_string())
    );
    let old_report_id = f.state.store.reports(old_worker, 1).unwrap()[0].id;
    let ask_after = f.state.store.report_ask(old_report_id).unwrap().unwrap();
    assert_eq!(
        ask_after.answer.as_ref().map(|a| a.by.as_str()),
        Some("person")
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn the_brain_settles_low_tiers_alone_and_asks_the_person_from_r2() {
    let (f, _, token, _, _) = stall_fixture().await;
    let held = |key: &str, risk: &str| {
        let mut plan = ticket(&f, key, &[], "conclusion");
        plan["risk"] = json!(risk);
        plan["acceptance"] = json!([{"kind": "person", "label": "Look at it"}]);
        plan
    };
    let (req, ids) = approved(
        &f,
        &token,
        json!([
            held("LOW", "R0"),
            held("HIGH", "R2"),
            held("DONE", "R1"),
            held("RUN", "R1")
        ]),
    )
    .await;
    for key in ["LOW", "HIGH"] {
        set_stage(&f, &json!(ids[key]), TicketStage::Review);
    }
    review_after_delivery(&f, &ids["DONE"]);

    let low = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({"action": "settle", "ticket_id": ids["LOW"]}),
    )
    .await;
    assert_eq!(low["isError"], false, "{low}");
    assert_eq!(tool_text(&low)["outcome"], "delivered");
    assert_eq!(tool_text(&low)["confirmed_by_person"], false);

    let running = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({"action": "settle", "ticket_id": ids["RUN"]}),
    )
    .await;
    assert_eq!(running["isError"], true, "{running}");

    let ended = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({"action": "end_review", "ticket_ids": [ids["DONE"]]}),
    )
    .await;
    assert_eq!(ended["isError"], false, "{ended}");
    assert_eq!(tool_text(&ended)["ended"][0]["key"], "DONE");

    // R2 needs a reason, then the person's yes in the window.
    let bare = agent_call(
        &f,
        &token,
        "tendly_ticket",
        json!({"action": "settle", "ticket_id": ids["HIGH"]}),
    )
    .await;
    assert_eq!(bare["isError"], true, "{bare}");
    let mut events = f.state.activity.subscribe();
    let app = f.app();
    let (high_id, brain_token) = (ids["HIGH"].clone(), token.clone());
    let asked = tokio::spawn(async move {
        let (_, result) = agent_request(
            app,
            "POST",
            "/api/agent/call",
            Some(&brain_token),
            Some("agent"),
            json!({"name": "tendly_ticket", "arguments": {"action": "settle", "ticket_id": high_id, "reason": "Checked by hand"}}),
        )
        .await;
        result
    });
    let request = next_event(&mut events, "request").await;
    assert_eq!(request["values"]["tier"], "R2");
    call(
        f.app(),
        "POST",
        &format!(
            "/api/agent-activity/requests/{}",
            request["id"].as_str().unwrap()
        ),
        json!({"approve": true}),
    )
    .await;
    let high = asked.await.unwrap();
    assert_eq!(high["isError"], false, "{high}");
    assert_eq!(tool_text(&high)["confirmed_by_person"], true);
    let view = view_of(&f, &req).await;
    assert_eq!(view["tickets"][1]["stage"], "delivered");
    assert_eq!(view["tickets"][1]["forced"]["settled_by"], "person");
    assert_eq!(view["tickets"][0]["forced"], Value::Null);
    f.state.chats.shutdown().await;
}

async fn wait_worker_settled(f: &Fixture, worker: Uuid) {
    // The fixture worker's initial turn completes without calling tendly_report,
    // which triggers one REPORT-LOOP reminder turn. Waiting for two completed
    // turns and idle prevents that background reminder from racing with tests.
    tokio::time::timeout(PATIENCE, async {
        loop {
            let completed = f
                .state
                .store
                .conversation_page(worker, None, 50)
                .unwrap()
                .events
                .iter()
                .filter(|event| event["type"] == "turn" && event["status"] == "completed")
                .count();
            if completed >= 2 && crate::agent_sessions::activity(&f.state, worker) == "idle" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("worker {worker} settles after reminder"));
}

#[tokio::test]
async fn blocked_report_without_endpoint_failure_does_not_hold_or_switch_endpoint() {
    let (f, brain, token, primary, spare) = stall_fixture().await;
    set_brain_window(&f, 0).await;
    let primary_id: Uuid = primary["id"].as_str().unwrap().parse().unwrap();
    let mut planned = ticket(&f, "GIT", &[], "code");
    planned["endpoint_id"] = primary["id"].clone();
    planned["fallback_endpoints"] = json!([spare["id"]]);
    let (requirement, _) = approved(&f, &token, json!([planned])).await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    wait_worker_settled(&f, worker).await;

    // Report blocked with generic auth/rate-limit prose, without endpoint_failure.
    let worker_token = token_of(&f, worker);
    let report = agent_call(
        &f,
        &worker_token,
        "tendly_report",
        json!({
            "state": "blocked",
            "summary": "Authentication failed pushing to git remote; third-party API rate limit exceeded"
        }),
    )
    .await;
    assert_eq!(report["isError"], false, "{report}");
    assert_eq!(tool_text(&report)["state"], "blocked");

    // Simulate a completed turn whose reply repeats the same prose: still not an endpoint outage.
    crate::conversations::say(
        &f.state,
        worker,
        "Authentication failed pushing to git remote.".into(),
    )
    .await
    .unwrap();
    tokio::time::timeout(PATIENCE, async {
        loop {
            let completed = f
                .state
                .store
                .conversation_page(worker, None, 50)
                .unwrap()
                .events
                .iter()
                .filter(|event| event["type"] == "turn" && event["status"] == "completed")
                .count();
            if completed >= 3 && crate::agent_sessions::activity(&f.state, worker) == "idle" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    crate::scheduler::pass(&f.state).await;
    let after = view_of(&f, &requirement).await;
    assert_eq!(after["tickets"][0]["endpoint_id"], primary["id"]);
    assert_eq!(after["tickets"][0]["session_id"], json!(worker.to_string()));
    assert_eq!(after["tickets"][0]["stall"], Value::Null);
    assert_eq!(after["tickets"][0]["last_report"]["state"], "blocked");
    assert!(
        crate::stall::held(primary_id).is_none(),
        "healthy endpoint must not be held by worker blocked prose"
    );
    wait_told(&f, brain, "Authentication failed pushing to git remote").await;
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn proactive_rebalance_skips_unanswered_waiting_and_blocked_workers_and_moves_progress_workers()
 {
    let (f, _brain, token, primary, spare) = stall_fixture().await;
    let primary_id: Uuid = primary["id"].as_str().unwrap().parse().unwrap();
    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 6, "quota_reserve_percent": 20 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let make_ticket = |key: &str| {
        let mut plan = ticket(&f, key, &[], "code");
        plan["endpoint_id"] = primary["id"].clone();
        plan["fallback_endpoints"] = json!([spare["id"]]);
        plan
    };
    let (requirement, ids) = approved(
        &f,
        &token,
        json!([make_ticket("WAIT"), make_ticket("BLK"), make_ticket("PROG")]),
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let wait_worker: Uuid = view["tickets"][0]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let blk_worker: Uuid = view["tickets"][1]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let prog_worker: Uuid = view["tickets"][2]["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    for worker in [wait_worker, blk_worker, prog_worker] {
        wait_worker_settled(&f, worker).await;
    }

    assert_eq!(
        agent_call(
            &f,
            &token_of(&f, wait_worker),
            "tendly_report",
            json!({ "state": "waiting", "summary": "Need answer", "question": "Proceed?" }),
        )
        .await["isError"],
        false
    );
    assert_eq!(
        agent_call(
            &f,
            &token_of(&f, blk_worker),
            "tendly_report",
            json!({ "state": "blocked", "summary": "Missing external credential" }),
        )
        .await["isError"],
        false
    );
    assert_eq!(
        agent_call(
            &f,
            &token_of(&f, prog_worker),
            "tendly_report",
            json!({ "state": "progress", "summary": "Halfway done" }),
        )
        .await["isError"],
        false
    );

    // Primary drops below quota reserve while all three workers are idle.
    reserve_balance(&f, primary_id, 10.0, 0);
    crate::scheduler::pass(&f.state).await;

    let after = view_of(&f, &requirement).await;
    assert_eq!(after["tickets"][0]["endpoint_id"], primary["id"]);
    assert_eq!(
        after["tickets"][0]["session_id"],
        json!(wait_worker.to_string()),
        "unanswered waiting worker must not be migrated"
    );
    assert_eq!(after["tickets"][1]["endpoint_id"], primary["id"]);
    assert_eq!(
        after["tickets"][1]["session_id"],
        json!(blk_worker.to_string()),
        "blocked worker awaiting decision must not be migrated"
    );
    assert_eq!(
        after["tickets"][2]["endpoint_id"], spare["id"],
        "idle progress worker below reserve must migrate"
    );
    assert_ne!(
        after["tickets"][2]["session_id"],
        json!(prog_worker.to_string())
    );
    assert_eq!(after["tickets"][2]["restarts"][0]["by"], "automatic");

    // Once the person answers the waiting question and the turn settles idle, it can migrate.
    let wait_ticket_id: Uuid = ids["WAIT"].parse().unwrap();
    let target = tendly_domain::Ref::uuid(tendly_domain::RefKind::Ticket, wait_ticket_id);
    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{wait_worker}/conversation/message"),
        json!({ "id": Uuid::new_v4(), "target_ref": target, "content": "Yes, proceed" }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    wait_event(&f, wait_worker, "turn", Some("completed")).await;
    wait_for_worker_idle(&f, wait_worker).await;

    crate::scheduler::pass(&f.state).await;
    let final_view = view_of(&f, &requirement).await;
    assert_eq!(
        final_view["tickets"][0]["endpoint_id"], spare["id"],
        "answered waiting worker can migrate once idle below reserve"
    );
    assert_ne!(
        final_view["tickets"][0]["session_id"],
        json!(wait_worker.to_string())
    );
    assert_eq!(
        final_view["tickets"][1]["session_id"],
        json!(blk_worker.to_string()),
        "blocked worker still stays put"
    );
    f.state.chats.shutdown().await;
}
