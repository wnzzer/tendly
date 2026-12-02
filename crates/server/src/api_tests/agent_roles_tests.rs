//! Roles in supervised work: which tools a worker or the brain gets, and the
//! reports a worker makes.

use super::*;
use tendly_domain::{AgentRole, ReportState};

pub(super) fn names(tools: &Value) -> Vec<String> {
    tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

pub(super) async fn agent_call(f: &Fixture, token: &str, name: &str, arguments: Value) -> Value {
    let (code, result) = agent_request(
        f.app(),
        "POST",
        "/api/agent/call",
        Some(token),
        Some("agent"),
        json!({ "name": name, "arguments": arguments }),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    result
}

pub(super) async fn tools_of(f: &Fixture, token: &str) -> Value {
    let (code, tools) = agent_request(
        f.app(),
        "GET",
        "/api/agent/tools",
        Some(token),
        None,
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    tools
}

/// A launched session with a running process, and its token.
pub(super) async fn running(f: &Fixture, session: &Session) -> String {
    let spec = launch::build(&f.state, session, f.path.join("repo")).unwrap();
    f.state
        .runtime
        .start(
            session.id.to_string(),
            tendly_runtime::SpawnSpec {
                program: waiting_process(&["-i"]).0,
                args: waiting_process(&["-i"]).1,
                cwd: f.path.join("repo"),
                env: BTreeMap::new(),
                env_remove: Vec::new(),
            },
        )
        .await
        .unwrap();
    spec.env["TENDLY_AGENT_TOKEN"].clone()
}

#[tokio::test]
async fn a_role_decides_the_tools_and_a_worker_reports_how_its_work_stands() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("roles", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let ordinary = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Terminal, "ordinary")
        .unwrap();
    let worker = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Pi, "worker")
        .unwrap();
    let brain = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "brain")
        .unwrap();

    for (session, role) in [(&worker, "worker"), (&brain, "brain")] {
        let path = format!("/api/sessions/{}/role", session.id);
        let (code, set) = call(f.app(), "PUT", &path, json!({ "role": role })).await;
        assert_eq!(code, StatusCode::OK, "{set}");
        let (_, read) = call(f.app(), "GET", &path, Value::Null).await;
        assert_eq!(read["role"], role);
    }
    let (code, _) = call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{}/role", worker.id),
        json!({ "role": "boss" }),
    )
    .await;
    assert!(code.is_client_error());

    // An ordinary session keeps every tool but the roles' own.
    let token = running(&f, &ordinary).await;
    let tools = tools_of(&f, &token).await;
    let listed = names(&tools);
    assert!(listed.contains(&"tendly_spawn".to_owned()));
    assert!(!listed.contains(&"tendly_report".to_owned()));
    let refused = agent_call(
        &f,
        &token,
        "tendly_report",
        json!({"state":"ready","summary":"x"}),
    )
    .await;
    assert_eq!(refused["isError"], true);

    // The brain plans and follows; it cannot start, configure or report.
    let token = running(&f, &brain).await;
    let tools = tools_of(&f, &token).await;
    let mut listed = names(&tools);
    listed.sort();
    assert_eq!(
        listed,
        [
            "tendly_balance",
            "tendly_endpoint",
            "tendly_list",
            "tendly_session",
            "tendly_status",
            "tendly_ticket",
            "tendly_usage"
        ]
    );
    assert!(
        tools["instructions"]
            .as_str()
            .unwrap()
            .starts_with("You are the coordinating session")
    );
    // It chooses where work runs by what is left on each endpoint.
    let (code, gateway) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name":"gateway","provider":"codex","endpoint_url":"http://gateway.test/v1","model":"m"}),
    )
    .await;
    assert_eq!(code, StatusCode::CREATED, "{gateway}");
    let id: uuid::Uuid = gateway["id"].as_str().unwrap().parse().unwrap();
    let endpoints = agent_call(&f, &token, "tendly_list", json!({"what":"endpoints"})).await;
    let listed = tool_text(&endpoints);
    let entry = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|endpoint| endpoint["id"] == gateway["id"])
        .unwrap()
        .clone();
    assert!(
        entry["balance"].is_null() && entry["quota"].is_null(),
        "{entry}"
    );
    f.state
        .store
        .set_endpoint_balance(
            id,
            &json!({
                "config": {"unit":{"kind":"money","currency":"CNY"},"query_url":"http://gateway.test/balance","auth":{"kind":"none"},"script":"return {value: 1}"},
                "reading": {"value":"42.50","unit":{"kind":"money","currency":"CNY"},"checked_at": chrono::Utc::now()},
            })
            .to_string(),
        )
        .unwrap();
    let endpoints = agent_call(&f, &token, "tendly_list", json!({"what":"endpoints"})).await;
    let listed = tool_text(&endpoints);
    let balance = &listed
        .as_array()
        .unwrap()
        .iter()
        .find(|endpoint| endpoint["id"] == gateway["id"])
        .unwrap()["balance"];
    assert_eq!(balance["reading"]["value"], "42.50", "{balance}");
    assert_eq!(balance["stale"], false);
    assert!(
        balance.get("config").is_none(),
        "the query itself stays out"
    );

    let refused = agent_call(
        &f,
        &token,
        "tendly_spawn",
        json!({"provider":"codex","prompt":"x"}),
    )
    .await;
    assert_eq!(refused["isError"], true);
    assert!(
        refused["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("not available to this session")
    );

    // A worker sees its own tools, is told to report, and reports.
    let token = running(&f, &worker).await;
    let tools = tools_of(&f, &token).await;
    let mut listed = names(&tools);
    listed.sort();
    assert_eq!(listed, ["tendly_report", "tendly_status", "tendly_usage"]);
    assert!(
        tools["instructions"]
            .as_str()
            .unwrap()
            .contains("Call tendly_report")
    );
    let refused = agent_call(&f, &token, "tendly_list", json!({"what":"sessions"})).await;
    assert_eq!(refused["isError"], true);

    let progress = agent_call(
        &f,
        &token,
        "tendly_report",
        json!({"state":"progress","summary":"Tests written, now the handler."}),
    )
    .await;
    assert_eq!(progress["isError"], false, "{progress}");
    let asking = agent_call(
        &f,
        &token,
        "tendly_report",
        json!({"state":"waiting","summary":"Need a key choice.","question":"Which signing key do the tests use?"}),
    )
    .await;
    assert_eq!(asking["isError"], false, "{asking}");
    for bad in [
        json!({"state":"ready","summary":"Done.","question":"Merge?"}),
        json!({"state":"finished","summary":"Done."}),
        json!({"state":"ready"}),
        json!({"state":"ready","summary":"x".repeat(501)}),
    ] {
        let refused = agent_call(&f, &token, "tendly_report", bad.clone()).await;
        assert_eq!(refused["isError"], true, "{bad}");
    }

    let (code, read) = call(
        f.app(),
        "GET",
        &format!("/api/sessions/{}/reports", worker.id),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let reports = read["reports"].as_array().unwrap();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0]["state"], "progress");
    assert_eq!(reports[1]["state"], "waiting");
    assert_eq!(
        reports[1]["question"],
        "Which signing key do the tests use?"
    );

    // The role is what it connected with: it changes only while stopped. (A
    // session's own token never reaches these routes, outside /api/agent/:
    // agent_tools_tests covers that guard.)
    let path = format!("/api/sessions/{}/role", worker.id);
    let (code, _) = call(f.app(), "PUT", &path, json!({ "role": null })).await;
    assert_eq!(code, StatusCode::CONFLICT);
}

#[tokio::test]
async fn each_client_is_told_its_role_and_the_brain_loses_its_own_tools() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("launch", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let cwd = f.path.join("repo");
    let session = |provider, title| {
        f.state
            .store
            .create_session(workspace.id, provider, title)
            .unwrap()
    };
    let set = async |id: SessionId, role: &str| {
        call(
            f.app(),
            "PUT",
            &format!("/api/sessions/{id}/role"),
            json!({ "role": role }),
        )
        .await
    };
    let value_after = |args: &[String], flag: &str| {
        args.iter()
            .position(|arg| arg == flag)
            .map(|at| args[at + 1].clone())
    };

    // Only Claude Code and Codex can be the brain; a terminal has no role.
    let pi = session(ProviderKind::Pi, "pi");
    let gemini = session(ProviderKind::Gemini, "gemini");
    let terminal = session(ProviderKind::Terminal, "shell");
    for (id, role) in [
        (pi.id, "brain"),
        (gemini.id, "brain"),
        (terminal.id, "worker"),
    ] {
        let (code, body) = set(id, role).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
    }

    // The tools come with a role even where the preference turns them off.
    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/preferences",
        json!({"agent_tools": false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let claude = session(ProviderKind::ClaudeCode, "claude");
    assert_eq!(set(claude.id, "brain").await.0, StatusCode::OK);
    let args = launch::build(&f.state, &claude, cwd.clone()).unwrap().args;
    assert!(
        args.iter().any(|arg| arg.starts_with("--mcp-config=")),
        "{args:?}"
    );
    assert_eq!(
        value_after(&args, "--tools").as_deref(),
        Some("Read,Grep,Glob")
    );
    assert!(
        value_after(&args, "--append-system-prompt")
            .unwrap()
            .starts_with("You are the coordinating session")
    );

    let codex = session(ProviderKind::Codex, "codex");
    assert_eq!(set(codex.id, "brain").await.0, StatusCode::OK);
    let args = launch::build(&f.state, &codex, cwd.clone()).unwrap().args;
    let overrides: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|(at, _)| *at > 0 && args[at - 1] == "-c")
        .map(|(_, value)| value)
        .collect();
    let at = |wanted: &str| overrides.iter().rposition(|value| value.as_str() == wanted);
    assert!(at("features.shell_tool=false").is_some(), "{args:?}");
    assert!(at("features.unified_exec=false").is_some(), "{args:?}");
    // It may still change code, in the sandbox its permission mode sets.
    assert!(at("sandbox_mode=\"read-only\"").is_none(), "{args:?}");
    assert!(
        overrides
            .iter()
            .any(|value| value.starts_with("developer_instructions=")
                && value.contains("coordinating session"))
    );
    assert!(
        overrides
            .iter()
            .any(|value| value.starts_with("mcp_servers.tendly."))
    );

    assert_eq!(set(pi.id, "worker").await.0, StatusCode::OK);
    let args = launch::build(&f.state, &pi, cwd.clone()).unwrap().args;
    assert!(
        value_after(&args, "--append-system-prompt")
            .unwrap()
            .contains("tendly_report")
    );
    assert!(value_after(&args, "--extension").is_some());
    assert!(!args.contains(&"--tools".to_owned()));

    // Gemini has no prompt flag: the MCP server alone tells it.
    assert_eq!(set(gemini.id, "worker").await.0, StatusCode::OK);
    let spec = launch::build(&f.state, &gemini, cwd).unwrap();
    assert!(spec.env.contains_key("TENDLY_AGENT_TOKEN"));
    assert!(!spec.args.iter().any(|arg| arg.contains("tendly_report")));
}

#[tokio::test]
async fn a_turn_counts_as_reported_only_for_a_report_made_during_it() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("turns", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let worker = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "worker")
        .unwrap();
    f.state
        .store
        .set_session_role(worker.id, Some(AgentRole::Worker))
        .unwrap();
    let runtime = crate::conversations::ChatRuntime::for_test();
    let turn = async |status: &str, report: bool| {
        crate::conversations::handle_event_for_test(
            &f.state,
            worker.id,
            &runtime,
            json!({"type":"turn","id":"t","status":"running"}),
        )
        .await
        .unwrap();
        if report {
            f.state
                .store
                .add_report(
                    worker.id,
                    tendly_persistence::NewReport {
                        state: ReportState::Ready,
                        summary: "Done.",
                        detail: None,
                        question: None,
                    },
                )
                .unwrap();
        }
        crate::conversations::handle_event_for_test(
            &f.state,
            worker.id,
            &runtime,
            json!({"type":"turn","id":"t","status":status}),
        )
        .await
        .unwrap();
        f.state.store.last_worker_turn(worker.id).unwrap().unwrap()
    };

    let reported = turn("completed", true).await;
    assert!(reported.reported && !reported.reminded);
    // The report before this turn does not count for it; the person stopped
    // it, so nobody is asked.
    let interrupted = turn("interrupted", false).await;
    assert!(!interrupted.reported && !interrupted.reminded);
    let failed = turn("failed", false).await;
    assert!(!failed.reported && !failed.reminded);
}
