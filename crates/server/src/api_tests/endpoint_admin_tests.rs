//! Managing an endpoint from the window and through `tendly_endpoint`:
//! pausing and enabling it, its environment variables, and its own context
//! windows. Every agent change waits for the person.

use super::*;

async fn claude_endpoint(f: &Fixture, model: &str) -> EndpointProfile {
    crate::secrets::store(
        &f.state.state_dir,
        "TENDLY_SECRET_ADMIN",
        "synthetic-admin-key",
    )
    .unwrap();
    let (status, body) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({
            "name": "Relay", "provider": "claude_code",
            "endpoint_url": "https://relay.example.test",
            "secret_ref": "env:TENDLY_SECRET_ADMIN", "model": model,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    serde_json::from_value(body).unwrap()
}

async fn endpoint_tool(f: &Fixture, arguments: Value) -> Value {
    let (_, result) = agent_request(
        f.app(),
        "POST",
        "/api/agent/call",
        None,
        Some("agent"),
        json!({ "name": "tendly_endpoint", "arguments": arguments }),
    )
    .await;
    result
}

/// Call the tool, wait for its card, answer it, and return the card and the
/// tool's answer.
async fn answered(
    f: &Fixture,
    events: &mut tokio::sync::broadcast::Receiver<Value>,
    arguments: Value,
    approve: bool,
) -> (Value, Value) {
    let app = f.app();
    let pending = tokio::spawn(async move {
        agent_request(
            app,
            "POST",
            "/api/agent/call",
            None,
            Some("agent"),
            json!({ "name": "tendly_endpoint", "arguments": arguments }),
        )
        .await
    });
    let request = next_event(events, "request").await;
    let (status, _) = call(
        f.app(),
        "POST",
        &format!(
            "/api/agent-activity/requests/{}",
            request["id"].as_str().unwrap()
        ),
        json!({ "approve": approve }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    (request, pending.await.unwrap().1)
}

fn error_text(result: &Value) -> String {
    assert_eq!(result["isError"], true, "{result}");
    result["content"][0]["text"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn deleting_or_pausing_an_endpoint_through_the_tool_waits_for_the_person() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let profile = claude_endpoint(&f, "claude-3-7-sonnet").await;
    let id = profile.id.to_string();

    // No window open: nobody can confirm, so nothing is deleted or paused.
    for action in ["delete", "disable"] {
        let text = error_text(&endpoint_tool(&f, json!({ "action": action, "id": id })).await);
        assert!(text.contains("No Tendly window"), "{action}: {text}");
    }
    let kept = f
        .state
        .store
        .get_endpoint_profile(profile.id)
        .unwrap()
        .unwrap();
    assert!(kept.disabled.is_none());

    let mut events = f.state.activity.subscribe();
    let (_, result) = answered(
        &f,
        &mut events,
        json!({ "action": "delete", "id": id }),
        false,
    )
    .await;
    assert!(error_text(&result).contains("declined"));
    assert!(
        f.state
            .store
            .get_endpoint_profile(profile.id)
            .unwrap()
            .is_some()
    );

    let until = (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
    let (card, result) = answered(
        &f,
        &mut events,
        json!({ "action": "disable", "id": id, "reason": "relay maintenance", "until": until }),
        true,
    )
    .await;
    assert_eq!(card["title"], "Disable endpoint profile “{name}”");
    assert!(card["rows"].to_string().contains("relay maintenance"));
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(tool_text(&result)["updated"]["enabled"], false);
    let notice = next_event(&mut events, "notice").await;
    assert_eq!(notice["undoable"], true);

    // Paused: listed as such, refused for new work with its reason, and its
    // key and settings untouched.
    let (_, listed) = agent_request(
        f.app(),
        "POST",
        "/api/agent/call",
        None,
        Some("agent"),
        json!({ "name": "tendly_list", "arguments": { "what": "endpoints" } }),
    )
    .await;
    let listed = &tool_text(&listed)[0];
    assert_eq!(listed["enabled"], false);
    assert_eq!(listed["usable"], false);
    assert_eq!(listed["reason"], "disabled");
    assert!(
        listed["reason_text"]
            .as_str()
            .unwrap()
            .contains("relay maintenance")
    );
    assert_eq!(listed["disabled"]["reason"], "relay maintenance");
    let refused = crate::endpoint_usability::require(
        &f.state,
        Some(profile.id),
        ProviderKind::ClaudeCode,
        None,
    )
    .await
    .unwrap_err();
    assert!(refused.message.contains("disabled"), "{}", refused.message);
    let (_, rest) = call(f.app(), "GET", "/api/endpoint-profiles", Value::Null).await;
    assert_eq!(rest[0]["enabled"], false);
    assert_eq!(rest[0]["secret_ref"], "env:TENDLY_SECRET_ADMIN");
    assert_eq!(rest[0]["model"], "claude-3-7-sonnet");

    // Undo puts it back as it was: enabled.
    let (status, _) = call(
        f.app(),
        "POST",
        &format!(
            "/api/agent-activity/notices/{}/undo",
            notice["id"].as_str().unwrap()
        ),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let restored = f
        .state
        .store
        .get_endpoint_profile(profile.id)
        .unwrap()
        .unwrap();
    assert!(restored.disabled.is_none());

    // Paused again, then enabled through the tool: usable at once.
    answered(
        &f,
        &mut events,
        json!({ "action": "disable", "id": id }),
        true,
    )
    .await;
    let (card, result) = answered(
        &f,
        &mut events,
        json!({ "action": "enable", "id": id }),
        true,
    )
    .await;
    assert_eq!(card["title"], "Enable endpoint profile “{name}”");
    assert_eq!(tool_text(&result)["updated"]["enabled"], true);
    crate::endpoint_usability::require(&f.state, Some(profile.id), ProviderKind::ClaudeCode, None)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_window_pauses_and_enables_an_endpoint_and_a_pause_runs_out() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let profile = claude_endpoint(&f, "claude-3-7-sonnet").await;
    let path = format!("/api/endpoint-profiles/{}/enabled", profile.id);
    let (status, _) = call(
        f.app(),
        "PUT",
        &path,
        json!({ "enabled": false, "until": "2001-01-01T00:00:00Z" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "an end in the past");
    let (status, body) = call(
        f.app(),
        "PUT",
        &path,
        json!({ "enabled": false, "reason": "over budget" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["disabled"]["reason"], "over budget");
    let (_, listed) = call(f.app(), "GET", "/api/endpoint-profiles", Value::Null).await;
    assert_eq!(listed[0]["enabled"], false);
    assert_eq!(listed[0]["reason"], "disabled");

    // A pause whose end has passed no longer counts, with nothing to run.
    let mut expired = f
        .state
        .store
        .get_endpoint_profile(profile.id)
        .unwrap()
        .unwrap();
    let mut pause = expired.disabled.clone().unwrap();
    pause.until = Some(chrono::Utc::now() - chrono::Duration::seconds(1));
    f.state
        .store
        .set_endpoint_disabled(profile.id, Some(&pause))
        .unwrap();
    expired.disabled = Some(pause);
    assert!(expired.enabled_at(chrono::Utc::now()));
    crate::endpoint_usability::require(&f.state, Some(profile.id), ProviderKind::ClaudeCode, None)
        .await
        .unwrap();

    let (status, body) = call(f.app(), "PUT", &path, json!({ "enabled": true })).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.get("disabled").is_none());
}

#[tokio::test]
async fn the_tool_edits_environment_but_never_secrets_and_shows_a_secret_only_as_set() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let profile = claude_endpoint(&f, "claude-3-7-sonnet").await;
    let id = profile.id.to_string();
    // A secret the person set in the window.
    let (status, body) = call(
        f.app(),
        "PATCH",
        &format!("/api/endpoint-profiles/{id}"),
        json!({ "environment": {
            "RELAY_TOKEN": { "kind": "secret_ref", "reference": "env:TENDLY_SECRET_ADMIN" },
            "OLD_FLAG": { "kind": "literal", "value": "1" },
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    for (environment, expected) in [
        (json!({ "MY_API_KEY": "typed-by-agent" }), "Sensitive"),
        (
            json!({ "OTHER": { "kind": "secret_ref", "reference": "env:TENDLY_SECRET_ADMIN" } }),
            "cannot write",
        ),
        (json!({ "RELAY_TOKEN": null }), "holds a secret"),
        (json!({ "RELAY_TOKEN": "replaced" }), "holds a secret"),
    ] {
        let text = error_text(
            &endpoint_tool(
                &f,
                json!({ "action": "update", "id": id, "environment": environment }),
            )
            .await,
        );
        assert!(text.contains(expected), "{text}");
        assert!(
            text.contains("person") || expected == "holds a secret" || text.contains("Secrets")
        );
    }

    let mut events = f.state.activity.subscribe();
    let (card, result) = answered(
        &f,
        &mut events,
        json!({ "action": "update", "id": id, "environment": {
            "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "400000",
            "OLD_FLAG": null,
            "HTTP_PROXY": { "kind": "unset" },
        }}),
        true,
    )
    .await;
    assert_eq!(result["isError"], false, "{result}");
    let rows = card["rows"].to_string();
    assert!(
        rows.contains("Environment CLAUDE_CODE_AUTO_COMPACT_WINDOW"),
        "{rows}"
    );
    assert!(rows.contains("— → 400000"), "{rows}");
    assert!(!rows.contains("synthetic-admin-key"));
    let saved = f
        .state
        .store
        .get_endpoint_profile(profile.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.environment["CLAUDE_CODE_AUTO_COMPACT_WINDOW"],
        tendly_domain::EnvironmentValue::Literal {
            value: "400000".into()
        }
    );
    assert_eq!(
        saved.environment["HTTP_PROXY"],
        tendly_domain::EnvironmentValue::Unset
    );
    assert!(!saved.environment.contains_key("OLD_FLAG"));
    assert!(matches!(
        saved.environment["RELAY_TOKEN"],
        tendly_domain::EnvironmentValue::SecretRef { .. }
    ));

    let view = &tool_text(&result)["updated"]["environment"];
    assert_eq!(
        view["RELAY_TOKEN"],
        json!({ "kind": "secret", "set": true })
    );
    assert_eq!(view["HTTP_PROXY"]["kind"], "unset");
    let text = result.to_string();
    assert!(!text.contains("synthetic-admin-key") && !text.contains("TENDLY_SECRET_ADMIN"));
}

#[tokio::test]
async fn an_endpoints_own_window_is_capped_by_the_model_and_compaction_is_injected_only_when_asked()
{
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let model = "claude-3-7-sonnet"; // published with a 200k window
    let profile = claude_endpoint(&f, model).await;
    let id = profile.id.to_string();
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let launch_env = || async {
        let session = f
            .state
            .store
            .create_session_with_profile(
                workspace.id,
                ProviderKind::ClaudeCode,
                "s",
                Some(profile.id),
            )
            .unwrap();
        crate::launch::prepare(&f.state, &session)
            .await
            .unwrap()
            .env
    };

    // Nothing set: nothing injected.
    let env = launch_env().await;
    assert!(!env.contains_key("CLAUDE_CODE_AUTO_COMPACT_WINDOW"));

    let path = format!("/api/endpoint-profiles/{id}/context-windows");
    let (status, body) = call(
        f.app(),
        "PUT",
        &path,
        json!({ "models": { model: { "context_window": 400_000 } } }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "above the model's own: {body}"
    );
    let (status, _) = call(
        f.app(),
        "PUT",
        &path,
        json!({ "models": { model: { "context_window": 150_000 } } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let env = launch_env().await;
    assert!(
        !env.contains_key("CLAUDE_CODE_AUTO_COMPACT_WINDOW"),
        "a window alone only counts the context"
    );
    assert_eq!(env["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "150000");
    let (_, context) = call(
        f.app(),
        "GET",
        &format!("/api/models/context?model={model}&endpoint={id}"),
        Value::Null,
    )
    .await;
    assert_eq!(context["context_window"], 150_000);
    assert_eq!(context["source"], "endpoint");
    let (_, context) = call(
        f.app(),
        "GET",
        &format!("/api/models/context?model={model}"),
        Value::Null,
    )
    .await;
    assert_eq!(
        context["source"], "published",
        "other endpoints keep the published one"
    );

    // Through the tool: asked first, then compaction follows the window.
    let text = error_text(
        &endpoint_tool(
            &f,
            json!({ "action": "update", "id": id, "context_windows": { model: { "context_window": 1_000_000 } } }),
        )
        .await,
    );
    assert!(text.contains("cannot be larger"), "{text}");
    let mut events = f.state.activity.subscribe();
    let (card, result) = answered(
        &f,
        &mut events,
        json!({ "action": "update", "id": id, "context_windows": {
            model: { "context_window": 180_000, "auto_compact": true }
        }}),
        true,
    )
    .await;
    assert_eq!(result["isError"], false, "{result}");
    assert!(
        card["rows"]
            .to_string()
            .contains("180000 tokens, compacts there")
    );
    assert_eq!(
        tool_text(&result)["updated"]["context_windows"][model]["auto_compact"],
        true
    );
    let env = launch_env().await;
    assert_eq!(env["CLAUDE_CODE_AUTO_COMPACT_WINDOW"], "180000");
    assert_eq!(env["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "180000");

    // Removing it leaves the endpoint as it was before.
    answered(
        &f,
        &mut events,
        json!({ "action": "update", "id": id, "context_windows": { model: null } }),
        true,
    )
    .await;
    let env = launch_env().await;
    assert!(!env.contains_key("CLAUDE_CODE_AUTO_COMPACT_WINDOW"));
    assert!(!env.contains_key("CLAUDE_CODE_MAX_CONTEXT_TOKENS"));
    let (_, windows) = call(f.app(), "GET", &path, Value::Null).await;
    assert_eq!(windows["models"], json!({}));
}

#[tokio::test]
async fn compaction_is_for_claude_code_only() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (status, body) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({ "name": "Codex relay", "provider": "codex", "endpoint_url": "https://relay.example.test/v1",
                "environment": { "OPENAI_API_KEY": { "kind": "unset" } } }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = call(
        f.app(),
        "PUT",
        &format!(
            "/api/endpoint-profiles/{}/context-windows",
            body["id"].as_str().unwrap()
        ),
        json!({ "models": { "some-model": { "context_window": 100_000, "auto_compact": true } } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// An endpoint that runs on the host's own Claude configuration takes the
/// same three settings: they are Tendly's, so none of them touches the
/// host's files, and the window follows the model its catalog runs by default.
#[tokio::test]
async fn a_host_configuration_endpoint_is_paused_and_configured_without_touching_the_host() {
    let mut f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (source_id, config_dir) = f.native_source(ProviderKind::ClaudeCode, Vec::new());
    let listing = |dir: &std::path::Path| {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name(),
                    std::fs::read(entry.path()).unwrap_or_default(),
                )
            })
            .collect();
        files.sort();
        files
    };
    let (status, profile) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles/import-native",
        json!({"source_id": source_id, "name": "claude code max", "confirmed_shared_config": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    let profile: EndpointProfile = serde_json::from_value(profile).unwrap();
    let id = profile.id.to_string();
    // The host's own settings set a limit, beside things never to be shown.
    std::fs::write(
        config_dir.join("settings.json"),
        r#"{"env":{"CLAUDE_CODE_AUTO_COMPACT_WINDOW":"150000","ANTHROPIC_AUTH_TOKEN":"synthetic-host-secret"},"permissions":{"allow":["Bash"]}}"#,
    )
    .unwrap();
    let host_before = listing(&config_dir);
    let mut events = f.state.activity.subscribe();

    // Pause and enable.
    let (_, result) = answered(
        &f,
        &mut events,
        json!({ "action": "disable", "id": id, "reason": "weekly limit" }),
        true,
    )
    .await;
    assert_eq!(tool_text(&result)["updated"]["enabled"], false, "{result}");
    assert_eq!(tool_text(&result)["updated"]["host_configuration"], true);
    let refused = crate::endpoint_usability::require(
        &f.state,
        Some(profile.id),
        ProviderKind::ClaudeCode,
        None,
    )
    .await
    .unwrap_err();
    assert!(
        refused.message.contains("weekly limit"),
        "{}",
        refused.message
    );
    answered(
        &f,
        &mut events,
        json!({ "action": "enable", "id": id }),
        true,
    )
    .await;

    // Its environment and windows, in one change; its endpoint stays the host's.
    let text = error_text(
        &endpoint_tool(
            &f,
            json!({ "action": "update", "id": id, "model": "claude-3-7-sonnet" }),
        )
        .await,
    );
    assert!(text.contains("host configuration"), "{text}");
    // Checked before asking: TENDLY_ names are reserved.
    let text = error_text(
        &endpoint_tool(
            &f,
            json!({ "action": "update", "id": id, "environment": { "TENDLY_FIXTURE_FLAG_X": "1" } }),
        )
        .await,
    );
    assert!(text.contains("reserved"), "{text}");
    let (_, result) = answered(
        &f,
        &mut events,
        json!({ "action": "update", "id": id,
            "environment": { "HOST_FIXTURE_FLAG": "1" },
            "context_windows": { "claude-3-7-sonnet": { "context_window": 180_000, "auto_compact": true } } }),
        true,
    )
    .await;
    assert_eq!(result["isError"], false, "{result}");
    let updated = &tool_text(&result)["updated"];
    assert_eq!(updated["environment"]["HOST_FIXTURE_FLAG"]["value"], "1");
    assert_eq!(
        updated["context_windows"]["claude-3-7-sonnet"]["context_window"],
        180_000
    );

    // The window reaches a session that names no model once the catalog says
    // which one the host runs by default.
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let session = f
        .state
        .store
        .create_session_with_profile(
            workspace.id,
            ProviderKind::ClaudeCode,
            "s",
            Some(profile.id),
        )
        .unwrap();
    let env = crate::launch::prepare(&f.state, &session)
        .await
        .unwrap()
        .env;
    assert_eq!(env["HOST_FIXTURE_FLAG"], "1");
    assert!(
        !env.contains_key("CLAUDE_CODE_AUTO_COMPACT_WINDOW"),
        "no model known yet: nothing is guessed"
    );
    let live = f
        .state
        .store
        .get_endpoint_profile(profile.id)
        .unwrap()
        .unwrap();
    crate::model_catalog::remember(
        &f.state,
        &live,
        crate::model_catalog::ModelCatalog {
            models: vec![crate::model_catalog::ModelEntry {
                id: "claude-3-7-sonnet".into(),
                name: "Sonnet".into(),
                efforts: Vec::new(),
                reports_efforts: false,
                codex_fast: false,
                codex_fast_unstated: false,
                reports_tiers: false,
                is_default: true,
                context_window: None,
                published_context: None,
            }],
            source_url: "fixture".into(),
            has_more: false,
            fetched_at: chrono::Utc::now(),
        },
    );
    let env = crate::launch::prepare(&f.state, &session)
        .await
        .unwrap()
        .env;
    assert_eq!(env["CLAUDE_CODE_AUTO_COMPACT_WINDOW"], "180000");
    assert_eq!(env["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "180000");

    // The window in force is the smallest: the host's 150k under the
    // endpoint's 180k and the published 200k, and it says where it is from.
    let (_, context) = call(
        f.app(),
        "GET",
        &format!(
            "/api/models/context?model=claude-3-7-sonnet&session={}",
            session.id
        ),
        Value::Null,
    )
    .await;
    assert_eq!(context["context_window"], 150_000, "{context}");
    assert_eq!(context["source"], "host_settings");
    assert_eq!(context["configured"]["tokens"], 180_000);
    assert_eq!(context["published"], 200_000);
    let (_, windows) = call(
        f.app(),
        "GET",
        &format!("/api/endpoint-profiles/{id}/context-windows"),
        Value::Null,
    )
    .await;
    assert_eq!(windows["host_settings"], 150_000);
    let (_, listed) = agent_request(
        f.app(),
        "POST",
        "/api/agent/call",
        None,
        Some("agent"),
        json!({ "name": "tendly_list", "arguments": { "what": "endpoints" } }),
    )
    .await;
    let listed = tool_text(&listed);
    assert_eq!(
        listed[0]["context_limit"],
        json!({ "tokens": 150_000, "source": "host_settings" })
    );
    for text in [context.to_string(), windows.to_string(), listed.to_string()] {
        assert!(!text.contains("synthetic-host-secret") && !text.contains("Bash"));
    }
    // An endpoint variable below that is the one in force for new sessions.
    let (_, result) = answered(
        &f,
        &mut events,
        json!({ "action": "update", "id": id, "environment": { "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "120000" } }),
        true,
    )
    .await;
    assert_eq!(result["isError"], false, "{result}");
    let (_, context) = call(
        f.app(),
        "GET",
        &format!("/api/models/context?model=claude-3-7-sonnet&endpoint={id}"),
        Value::Null,
    )
    .await;
    assert_eq!(
        (context["context_window"].clone(), context["source"].clone()),
        (json!(120_000), json!("environment"))
    );

    assert_eq!(
        listing(&config_dir),
        host_before,
        "the host's files are untouched"
    );
}

/// A brain's `tendly_endpoint delete` waits for the person like anyone's:
/// neither the brain itself (with its token, or plainly through loopback,
/// where the API needs none) nor any request without an open window's key
/// can approve the card it raised.
#[tokio::test]
async fn a_brain_cannot_approve_its_own_delete_and_only_the_window_can() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let profile = claude_endpoint(&f, "claude-3-7-sonnet").await;
    let workspace = f
        .state
        .store
        .create_workspace("brain", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let brain = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "brain")
        .unwrap();
    f.state
        .store
        .set_session_role(brain.id, Some(tendly_domain::AgentRole::Brain))
        .unwrap();
    let brain = f.state.store.get_session(brain.id).unwrap().unwrap();
    let token = super::agent_roles_tests::running(&f, &brain).await;

    // No window: refused at once, nothing deleted.
    let refused = super::agent_roles_tests::agent_call(
        &f,
        &token,
        "tendly_endpoint",
        json!({ "action": "delete", "id": profile.id }),
    )
    .await;
    assert!(
        error_text(&refused).contains("No Tendly window"),
        "{refused}"
    );

    let mut events = f.state.activity.subscribe();
    let app = f.app();
    let (call_token, id) = (token.clone(), profile.id);
    let pending = tokio::spawn(async move {
        agent_request(
            app,
            "POST",
            "/api/agent/call",
            Some(&call_token),
            Some("agent"),
            json!({ "name": "tendly_endpoint", "arguments": { "action": "delete", "id": id } }),
        )
        .await
    });
    let card = next_event(&mut events, "request").await;
    assert_eq!(card["who"]["kind"], "session");
    let path = format!(
        "/api/agent-activity/requests/{}",
        card["id"].as_str().unwrap()
    );
    // The brain answers with its own token, as a web client or as an agent.
    for client in ["web", "agent"] {
        let (status, _) = agent_request(
            f.app(),
            "POST",
            &path,
            Some(&token),
            Some(client),
            json!({ "approve": true }),
        )
        .await;
        assert_ne!(status, StatusCode::OK, "with its token, as {client}");
    }
    // Any local process through loopback without a window's key: a curl.
    let (status, body) = agent_request(
        f.app(),
        "POST",
        &path,
        None,
        Some("web"),
        json!({ "approve": true }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // A made-up key is no window's.
    let request = Request::builder()
        .method("POST")
        .uri(&path)
        .header("host", "127.0.0.1:8787")
        .header("x-tendly-client", "web")
        .header("x-tendly-window", "guessed")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "approve": true }).to_string()))
        .unwrap();
    assert_eq!(
        f.app().oneshot(request).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    // The agent cannot watch the questions either.
    let (status, _) = agent_request(
        f.app(),
        "GET",
        "/api/agent-activity/ws",
        Some(&token),
        None,
        Value::Null,
    )
    .await;
    assert_ne!(status, StatusCode::SWITCHING_PROTOCOLS);
    assert!(
        f.state
            .store
            .get_endpoint_profile(profile.id)
            .unwrap()
            .is_some(),
        "nothing is deleted until the person answers"
    );
    assert!(!pending.is_finished(), "the brain is still waiting");

    // The person, in the window.
    let (status, _) = call(f.app(), "POST", &path, json!({ "approve": true })).await;
    assert_eq!(status, StatusCode::OK);
    let (_, result) = pending.await.unwrap();
    assert_eq!(tool_text(&result)["deleted"], json!(profile.id));
    assert!(
        f.state
            .store
            .get_endpoint_profile(profile.id)
            .unwrap()
            .is_none()
    );
}
