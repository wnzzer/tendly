//! Restarting a conversation on its endpoint's current configuration
//! (conversations/restart.rs), through the routes and `tendly_session`.
use super::conversation_tests::{chat_fixture, new_chat, wait_event};
use super::*;

const NATIVE: &str = "22222222-2222-4222-8222-222222222222";

async fn start(fixture: &Fixture, id: Uuid) {
    let (status, session) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{session}");
}

async fn say(fixture: &Fixture, id: Uuid, content: &str) {
    let (status, ack) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/message"),
        json!({"id":Uuid::new_v4(),"content":content}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{ack}");
}

/// The client's turn has ended and its approvals are settled: what a restart
/// or a message waiting for it checks.
async fn wait_idle(fixture: &Fixture, id: Uuid) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !fixture.state.chats.get(id).is_some_and(|r| r.idle()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("client idle deadline");
}

async fn restart_status(fixture: &Fixture, id: Uuid) -> Value {
    let (status, view) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{id}/restart"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    view
}

/// Change the fixture endpoint's environment, as the endpoint editor does.
fn edit_endpoint(fixture: &Fixture, change: impl FnOnce(&mut tendly_domain::EndpointProfile)) {
    let id = fixture.endpoint("codex");
    let mut profile = fixture
        .state
        .store
        .get_endpoint_profile(id)
        .unwrap()
        .unwrap();
    change(&mut profile);
    assert!(
        fixture
            .state
            .store
            .update_endpoint_profile(&profile)
            .unwrap()
    );
}

fn literal(value: &str) -> tendly_domain::EnvironmentValue {
    tendly_domain::EnvironmentValue::Literal {
        value: value.into(),
    }
}

fn restarted(fixture: &Fixture, id: Uuid) -> Vec<Value> {
    fixture
        .state
        .store
        .conversation(id)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| event["type"] == "restarted")
        .collect()
}

#[tokio::test]
async fn an_idle_session_restarts_on_the_endpoints_environment_and_resumes_its_conversation() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    say(&fixture, id, "HELLO").await;
    wait_event(&fixture, id, "turn", Some("completed")).await;
    // The client named this conversation; a restart must continue it.
    assert!(
        fixture
            .state
            .store
            .set_native_conversation_id(id, NATIVE)
            .unwrap()
    );
    assert_eq!(restart_status(&fixture, id).await["changes"], json!([]));

    edit_endpoint(&fixture, |profile| {
        profile
            .environment
            .insert("ADDED_LATER".into(), literal("yes"));
    });
    let view = restart_status(&fixture, id).await;
    assert_eq!(view["changes"], json!(["environment"]), "{view}");
    assert_eq!(view["supported"], true);
    assert_eq!(view["running"], true);

    let (status, done) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["restart"], "done");
    assert_eq!(done["changes"], json!(["environment"]));

    let session = fixture.state.store.get_session(id).unwrap().unwrap();
    assert!(matches!(session.status, SessionStatus::Running));
    // The endpoint's new value, and the session's own value kept.
    assert!(session.environment["ADDED_LATER"] == literal("yes"));
    assert!(session.environment.contains_key("OLD_ACCOUNT_VALUE"));
    assert!(
        session
            .endpoint_snapshot
            .unwrap()
            .environment
            .contains_key("ADDED_LATER"),
        "the endpoint is pinned as it is now"
    );
    // The fixture reports the conversation it was asked to resume.
    assert_eq!(session.provider_session_id.as_deref(), Some(NATIVE));
    let notes = restarted(&fixture, id);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["by"], "person");
    assert_eq!(notes[0]["changes"], json!(["environment"]));
    // The person's restart sends the client nothing.
    let users = fixture
        .state
        .store
        .conversation(id)
        .unwrap()
        .events
        .iter()
        .filter(|event| event["type"] == "message" && event["role"] == "user")
        .count();
    assert_eq!(users, 1);
    assert_eq!(restart_status(&fixture, id).await["changes"], json!([]));
}

#[tokio::test]
async fn a_busy_session_restarts_when_its_turn_ends() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    say(&fixture, id, "WAIT").await;
    wait_event(&fixture, id, "turn", Some("running")).await;

    let (status, queued) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{queued}");
    assert_eq!(queued["restart"], "queued");
    assert_eq!(restart_status(&fixture, id).await["pending"], true);
    // Still working: nothing happens yet.
    crate::conversations::run_due_restarts(&fixture.state).await;
    assert!(restarted(&fixture, id).is_empty());
    assert_eq!(restart_status(&fixture, id).await["pending"], true);

    call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_event(&fixture, id, "turn", Some("interrupted")).await;
    crate::conversations::run_due_restarts(&fixture.state).await;
    assert_eq!(restarted(&fixture, id).len(), 1);
    let view = restart_status(&fixture, id).await;
    assert_eq!(view["pending"], false);
    assert_eq!(view["running"], true);
}

#[tokio::test]
async fn an_immediate_restart_cuts_the_turn() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    say(&fixture, id, "WAIT").await;
    wait_event(&fixture, id, "turn", Some("running")).await;
    let (status, done) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/restart"),
        json!({"immediate":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["restart"], "done");
    let events = fixture.state.store.conversation(id).unwrap().events;
    let last_turn = events.iter().rev().find(|event| event["type"] == "turn");
    assert_eq!(
        last_turn.unwrap()["status"],
        "interrupted",
        "the cut turn is not left running"
    );
    assert_eq!(restarted(&fixture, id).len(), 1);
    assert!(matches!(
        fixture.state.store.get_session(id).unwrap().unwrap().status,
        SessionStatus::Running
    ));
}

#[tokio::test]
async fn a_changed_context_window_is_reported_for_the_running_client() {
    let fixture = chat_fixture();
    edit_endpoint(&fixture, |profile| {
        profile.model = Some("gpt-fixture".into())
    });
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    assert_eq!(restart_status(&fixture, id).await["changes"], json!([]));
    crate::model_limits::save_endpoint(
        &fixture.state.state_dir,
        fixture.endpoint("codex"),
        [(
            "gpt-fixture".to_owned(),
            crate::model_limits::EndpointLimit {
                context_window: 200_000,
                auto_compact: false,
            },
        )]
        .into(),
    )
    .unwrap();
    assert_eq!(
        restart_status(&fixture, id).await["changes"],
        json!(["context_window"])
    );
    let (status, done) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["changes"], json!(["context_window"]));
    assert_eq!(restart_status(&fixture, id).await["changes"], json!([]));
}

#[tokio::test]
async fn a_conversation_that_cannot_be_continued_is_refused_not_restarted_fresh() {
    let fixture = chat_fixture();
    // A terminal has no conversation a client could resume.
    let workspace = fixture
        .state
        .store
        .create_workspace("Terminal", fixture.path.join("repo").to_str().unwrap())
        .unwrap();
    let (status, terminal) = call(
        fixture.app(),
        "POST",
        &format!("/api/workspaces/{}/sessions", workspace.id),
        json!({"provider":"terminal","title":"Shell"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{terminal}");
    let terminal = terminal["id"].as_str().unwrap();
    let (status, refused) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{terminal}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(
        refused.to_string().contains("Only chat sessions"),
        "{refused}"
    );
    let (_, view) = call(
        fixture.app(),
        "GET",
        &format!("/api/sessions/{terminal}/restart"),
        Value::Null,
    )
    .await;
    assert_eq!(view["supported"], false);

    // A conversation whose client never named its native session: a new
    // client could only start over, so it is refused rather than started
    // fresh, and the session keeps running as it was.
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    say(&fixture, id, "HELLO").await;
    wait_event(&fixture, id, "turn", Some("completed")).await;
    assert!(
        fixture
            .state
            .store
            .set_native_conversation_id(id, "")
            .unwrap()
    );
    let (status, refused) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(
        refused
            .to_string()
            .contains("has not named its native session"),
        "{refused}"
    );
    assert!(restarted(&fixture, id).is_empty());
    assert_eq!(restart_status(&fixture, id).await["supported"], false);
    assert!(matches!(
        fixture.state.store.get_session(id).unwrap().unwrap().status,
        SessionStatus::Running
    ));
}

/// By the time a queued restart is due the conversation may not be one that can
/// be continued. It is given up with a word on why, and not begun anew.
#[tokio::test]
async fn a_queued_restart_that_cannot_continue_the_conversation_is_given_up() {
    let fixture = chat_fixture();
    // Found due by the scheduler, or right before the next message.
    for by_message in [false, true] {
        let id = new_chat(&fixture).await;
        start(&fixture, id).await;
        say(&fixture, id, "HELLO").await;
        wait_event(&fixture, id, "turn", Some("completed")).await;
        let client = fixture.state.chats.get(id).unwrap();
        tokio::time::timeout(Duration::from_secs(20), async {
            while !client.idle() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        client.busy_for_test(true);
        let uri = format!("/api/sessions/{id}/restart");
        let (status, said) = call(fixture.app(), "POST", &uri, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(said["restart"], "queued", "{said}");
        let store = &fixture.state.store;
        assert!(store.set_native_conversation_id(id, "").unwrap());
        client.busy_for_test(false);
        if by_message {
            say(&fixture, id, "HELLO again").await;
        }
        for _ in 0..3 {
            crate::conversations::run_due_restarts(&fixture.state).await;
        }
        assert!(client.running(), "the client keeps the conversation");
        assert!(restarted(&fixture, id).is_empty());
        let events = store.conversation(id).unwrap().events;
        let told: Vec<_> = events.iter().filter(|e| e["type"] == "error").collect();
        assert_eq!(told.len(), 1, "{told:?}");
        let why = told[0]["message"].as_str().unwrap();
        assert!(why.starts_with("Restart failed: "), "{why}");
        assert!(why.contains("has not named its native session"), "{why}");
    }
    fixture.state.chats.shutdown().await;
}

#[tokio::test]
async fn tendly_session_restart_checks_its_arguments_and_restarts_the_caller_after_its_turn() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    let session = fixture.state.store.get_session(id).unwrap().unwrap();
    let token = launch::build(&fixture.state, &session, fixture.path.join("repo"))
        .unwrap()
        .env["TENDLY_AGENT_TOKEN"]
        .clone();
    let call_tool = |arguments: Value| {
        let app = fixture.app();
        let token = token.clone();
        async move {
            agent_request(
                app,
                "POST",
                "/api/agent/call",
                Some(&token),
                Some("agent"),
                json!({"name":"tendly_session","arguments":arguments}),
            )
            .await
            .1
        }
    };
    let error = |result: &Value| {
        assert_eq!(result["isError"], true, "{result}");
        result["content"][0]["text"].as_str().unwrap().to_owned()
    };
    // Its own session cannot be cut mid-call.
    let refused = call_tool(json!({"action":"restart","immediate":true})).await;
    assert!(error(&refused).contains("after your current turn"));
    let refused = call_tool(json!({"action":"restart","immediate":"yes"})).await;
    assert!(error(&refused).contains("immediate must be true or false"));
    let refused = call_tool(json!({"action":"restart","id":"not-an-id"})).await;
    assert!(error(&refused).contains("not a session or ticket id"));
    // Only a session it started.
    let other = new_chat(&fixture).await;
    let refused = call_tool(json!({"action":"restart","id":other})).await;
    assert!(error(&refused).contains("not a session you started"));

    let queued = call_tool(json!({"action":"restart"})).await;
    assert_eq!(queued["isError"], false, "{queued}");
    let queued = tool_text(&queued);
    assert_eq!(queued["restart"], "queued");
    assert_eq!(queued["id"], id.to_string());
    assert!(
        queued["message"]
            .as_str()
            .unwrap()
            .contains("after this turn ends")
    );
    // The fixture's client is idle, as an agent's is once its turn ends.
    crate::conversations::run_due_restarts(&fixture.state).await;
    let notes = restarted(&fixture, id);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0]["by"], "self");
    // And the agent is told, so its next turn starts from it.
    let events = wait_event(&fixture, id, "turn", Some("completed")).await;
    assert!(events.iter().any(|event| {
        event["type"] == "message"
            && event["role"] == "user"
            && event["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("[Tendly] This session was restarted"))
    }));
}

async fn queue_person_restart(fixture: &Fixture, id: Uuid) {
    let (status, queued) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{queued}");
    assert_eq!(queued["restart"], "queued");
}

#[tokio::test]
async fn restarting_a_session_that_is_already_queued_leaves_nothing_to_restart_twice() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    say(&fixture, id, "WAIT").await;
    wait_event(&fixture, id, "turn", Some("running")).await;
    queue_person_restart(&fixture, id).await;
    assert_eq!(restart_status(&fixture, id).await["pending"], true);

    // "Restart now" over the queued one.
    let (status, done) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/restart"),
        json!({"immediate":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["restart"], "done");
    assert_eq!(restart_status(&fixture, id).await["pending"], false);
    // The scheduler's pass finds nothing waiting: no second restart.
    crate::conversations::run_due_restarts(&fixture.state).await;
    assert_eq!(restarted(&fixture, id).len(), 1);

    // Likewise when the turn had just ended and the person restarts directly.
    say(&fixture, id, "WAIT").await;
    wait_event(&fixture, id, "turn", Some("running")).await;
    queue_person_restart(&fixture, id).await;
    call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_event(&fixture, id, "turn", Some("interrupted")).await;
    wait_idle(&fixture, id).await;
    let (status, done) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["restart"], "done");
    crate::conversations::run_due_restarts(&fixture.state).await;
    assert_eq!(restarted(&fixture, id).len(), 2);
}

#[tokio::test]
async fn a_message_waits_for_a_restart_due_instead_of_reaching_the_old_client() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    say(&fixture, id, "WAIT").await;
    wait_event(&fixture, id, "turn", Some("running")).await;
    queue_person_restart(&fixture, id).await;
    call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_event(&fixture, id, "turn", Some("interrupted")).await;
    wait_idle(&fixture, id).await;

    // The turn is over but the scheduler has not run the restart yet: an
    // agent's message is queued behind it, not sent to the old client.
    let sent = crate::conversations::agent_message(&fixture.state, id, "AFTER".into(), "queue")
        .await
        .unwrap();
    assert_eq!(sent["delivery"], "queued", "{sent}");
    assert!(restarted(&fixture, id).is_empty());
    crate::conversations::run_due_restarts(&fixture.state).await;
    crate::conversations::drain_agent_queue(&fixture.state).await;
    assert_eq!(restarted(&fixture, id).len(), 1);
    let events = wait_event(&fixture, id, "turn", Some("completed")).await;
    wait_idle(&fixture, id).await;
    let restarted_at = events
        .iter()
        .position(|event| event["type"] == "restarted")
        .unwrap();
    let message_at = events
        .iter()
        .position(|event| event["role"] == "user" && event["text"] == "AFTER")
        .expect("the queued message was delivered");
    assert!(restarted_at < message_at, "{events:?}");

    // A person's message does the restart first, then reaches the new client.
    say(&fixture, id, "WAIT").await;
    wait_event(&fixture, id, "turn", Some("running")).await;
    queue_person_restart(&fixture, id).await;
    call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_event(&fixture, id, "turn", Some("interrupted")).await;
    wait_idle(&fixture, id).await;
    say(&fixture, id, "HELLO AGAIN").await;
    assert_eq!(restarted(&fixture, id).len(), 2);
    assert_eq!(restart_status(&fixture, id).await["pending"], false);
}

#[tokio::test]
async fn a_restart_that_cannot_launch_leaves_the_running_session_alone() {
    let mut fixture = chat_fixture();
    // A file-backed store, so an environment the editor would refuse can be
    // written underneath it (HOME is reserved).
    let database = fixture.path.join("restart.sqlite");
    fixture.reopen_chat_store(&database).await;
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    say(&fixture, id, "HELLO").await;
    wait_event(&fixture, id, "turn", Some("completed")).await;
    wait_idle(&fixture, id).await;
    assert!(
        fixture
            .state
            .store
            .set_native_conversation_id(id, NATIVE)
            .unwrap()
    );
    let endpoint = fixture.endpoint("codex");
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE endpoint_profiles SET environment=json_set(environment,'$.HOME',json('{\"kind\":\"literal\",\"value\":\"/tmp\"}')) WHERE id=?1",
            [endpoint.to_string()],
        )
        .unwrap();
    let (status, refused) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/restart"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    // Not stopped, and no restart recorded.
    assert!(matches!(
        fixture.state.store.get_session(id).unwrap().unwrap().status,
        SessionStatus::Running
    ));
    assert!(fixture.state.chats.get(id).is_some_and(|r| r.running()));
    assert!(restarted(&fixture, id).is_empty());
}

#[tokio::test]
async fn a_queued_message_drained_before_the_scheduler_restarts_still_reaches_the_new_client() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    say(&fixture, id, "WAIT").await;
    wait_event(&fixture, id, "turn", Some("running")).await;
    // Queued behind the running turn, and a restart waits for it too.
    let sent = crate::conversations::agent_message(&fixture.state, id, "AFTER".into(), "queue")
        .await
        .unwrap();
    assert_eq!(sent["delivery"], "queued", "{sent}");
    queue_person_restart(&fixture, id).await;
    // The scheduler looks while the turn is still going: nothing to do yet.
    crate::conversations::run_due_restarts(&fixture.state).await;
    assert!(restarted(&fixture, id).is_empty());

    call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_event(&fixture, id, "turn", Some("interrupted")).await;
    wait_idle(&fixture, id).await;
    // The turn ended after that look and before the next: the queue is drained
    // first, and delivery restarts the session before the message reaches it.
    crate::conversations::drain_agent_queue(&fixture.state).await;
    assert_eq!(restarted(&fixture, id).len(), 1);
    assert_eq!(restart_status(&fixture, id).await["pending"], false);
    let events = wait_event(&fixture, id, "turn", Some("completed")).await;
    let restarted_at = events
        .iter()
        .position(|event| event["type"] == "restarted")
        .unwrap();
    let message_at = events
        .iter()
        .position(|event| event["role"] == "user" && event["text"] == "AFTER")
        .expect("the queued message was delivered");
    assert!(restarted_at < message_at, "{events:?}");
    // And nothing is left to restart the new client again.
    crate::conversations::run_due_restarts(&fixture.state).await;
    assert_eq!(restarted(&fixture, id).len(), 1);
}

#[tokio::test]
async fn a_nudge_to_an_idle_session_restarts_it_first() {
    let fixture = chat_fixture();
    let id = new_chat(&fixture).await;
    start(&fixture, id).await;
    say(&fixture, id, "WAIT").await;
    wait_event(&fixture, id, "turn", Some("running")).await;
    queue_person_restart(&fixture, id).await;
    call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_event(&fixture, id, "turn", Some("interrupted")).await;
    wait_idle(&fixture, id).await;
    let sent = crate::conversations::nudge_running(&fixture.state, id, "NUDGE".into())
        .await
        .unwrap();
    assert!(sent);
    assert_eq!(restarted(&fixture, id).len(), 1);
    assert_eq!(restart_status(&fixture, id).await["pending"], false);
}

/// A session whose turn has ended while a restart by `by` waited on it: the
/// scheduler has not looked since.
async fn idle_with_restart(fixture: &Fixture, by: crate::conversations::RestartRequester) -> Uuid {
    let id = new_chat(fixture).await;
    start(fixture, id).await;
    say(fixture, id, "WAIT").await;
    wait_event(fixture, id, "turn", Some("running")).await;
    assert!(
        fixture
            .state
            .store
            .set_native_conversation_id(id, NATIVE)
            .unwrap()
    );
    let queued = crate::conversations::request_restart(&fixture.state, id, by, false)
        .await
        .unwrap();
    assert_eq!(queued["restart"], "queued", "{queued}");
    call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_event(fixture, id, "turn", Some("interrupted")).await;
    wait_idle(fixture, id).await;
    id
}

/// The conversation shows the restart, then `text` as a user
/// message, and the new client was told about the restart in the same turn.
async fn assert_restarted_then_delivered(fixture: &Fixture, id: Uuid, text: &str, owes: bool) {
    let events = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let events = fixture.state.store.conversation(id).unwrap().events;
            let echoed = events.iter().any(|event| {
                event["role"] == "assistant"
                    && event["text"]
                        .as_str()
                        .is_some_and(|reply| reply.starts_with("echo: ") && reply.contains(text))
            });
            if echoed {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the message reached the new client");
    let restarted_at = events
        .iter()
        .position(|event| event["type"] == "restarted")
        .expect("restarted");
    let message_at = events
        .iter()
        .position(|event| event["role"] == "user" && event["text"] == text)
        .expect("the message is stored as sent");
    assert!(restarted_at < message_at, "{events:?}");
    assert_eq!(restarted(fixture, id).len(), 1);
    let echo = events
        .iter()
        .find(|event| {
            event["role"] == "assistant"
                && event["text"]
                    .as_str()
                    .is_some_and(|reply| reply.starts_with("echo: "))
        })
        .unwrap()["text"]
        .as_str()
        .unwrap();
    assert_eq!(
        echo.contains("[Tendly] This session was restarted"),
        owes,
        "{echo}"
    );
    assert!(
        !events.iter().any(|event| {
            event["role"] == "user"
                && event["text"]
                    .as_str()
                    .is_some_and(|text| text.starts_with("[Tendly] This session was restarted"))
        }),
        "no notice of its own competes with the message for the turn"
    );
}

#[tokio::test]
async fn an_agents_restart_reaches_the_session_through_the_message_that_triggered_it() {
    use crate::conversations::RestartRequester::{Agent, Itself, Person};
    for (by, owes) in [(Agent, true), (Itself, true), (Person, false)] {
        // The agent queue, drained before the scheduler restarts.
        let fixture = chat_fixture();
        let id = idle_with_restart(&fixture, by).await;
        let queued = crate::conversations::agent_message(
            &fixture.state,
            id,
            "ECHO_CONTENT queued".into(),
            "queue",
        )
        .await
        .unwrap();
        assert_eq!(queued["delivery"], "queued", "{queued}");
        crate::conversations::drain_agent_queue(&fixture.state).await;
        assert_restarted_then_delivered(&fixture, id, "ECHO_CONTENT queued", owes).await;
        crate::conversations::run_due_restarts(&fixture.state).await;
        assert_eq!(restarted(&fixture, id).len(), 1);

        // A routed message (`routing::dispatch`).
        let fixture = chat_fixture();
        let id = idle_with_restart(&fixture, by).await;
        let sent = crate::conversations::routing::system_message(
            &fixture.state,
            id,
            tendly_domain::Ref::uuid(tendly_domain::RefKind::Session, id),
            "ECHO_CONTENT routed".into(),
            Vec::new(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(sent["delivery"], "delivered", "{sent}");
        assert_restarted_then_delivered(&fixture, id, "ECHO_CONTENT routed", owes).await;

        // A nudge.
        let fixture = chat_fixture();
        let id = idle_with_restart(&fixture, by).await;
        let sent =
            crate::conversations::nudge_running(&fixture.state, id, "ECHO_CONTENT nudge".into())
                .await
                .unwrap();
        assert!(sent);
        assert_restarted_then_delivered(&fixture, id, "ECHO_CONTENT nudge", owes).await;
    }
}

#[tokio::test]
async fn a_slash_command_after_an_agents_restart_reaches_the_client_alone() {
    let fixture = chat_fixture();
    let id = idle_with_restart(&fixture, crate::conversations::RestartRequester::Agent).await;
    let (status, ack) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/message"),
        json!({"id":Uuid::new_v4(),"content":"/compact ECHO_CONTENT"}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{ack}");
    let events = wait_event(&fixture, id, "turn", Some("completed")).await;
    assert_eq!(restarted(&fixture, id).len(), 1);
    // Nothing went ahead of the command, and no turn of its own for a notice.
    assert!(!events.iter().any(|event| {
        event["text"]
            .as_str()
            .is_some_and(|text| text.contains("[Tendly] This session was restarted"))
    }));
}

#[tokio::test]
async fn a_pending_restart_of_a_client_that_has_gone_is_dropped_not_run_on_the_next_start() {
    let fixture = chat_fixture();
    let id = idle_with_restart(&fixture, crate::conversations::RestartRequester::Agent).await;
    let (status, _) = call(
        fixture.app(),
        "POST",
        &format!("/api/sessions/{id}/stop"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(fixture.state.chats.get(id).is_none_or(|r| !r.running()));
    // A message that starts the stopped session finds the restart still queued.
    let sent =
        crate::conversations::agent_message(&fixture.state, id, "ECHO_CONTENT up".into(), "queue")
            .await
            .unwrap();
    let _ = sent;
    crate::conversations::drain_agent_queue(&fixture.state).await;
    wait_event(&fixture, id, "turn", Some("completed")).await;
    assert!(restarted(&fixture, id).is_empty());
    assert_eq!(restart_status(&fixture, id).await["pending"], false);
}
