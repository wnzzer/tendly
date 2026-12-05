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
    let cwd = session
        .checkout_path
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| f.path.join("repo"));
    let spec = launch::build(&f.state, session, cwd.clone()).unwrap();
    f.state
        .runtime
        .start(
            session.id.to_string(),
            tendly_runtime::SpawnSpec {
                program: waiting_process(&["-i"]).0,
                args: waiting_process(&["-i"]).1,
                cwd,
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
            "tendly_brief",
            "tendly_endpoint",
            "tendly_list",
            "tendly_note",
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
    assert_eq!(
        listed,
        [
            "tendly_note",
            "tendly_report",
            "tendly_show",
            "tendly_status",
            "tendly_usage"
        ]
    );
    assert!(
        tools["instructions"]
            .as_str()
            .unwrap()
            .contains("Call tendly_report")
    );
    assert!(
        tools["instructions"]
            .as_str()
            .unwrap()
            .contains("tendly_show")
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

    // Pi cannot be the brain, Antigravity only in a structured chat (where
    // Tendly answers what it asks), and a terminal has no role.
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
    let (_, refused) = set(pi.id, "brain").await;
    let reason = refused["error"].as_str().expect("brain role refusal");
    assert!(reason.contains("Pi cannot be the brain"), "{reason}");
    assert!(
        ["Claude Code", "Codex", "Antigravity"]
            .iter()
            .all(|name| reason.contains(name)),
        "{reason}"
    );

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

    // A worker on Antigravity gets no system prompt: the MCP server alone
    // tells it.
    assert_eq!(set(gemini.id, "worker").await.0, StatusCode::OK);
    let spec = launch::build(&f.state, &gemini, cwd.clone()).unwrap();
    assert!(spec.env.contains_key("TENDLY_AGENT_TOKEN"));
    assert!(!spec.args.iter().any(|arg| arg.contains("tendly_report")));
    assert!(
        !spec
            .args
            .contains(&crate::adapters::gemini::ROLE_PROMPT.to_owned())
    );

    // The brain on Antigravity, in a structured chat: its whole role (the
    // MCP instructions too, which agy never reads) goes with the launch for
    // the chat to send as the conversation's system prompt.
    assert!(
        f.state
            .store
            .set_interaction_mode(gemini.id, tendly_domain::InteractionMode::Structured)
            .unwrap()
    );
    assert_eq!(set(gemini.id, "brain").await.0, StatusCode::OK);
    let gemini = f.state.store.get_session(gemini.id).unwrap().unwrap();
    let args = launch::build(&f.state, &gemini, cwd).unwrap().args;
    let prompt = value_after(&args, crate::adapters::gemini::ROLE_PROMPT).expect("role prompt");
    assert!(prompt.starts_with("You are the coordinating session"));
    assert!(prompt.contains(crate::agent_roles::BRAIN_INSTRUCTIONS));
    assert!(prompt.contains("Use only Tendly's tools"));
    assert!(!args.iter().any(|arg| arg == "--tools"), "{args:?}");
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

#[tokio::test]
async fn a_worker_can_show_only_files_and_views_inside_its_own_worktree() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let repo = f.path.join("repo");
    fs::write(repo.join("README.md"), "# main repo\n").unwrap();
    for args in [
        vec!["checkout", "-qb", "main"],
        vec!["add", "README.md"],
        vec!["commit", "-q", "-m", "initial"],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }

    let trees = f.path.join("repo.worktrees");
    let worker_tree = trees.join("worker-a");
    let other_tree = trees.join("worker-b");
    for (tree, branch) in [(&worker_tree, "worker-a"), (&other_tree, "worker-b")] {
        assert!(
            std::process::Command::new("git")
                .args([
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    branch,
                    tree.to_str().unwrap(),
                    "main",
                ])
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }

    // Minimal valid 1x1 PNG bytes.
    const PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, b'I',
        b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
    ];
    fs::create_dir_all(worker_tree.join("shots")).unwrap();
    fs::write(worker_tree.join("shots/preview.png"), PNG).unwrap();
    fs::write(worker_tree.join("shot.png"), PNG).unwrap();
    fs::create_dir_all(worker_tree.join("src")).unwrap();
    fs::write(worker_tree.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
    fs::write(other_tree.join("secret.png"), PNG).unwrap();
    let outside = f.path.join("outside.txt");
    fs::write(&outside, "secret\n").unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(repo.join("README.md"), worker_tree.join("leak.md")).unwrap();
        std::os::unix::fs::symlink(
            f.path.join("missing-outside.png"),
            worker_tree.join("dangling.png"),
        )
        .unwrap();
    }

    let workspace = f
        .state
        .store
        .create_workspace("repo", repo.to_str().unwrap())
        .unwrap();
    let worker = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "worker-a")
        .unwrap();
    let other = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "other")
        .unwrap();
    let plain_worker = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "plain-worker")
        .unwrap();
    f.state
        .store
        .set_session_role(worker.id, Some(AgentRole::Worker))
        .unwrap();
    f.state
        .store
        .set_session_role(plain_worker.id, Some(AgentRole::Worker))
        .unwrap();
    let worker_tree_str = worker_tree.to_str().unwrap().to_owned();
    f.state
        .store
        .set_session_checkout(
            worker.id,
            Some(&worker_tree_str),
            Some("worker-a"),
            Some("main"),
            "worktree",
        )
        .unwrap();
    let worker = f.state.store.get_session(worker.id).unwrap().unwrap();
    let token = running(&f, &worker).await;
    let mut events = f.state.activity.subscribe();

    // 1. Relative PNG inside worktree: resolves with the worker's checkout and serves as image/png.
    let shown = agent_call(
        &f,
        &token,
        "tendly_show",
        json!({"file": "shots/preview.png"}),
    )
    .await;
    assert_eq!(shown["isError"], false, "{shown}");
    let event = next_event(&mut events, "show").await;
    assert_eq!(event["target"]["kind"], "file");
    assert_eq!(event["target"]["workspace_id"], workspace.id.to_string());
    assert_eq!(event["target"]["path"], "shots/preview.png");
    assert_eq!(event["target"]["checkout"], worker_tree_str);
    assert_eq!(event["target"]["exact"], true);

    let asset_uri = format!(
        "/api/workspaces/{}/asset?path={}&checkout={}",
        workspace.id,
        url_escape(event["target"]["path"].as_str().unwrap()),
        url_escape(event["target"]["checkout"].as_str().unwrap()),
    );
    let response = f
        .app()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(&asset_uri)
                .header("host", "127.0.0.1:8787")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(&body[..], PNG);

    // 2. Root-level `./shot.png` and absolute path inside worktree normalize to clean relative paths.
    let shown = agent_call(&f, &token, "tendly_show", json!({"file": "./shot.png"})).await;
    assert_eq!(shown["isError"], false, "{shown}");
    let event = next_event(&mut events, "show").await;
    assert_eq!(event["target"]["path"], "shot.png");
    assert_eq!(event["target"]["checkout"], worker_tree_str);
    assert_eq!(event["target"]["exact"], true);

    let abs_inside = worker_tree.join("src/lib.rs").to_str().unwrap().to_owned();
    let shown = agent_call(
        &f,
        &token,
        "tendly_show",
        json!({"file": abs_inside, "line": 1}),
    )
    .await;
    assert_eq!(shown["isError"], false, "{shown}");
    let event = next_event(&mut events, "show").await;
    assert_eq!(event["target"]["path"], "src/lib.rs");
    assert_eq!(event["target"]["line"], 1);
    assert_eq!(event["target"]["checkout"], worker_tree_str);
    assert_eq!(event["target"]["exact"], true);

    // 3. Out-of-bounds, symlink escape, protected, directory, and missing paths are refused cleanly.
    let refused_paths = vec![
        "../repo/README.md".to_owned(),
        "shots/../../outside.txt".to_owned(),
        repo.join("README.md").to_str().unwrap().to_owned(),
        other_tree.join("secret.png").to_str().unwrap().to_owned(),
        outside.to_str().unwrap().to_owned(),
        f.path
            .join("no-such-outside.png")
            .to_str()
            .unwrap()
            .to_owned(),
        ".git".to_owned(),
        "shots".to_owned(),
        ".".to_owned(),
        "shots/missing.png".to_owned(),
        #[cfg(unix)]
        "leak.md".to_owned(),
        #[cfg(unix)]
        "dangling.png".to_owned(),
    ];
    for bad in refused_paths {
        let result = agent_call(&f, &token, "tendly_show", json!({"file": bad})).await;
        assert_eq!(
            result["isError"], true,
            "expected error for {bad}: {result}"
        );
        let message = result["content"][0]["text"].as_str().unwrap_or_default();
        assert!(!message.is_empty(), "expected clear error for {bad}");
    }

    // 4. Git changes open the worker's own worktree.
    let shown = agent_call(&f, &token, "tendly_show", json!({"changes": true})).await;
    assert_eq!(shown["isError"], false, "{shown}");
    let event = next_event(&mut events, "show").await;
    assert_eq!(event["target"]["kind"], "changes");
    assert_eq!(event["target"]["workspace_id"], workspace.id.to_string());
    assert_eq!(event["target"]["checkout"], worker_tree_str);

    // 5. Session view allows only the worker's own session, never another session.
    let shown = agent_call(
        &f,
        &token,
        "tendly_show",
        json!({"session_id": worker.id.to_string()}),
    )
    .await;
    assert_eq!(shown["isError"], false, "{shown}");
    let event = next_event(&mut events, "show").await;
    assert_eq!(event["target"]["kind"], "session");
    assert_eq!(event["target"]["session_id"], worker.id.to_string());

    let denied = agent_call(
        &f,
        &token,
        "tendly_show",
        json!({"session_id": other.id.to_string()}),
    )
    .await;
    assert_eq!(denied["isError"], true, "{denied}");
    assert!(
        denied["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("own session"),
        "{denied}"
    );

    // 6. A non-isolated worker is scoped to the workspace directory, not outside it.
    let plain_token = running(&f, &plain_worker).await;
    let shown = agent_call(
        &f,
        &plain_token,
        "tendly_show",
        json!({"file": "README.md"}),
    )
    .await;
    assert_eq!(shown["isError"], false, "{shown}");
    let event = next_event(&mut events, "show").await;
    assert_eq!(event["target"]["path"], "README.md");
    assert!(event["target"]["checkout"].is_null());
    assert_eq!(event["target"]["exact"], true);

    let escaped = agent_call(
        &f,
        &plain_token,
        "tendly_show",
        json!({"file": outside.to_str().unwrap()}),
    )
    .await;
    assert_eq!(escaped["isError"], true, "{escaped}");

    f.state.runtime.stop(&worker.id.to_string()).await.unwrap();
    f.state
        .runtime
        .stop(&plain_worker.id.to_string())
        .await
        .unwrap();
}

#[tokio::test]
async fn the_delivery_report_survives_later_progress_reports() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("delivery", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let worker = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "worker")
        .unwrap();
    let report = |state, summary| {
        f.state
            .store
            .add_report(
                worker.id,
                tendly_persistence::NewReport {
                    state,
                    summary,
                    detail: None,
                    question: None,
                },
            )
            .unwrap()
    };
    let none = f
        .state
        .store
        .last_report_in_state(worker.id, ReportState::Ready)
        .unwrap();
    assert!(none.is_none());
    report(ReportState::Ready, "Shipped the layout.");
    report(ReportState::Progress, "Looking at the follow-up.");
    let latest = f.state.store.reports(worker.id, 1).unwrap();
    assert_eq!(latest[0].summary, "Looking at the follow-up.");
    let delivery = f
        .state
        .store
        .last_report_in_state(worker.id, ReportState::Ready)
        .unwrap()
        .unwrap();
    assert_eq!(delivery.summary, "Shipped the layout.");
}

#[tokio::test]
async fn brain_notes_are_scoped_editable_and_injected_at_launch() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let store = &f.state.store;
    let workspace = store
        .create_workspace("notes", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let brain = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "brain")
        .unwrap();
    let worker = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "worker")
        .unwrap();
    let (code, _) = call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{}/role", brain.id),
        json!({"role":"brain"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let (code, _) = call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{}/role", worker.id),
        json!({"role":"worker"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let token = running(&f, &brain).await;
    let result = agent_call(&f, &token, "tendly_note", json!({
        "action":"add","content":"Prefer warm colors","reason":"Consistent appearance","source":"person"
    })).await;
    assert_eq!(result["isError"], false, "{result}");
    let created = tool_text(&result);
    let scoped = agent_call(
        &f,
        &token,
        "tendly_note",
        json!({
            "action":"add","workspace_id":workspace.id,"content":"Release from main",
            "reason":"Release automation","source":"confirmed_inference","kind":"fact"
        }),
    )
    .await;
    assert_eq!(scoped["isError"], false, "{scoped}");
    let scoped = tool_text(&scoped);
    let scoped_list = agent_call(
        &f,
        &token,
        "tendly_note",
        json!({
            "action":"list", "workspace_id": workspace.id
        }),
    )
    .await;
    assert_eq!(scoped_list["isError"], false, "{scoped_list}");
    assert_eq!(tool_text(&scoped_list), json!([scoped]));

    let brain_spec = launch::build(&f.state, &brain, f.path.join("repo")).unwrap();
    let worker_spec = launch::build(&f.state, &worker, f.path.join("repo")).unwrap();
    for phrase in ["Prefer warm colors", "Release from main"] {
        assert!(brain_spec.args.iter().any(|arg| arg.contains(phrase)));
        assert!(!worker_spec.args.iter().any(|arg| arg.contains(phrase)));
    }

    let neutral = store
        .create_brain_directory(f.path.join("neutral").to_str().unwrap())
        .unwrap();
    let fresh_brain = store
        .create_session(neutral.id, ProviderKind::Codex, "new brain")
        .unwrap();
    store
        .set_session_role(fresh_brain.id, Some(AgentRole::Brain))
        .unwrap();
    let fresh_spec = launch::build(&f.state, &fresh_brain, f.path.join("repo")).unwrap();
    let prompt = fresh_spec
        .args
        .iter()
        .find(|arg| arg.starts_with("developer_instructions="))
        .unwrap();
    assert!(prompt.contains("Prefer warm colors"));
    assert!(!prompt.contains("Release from main"));

    let token = brain_spec.env["TENDLY_AGENT_TOKEN"].as_str();
    let notes = agent_call(&f, token, "tendly_note", json!({"action":"list"})).await;
    assert_eq!(tool_text(&notes), json!([created]));
    let wrong_scope = agent_call(
        &f,
        token,
        "tendly_note",
        json!({"action":"remove","id":scoped["id"]}),
    )
    .await;
    assert_eq!(wrong_scope["isError"], true);
    let updated = agent_call(
        &f,
        token,
        "tendly_note",
        json!({
            "action":"update","id":created["id"],"content":"Keep the dock palette",
            "reason":"Personal preference","source":"person"
        }),
    )
    .await;
    assert_eq!(tool_text(&updated)["content"], "Keep the dock palette");
    let removed = agent_call(
        &f,
        token,
        "tendly_note",
        json!({"action":"remove","id":created["id"]}),
    )
    .await;
    assert_eq!(removed["isError"], false, "{removed}");
    let notes = agent_call(&f, token, "tendly_note", json!({"action":"list"})).await;
    assert_eq!(tool_text(&notes), json!([]));
}
