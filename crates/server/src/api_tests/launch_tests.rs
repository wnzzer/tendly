use super::*;

const NATIVE_ID: &str = "11111111-2222-3333-4444-555555555555";

fn mark_conversation(f: &Fixture, id: SessionId) -> Session {
    f.state
        .store
        .set_interaction_mode(id, InteractionMode::Structured)
        .unwrap();
    f.state
        .store
        .set_native_conversation_id(id, NATIVE_ID)
        .unwrap();
    f.state.store.get_session(id).unwrap().unwrap()
}

async fn reopen(f: &Fixture, source: &Session) -> Session {
    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{}/terminal", source.id),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["id"].as_str().unwrap().parse().unwrap();
    f.state.store.get_session(id).unwrap().unwrap()
}

#[tokio::test]
async fn terminal_launch_pins_snapshot_revision_credentials_and_flags_for_every_client() {
    for (provider, config_key, key_variable, model, effort_flag) in [
        (
            ProviderKind::ClaudeCode,
            "CLAUDE_CONFIG_DIR",
            "ANTHROPIC_API_KEY",
            "chosen-model",
            "--effort",
        ),
        (
            ProviderKind::Codex,
            "CODEX_HOME",
            "OPENAI_API_KEY",
            "chosen-model",
            "-c",
        ),
        (
            ProviderKind::Pi,
            "PI_CODING_AGENT_DIR",
            "TENDLY_PI_API_KEY",
            "tendly/chosen-model",
            "--thinking",
        ),
    ] {
        let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        let workspace = f
            .state
            .store
            .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
            .unwrap();
        let (status, _) = call(
            f.app(),
            "PUT",
            "/api/secrets/TENDLY_SECRET_LAUNCH",
            json!({"value":"synthetic-launch-key"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let mode = match provider {
            ProviderKind::ClaudeCode => "plan",
            ProviderKind::Codex => "interactive",
            _ => "native",
        };
        let (status, body) = call(f.app(), "POST", "/api/endpoint-profiles", json!({
            "name":"launch fixture", "provider":provider, "endpoint_url":"https://original.example.test/v1",
            "secret_ref":"env:TENDLY_SECRET_LAUNCH", "model":"template-model", "effort":"low", "permission_mode":mode,
            "environment":{"LAUNCH_MARKER":{"kind":"literal","value":"original"}}
        })).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let mut profile: EndpointProfile = serde_json::from_value(body).unwrap();
        let created = f
            .state
            .store
            .create_session_with_profile(workspace.id, provider, "source", Some(profile.id))
            .unwrap();
        // A session-level choice is part of the pinned launch, not the template.
        assert!(
            f.state
                .store
                .switch_session_configuration_with_effort(
                    created.id,
                    Some(profile.id),
                    Some("chosen-model".into()),
                    Some("high".into())
                )
                .unwrap()
        );
        let source = mark_conversation(&f, created.id);
        let original = launch::prepare(&f.state, &source).await.unwrap();
        profile.endpoint_url = Some("https://changed.example.test/v1".into());
        profile.model = Some("changed-model".into());
        assert!(f.state.store.update_endpoint_profile(&profile).unwrap());
        let terminal = reopen(&f, &source).await;
        assert_eq!(
            serde_json::to_value(&terminal.endpoint_snapshot).unwrap(),
            serde_json::to_value(&source.endpoint_snapshot).unwrap()
        );
        assert_eq!(terminal.environment, source.environment);
        assert_eq!(terminal.resume_configuration_revision, Some(1));
        // Moving the source to its next context must not move this terminal.
        assert!(
            f.state
                .store
                .switch_session_configuration(source.id, Some(profile.id), None)
                .unwrap()
        );
        let spec = launch::prepare(&f.state, &terminal).await.unwrap();
        assert_eq!(spec.env[config_key], original.env[config_key]);
        assert_eq!(spec.env[key_variable], "synthetic-launch-key");
        assert_eq!(spec.env["LAUNCH_MARKER"], "original");
        let args = without_tendly(&spec.args);
        assert!(
            args.windows(2).any(|pair| pair == ["--model", model]),
            "{args:?}"
        );
        assert!(args.iter().any(|arg| arg == effort_flag), "{args:?}");
        assert!(
            args.iter()
                .any(|arg| arg == "high" || arg == "model_reasoning_effort=\"high\""),
            "{args:?}"
        );
        let resume = crate::adapters::agent(provider)
            .unwrap()
            .resume_args(NATIVE_ID);
        assert!(args.ends_with(&resume), "{args:?}");
        assert!(
            !args.iter().any(|arg| arg == "--name"),
            "continuation keeps its original native title"
        );
        match provider {
            ProviderKind::ClaudeCode => {
                // Claude Code adds /v1 itself.
                assert_eq!(
                    spec.env["ANTHROPIC_BASE_URL"],
                    "https://original.example.test"
                );
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--permission-mode", "plan"])
                );
            }
            ProviderKind::Codex => {
                let config =
                    fs::read_to_string(PathBuf::from(&spec.env[config_key]).join("config.toml"))
                        .unwrap();
                assert!(config.contains("https://original.example.test/v1"));
                assert!(
                    args.iter()
                        .any(|arg| arg == "approval_policy=\"on-request\"")
                );
            }
            ProviderKind::Pi => {
                let config =
                    fs::read_to_string(PathBuf::from(&spec.env[config_key]).join("models.json"))
                        .unwrap();
                assert!(config.contains("https://original.example.test/v1"));
                assert!(!config.contains("synthetic-launch-key"));
            }
            _ => unreachable!(),
        }
        // Continuing a continuation resolves to the same original home, not a
        // new directory under the intermediate terminal's Tendly id.
        let nested = reopen(&f, &terminal).await;
        assert_eq!(nested.resume_source_id, Some(source.id));
        assert_eq!(nested.resume_configuration_revision, Some(1));
        let nested_spec = launch::prepare(&f.state, &nested).await.unwrap();
        assert_eq!(nested_spec.env[config_key], original.env[config_key]);
    }
}

#[tokio::test]
async fn terminal_launch_keeps_the_sources_worktree() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let repo = f.path.join("repo");
    assert!(
        Command::new("git")
            .args(["commit", "--allow-empty", "-qm", "fixture"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    let checkout = f.path.join("continuation-worktree");
    assert!(
        Command::new("git")
            .args(["worktree", "add", "-qb", "continuation-fixture"])
            .arg(&checkout)
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    let checkout = dunce::canonicalize(checkout).unwrap();
    let workspace = f
        .state
        .store
        .create_workspace("fixture", repo.to_str().unwrap())
        .unwrap();
    let created = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "worktree source")
        .unwrap();
    assert!(
        f.state
            .store
            .set_session_checkout(
                created.id,
                checkout.to_str(),
                Some("continuation-fixture"),
                None,
                "fixture"
            )
            .unwrap()
    );
    let source = mark_conversation(&f, created.id);
    let terminal = reopen(&f, &source).await;
    assert_eq!(terminal.checkout_path, source.checkout_path);
    assert_eq!(terminal.checkout_branch, source.checkout_branch);
    assert!(
        f.state
            .store
            .set_session_checkout(source.id, None, None, None, "workspace")
            .unwrap()
    );
    assert_eq!(
        launch::prepare(&f.state, &terminal).await.unwrap().cwd,
        checkout
    );
}

#[tokio::test]
async fn terminal_launch_failure_leaves_no_session_record() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let (_, body) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name":"blocked", "provider":"codex", "permission_mode":"blocked"}),
    )
    .await;
    let profile: EndpointProfile = serde_json::from_value(body).unwrap();
    let created = f
        .state
        .store
        .create_session_with_profile(
            workspace.id,
            ProviderKind::Codex,
            "blocked source",
            Some(profile.id),
        )
        .unwrap();
    let source = mark_conversation(&f, created.id);
    let (status, _) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{}/terminal", source.id),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(f.state.store.list_sessions(None).unwrap().len(), 1);
    assert!(f.state.runtime.get(&source.id.to_string()).is_none());
}

#[tokio::test]
async fn terminal_launch_of_imported_history_keeps_the_original_home_and_one_resume_selector() {
    let mut f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    for provider in ProviderKind::AGENTS {
        let (source_id, directory) = f.native_source(provider, Vec::new());
        let source = f
            .state
            .store
            .import_native_session(
                workspace.id,
                provider,
                "imported",
                &source_id,
                NATIVE_ID,
                directory.to_str().unwrap(),
            )
            .unwrap();
        let terminal = reopen(&f, &source).await;
        assert_eq!(terminal.native_source_id, source.native_source_id);
        assert_eq!(terminal.native_config_dir, source.native_config_dir);
        let spec = launch::prepare(&f.state, &terminal).await.unwrap();
        let client = crate::adapters::agent(provider).unwrap();
        assert_eq!(spec.env[client.config_key()], directory.to_string_lossy());
        assert_eq!(without_tendly(&spec.args), client.resume_args(NATIVE_ID));
        let again = f
            .state
            .store
            .import_native_session(
                workspace.id,
                provider,
                "imported again",
                &source_id,
                NATIVE_ID,
                directory.to_str().unwrap(),
            )
            .unwrap();
        assert_eq!(
            again.id, source.id,
            "reimport finds the owner, never a terminal view"
        );
        let second = reopen(&f, &source).await;
        assert_ne!(second.id, terminal.id);
    }
}

#[tokio::test]
async fn choosing_a_new_context_detaches_a_terminal_from_its_original_home() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let created = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "source")
        .unwrap();
    let source = mark_conversation(&f, created.id);
    for change_endpoint in [true, false] {
        let terminal = reopen(&f, &source).await;
        let original = launch::prepare(&f.state, &terminal).await.unwrap();
        if change_endpoint {
            assert!(
                f.state
                    .store
                    .switch_session_configuration(terminal.id, None, Some("different-model".into()))
                    .unwrap()
            );
        } else {
            assert!(
                f.state
                    .store
                    .set_session_checkout(terminal.id, None, None, None, "workspace")
                    .unwrap()
            );
        }
        let changed = f.state.store.get_session(terminal.id).unwrap().unwrap();
        assert_eq!(changed.resume_source_id, None);
        assert_eq!(changed.resume_configuration_revision, None);
        assert_eq!(changed.provider_session_id, None);
        let plan = launch::prepare(&f.state, &changed).await.unwrap();
        assert_ne!(plan.env["CODEX_HOME"], original.env["CODEX_HOME"]);
        assert!(!plan.args.iter().any(|arg| arg == "resume"));
    }
}

async fn launch_plan(
    f: &Fixture,
    id: SessionId,
    peer: Option<&str>,
    query: &str,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri(format!("/api/sessions/{id}/launch-plan{query}"))
        .header("host", "127.0.0.1:8787")
        .header("x-tendly-client", "cli")
        .body(Body::empty())
        .unwrap();
    if let Some(peer) = peer {
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo::<SocketAddr>(
                peer.parse().unwrap(),
            ));
    }
    let response = f.app().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn launch_plan_continues_the_conversation_for_this_machine_only_and_records_nothing() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let created = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "cli source")
        .unwrap();
    let source = mark_conversation(&f, created.id);
    let before = f.state.store.list_sessions(None).unwrap().len();

    let (status, plan) = launch_plan(&f, source.id, Some("127.0.0.1:50000"), "").await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let args: Vec<&str> = plan["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    assert!(
        args.windows(2).any(|pair| pair == ["resume", NATIVE_ID]),
        "{args:?}"
    );
    let home = plan["env"]["CODEX_HOME"].as_str().unwrap();
    assert!(home.contains(&source.id.to_string()), "{home}");
    assert_eq!(plan["provider_session_id"], NATIVE_ID);
    assert_eq!(f.state.store.list_sessions(None).unwrap().len(), before);

    for peer in [None, Some("192.168.0.9:50000")] {
        let (status, body) = launch_plan(&f, source.id, peer, "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert!(body.get("env").is_none());
    }
}

#[tokio::test]
async fn launch_plan_refuses_a_running_session_unless_forced_and_needs_a_conversation() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let fresh = f
        .state
        .store
        .create_session(
            workspace.id,
            ProviderKind::ClaudeCode,
            "no conversation yet",
        )
        .unwrap();
    let (status, _) = launch_plan(&f, fresh.id, Some("127.0.0.1:50000"), "").await;
    assert_eq!(status, StatusCode::CONFLICT);

    let source = mark_conversation(&f, fresh.id);
    f.state
        .store
        .set_session_status(source.id, SessionStatus::Running)
        .unwrap();
    let (status, body) = launch_plan(&f, source.id, Some("127.0.0.1:50000"), "").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body["error"].as_str().unwrap().contains("--force"));
    let (status, plan) = launch_plan(&f, source.id, Some("[::1]:50000"), "?force=true").await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert!(
        plan["args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|arg| arg == "--resume")
    );
}

/// What a ticket's worker starts its client with. Nobody is at these clients
/// to answer an approval, so every client runs unattended -- whatever the
/// endpoint says, and whether or not the ticket gave the worker a worktree of
/// its own (permission-boundary.md). An ordinary session on the same endpoint
/// is untouched.
#[tokio::test]
async fn ticket_workers_start_unattended_on_every_client() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    // `native` is the client's own default and `trusted` the person saying
    // "do not ask": neither changes a worker, and neither does the middle one.
    for mode in ["native", "interactive", "trusted"] {
        for provider in ProviderKind::AGENTS {
            let (status, body) = call(
                f.app(),
                "POST",
                "/api/endpoint-profiles",
                json!({"name":format!("{mode} {provider:?}"), "provider":provider, "permission_mode":mode}),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            let profile: EndpointProfile = serde_json::from_value(body).unwrap();
            let session = f
                .state
                .store
                .create_session_with_profile(workspace.id, provider, "worker", Some(profile.id))
                .unwrap();
            f.state
                .store
                .set_session_role(session.id, Some(tendly_domain::AgentRole::Worker))
                .unwrap();
            let session = f.state.store.get_session(session.id).unwrap().unwrap();
            assert!(
                session.checkout_path.is_none(),
                "a worker may work in the shared directory"
            );
            let policy = crate::preferences::worker_policy(&f.state, &session)
                .await
                .unwrap();
            assert_eq!(
                policy,
                Some(crate::preferences::WorkerPolicy::Trusted),
                "{provider:?} on {mode}"
            );
            let spec = crate::launch::prepare(&f.state, &session).await.unwrap();
            let init = crate::conversations::chat_init(&spec, &session, policy);
            assert!(init.full_trust, "{provider:?} on {mode}");
            assert_unattended(&provider, &init);

            // The person's own session on that endpoint keeps its mode.
            let plain = f
                .state
                .store
                .create_session_with_profile(workspace.id, provider, "plain", Some(profile.id))
                .unwrap();
            assert_eq!(
                crate::preferences::worker_policy(&f.state, &plain)
                    .await
                    .unwrap(),
                None,
                "{provider:?} on {mode}"
            );
            let spec = crate::launch::prepare(&f.state, &plain).await.unwrap();
            let init = crate::conversations::chat_init(&spec, &plain, None);
            assert!(!init.full_trust, "{provider:?} on {mode}");
        }
    }
}

/// The launch each client takes when nothing will ask a person: Claude Code
/// bypasses its permission prompts, Codex turns approvals off and drops the
/// sandbox, Antigravity runs agy's own auto mode. Pi has no such mode: its
/// tools always run.
fn assert_unattended(provider: &ProviderKind, init: &crate::chat_adapter::ChatInit) {
    match provider {
        ProviderKind::ClaudeCode => {
            let launch = crate::claude_chat::claude_launch(init).unwrap();
            assert!(
                launch
                    .args
                    .windows(2)
                    .any(|pair| pair == ["--permission-mode", "bypassPermissions"]),
                "{:?}",
                launch.args
            );
        }
        ProviderKind::Codex => {
            let launch = crate::codex_chat::codex_launch(init).unwrap();
            for expected in [
                ["-c", "approval_policy=\"never\""],
                ["-c", "sandbox_mode=\"danger-full-access\""],
            ] {
                assert!(
                    launch.args.windows(2).any(|args| args == expected),
                    "{expected:?} is missing from {:?}",
                    launch.args
                );
            }
            assert_eq!(launch.thread["approvalPolicy"], "never");
            assert_eq!(launch.thread["sandbox"], "danger-full-access");
        }
        ProviderKind::Gemini => {
            let launch = crate::gemini_chat::gemini_launch(init, None).unwrap();
            assert_eq!(launch.mode.as_deref(), Some("auto"));
        }
        ProviderKind::Pi => {
            let args = crate::pi_chat::pi_launch(init).unwrap();
            assert_eq!(&args[..2], ["--mode", "rpc"]);
        }
        ProviderKind::Terminal => unreachable!("terminals are not agents"),
    }
}

/// An endpoint that asks for more care than trust keeps it for a worker too:
/// a plan profile leaves Claude Code reading rather than editing, and a
/// blocked profile still refuses the launch.
#[tokio::test]
async fn a_workers_stricter_endpoint_keeps_its_mode() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    for (mode, kept) in [("plan", "--permission-mode plan"), ("blocked", "")] {
        let (status, body) = call(
            f.app(),
            "POST",
            "/api/endpoint-profiles",
            json!({"name":format!("{mode} worker"), "provider":"claude_code", "permission_mode":mode}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let profile: EndpointProfile = serde_json::from_value(body).unwrap();
        let session = f
            .state
            .store
            .create_session_with_profile(
                workspace.id,
                ProviderKind::ClaudeCode,
                "worker",
                Some(profile.id),
            )
            .unwrap();
        f.state
            .store
            .set_session_role(session.id, Some(tendly_domain::AgentRole::Worker))
            .unwrap();
        let session = f.state.store.get_session(session.id).unwrap().unwrap();
        let policy = crate::preferences::worker_policy(&f.state, &session)
            .await
            .unwrap();
        assert_eq!(
            policy,
            Some(crate::preferences::WorkerPolicy::Endpoint),
            "{mode}"
        );
        let spec = match crate::launch::prepare(&f.state, &session).await {
            Ok(spec) => spec,
            Err(error) => {
                assert_eq!(mode, "blocked", "{error:?}");
                continue;
            }
        };
        let init = crate::conversations::chat_init(&spec, &session, policy);
        assert!(!init.full_trust, "{mode}");
        let launch = crate::claude_chat::claude_launch(&init).unwrap();
        let pair: Vec<&str> = kept.splitn(2, ' ').collect();
        assert!(
            launch
                .args
                .windows(2)
                .any(|args| args == [pair[0], pair[1]]),
            "{kept} is missing from {:?}",
            launch.args
        );
        assert!(
            !launch
                .args
                .windows(2)
                .any(|pair| pair == ["--permission-mode", "bypassPermissions"]),
            "{mode} must not become trust: {:?}",
            launch.args
        );
    }
}

/// A worker whose endpoint asks for `plan` is not moved off it by the
/// client's own preference: the endpoint's stricter mode is the whole point
/// of choosing it. An ordinary session on the same endpoint still follows the
/// preference, as it always did.
#[tokio::test]
async fn a_workers_plan_endpoint_outranks_the_client_preference() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let (status, body) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name":"plan", "provider":"claude_code", "permission_mode":"plan"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile: EndpointProfile = serde_json::from_value(body).unwrap();
    let (status, _) = call(
        f.app(),
        "PUT",
        "/api/preferences",
        json!({"claude_code":{"permission":"ask"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let worker = f
        .state
        .store
        .create_session_with_profile(
            workspace.id,
            ProviderKind::ClaudeCode,
            "worker",
            Some(profile.id),
        )
        .unwrap();
    f.state
        .store
        .set_session_role(worker.id, Some(tendly_domain::AgentRole::Worker))
        .unwrap();
    let worker = f.state.store.get_session(worker.id).unwrap().unwrap();
    let pinned = crate::preferences::worker_policy(&f.state, &worker)
        .await
        .unwrap()
        .is_some();
    assert!(pinned, "the endpoint's plan holds for the worker");
    assert_eq!(
        crate::conversations::start_permission(&f.state, &worker, pinned)
            .await
            .unwrap(),
        None,
        "the worker is left in its endpoint's plan"
    );

    let ordinary = f
        .state
        .store
        .create_session_with_profile(
            workspace.id,
            ProviderKind::ClaudeCode,
            "ordinary",
            Some(profile.id),
        )
        .unwrap();
    assert_eq!(
        crate::conversations::start_permission(&f.state, &ordinary, false)
            .await
            .unwrap()
            .as_deref(),
        Some("ask"),
        "the person's own session still follows the preference"
    );
}

/// The case that reached the person: an isolated ticket (a worktree of its
/// own) on a host account endpoint (`permission_mode: native`, a reference to
/// the machine's own `~/.claude`). Its claude worker must still start with the
/// unattended flags: a native profile supplies no mode of its own, so nothing
/// but full trust can say "do not ask".
#[tokio::test]
async fn an_isolated_worker_on_a_host_account_endpoint_runs_unattended() {
    let mut f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let worktree = f.path.join("worktree");
    assert!(
        Command::new("git")
            .args(["commit", "--allow-empty", "-qm", "fixture"])
            .current_dir(f.path.join("repo"))
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["worktree", "add", "-qb", "task-fixture"])
            .arg(&worktree)
            .current_dir(f.path.join("repo"))
            .status()
            .unwrap()
            .success()
    );
    let worktree = dunce::canonicalize(worktree).unwrap();
    let (source_id, _) = f.native_source(ProviderKind::ClaudeCode, Vec::new());
    let (status, profile) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles/import-native",
        json!({"source_id":source_id, "name":"Host account", "confirmed_shared_config":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    assert_eq!(profile["permission_mode"], "native");
    let profile: EndpointProfile = serde_json::from_value(profile).unwrap();
    assert!(profile.native_config.is_some(), "a host account endpoint");

    let session = f
        .state
        .store
        .create_session_with_profile(
            workspace.id,
            ProviderKind::ClaudeCode,
            "worker",
            Some(profile.id),
        )
        .unwrap();
    f.state
        .store
        .set_session_role(session.id, Some(tendly_domain::AgentRole::Worker))
        .unwrap();
    let (path, label) = (worktree.to_str().unwrap().to_owned(), "task".to_owned());
    assert!(
        f.state
            .store
            .set_session_checkout(session.id, Some(&path), Some("task-fixture"), None, &label)
            .unwrap(),
        "an isolated worker keeps its own worktree"
    );
    let session = f.state.store.get_session(session.id).unwrap().unwrap();
    assert!(session.checkout_path.is_some());

    let policy = crate::preferences::worker_policy(&f.state, &session)
        .await
        .unwrap();
    assert_eq!(
        policy,
        Some(crate::preferences::WorkerPolicy::Trusted),
        "a native endpoint does not ask for more care than trust"
    );
    let spec = crate::launch::prepare(&f.state, &session).await.unwrap();
    let init = crate::conversations::chat_init(&spec, &session, policy);
    assert!(init.full_trust);
    assert_unattended(&ProviderKind::ClaudeCode, &init);
    let launch = crate::claude_chat::claude_launch(&init).unwrap();
    assert!(
        launch
            .args
            .iter()
            .any(|arg| arg == "--allow-dangerously-skip-permissions"),
        "{:?}",
        launch.args
    );
    assert!(
        !launch
            .args
            .windows(2)
            .any(|pair| pair == ["--permission-mode", "default"]
                || pair == ["--permission-mode", "manual"]),
        "no later mode may take it back: {:?}",
        launch.args
    );
}

#[tokio::test]
async fn codex_window_reaches_native_and_managed_brains_and_chats() {
    let mut f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (source, home) = f.native_source(ProviderKind::Codex, vec![]);
    let host = "model_context_window = 120000\nmodel_auto_compact_token_limit = 70000\n";
    fs::write(home.join("config.toml"), host).unwrap();
    let (_, profile) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles/import-native",
        json!({"source_id":source, "name":"Codex host", "confirmed_shared_config":true}),
    )
    .await;
    let native: EndpointProfile = serde_json::from_value(profile).unwrap();
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    for endpoint in [native.id, f.endpoint("codex")] {
        let (status, _) = call(f.app(), "PATCH", &format!("/api/endpoint-profiles/{endpoint}"),
            json!({"environment":{"WINDOW_PROBE":{"kind":"main_model_context"},"ENDPOINT_PROBE":{"kind":"literal","value":"alpha"}}})).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = call(f.app(), "PUT", &format!("/api/endpoint-profiles/{endpoint}/context-windows"),
            json!({"models":{"default":{"context_window":80000},"probe-model":{"context_window":96000}}})).await;
        assert_eq!(status, StatusCode::OK);
        // Fetching a catalog must not make the default entry disappear.
        let profile = f
            .state
            .store
            .get_endpoint_profile(endpoint)
            .unwrap()
            .unwrap();
        for (warm, model, expected) in [
            (false, None, "80000"),
            (true, None, "80000"),
            (true, Some("probe-model"), "96000"),
        ] {
            if warm {
                let catalog = crate::model_catalog::parse_models(
                    json!({"data":[{"id":"catalog-default","isDefault":true}]}),
                    "fixture".into(),
                )
                .unwrap();
                crate::model_catalog::remember(&f.state, &profile, catalog);
            }
            let ordinary = f
                .state
                .store
                .create_session_with_configuration(
                    workspace.id,
                    ProviderKind::Codex,
                    "ordinary",
                    Some(endpoint),
                    model.map(String::from),
                    None,
                    Default::default(),
                    false,
                )
                .unwrap();
            let brain = crate::orchestrator::new_brain(
                &f.state,
                ProviderKind::Codex,
                Some(endpoint),
                model.map(String::from),
                None,
                None,
            )
            .await
            .unwrap();
            let brain_id = brain.id;
            for session in [ordinary, brain] {
                let spec = crate::launch::prepare(&f.state, &session).await.unwrap();
                assert_eq!(spec.env["ENDPOINT_PROBE"], "alpha");
                assert_eq!(spec.env["WINDOW_PROBE"], expected);
                let init = crate::conversations::chat_init(&spec, &session, None);
                let launch = crate::codex_chat::codex_launch(&init).unwrap();
                let windows: Vec<_> = launch
                    .args
                    .windows(2)
                    .filter(|pair| pair[0] == "-c")
                    .filter_map(|pair| pair[1].strip_prefix("model_context_window="))
                    .collect();
                assert_eq!(windows, [expected], "{}", session.title);
                assert!(
                    !launch
                        .args
                        .iter()
                        .any(|s| s.starts_with("model_auto_compact_token_limit="))
                );
                assert_eq!(launch.thread.get("model").and_then(Value::as_str), model);
                if session.id == brain_id {
                    assert!(launch.args.iter().any(|s| s == "features.shell_tool=false"));
                    assert!(!init.full_trust);
                }
            }
        }
        let other = crate::orchestrator::new_brain(
            &f.state,
            ProviderKind::Codex,
            Some(endpoint),
            Some("other-model".into()),
            None,
            None,
        )
        .await
        .unwrap();
        let spec = crate::launch::prepare(&f.state, &other).await.unwrap();
        assert!(!spec.env.contains_key("WINDOW_PROBE"));
        assert!(
            !spec
                .args
                .iter()
                .any(|s| s.starts_with("model_context_window="))
        );
    }
    assert_eq!(fs::read_to_string(home.join("config.toml")).unwrap(), host);
}
