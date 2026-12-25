use super::*;

pub(super) fn chat_fixture() -> Fixture {
    let mut fixture = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    fixture.state.chat_fixture = Some(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/chat-supervisor.mjs"),
    );
    fixture
}
pub(super) async fn new_chat(fixture: &Fixture) -> Uuid {
    let workspace = fixture
        .state
        .store
        .create_workspace("Chat fixture", fixture.path.join("repo").to_str().unwrap())
        .unwrap();
    let (status,session)=call(fixture.app(),"POST",&format!("/api/workspaces/{}/sessions",workspace.id),json!({"provider":"codex","title":"Fixture chat","interaction_mode":"structured","endpoint_profile_id":fixture.endpoint("codex"),"environment":{"OLD_ACCOUNT_VALUE":{"kind":"literal","value":"not-carried"}}})).await;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    assert_eq!(session["interaction_mode"], "structured");
    Uuid::parse_str(session["id"].as_str().unwrap()).unwrap()
}
pub(super) async fn wait_event(
    fixture: &Fixture,
    id: Uuid,
    kind: &str,
    status: Option<&str>,
) -> Vec<Value> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let events = fixture.state.store.conversation(id).unwrap().events;
            if events
                .iter()
                .any(|e| e["type"] == kind && status.is_none_or(|s| e["status"] == s))
            {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fixture event deadline")
}

#[tokio::test]
async fn structured_conversation_open_is_prompt_free_and_messages_are_durable_and_idempotent() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let (status, snapshot) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{id}/conversation"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(snapshot["mode"], "structured");
    assert_eq!(snapshot["running"], false);
    assert_eq!(snapshot["events"], json!([]));
    let (status, session) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{session}");
    assert_eq!(session["status"], "running");
    let initial = fixture.state.store.conversation(id).unwrap().events;
    assert!(initial.iter().all(|e| e["type"] == "ready"));
    let message_id = Uuid::new_v4().to_string();
    let request = json!({"id":message_id,"content":"HELLO"});
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &format!("/api/sessions/{id}/conversation/message"),
            request.clone()
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let events = wait_event(&fixture, id, "turn", Some("completed")).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["type"] == "message" && e["role"] == "user")
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e["type"] == "message" && e["role"] == "assistant")
            .map(|e| e["text"].as_str().unwrap())
            .collect::<String>(),
        "fixture reply"
    );
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &format!("/api/sessions/{id}/conversation/message"),
            request
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        fixture.state.store.conversation(id).unwrap().events.len(),
        events.len()
    );
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &format!("/api/sessions/{id}/conversation/message"),
            json!({"id":message_id,"content":"different"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &format!("/api/sessions/{id}/stop"),
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert!(!fixture.state.chats.get(id).unwrap().running());
    assert_eq!(
        fixture
            .state
            .store
            .get_session(id)
            .unwrap()
            .unwrap()
            .provider_session_id
            .as_deref(),
        Some("fixture-native-thread")
    );
    assert!(
        !fixture
            .state
            .store
            .conversation(id)
            .unwrap()
            .events
            .is_empty()
    );
}

#[tokio::test]
async fn native_approvals_require_explicit_supported_decisions_and_block_endpoint_switches() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let base = format!("/api/sessions/{id}");
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/message"),
            json!({"id":Uuid::new_v4(),"content":"APPROVAL"})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    wait_event(&fixture, id, "approval", None).await;
    assert_eq!(
        call(
            fixture.app(),
            "PATCH",
            &(base.clone() + "/configuration"),
            json!({"endpoint_profile_id":fixture.endpoint("codex"),"confirmed":true})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/approval"),
            json!({"request_id":"fixture-approval","decision":"acceptForSession"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/approval"),
            json!({"request_id":"other-session-request","decision":"accept"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/approval"),
            json!({"request_id":"fixture-approval","decision":"decline"})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let events = wait_event(&fixture, id, "turn", Some("completed")).await;
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "tool" && e["status"] == "failed" && e["text"] == "decline")
    );
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/approval"),
            json!({"request_id":"fixture-approval","decision":"accept"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    fixture.state.chats.stop(id).await.unwrap();
}

/// A request Tendly granted for a fully trusted worker is a record, not a
/// card: the session never waits, nothing is reported as pending, and nothing
/// can be answered because nothing is open.
#[tokio::test]
async fn a_granted_native_request_is_a_record_and_the_session_never_waits() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let base = format!("/api/sessions/{id}");
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/message"),
            json!({"id":Uuid::new_v4(),"content":"SIMULATE_AUTO_APPROVAL"})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let events = wait_event(&fixture, id, "turn", Some("completed")).await;
    let granted = events
        .iter()
        .find(|e| e["type"] == "approval")
        .expect("the granted request is recorded");
    assert_eq!(granted["automatic"], true, "{granted}");
    assert_eq!(granted["title"], "Fixture granted request");
    assert!(
        !events.iter().any(|e| e["type"] == "approval_resolved"),
        "nothing was left open to resolve: {events:?}"
    );
    let session = fixture.state.store.get_session(id).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(session.status).unwrap(),
        serde_json::to_value(SessionStatus::Running).unwrap()
    );
    assert_ne!(
        crate::agent_sessions::activity(&fixture.state, id),
        "waiting_for_approval"
    );
    // Nothing is open to answer.
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/approval"),
            json!({"request_id": granted["id"], "decision": "accept"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    fixture.state.chats.stop(id).await.unwrap();
}

#[tokio::test]
async fn interrupt_cancels_a_turn_not_the_session_and_allows_a_confirmed_fresh_endpoint_context() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let base = format!("/api/sessions/{id}");
    let (_,profile)=call(fixture.app(),"POST","/api/endpoint-profiles",json!({"name":"Next account","provider":"codex","endpoint_url":"https://fixture.invalid/v1","environment":{"NEW_ACCOUNT_VALUE":{"kind":"literal","value":"new"}}})).await;
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/message"),
            json!({"id":Uuid::new_v4(),"content":"WAIT"})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    wait_event(&fixture, id, "turn", Some("running")).await;
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/message"),
            json!({"id":Uuid::new_v4(),"content":"must-not-queue"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/interrupt"),
            json!({})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    wait_event(&fixture, id, "turn", Some("interrupted")).await;
    assert!(fixture.state.chats.get(id).unwrap().running());
    assert_eq!(
        call(
            fixture.app(),
            "PATCH",
            &(base.clone() + "/configuration"),
            json!({"endpoint_profile_id":profile["id"],"confirmed":false})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (status, changed) = call(
        fixture.app(),
        "PATCH",
        &(base.clone() + "/configuration"),
        json!({"endpoint_profile_id":profile["id"],"confirmed":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["status"], "stopped");
    assert_eq!(changed["configuration_revision"], 1);
    assert_eq!(changed["provider_session_id"], Value::Null);
    assert_eq!(
        changed["environment"],
        json!({"NEW_ACCOUNT_VALUE":{"kind":"literal","value":"new"}})
    );
    assert!(!fixture.state.chats.get(id).unwrap().running());
    assert!(
        fixture
            .state
            .store
            .conversation(id)
            .unwrap()
            .events
            .iter()
            .any(|e| e["type"] == "configuration")
    );
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &(base.clone() + "/conversation/message"),
            json!({"id":Uuid::new_v4(),"content":"HELLO"})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    assert!(
        fixture
            .state
            .state_dir
            .join("sessions")
            .join(id.to_string())
            .join("configurations/1/config.toml")
            .exists()
    );
    fixture.state.chats.stop(id).await.unwrap();
}

#[tokio::test]
async fn chat_conversion_and_configuration_do_not_take_over_a_live_pty_or_change_cli() {
    let fixture = chat_fixture();
    let workspace = fixture
        .state
        .store
        .create_workspace("Fixture", fixture.path.join("repo").to_str().unwrap())
        .unwrap();
    let record = fixture
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "Existing PTY")
        .unwrap();
    let id = record.id;
    let spec = tendly_runtime::SpawnSpec {
        program: waiting_process(&["-c", "read line"]).0,
        args: waiting_process(&["-c", "read line"]).1,
        cwd: fixture.path.join("repo"),
        env: Default::default(),
        env_remove: vec![],
    };
    fixture
        .state
        .runtime
        .start(id.to_string(), spec)
        .await
        .unwrap(); // DB deliberately still stopped: live-runtime check must win.
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &format!("/api/sessions/{id}/conversation/open"),
            json!({})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            fixture.app(),
            "PATCH",
            &format!("/api/sessions/{id}/configuration"),
            json!({"endpoint_profile_id":null,"confirmed":true})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert!(
        fixture
            .state
            .runtime
            .get(&id.to_string())
            .unwrap()
            .running()
    );
    fixture.state.runtime.shutdown().await;
    let (_, foreign) = call(
        fixture.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name":"Other CLI","provider":"claude_code"}),
    )
    .await;
    assert_eq!(
        call(
            fixture.app(),
            "PATCH",
            &format!("/api/sessions/{id}/configuration"),
            json!({"endpoint_profile_id":foreign["id"],"confirmed":true})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fixture
            .state
            .store
            .get_session(id)
            .unwrap()
            .unwrap()
            .interaction_mode,
        InteractionMode::Pty
    );
}

#[tokio::test]
async fn chat_and_configuration_routes_require_existing_authentication() {
    let fixture = Fixture::new(
        "127.0.0.1:8787".parse().unwrap(),
        Some("fixture-auth-token-long-enough"),
    );
    let id = Uuid::new_v4();
    for (method, suffix, body) in [
        ("GET", "conversation", Value::Null),
        ("POST", "conversation/open", json!({})),
        (
            "POST",
            "conversation/message",
            json!({"id":Uuid::new_v4(),"content":"not sent"}),
        ),
        (
            "PATCH",
            "configuration",
            json!({"confirmed":true,"endpoint_profile_id":null}),
        ),
    ] {
        assert_eq!(
            call(
                fixture.app(),
                method,
                &format!("/api/sessions/{id}/{suffix}"),
                body
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
    }
}

#[tokio::test]
async fn structured_websocket_only_attaches_and_disconnection_keeps_native_process_alive() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut fixture = chat_fixture();
    fixture.state.security = security::Security::for_test(address, None);
    let workspace = fixture
        .state
        .store
        .create_workspace(
            "Socket fixture",
            fixture.path.join("repo").to_str().unwrap(),
        )
        .unwrap();
    let session = fixture
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "Socket fixture")
        .unwrap();
    let id = session.id;
    fixture
        .state
        .store
        .set_interaction_mode(id, InteractionMode::Structured)
        .unwrap();
    let app = fixture.app();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let url = format!("ws://{address}/api/sessions/{id}/chat/ws");
    let (mut ws, _) = connect_async(&url).await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let snapshot: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
    assert_eq!(snapshot["running"], false);
    assert!(fixture.state.chats.get(id).is_none());
    // A browser cannot send a WebSocket ping, so the view probes with its own.
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        json!({"type":"ping"}).to_string().into(),
    ))
    .await
    .unwrap();
    let pong = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(pong.to_text().unwrap(), r#"{"type":"pong"}"#);
    ws.close(None).await.unwrap();
    {
        let _guard = fixture.state.operations.lock().await;
        conversations::start_locked(
            &fixture.state,
            &fixture.state.store.get_session(id).unwrap().unwrap(),
        )
        .await
        .unwrap();
    }
    let (mut attached, _) = connect_async(&url).await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(2), attached.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let snapshot: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
    assert_eq!(snapshot["running"], true);
    assert_eq!(snapshot["events"][0]["type"], "ready");
    attached.close(None).await.unwrap();
    assert!(fixture.state.chats.get(id).unwrap().running());
    let (mut again, _) = connect_async(&url).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), again.next())
            .await
            .unwrap()
            .unwrap()
            .is_ok()
    );
    again.close(None).await.unwrap();
    fixture.state.chats.stop(id).await.unwrap();
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn managed_account_profiles_cannot_be_orphaned_by_generic_profile_deletion() {
    let fixture = chat_fixture();
    fs::create_dir_all(&fixture.state.state_dir).unwrap();
    let (status, account) = call(
        fixture.app(),
        "POST",
        "/api/accounts",
        json!({"name":"Fixture managed account","provider":"codex"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{account}");
    let profile = account["profile_id"].as_str().unwrap();
    assert_eq!(
        call(
            fixture.app(),
            "DELETE",
            &format!("/api/endpoint-profiles/{profile}"),
            Value::Null
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert!(
        fixture
            .state
            .store
            .get_endpoint_profile(Uuid::parse_str(profile).unwrap())
            .unwrap()
            .is_some()
    );
    assert_eq!(account["status"], "unknown"); // Creation is not a login or account probe.
}

#[tokio::test]
async fn typed_command_receipts_are_readable_and_stale_configuration_cannot_dispatch_a_message() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let path = format!("/api/sessions/{id}/conversation/message");
    fixture
        .state
        .store
        .switch_session_configuration(id, None, None)
        .unwrap();
    let message_id = Uuid::new_v4();
    let (status, _) = call(
        fixture.app(),
        "POST",
        &path,
        json!({"id":message_id,"content":"not another account","configuration_revision":0}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(fixture.state.chats.get(id).is_none());
    let input = json!({"id":message_id,"content":"intended account","configuration_revision":1});
    let (status, receipt) = call(fixture.app(), "POST", &path, input.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(receipt["accepted"], true);
    assert_eq!(receipt["id"], message_id.to_string());
    assert_eq!(receipt["duplicate"], false);
    let (_, repeat) = call(fixture.app(), "POST", &path, input).await;
    assert_eq!(repeat["duplicate"], true);
    let (_, interrupt) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/interrupt"),
        json!({}),
    )
    .await;
    assert_eq!(interrupt["accepted"], true);
    fixture.state.chats.stop(id).await.unwrap();
}

/// Posts to one of a conversation's routes.
async fn say(fixture: &Fixture, id: Uuid, route: &str, input: Value) -> (StatusCode, Value) {
    let path = format!("/api/sessions/{id}/conversation/{route}");
    call(fixture.app(), "POST", &path, input).await
}
fn stored(fixture: &Fixture, id: Uuid, text: &str) -> usize {
    let events = fixture.state.store.conversation(id).unwrap().events;
    events
        .iter()
        .filter(|event| event["role"] == "user" && event["text"] == text)
        .count()
}

/// The configuration a steer was written under holds whether the turn is still
/// running or over; a message the server has is a repeat whatever it is now.
#[tokio::test]
async fn conversations_refuse_a_steer_written_under_another_configuration_but_know_a_repeat() {
    for busy in [true, false] {
        let fixture = chat_fixture();
        let id = new_chat(&fixture).await;
        let before = json!({"id":Uuid::new_v4(),"content":"before","configuration_revision":0});
        assert_eq!(
            say(&fixture, id, "steer", before.clone()).await.0,
            StatusCode::ACCEPTED
        );
        wait_event(&fixture, id, "turn", Some("completed")).await;
        fixture.state.chats.stop(id).await.unwrap();
        // As the configuration route does: the exit is written down a moment later.
        let store = &fixture.state.store;
        store
            .set_session_status(id, SessionStatus::Stopped)
            .unwrap();
        assert!(store.switch_session_configuration(id, None, None).unwrap());
        if busy {
            let (status, _) = say(
                &fixture,
                id,
                "message",
                json!({"id":Uuid::new_v4(),"content":"WAIT","configuration_revision":1}),
            )
            .await;
            assert_eq!(status, StatusCode::ACCEPTED);
        }
        let late = Uuid::new_v4();
        let (status, refusal) = say(
            &fixture,
            id,
            "steer",
            json!({"id":late,"content":"late","configuration_revision":0}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "busy: {busy}");
        assert!(
            refusal["error"]
                .as_str()
                .unwrap()
                .starts_with("The session configuration changed"),
            "{refusal}"
        );
        assert_eq!(stored(&fixture, id, "late"), 0);
        for route in ["steer", "message"] {
            let (status, repeat) = say(&fixture, id, route, before.clone()).await;
            assert_eq!(status, StatusCode::ACCEPTED, "busy: {busy}, {route}");
            assert_eq!(repeat["duplicate"], true);
        }
        assert_eq!(stored(&fixture, id, "before"), 1);
        // An older page names no configuration, and is taken as it was.
        let (status, _) = say(
            &fixture,
            id,
            "steer",
            json!({"id":late,"content":"unversioned"}),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(stored(&fixture, id, "unversioned"), 1);
        fixture.state.chats.stop(id).await.unwrap();
    }
}

/// Asking after a message only reads. Giving its ID up is final: the request
/// that was still on its way is refused, by either route, busy or idle.
#[tokio::test]
async fn conversations_give_up_the_id_of_a_message_they_do_not_have() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let ask = async |message: Uuid| {
        let path = format!("/api/sessions/{id}/conversation/message/{message}");
        call(fixture.app(), "GET", &path, Value::Null).await.1["state"].clone()
    };
    let release = async |message: Uuid| {
        let (status, found) = say(
            &fixture,
            id,
            &format!("message/{message}/release"),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{found}");
        found["state"].clone()
    };
    let (known, lost, read) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    say(
        &fixture,
        id,
        "message",
        json!({"id":known,"content":"WAIT"}),
    )
    .await;
    assert_eq!(ask(known).await, "arrived");
    assert_eq!(release(known).await, "arrived");
    assert_eq!(ask(read).await, "absent");
    assert_eq!(
        say(&fixture, id, "steer", json!({"id":read,"content":"read"}))
            .await
            .0,
        StatusCode::ACCEPTED,
        "asking gives nothing up"
    );

    assert_eq!(release(lost).await, "absent");
    assert_eq!(release(lost).await, "absent", "asked twice, the same");
    let input = json!({"id":lost,"content":"lost"});
    assert_eq!(
        say(&fixture, id, "steer", input.clone()).await.0,
        StatusCode::CONFLICT
    );
    say(&fixture, id, "interrupt", json!({})).await;
    wait_event(&fixture, id, "turn", Some("interrupted")).await;
    for route in ["steer", "message"] {
        assert_eq!(
            say(&fixture, id, route, input.clone()).await.0,
            StatusCode::CONFLICT
        );
    }
    assert_eq!(stored(&fixture, id, "lost"), 0);
    let missing = Uuid::new_v4();
    let (status, _) = say(
        &fixture,
        missing,
        &format!("message/{lost}/release"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    fixture.state.chats.stop(id).await.unwrap();
}

/// Sending, steering, asking and giving up read one ID as the same message
/// whether it is written in lower case, in upper case or without its hyphens.
#[tokio::test]
async fn conversations_know_a_message_id_in_every_spelling() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let ask = async |method: &str, message: &str, more: &str| {
        let path = format!("/api/sessions/{id}/conversation/message/{message}{more}");
        let (status, found) = call(fixture.app(), method, &path, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{found}");
        found["state"].clone()
    };
    say(
        &fixture,
        id,
        "message",
        json!({"id":Uuid::new_v4(),"content":"WAIT"}),
    )
    .await;
    let spellings = |id: Uuid| {
        [
            id.to_string(),
            id.to_string().to_uppercase(),
            id.simple().to_string(),
        ]
    };
    let mut lost = Vec::new();
    for written in 0..3 {
        // Taken first, then asked after.
        let (known, text) = (spellings(Uuid::new_v4()), format!("known {written}"));
        let (status, ack) = say(
            &fixture,
            id,
            "steer",
            json!({"id":known[written],"content":text}),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{ack}");
        assert_eq!(ack["id"], known[written], "answered as it was asked");
        for spelling in &known {
            assert_eq!(ask("GET", spelling, "").await, "arrived", "{spelling}");
            assert_eq!(ask("POST", spelling, "/release").await, "arrived");
            for route in ["steer", "message"] {
                let input = json!({"id":spelling,"content":text});
                let (status, repeat) = say(&fixture, id, route, input).await;
                assert_eq!(status, StatusCode::ACCEPTED, "{repeat}");
                assert_eq!(repeat["duplicate"], true);
            }
        }
        assert_eq!(stored(&fixture, id, &text), 1);
        // Given up first; the request comes after.
        let given_up = spellings(Uuid::new_v4());
        assert_eq!(ask("POST", &given_up[written], "/release").await, "absent");
        for spelling in &given_up {
            let input = json!({"id":spelling,"content":"lost"});
            let (status, _) = say(&fixture, id, "steer", input).await;
            assert_eq!(status, StatusCode::CONFLICT, "{spelling}");
            assert_eq!(ask("GET", spelling, "").await, "absent");
        }
        lost.extend(given_up);
    }
    say(&fixture, id, "interrupt", json!({})).await;
    wait_event(&fixture, id, "turn", Some("interrupted")).await;
    for spelling in lost {
        let input = json!({"id":spelling,"content":"lost"});
        let (status, _) = say(&fixture, id, "message", input).await;
        assert_eq!(status, StatusCode::CONFLICT, "{spelling}");
    }
    assert_eq!(stored(&fixture, id, "lost"), 0);
    fixture.state.chats.stop(id).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn bridge_exit_closes_its_owned_group_and_records_only_one_exit() {
    let mut fixture = chat_fixture();
    let bridge = fixture.path.join("owned-group-fixture.mjs");
    fs::write(&bridge,r#"import {spawn} from 'node:child_process';
import {writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {createInterface} from 'node:readline';
process.on('SIGTERM',()=>process.exit(0));
for await (const line of createInterface({input:process.stdin})) {
  const job=JSON.parse(line);
  if(job.type==='init') {
    const child=spawn('/bin/sh',['-c','trap "" TERM; printf ready; while :; do sleep 10; done'],{stdio:['ignore','pipe','ignore']});
    writeFileSync(join(job.cwd,'owned-child.pid'),String(child.pid));
    child.stdout.once('data',()=>process.stdout.write('{"type":"ready"}\n'));
  }
  if(job.type==='message') process.stdout.write('{"type":"exit"}\n');
  if(job.type==='shutdown') process.exit(0);
}
"#).unwrap();
    fixture.state.chat_fixture = Some(bridge);
    let id = new_chat(&fixture).await;
    assert_eq!(
        call(
            fixture.app(),
            "POST",
            &format!("/api/sessions/{id}/conversation/message"),
            json!({"id":Uuid::new_v4(),"content":"synthetic exit"})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let events = wait_event(&fixture, id, "exit", None).await;
    assert_eq!(
        events
            .iter()
            .filter(|event| event["type"] == "exit")
            .count(),
        1
    );
    assert!(!fixture.state.chats.get(id).unwrap().running());
    let pid = fs::read_to_string(fixture.path.join("repo/owned-child.pid")).unwrap();
    let output = Command::new("ps")
        .args(["-o", "stat=", "-p", pid.trim()])
        .output()
        .unwrap();
    let status = String::from_utf8_lossy(&output.stdout);
    assert!(
        status.trim().is_empty() || status.trim().starts_with('Z'),
        "owned descendant still executing: {status}"
    );
}

/// A running structured session and a token that speaks for it.
async fn agent_chat(fixture: &Fixture) -> (Uuid, String) {
    let id = new_chat(fixture).await;
    let (status, _) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let session = fixture.state.store.get_session(id).unwrap().unwrap();
    // A fresh launch spec reissues the session's token; the chat is running,
    // so the new one identifies it.
    let token = launch::build(&fixture.state, &session, fixture.path.join("repo"))
        .unwrap()
        .env["TENDLY_AGENT_TOKEN"]
        .clone();
    (id, token)
}

/// A Codex endpoint profile, which a spawned Codex session starts with when
/// the call names none: without one there is nothing to start it with.
/// The usable Codex endpoint the fixture's sessions run on, as the API lists it.
pub(super) async fn codex_profile(fixture: &Fixture) -> Value {
    let id = fixture.endpoint("codex");
    let (status, profile) = call(
        fixture.app(),
        "GET",
        &format!("/api/endpoint-profiles/{id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    profile
}

async fn tool(fixture: &Fixture, token: &str, name: &str, arguments: Value) -> Value {
    agent_request(
        fixture.app(),
        "POST",
        "/api/agent/call",
        Some(token),
        Some("agent"),
        json!({"name":name,"arguments":arguments}),
    )
    .await
    .1
}

#[tokio::test]
async fn a_spawn_with_no_profile_for_its_client_is_refused_with_what_to_do() {
    let fixture = chat_fixture();
    let (_, token) = agent_chat(&fixture).await;
    let mut events = fixture.state.activity.subscribe();
    let app = fixture.app();
    let spawn = tokio::spawn(async move {
        agent_request(app, "POST", "/api/agent/call", Some(&token), Some("agent"), json!({"name":"tendly_spawn","arguments":{"provider":"claude_code","prompt":"Anything","title":"Nowhere to start"}})).await.1
    });
    let request = next_event(&mut events, "request").await;
    call(
        fixture.app(),
        "POST",
        &format!(
            "/api/agent-activity/requests/{}",
            request["id"].as_str().unwrap()
        ),
        json!({"approve":true}),
    )
    .await;
    let refused = spawn.await.unwrap();
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(
        refused.to_string().contains("no usable endpoint profile"),
        "{refused}"
    );
    let (_, sessions) = call(fixture.app(), "GET", "/api/sessions", Value::Null).await;
    assert!(
        !sessions.to_string().contains("Nowhere to start"),
        "nothing was created: {sessions}"
    );
}

#[tokio::test]
async fn a_session_starts_another_follows_its_reply_and_only_its_own() {
    let fixture = chat_fixture();
    let (parent, token) = agent_chat(&fixture).await;
    let profile = codex_profile(&fixture).await;
    let named = profile["id"].clone();
    let mut events = fixture.state.activity.subscribe();

    // The first start is the person's call.
    let app = fixture.app();
    let spawn = {
        let token = token.clone();
        tokio::spawn(async move {
            agent_request(app, "POST", "/api/agent/call", Some(&token), Some("agent"), json!({"name":"tendly_spawn","arguments":{"provider":"codex","prompt":"Try the other approach","title":"Other approach","endpoint_id":named}})).await.1
        })
    };
    let request = next_event(&mut events, "request").await;
    assert_eq!(request["title"], "Start a {client} session");
    assert_eq!(request["who"]["session_id"], parent.to_string());
    call(
        fixture.app(),
        "POST",
        &format!(
            "/api/agent-activity/requests/{}",
            request["id"].as_str().unwrap()
        ),
        json!({"approve":true}),
    )
    .await;
    let started = spawn.await.unwrap();
    assert_eq!(started["isError"], false, "{started}");
    let child: Uuid = tool_text(&started)["started"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        fixture.state.store.agent_parent(child).unwrap(),
        Some(parent)
    );
    // On the endpoint it named: with two usable ones, none would be guessed.
    assert_eq!(
        fixture
            .state
            .store
            .get_session(child)
            .unwrap()
            .unwrap()
            .endpoint_profile_id
            .map(|id| id.to_string()),
        profile["id"].as_str().map(str::to_owned)
    );
    let session = fixture.state.store.get_session(child).unwrap().unwrap();
    assert!(
        session.ephemeral,
        "a started session is temporary unless kept"
    );
    let notice = next_event(&mut events, "notice").await;
    assert_eq!(notice["open"]["session_id"], child.to_string());

    let waited = tool_text(
        &tool(
            &fixture,
            &token,
            "tendly_session",
            json!({"action":"wait","id":child,"seconds":5}),
        )
        .await,
    );
    assert_eq!(waited["finished_waiting"], true, "{waited}");
    assert_eq!(waited["last_reply"], "fixture reply");
    assert_eq!(waited["last_turn"], "completed");

    let sent = tool(
        &fixture,
        &token,
        "tendly_session",
        json!({"action":"message","id":child,"text":"And now?"}),
    )
    .await;
    assert_eq!(sent["isError"], false, "{sent}");
    let listed =
        tool_text(&tool(&fixture, &token, "tendly_session", json!({"action":"list"})).await);
    assert_eq!(listed[0]["id"], child.to_string());

    // After the first, no more questions.
    let again = tool(
        &fixture,
        &token,
        "tendly_spawn",
        json!({"provider":"codex","prompt":"A third look"}),
    )
    .await;
    assert_eq!(again["isError"], false, "{again}");

    // A started session cannot start more, nor read what it did not start.
    let child_session = fixture.state.store.get_session(child).unwrap().unwrap();
    let child_token = launch::build(&fixture.state, &child_session, fixture.path.join("repo"))
        .unwrap()
        .env["TENDLY_AGENT_TOKEN"]
        .clone();
    let refused = tool(
        &fixture,
        &child_token,
        "tendly_spawn",
        json!({"provider":"codex","prompt":"Grandchild"}),
    )
    .await;
    assert_eq!(refused["isError"], true);
    let prying = tool(
        &fixture,
        &child_token,
        "tendly_session",
        json!({"action":"result","id":parent}),
    )
    .await;
    assert_eq!(prying["isError"], true);
    assert!(
        prying["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("not a session you started")
    );

    // Pointing at a file reaches the window; the usage of a native sign-in is unknown.
    let shown = tool(
        &fixture,
        &token,
        "tendly_show",
        json!({"file":"README.md","line":3}),
    )
    .await;
    assert_eq!(shown["isError"], false, "{shown}");
    let show = next_event(&mut events, "show").await;
    assert_eq!(show["target"]["kind"], "file");
    assert_eq!(show["target"]["line"], 3);
    let usage = tool_text(&tool(&fixture, &token, "tendly_usage", json!({})).await);
    assert_eq!(usage["known"], false);

    let renamed = tool(
        &fixture,
        &token,
        "tendly_session",
        json!({"action":"rename","title":"Lead"}),
    )
    .await;
    assert_eq!(renamed["isError"], false);
    assert_eq!(
        fixture
            .state
            .store
            .get_session(parent)
            .unwrap()
            .unwrap()
            .title,
        "Lead"
    );
    fixture.state.chats.shutdown().await;
}

#[tokio::test]
async fn an_isolated_child_works_in_a_worktree_of_its_own() {
    let fixture = chat_fixture();
    codex_profile(&fixture).await;
    let repo = fixture.path.join("repo");
    for args in [
        vec!["checkout", "-qb", "main"],
        vec!["commit", "-q", "--allow-empty", "-m", "start"],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }
    let (parent, token) = agent_chat(&fixture).await;
    let mut events = fixture.state.activity.subscribe();
    let app = fixture.app();
    let spawn = {
        let token = token.clone();
        tokio::spawn(async move {
            agent_request(app, "POST", "/api/agent/call", Some(&token), Some("agent"), json!({"name":"tendly_spawn","arguments":{"provider":"codex","prompt":"Fix it on the side","title":"Side fix","isolated":true}})).await.1
        })
    };
    let request = next_event(&mut events, "request").await;
    assert!(
        request["rows"].to_string().contains("Worktree"),
        "the person sees that it gets a worktree: {request}"
    );
    call(
        fixture.app(),
        "POST",
        &format!(
            "/api/agent-activity/requests/{}",
            request["id"].as_str().unwrap()
        ),
        json!({"approve":true}),
    )
    .await;
    let started = spawn.await.unwrap();
    assert_eq!(started["isError"], false, "{started}");
    let started = tool_text(&started)["started"].clone();
    assert_eq!(started["branch"], "tendly/side-fix");
    assert_eq!(started["base"], "main");
    let child: Uuid = started["id"].as_str().unwrap().parse().unwrap();
    let session = fixture.state.store.get_session(child).unwrap().unwrap();
    assert_eq!(session.checkout_base.as_deref(), Some("main"));
    assert!(
        std::path::Path::new(session.checkout_path.as_deref().unwrap())
            .ends_with("repo.worktrees/tendly-side-fix")
    );

    // Each side knows where it works and with whom.
    let child_token = launch::build(
        &fixture.state,
        &session,
        PathBuf::from(session.checkout_path.clone().unwrap()),
    )
    .unwrap()
    .env["TENDLY_AGENT_TOKEN"]
        .clone();
    let theirs = tool_text(&tool(&fixture, &child_token, "tendly_status", json!({})).await);
    assert_eq!(
        theirs["you"]["checkout"]["isolated_from"], "main",
        "{theirs}"
    );
    assert_eq!(theirs["you"]["checkout"]["branch"], "tendly/side-fix");
    let mine = tool_text(&tool(&fixture, &token, "tendly_status", json!({})).await);
    assert_eq!(mine["you"]["checkout"]["branch"], "main", "{mine}");
    assert_eq!(mine["you"]["checkout"]["worktree"], false);
    assert!(mine["you"]["checkout"]["isolated_from"].is_null());
    let _ = parent;
    fixture.state.chats.shutdown().await;
}

/// A client that is ready at once and takes the adapter's full shutdown
/// allowance (NativeAdapter waits up to 6 s for its task) to stop.
struct SlowToStop {
    ready: bool,
}
impl crate::chat_adapter::ClientAdapter for SlowToStop {
    fn pid(&self) -> Option<u32> {
        None
    }
    async fn start(
        &mut self,
        _: &crate::chat_adapter::ChatInit,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn message(
        &mut self,
        _: String,
        _: String,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn steer(
        &mut self,
        _: String,
        _: String,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn approve(
        &mut self,
        _: String,
        _: crate::chat_adapter::Decision,
        _: Option<crate::chat_adapter::Answers>,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn interrupt(&mut self) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn set_model(
        &mut self,
        _: Option<String>,
        _: Option<crate::chat_adapter::Depth>,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn set_permission_mode(
        &mut self,
        _: String,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn next_event(
        &mut self,
    ) -> Option<std::result::Result<Value, crate::chat_adapter::Failure>> {
        if !self.ready {
            self.ready = true;
            return Some(Ok(json!({"type":"ready"})));
        }
        std::future::pending().await
    }
    async fn shutdown(self) {
        tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    }
}

/// Stopping a conversation waits for a client that uses the whole time its
/// adapter allows to shut down, instead of answering "still shutting down"
/// while it is still on its way out -- which made a restart fail.
#[tokio::test]
async fn stopping_waits_for_a_client_that_takes_its_full_shutdown_time() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let session = session_record(&fixture.state, id).await.unwrap();
    let init = crate::chat_adapter::ChatInit {
        effort_default: false,
        full_trust: false,
        provider: "codex".into(),
        program: "codex".into(),
        args: Vec::new(),
        cwd: fixture.path.to_string_lossy().into_owned(),
        resume_id: None,
    };
    crate::conversations::run_adapter(&fixture.state, &session, SlowToStop { ready: false }, init)
        .await
        .expect("started");
    let started = std::time::Instant::now();
    let stopped = fixture.state.chats.stop(session.id).await;
    assert!(
        stopped.is_ok(),
        "stop gave up after {:?}",
        started.elapsed()
    );
}

/// History is read in pages: the latest with the state it needs, older ones
/// by cursor; a socket resumes after the last event a view holds, or sends
/// the latest page to a view too far behind or holding an event past the end.
#[tokio::test]
async fn conversations_read_in_pages_and_sockets_resume_where_a_view_left_off() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut fixture = chat_fixture();
    let workspace = fixture
        .state
        .store
        .create_workspace("Pages", fixture.path.join("repo").to_str().unwrap())
        .unwrap();
    let id = fixture
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "Pages")
        .unwrap()
        .id;
    fixture
        .state
        .store
        .set_interaction_mode(id, InteractionMode::Structured)
        .unwrap();
    let store = &fixture.state.store;
    store
        .append_conversation_event(
            id,
            json!({"type":"settings","model":"m","models":[{"id":"m"}]}),
        )
        .unwrap();
    for n in 0..7000 {
        store
            .append_conversation_event(
                id,
                json!({"type":"tool","id":format!("t{n}"),"name":"Bash","status":"completed"}),
            )
            .unwrap();
    }
    let (status, latest) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{id}/conversation"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{latest}");
    let events = latest["events"].as_array().unwrap();
    assert_eq!(
        events.len(),
        1001,
        "the latest thousand and the settings they need"
    );
    assert_eq!(events[0]["type"], "settings");
    assert_eq!(latest["older"], 6002);
    let (_, older) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{id}/conversation?before=6002&limit=50"),
        Value::Null,
    )
    .await;
    assert_eq!(older["type"], "page");
    assert_eq!(older["events"].as_array().unwrap().len(), 50);
    assert_eq!(older["events"][0]["seq"], 5952);
    assert_eq!(older["older"], 5952);
    let (status, _) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{id}/conversation?before=x"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    fixture.state.security = security::Security::for_test(address, None);
    let app = fixture.app();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let greet = |after: Option<u64>| async move {
        let query = after.map_or(String::new(), |a| format!("?after={a}"));
        let (mut ws, _) = connect_async(format!("ws://{address}/api/sessions/{id}/chat/ws{query}"))
            .await
            .unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let _ = ws.close(None).await;
        serde_json::from_str::<Value>(first.to_text().unwrap()).unwrap()
    };
    let resumed = greet(Some(6900)).await;
    assert_eq!(resumed["after"], 6900);
    assert_eq!(resumed["events"].as_array().unwrap().len(), 101);
    assert_eq!(resumed["running"], false);
    // 4,900 behind is still resumed, not reloaded.
    assert_eq!(
        greet(Some(2101)).await["events"].as_array().unwrap().len(),
        4900
    );
    // Too far behind, past the end, or a fresh view: the latest page.
    for after in [Some(100), Some(9999), None] {
        let full = greet(after).await;
        assert!(full.get("after").is_none(), "{after:?}");
        assert_eq!(full["events"].as_array().unwrap().len(), 1001, "{after:?}");
    }
    server.abort();
}

/// Search covers the whole stored history, newest first, and refuses an
/// oversized query.
#[tokio::test]
async fn a_conversation_is_searched_through_its_whole_history() {
    let fixture = chat_fixture();
    let workspace = fixture
        .state
        .store
        .create_workspace("Search", fixture.path.join("repo").to_str().unwrap())
        .unwrap();
    let id = fixture
        .state
        .store
        .create_session(workspace.id, ProviderKind::Codex, "Search")
        .unwrap()
        .id;
    let store = &fixture.state.store;
    store
        .append_conversation_event(
            id,
            json!({"type":"message","id":"old","role":"user","text":"the needle, long ago"}),
        )
        .unwrap();
    for n in 0..3000 {
        store
            .append_conversation_event(id, json!({"type":"tool","id":format!("t{n}"),"name":"Bash","status":"completed","text":"hay"}))
            .unwrap();
    }
    store
        .append_conversation_event(
            id,
            json!({"type":"message","id":"new","role":"assistant","text":"another Needle"}),
        )
        .unwrap();
    let (status, found) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{id}/conversation/search?q=needle"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let ids: Vec<&str> = found["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["new", "old"]);
    assert_eq!(found["hits"][1]["seq"], 1);
    assert_eq!(found["hits"][1]["snippet"], "the needle, long ago");
    assert_eq!(found["more"], false);
    let (_, limited) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{id}/conversation/search?q=hay&limit=5"),
        Value::Null,
    )
    .await;
    // The calls are searched only when asked for.
    assert_eq!(limited["hits"], json!([]));
    let (_, limited) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{id}/conversation/search?q=hay&limit=5&tools=true"),
        Value::Null,
    )
    .await;
    assert_eq!(limited["hits"][0]["count"], 1);
    assert_eq!(limited["hits"].as_array().unwrap().len(), 5);
    assert_eq!(limited["more"], true);
    let long = "x".repeat(201);
    let (status, _) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{id}/conversation/search?q={long}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// P2: an agent here starts a session on a paired machine, waits for it and
/// reads its reply, all through `machine`; the person here says yes once, and
/// the machine there allowed it when it made the invite.
#[tokio::test]
async fn a_session_starts_one_on_another_machine_and_follows_it() {
    let here = chat_fixture();
    let (parent, token) = agent_chat(&here).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut there = Fixture::new(address, None);
    there.state.chat_fixture = here.state.chat_fixture.clone();
    // Straight into its store: requests here are addressed to the other machine.
    let profile: tendly_domain::EndpointProfile = serde_json::from_value(json!({
        "id": Uuid::new_v4(), "name": "Codex", "provider": "codex", "endpoint_url": null,
        "model": null, "permission_mode": "native", "secret_ref": null,
        "environment": { "FIXTURE_ENDPOINT": { "kind": "literal", "value": "1" } },
        "created_at": "2026-11-11T00:00:00Z",
    }))
    .unwrap();
    there.state.store.create_endpoint_profile(&profile).unwrap();
    // Named like the workspace here, so a start there finds it by default.
    there
        .state
        .store
        .create_workspace("Chat fixture", there.path.join("repo").to_str().unwrap())
        .unwrap();
    let app = there.app();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let code = there.state.peers.invite(crate::peers::Grant::Spawn);
    let (status, peer) = call(
        here.app(),
        "POST",
        "/api/peers",
        json!({ "invite": format!("http://{address}/#tendly-pair={code}"), "grant": "view" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{peer}");
    let machine = peer["id"].as_str().unwrap().to_owned();

    let mut events = here.state.activity.subscribe();
    let spawn = {
        let (app, token, machine) = (here.app(), token.clone(), machine.clone());
        tokio::spawn(async move {
            agent_request(app, "POST", "/api/agent/call", Some(&token), Some("agent"), json!({"name":"tendly_spawn","arguments":{"provider":"codex","prompt":"Run the suite there","title":"Suite","machine":machine}})).await.1
        })
    };
    let request = next_event(&mut events, "request").await;
    assert_eq!(request["title"], "Start a {client} session on {machine}");
    assert_eq!(request["who"]["session_id"], parent.to_string());
    call(
        here.app(),
        "POST",
        &format!(
            "/api/agent-activity/requests/{}",
            request["id"].as_str().unwrap()
        ),
        json!({"approve":true}),
    )
    .await;
    let started = spawn.await.unwrap();
    assert_eq!(started["isError"], false, "{started}");
    let child: Uuid = tool_text(&started)["result"]["started"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    // It lives there, kept in its list, and nothing about it is here.
    let session = there.state.store.get_session(child).unwrap().unwrap();
    assert!(!session.ephemeral);
    assert!(
        session.title.starts_with('⇠') && session.title.ends_with("Suite"),
        "{}",
        session.title
    );
    assert!(here.state.store.get_session(child).unwrap().is_none());
    assert!(there.state.peers.started_by_peer(child));

    let waited = tool_text(
        &tool(
            &here,
            &token,
            "tendly_session",
            json!({"action":"wait","id":child,"seconds":5,"machine":machine}),
        )
        .await,
    );
    assert_eq!(waited["result"]["finished_waiting"], true, "{waited}");
    assert_eq!(waited["result"]["last_reply"], "fixture reply");
    let listed = tool_text(
        &tool(
            &here,
            &token,
            "tendly_session",
            json!({"action":"list","machine":machine}),
        )
        .await,
    );
    assert_eq!(listed["result"][0]["id"], child.to_string(), "{listed}");
    // Another session here did not start it, so it can neither see nor follow it.
    let (_, sibling) = agent_chat(&here).await;
    let refused = tool(
        &here,
        &sibling,
        "tendly_session",
        json!({"action":"result","id":child,"machine":machine}),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
    let theirs = tool_text(
        &tool(
            &here,
            &sibling,
            "tendly_session",
            json!({"action":"list","machine":machine}),
        )
        .await,
    );
    assert_eq!(theirs["result"], json!([]), "{theirs}");
    // A session there it did not start stays out of reach.
    let stranger = there
        .state
        .store
        .list_sessions(None)
        .unwrap()
        .into_iter()
        .find(|s| s.id != child);
    if let Some(stranger) = stranger {
        let refused = tool(
            &here,
            &token,
            "tendly_session",
            json!({"action":"result","id":stranger.id,"machine":machine}),
        )
        .await;
        assert_eq!(refused["isError"], true);
    }
    // And the session started there cannot start more, there or anywhere.
    let refused = crate::agent_sessions::spawn(
        &there.state,
        crate::agent::Caller::Session(child),
        &json!({"provider":"codex","prompt":"Grandchild"}),
    )
    .await;
    assert!(refused.is_err());
    let refused = crate::peers::forward(
        &there.state,
        crate::agent::Caller::Session(child),
        "tendly_spawn",
        &json!({"provider":"codex","prompt":"Further","machine":"anything"}),
    )
    .await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn a_worker_whose_turn_ends_without_a_report_is_asked_once() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let (status, body) = call(
        fixture.app(),
        "PUT",
        &format!("/api/sessions/{id}/role"),
        json!({"role":"worker"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/message"),
        json!({"id":Uuid::new_v4().to_string(),"content":"Do the work."}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    // The fixture never reports: its turn ends, Tendly asks once, and the
    // turn that asking started ends without a report too.
    let reminders = |events: &[Value]| {
        events
            .iter()
            .filter(|e| {
                e["type"] == "message"
                    && e["role"] == "user"
                    && e["text"]
                        .as_str()
                        .is_some_and(|t| t.starts_with(crate::agent_roles::REMINDER))
            })
            .count()
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let events = fixture.state.store.conversation(id).unwrap().events;
            let ended = events
                .iter()
                .filter(|e| e["type"] == "turn" && e["status"] == "completed")
                .count();
            if reminders(&events) == 1 && ended == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a reminder and its turn");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let events = fixture.state.store.conversation(id).unwrap().events;
    assert_eq!(reminders(&events), 1, "asked once, not forever");

    let (_, read) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{id}/reports"),
        Value::Null,
    )
    .await;
    assert_eq!(read["unreported"], true, "{read}");
    assert_eq!(read["last_turn"]["status"], "completed");
    assert_eq!(read["last_turn"]["reminded"], false);
    call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/stop"),
        json!({}),
    )
    .await;
}

/// One search across every conversation finds what the person and the agents
/// said, not tool output or streamed pieces, newest match per session, and
/// leaves archived sessions out.
#[tokio::test]
async fn every_conversation_is_searched_for_what_was_said() {
    let fixture = chat_fixture();
    let store = &fixture.state.store;
    let workspace = store
        .create_workspace("Search", fixture.path.join("repo").to_str().unwrap())
        .unwrap();
    let session = |title: &str| {
        store
            .create_session(workspace.id, ProviderKind::ClaudeCode, title)
            .unwrap()
            .id
    };
    let (talk, tools, archived) = (session("talk"), session("tools"), session("archived"));
    let say = |id, role: &str, text: &str, delta: bool| {
        store
            .append_conversation_event(
                id,
                json!({"type":"message","id":format!("{role}{text}"),"role":role,"text":text,"delta":delta}),
            )
            .unwrap();
    };
    say(talk, "user", "看看小说的进度", false);
    say(talk, "assistant", "小说", true);
    say(talk, "assistant", "小说写到第 12 章了", false);
    store
        .append_conversation_event(
            tools,
            json!({"type":"tool","id":"t","name":"Bash","status":"completed","text":"小说.md"}),
        )
        .unwrap();
    say(archived, "user", "小说的大纲", false);
    store.set_session_archived(archived, true).unwrap();

    let (status, found) = call(
        fixture.app(),
        "GET",
        "/api/conversations/search?q=%E5%B0%8F%E8%AF%B4",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let matches = found["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 1, "{found}");
    assert_eq!(matches[0]["session_id"], talk.to_string());
    assert_eq!(matches[0]["role"], "assistant");
    assert_eq!(matches[0]["snippet"], "小说写到第 12 章了");
    assert_eq!(
        matches[0]["matches"], 2,
        "the streamed piece is not counted"
    );

    let (_, none) = call(
        fixture.app(),
        "GET",
        "/api/conversations/search?q=%25",
        Value::Null,
    )
    .await;
    assert_eq!(
        none["matches"],
        json!([]),
        "a % is a character, not a pattern"
    );
}

#[tokio::test]
async fn agent_messages_merge_and_follow_the_active_turn() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    conversations::say(&fixture.state, id, "WAIT".into())
        .await
        .unwrap();
    wait_event(&fixture, id, "turn", Some("running")).await;

    let session = fixture.state.store.get_session(id).unwrap().unwrap();
    let steered = agent_sessions::follow(
        &fixture.state,
        session.clone(),
        "message",
        &json!({"text":"During this turn","mode":"steer"}),
    )
    .await
    .unwrap();
    assert_eq!(steered["delivery"], "steered");
    for text in ["First note", "Second note"] {
        let result = agent_sessions::follow(
            &fixture.state,
            session.clone(),
            "message",
            &json!({"text":text}),
        )
        .await
        .unwrap();
        assert_eq!(result["delivery"], "queued");
    }
    crate::scheduler::pass(&fixture.state).await;
    let path = format!("/api/sessions/{id}/conversation/agent-queue");
    let (status, queued) = call(fixture.app(), "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(queued["text"], "First note\n\nSecond note");

    let (status, _) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/interrupt"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    wait_event(&fixture, id, "turn", Some("interrupted")).await;
    crate::scheduler::pass(&fixture.state).await;
    let events = wait_event(&fixture, id, "turn", Some("completed")).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["role"] == "user" && e["text"] == queued["text"])
            .count(),
        1
    );
    assert_eq!(
        call(fixture.app(), "GET", &path, Value::Null).await.1,
        Value::Null
    );
}

#[tokio::test]
async fn a_queued_agent_message_is_delivered_after_reopening_state() {
    let (fixture, id) = queued_message_across_restart().await;
    crate::scheduler::pass(&fixture.state).await;
    let events = wait_event(&fixture, id, "turn", Some("completed")).await;
    assert!(
        events
            .iter()
            .any(|e| e["role"] == "user" && e["text"] == "After restart")
    );
}

#[tokio::test]
async fn a_queued_agent_message_waits_for_resumed_dispatch_after_reopening_state() {
    let (fixture, id) = queued_message_across_restart().await;
    super::orchestrator_tests::set_paused(&fixture, true).await;
    for _ in 0..3 {
        crate::scheduler::pass(&fixture.state).await;
    }
    // Paused: the stopped session is not started to take the message.
    assert!(!crate::agent::live(&fixture.state, id));
    let path = format!("/api/sessions/{id}/conversation/agent-queue");
    let (_, queued) = call(fixture.app(), "GET", &path, Value::Null).await;
    assert_eq!(queued["text"], "After restart", "{queued}");
    assert_eq!(queued["held"], crate::scheduler::PAUSED_START, "{queued}");
    assert!(
        !fixture
            .state
            .store
            .conversation(id)
            .unwrap()
            .events
            .iter()
            .any(|e| e["role"] == "user" && e["text"] == "After restart")
    );
    super::orchestrator_tests::set_paused(&fixture, false).await;
    crate::scheduler::pass(&fixture.state).await;
    let events = wait_event(&fixture, id, "turn", Some("completed")).await;
    assert!(
        events
            .iter()
            .any(|e| e["role"] == "user" && e["text"] == "After restart")
    );
    fixture.state.chats.shutdown().await;
}

/// A session with an agent message queued behind a busy turn, then Tendly
/// stopped and its state reopened as a new process would.
async fn queued_message_across_restart() -> (Fixture, SessionId) {
    let mut fixture = chat_fixture();
    let database = fixture.path.join("restart.sqlite");
    fixture.state.store = Arc::new(Store::open(&database).unwrap());
    let workspace = fixture
        .state
        .store
        .create_workspace(
            "Gemini fixture",
            fixture.path.join("repo").to_str().unwrap(),
        )
        .unwrap();
    let (status, session) = call(
        fixture.app(),
        "POST",
        &format!("/api/workspaces/{}/sessions", workspace.id),
        json!({"provider":"gemini","title":"Queue restart fixture","interaction_mode":"structured","endpoint_profile_id":fixture.endpoint("gemini")}),
    ).await;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let id = session["id"].as_str().unwrap().parse().unwrap();
    conversations::say(&fixture.state, id, "WAIT".into())
        .await
        .unwrap();
    wait_event(&fixture, id, "turn", Some("running")).await;
    let target = fixture.state.store.get_session(id).unwrap().unwrap();
    let result = agent_sessions::follow(
        &fixture.state,
        target,
        "message",
        &json!({"text":"After restart","mode":"queue"}),
    )
    .await
    .unwrap();
    assert_eq!(result["delivery"], "queued");

    fixture.reopen_chat_store(&database).await;
    assert!(matches!(
        fixture.state.store.get_session(id).unwrap().unwrap().status,
        SessionStatus::Stopped
    ));
    (fixture, id)
}

/// A client that answers nothing after being asked to start: `hang` waits for
/// an initialization that never comes (the supervisor never leaves `start`),
/// and the other reports that it could not start at all.
struct BadStart {
    hang: bool,
}
impl crate::chat_adapter::ClientAdapter for BadStart {
    fn pid(&self) -> Option<u32> {
        None
    }
    async fn start(
        &mut self,
        _: &crate::chat_adapter::ChatInit,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        if self.hang {
            return std::future::pending().await;
        }
        Err("Native client could not be started")
    }
    async fn message(
        &mut self,
        _: String,
        _: String,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn steer(
        &mut self,
        _: String,
        _: String,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn approve(
        &mut self,
        _: String,
        _: crate::chat_adapter::Decision,
        _: Option<crate::chat_adapter::Answers>,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn interrupt(&mut self) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn set_model(
        &mut self,
        _: Option<String>,
        _: Option<crate::chat_adapter::Depth>,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn set_permission_mode(
        &mut self,
        _: String,
    ) -> std::result::Result<(), crate::chat_adapter::Failure> {
        Ok(())
    }
    async fn next_event(
        &mut self,
    ) -> Option<std::result::Result<Value, crate::chat_adapter::Failure>> {
        std::future::pending().await
    }
    async fn shutdown(self) {}
}

pub(super) fn test_init(fixture: &Fixture) -> crate::chat_adapter::ChatInit {
    crate::chat_adapter::ChatInit {
        effort_default: false,
        full_trust: false,
        provider: "codex".into(),
        program: "codex".into(),
        args: Vec::new(),
        cwd: fixture.path.to_string_lossy().into_owned(),
        resume_id: None,
    }
}

/// A supervisor that is still inside `start` never clears its own flag, so the
/// registration has to be released where the start is given up on. Otherwise
/// every initialization that times out holds one of the limit's places until
/// the server is restarted.
#[tokio::test(start_paused = true)]
async fn a_start_that_never_becomes_ready_releases_its_place() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let session = session_record(&fixture.state, id).await.unwrap();
    let error = crate::conversations::run_adapter(
        &fixture.state,
        &session,
        BadStart { hang: true },
        test_init(&fixture),
    )
    .await
    .err()
    .expect("a client that never answers does not start");
    assert!(error.message.contains("timed out"), "{}", error.message);
    let load = crate::conversations::chat_load(&fixture.state);
    assert_eq!(
        load.running, 0,
        "a start that never came up holds no place: {load:?}"
    );
}

/// The same for a client that reports it could not start: the supervisor ends
/// by itself here, and the registration goes with it.
#[tokio::test]
async fn a_start_that_fails_releases_its_place() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let session = session_record(&fixture.state, id).await.unwrap();
    crate::conversations::run_adapter(
        &fixture.state,
        &session,
        BadStart { hang: false },
        test_init(&fixture),
    )
    .await
    .err()
    .expect("a client that cannot start does not start");
    assert_eq!(crate::conversations::chat_load(&fixture.state).running, 0);
    assert!(matches!(
        fixture.state.store.get_session(id).unwrap().unwrap().status,
        tendly_domain::SessionStatus::Failed
    ));
}

/// A client that exits by itself, without being stopped, frees its place too.
#[tokio::test]
async fn a_client_that_exits_on_its_own_frees_its_place() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let (status, body) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(crate::conversations::chat_load(&fixture.state).running, 1);
    conversations::say(&fixture.state, id, "SIMULATE_EXIT".into())
        .await
        .unwrap();
    wait_event(&fixture, id, "exit", None).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while crate::conversations::chat_load(&fixture.state).running != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("an exited client keeps a place");
}

/// Ending a session frees the place its client held.
#[tokio::test]
async fn stopping_a_session_frees_its_place() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let (status, body) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(crate::conversations::chat_load(&fixture.state).running, 1);
    let (status, body) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/stop"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(crate::conversations::chat_load(&fixture.state).running, 0);
}

/// A registration nothing stands behind any more is released by the next look
/// at the count -- a supervisor that ended, or a client that is no longer a
/// process -- instead of waiting for a restart.
#[tokio::test]
async fn a_registration_nothing_stands_behind_is_released_by_the_count() {
    let fixture = chat_fixture();
    let state = &fixture.state;
    // Answered for: a supervisor that is still there.
    let answered = Arc::new(conversations::ChatRuntime::for_test());
    answered.supervised_by(tokio::spawn(std::future::pending::<()>()));
    state.chats.register_for_test(Uuid::new_v4(), answered);
    // Its supervisor ended without clearing the flag.
    let unsupervised = Arc::new(conversations::ChatRuntime::for_test());
    let supervisor = tokio::spawn(async {});
    while !supervisor.is_finished() {
        tokio::task::yield_now().await;
    }
    unsupervised.supervised_by(supervisor);
    let unsupervised_id = Uuid::new_v4();
    state.chats.register_for_test(unsupervised_id, unsupervised);
    // Its client is no longer a process.
    let mut child = tokio::process::Command::new("git")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    child.wait().await.unwrap();
    let exited = Arc::new(conversations::ChatRuntime::for_test());
    exited.pid_for_test(Some(pid));
    let exited_id = Uuid::new_v4();
    state.chats.register_for_test(exited_id, exited);

    let load = crate::conversations::chat_load(state);
    assert_eq!(load.running, 1, "{load:?}");
    assert_eq!(load.released, 2, "{load:?}");
    assert_eq!(load.activity.get("idle"), Some(&1), "{load:?}");
    assert_eq!(load.limit, 32);
    // Releasing is not a private count: everything that asks reads stopped.
    assert!(!state.chats.get(unsupervised_id).unwrap().running());
    assert!(!state.chats.get(exited_id).unwrap().running());
    assert!(
        state
            .chats
            .get(unsupervised_id)
            .unwrap()
            .finished_for_test()
    );
}

/// The refusal names the count and what it is made of, and the scheduling view
/// carries the same number for the panel.
#[tokio::test]
async fn the_limit_refusal_names_the_count_and_the_panel_reads_the_same_one() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let mut holders = Vec::new();
    for _ in 0..conversations::CHAT_LIMIT {
        let runtime = Arc::new(conversations::ChatRuntime::for_test());
        runtime.supervised_by(tokio::spawn(std::future::pending::<()>()));
        fixture
            .state
            .chats
            .register_for_test(Uuid::new_v4(), runtime.clone());
        holders.push(runtime);
    }
    let (status, body) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["error"],
        format!(
            "At most 32 native chat processes can run at once (32 running: {} idle)",
            conversations::CHAT_LIMIT
        )
    );

    let (status, settings) = call(
        fixture.app(),
        "GET",
        "/api/orchestrator/settings",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(
        settings["native_chats"]["running"],
        conversations::CHAT_LIMIT
    );
    assert_eq!(settings["native_chats"]["limit"], conversations::CHAT_LIMIT);
    assert_eq!(
        settings["native_chats"]["activity"]["idle"],
        conversations::CHAT_LIMIT
    );
    assert_eq!(settings["native_chats"]["released"], 0);
    // The refusal is there for the panel to warn about, and the limit it was
    // measured against is the default the person has not moved.
    assert!(
        settings["native_chats"]["refused_secs_ago"].is_u64(),
        "{settings}"
    );
    assert_eq!(settings["native_chat_limit"], conversations::CHAT_LIMIT);
    // The slots themselves are unchanged: this ticket does not move the limit.
    assert_eq!(settings["slots"], 4);

    // Releasing one makes room again.
    holders[0].retire();
    assert_eq!(
        crate::conversations::chat_load(&fixture.state).running,
        conversations::CHAT_LIMIT - 1
    );
}

/// The limit is the person's to move: a lower one refuses sooner and names
/// itself, a higher one lets the refused start through, and the refusal the
/// panel warned about is forgotten once a start gets its place.
#[tokio::test]
async fn the_native_chat_limit_follows_the_setting() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let lowered = conversations::MIN_CHAT_LIMIT;
    let (status, saved) = call(
        fixture.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "native_chat_limit": lowered }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["native_chat_limit"], lowered);
    for _ in 0..lowered {
        let runtime = Arc::new(conversations::ChatRuntime::for_test());
        runtime.supervised_by(tokio::spawn(std::future::pending::<()>()));
        fixture
            .state
            .chats
            .register_for_test(Uuid::new_v4(), runtime);
    }
    let start = format!("/api/sessions/{id}/start");
    let (status, body) = call(fixture.app(), "POST", &start, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["error"],
        format!(
            "At most {lowered} native chat processes can run at once ({lowered} running: {lowered} idle)"
        )
    );
    let load = crate::conversations::chat_load(&fixture.state);
    assert_eq!(load.limit, lowered);
    assert!(load.refused_secs_ago.is_some(), "{load:?}");

    // One place more, and the same start goes through.
    let (status, saved) = call(
        fixture.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 4, "native_chat_limit": lowered + 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let (status, body) = call(fixture.app(), "POST", &start, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, settings) = call(
        fixture.app(),
        "GET",
        "/api/orchestrator/settings",
        Value::Null,
    )
    .await;
    assert_eq!(settings["native_chat_limit"], lowered + 1);
    assert_eq!(settings["native_chats"]["limit"], lowered + 1);
    assert_eq!(settings["native_chats"]["running"], lowered + 1);
    assert!(
        settings["native_chats"]["refused_secs_ago"].is_null(),
        "{settings}"
    );
}

/// The protection can be moved, not removed: a limit outside its range is
/// refused when saved, and one written into the file by hand is brought back
/// into the range before it is applied.
#[tokio::test]
async fn the_native_chat_limit_stays_within_its_range() {
    let fixture = chat_fixture();
    for limit in [
        0,
        conversations::MIN_CHAT_LIMIT - 1,
        conversations::MAX_CHAT_LIMIT + 1,
    ] {
        let (status, body) = call(
            fixture.app(),
            "PUT",
            "/api/orchestrator/settings",
            json!({ "slots": 4, "native_chat_limit": limit }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{limit}: {body}");
    }
    assert_eq!(
        crate::conversations::chat_load(&fixture.state).limit,
        conversations::CHAT_LIMIT,
        "a refused save changes nothing"
    );
    for limit in [conversations::MIN_CHAT_LIMIT, conversations::MAX_CHAT_LIMIT] {
        let (status, body) = call(
            fixture.app(),
            "PUT",
            "/api/orchestrator/settings",
            json!({ "slots": 4, "native_chat_limit": limit }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{limit}: {body}");
        assert_eq!(crate::conversations::chat_load(&fixture.state).limit, limit);
    }

    // Settings saved before the limit could be set keep the default.
    let path = fixture.state.state_dir.join("orchestrator.json");
    std::fs::write(&path, r#"{"slots":3}"#).unwrap();
    assert_eq!(
        crate::conversations::chat_load(&fixture.state).limit,
        conversations::CHAT_LIMIT
    );
    for (written, applied) in [
        (0, conversations::MIN_CHAT_LIMIT),
        (100_000, conversations::MAX_CHAT_LIMIT),
    ] {
        std::fs::write(
            &path,
            json!({ "slots": 3, "native_chat_limit": written }).to_string(),
        )
        .unwrap();
        let (status, settings) = call(
            fixture.app(),
            "GET",
            "/api/orchestrator/settings",
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{settings}");
        assert_eq!(settings["slots"], 3);
        assert_eq!(settings["native_chat_limit"], applied);
        assert_eq!(settings["native_chats"]["limit"], applied);
    }
}

/// Choosing the default takes the session's own depth away for good: the
/// client is told, the conversation says so to a page opened later, and the
/// next launch goes by the endpoint. A refused depth changes none of that.
#[tokio::test]
async fn a_session_goes_back_to_the_default_depth_and_stays_there() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let endpoint = fixture.endpoint("codex");
    let post = |path: &str, body: Value| {
        let (app, path) = (fixture.app(), format!("/api/sessions/{id}/{path}"));
        async move { call(app, "POST", &path, body).await }
    };
    assert_eq!(post("start", json!({})).await.0, StatusCode::OK);
    let settings = |count: usize| {
        let store = fixture.state.store.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let kept = store.get_session(id).unwrap().unwrap().endpoint_snapshot;
                    let events = store.conversation(id).unwrap().events;
                    let seen = events
                        .iter()
                        .filter(|e| e["type"] == "settings" || e["type"] == "error")
                        .count();
                    if seen >= count {
                        let last = events.last().unwrap().clone();
                        return (last, kept.unwrap());
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("settings")
        }
    };
    let pick = |effort: &'static str| post("conversation/model", json!({"effort":effort}));

    assert_eq!(pick("high").await.0, StatusCode::ACCEPTED);
    let (event, kept) = settings(1).await;
    assert_eq!(event["effort"], "high");
    assert_eq!(
        (kept.effort.as_deref(), kept.effort_default),
        (Some("high"), false)
    );

    // The endpoint sets none: the client's own.
    assert_eq!(pick("").await.0, StatusCode::ACCEPTED);
    let (event, kept) = settings(2).await;
    assert_eq!(event["effort_default"], true, "{event}");
    assert!(event.get("effort").is_none());
    assert_eq!((kept.effort, kept.effort_default), (None, true));

    // The endpoint has set one since: that, still as the default.
    let mut profile = fixture
        .state
        .store
        .get_endpoint_profile(endpoint)
        .unwrap()
        .unwrap();
    profile.effort = Some("low".into());
    fixture
        .state
        .store
        .update_endpoint_profile(&profile)
        .unwrap();
    assert_eq!(pick("").await.0, StatusCode::ACCEPTED);
    let (event, kept) = settings(3).await;
    assert_eq!(
        (&event["effort"], &event["effort_default"]),
        (&json!("low"), &json!(true))
    );
    assert_eq!(
        (kept.effort.as_deref(), kept.effort_default),
        (Some("low"), true)
    );

    assert_eq!(pick("max").await.0, StatusCode::ACCEPTED);
    let (event, kept) = settings(4).await;
    assert_eq!(event["type"], "error");
    assert_eq!(
        (kept.effort.as_deref(), kept.effort_default),
        (Some("low"), true)
    );

    assert_eq!(pick("extreme").await.0, StatusCode::BAD_REQUEST);
}

/// What the session list says a client is doing, and what an open window is
/// told of it: at work only while a turn is.
#[tokio::test]
async fn the_session_list_says_whether_a_turn_is_under_way_and_windows_hear_it_change() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    let listed = async || {
        let (_, sessions) = call(fixture.app(), "GET", "/api/sessions", Value::Null).await;
        let of = sessions
            .as_array()
            .unwrap()
            .iter()
            .find(|session| session["id"] == json!(id))
            .cloned()
            .unwrap();
        (of["status"].clone(), of["activity"].clone())
    };
    let mut events = fixture.state.activity.subscribe();
    // The next change that leaves it like this; what it passes through is not asked.
    let mut heard = async |status: &str, activity: &str| {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = events.recv().await.unwrap();
                if event["type"] == "session"
                    && event["session"]["id"] == json!(id)
                    && event["session"]["status"] == status
                    && event["session"]["activity"] == activity
                {
                    return;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no window was told it is {status}, {activity}"));
    };
    let base = format!("/api/sessions/{id}");
    let send = async |path: &str, body: Value| {
        let (status, answer) = call(fixture.app(), "POST", &format!("{base}{path}"), body).await;
        assert!(status.is_success(), "{path}: {answer}");
    };
    let message = |content: &str| json!({"id": Uuid::new_v4().to_string(), "content": content});

    assert_eq!(listed().await, (json!("stopped"), json!("stopped")));
    send("/start", json!({})).await;
    heard("running", "idle").await;
    assert_eq!(listed().await, (json!("running"), json!("idle")));

    send("/conversation/message", message("WAIT")).await;
    heard("running", "working").await;
    assert_eq!(listed().await, (json!("running"), json!("working")));
    // A record answered to another request says the same as the list.
    let (_, renamed) = call(fixture.app(), "PATCH", &base, json!({"title": "Named"})).await;
    assert_eq!(renamed["activity"], "working");
    send("/conversation/interrupt", json!({})).await;
    heard("running", "idle").await;
    assert_eq!(listed().await, (json!("running"), json!("idle")));

    send("/conversation/message", message("APPROVAL")).await;
    heard("waiting", "waiting_for_approval").await;
    assert_eq!(
        listed().await,
        (json!("waiting"), json!("waiting_for_approval"))
    );
    send(
        "/conversation/approval",
        json!({"request_id": "fixture-approval", "decision": "accept"}),
    )
    .await;
    heard("running", "idle").await;

    send("/stop", json!({})).await;
    heard("stopped", "stopped").await;
    assert_eq!(listed().await, (json!("stopped"), json!("stopped")));

    // A terminal has no turns: nothing is said of one.
    let workspace = fixture.state.store.list_workspaces().unwrap()[0].id;
    let (_, terminal) = call(
        fixture.app(),
        "POST",
        &format!("/api/workspaces/{workspace}/sessions"),
        json!({"provider": "terminal", "title": "Shell"}),
    )
    .await;
    assert!(terminal["id"].is_string(), "{terminal}");
    assert!(terminal.get("activity").is_none(), "{terminal}");
}
