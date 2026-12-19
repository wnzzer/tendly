//! Handing a super agent off to another client (conversations/handoff.rs):
//! the open work, the inbox and the recent conversation move to a new brain;
//! the old one stops, marked handed off.
use super::agent_roles_tests::agent_call;
use super::conversation_tests::wait_event;
use super::orchestrator_tests::{
    approved, inbox_messages, inbox_report, set_brain_window, stall_fixture, ticket, token_of,
    view_of,
};
use super::*;
use tendly_domain::RequirementStatus;

async fn say(f: &Fixture, id: Uuid, content: &str) {
    let (status, ack) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{id}/conversation/message"),
        json!({"id":Uuid::new_v4(),"content":content}),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{ack}");
}

async fn hand_off(f: &Fixture, brain: Uuid) -> (StatusCode, Value) {
    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/brains/{brain}/handoff"),
        json!({ "provider": "claude_code", "endpoint_profile_id": f.endpoint("claude_code") }),
    )
    .await
}

async fn handoff_status(f: &Fixture, brain: Uuid) -> Value {
    let (status, view) = call(
        f.app(),
        "GET",
        &format!("/api/orchestrator/brains/{brain}/handoff"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    view
}

async fn wait_idle(f: &Fixture, id: Uuid) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !f.state.chats.get(id).is_some_and(|r| r.idle()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("client idle deadline");
}

fn requirement_ids(f: &Fixture, brain: Uuid) -> Vec<String> {
    f.state
        .store
        .requirements_of(brain)
        .unwrap()
        .into_iter()
        .map(|r| r.id.to_string())
        .collect()
}

fn events_of(f: &Fixture, id: Uuid, kind: &str) -> Vec<Value> {
    f.state
        .store
        .conversation(id)
        .unwrap()
        .events
        .into_iter()
        .filter(|event| event["type"] == kind)
        .collect()
}

/// A brain with one approved requirement of two running tickets and a
/// cancelled one; the worker tokens of the running tickets.
async fn brain_with_work() -> (Fixture, Uuid, String, String, Vec<String>) {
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
    let (finished, _) = approved(&f, &token, json!([ticket(&f, "C", &[], "conclusion")])).await;
    let mut done = f
        .state
        .store
        .requirement(finished.parse().unwrap())
        .unwrap()
        .unwrap();
    done.status = RequirementStatus::Cancelled;
    f.state.store.update_requirement(&done).unwrap();
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let mut workers = Vec::new();
    for ticket in view["tickets"].as_array().unwrap() {
        let worker = ticket["session_id"].as_str().unwrap().parse().unwrap();
        wait_event(&f, worker, "turn", Some("completed")).await;
        workers.push(token_of(&f, worker));
    }
    (f, brain, requirement, finished, workers)
}

#[tokio::test]
async fn a_handoff_moves_open_work_and_the_inbox_to_a_new_brain_with_the_context() {
    let (f, brain, requirement, finished, workers) = brain_with_work().await;
    set_brain_window(&f, 0).await;
    say(&f, brain, "ECHO_CONTENT remember the PINEAPPLE decision").await;
    wait_event(&f, brain, "turn", Some("completed")).await;
    // Delivered to the old brain before the handoff: not told again.
    inbox_report(&f, &workers[1], "ready", "Told the old brain").await;
    crate::scheduler::pass(&f.state).await;
    assert_eq!(inbox_messages(&f, brain).len(), 1);
    wait_idle(&f, brain).await;

    let (status, done) = hand_off(&f, brain).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(done["handoff"], "done");
    assert_eq!(done["session"]["provider"], "claude_code");
    let successor: Uuid = done["session"]["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        f.state.store.session_role(successor).unwrap(),
        Some(tendly_domain::AgentRole::Brain)
    );

    // The open requirement moved; the finished one stays as history.
    assert_eq!(requirement_ids(&f, successor), vec![requirement.clone()]);
    assert_eq!(requirement_ids(&f, brain), vec![finished]);
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["requirement"]["brain_session_id"], json!(successor));

    // The old brain stopped, marked handed off, and links to the new one.
    let old = f.state.store.get_session(brain).unwrap().unwrap();
    assert!(matches!(old.status, SessionStatus::Stopped));
    assert!(old.archived_at.is_none(), "kept, not removed");
    let marked = events_of(&f, brain, "handed_off");
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0]["to"], json!(successor));
    assert_eq!(
        handoff_status(&f, brain).await["handed_off_to"],
        json!(successor)
    );
    assert_eq!(
        handoff_status(&f, successor).await["taken_over_from"],
        json!(brain)
    );

    // The new brain started with the open work, and the recent conversation
    // went ahead of it (the fixture echoes what its client was sent).
    wait_event(&f, successor, "turn", Some("completed")).await;
    let first = events_of(&f, successor, "message")
        .into_iter()
        .rev()
        .find(|e| e["role"] == "user")
        .unwrap();
    let brief = first["text"].as_str().unwrap();
    assert!(
        brief.contains("You take over as the super agent"),
        "{brief}"
    );
    assert!(brief.contains(&requirement), "{brief}");
    assert!(
        brief.contains("A [running]") && brief.contains("B [delivered]"),
        "{brief}"
    );
    let echoed = events_of(&f, successor, "message")
        .into_iter()
        .rev()
        .filter_map(|e| e["text"].as_str().map(str::to_owned))
        // The last one is the new client's; the copied conversation holds
        // the old client's echo too.
        .find(|text| text.starts_with("echo: "))
        .expect("the client was sent the carried conversation");
    assert!(echoed.contains("PINEAPPLE"), "{echoed}");
    assert!(echoed.contains("You take over"), "{echoed}");

    // The cursor came along: what the old brain was told waits for no one.
    assert!(
        f.state
            .store
            .pending_reports(successor, 10)
            .unwrap()
            .is_empty()
    );

    // From now on a worker's report reaches the new brain, and only it.
    inbox_report(&f, &workers[0], "ready", "Ready after the handoff").await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !inbox_messages(&f, successor)
            .iter()
            .any(|m| m.contains("Ready after the handoff"))
        {
            crate::scheduler::pass(&f.state).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the new brain is told");
    // Once: in the conversation copied over, not delivered again.
    let told = inbox_messages(&f, successor).join("\n");
    assert_eq!(told.matches("Told the old brain").count(), 1, "{told}");
    assert_eq!(
        inbox_messages(&f, brain).len(),
        1,
        "the old brain hears nothing more"
    );

    // Once is enough.
    let (status, again) = hand_off(&f, brain).await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
}

#[tokio::test]
async fn a_busy_brain_is_handed_off_when_its_turn_ends() {
    let (f, brain, requirement, _, _) = brain_with_work().await;
    say(&f, brain, "WAIT").await;
    wait_event(&f, brain, "turn", Some("running")).await;

    let (status, queued) = hand_off(&f, brain).await;
    assert_eq!(status, StatusCode::OK, "{queued}");
    assert_eq!(queued["handoff"], "queued");
    assert_eq!(
        handoff_status(&f, brain).await["pending"]["provider"],
        "claude_code"
    );
    let (_, restart) = call(
        f.app(),
        "GET",
        &format!("/api/sessions/{brain}/restart"),
        Value::Null,
    )
    .await;
    assert!(restart["handoff_pending"].is_object(), "{restart}");
    assert_eq!(restart["pending"], false, "{restart}");

    // Still working: nothing moves.
    crate::conversations::run_due_restarts(&f.state).await;
    assert!(events_of(&f, brain, "handed_off").is_empty());
    assert_eq!(requirement_ids(&f, brain).len(), 2);

    call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_event(&f, brain, "turn", Some("interrupted")).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !f.state.chats.get(brain).is_some_and(|r| r.idle()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    crate::conversations::run_due_restarts(&f.state).await;
    let marked = events_of(&f, brain, "handed_off");
    assert_eq!(marked.len(), 1);
    let successor: Uuid = marked[0]["to"].as_str().unwrap().parse().unwrap();
    assert_eq!(requirement_ids(&f, successor), vec![requirement]);
    assert!(handoff_status(&f, brain).await["pending"].is_null());
    assert!(!f.state.chats.get(brain).is_some_and(|r| r.running()));
}

#[tokio::test]
async fn a_message_waiting_behind_a_handoff_reaches_the_new_brain() {
    let (f, brain, _, _, _) = brain_with_work().await;
    say(&f, brain, "WAIT").await;
    wait_event(&f, brain, "turn", Some("running")).await;
    let (_, queued) = hand_off(&f, brain).await;
    assert_eq!(queued["handoff"], "queued");
    call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_event(&f, brain, "turn", Some("interrupted")).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !f.state.chats.get(brain).is_some_and(|r| r.idle()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // The person's message goes through send_locked, which finds the
    // handoff due before the scheduler does.
    let (status, ack) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/conversation/message"),
        json!({"id":Uuid::new_v4(),"content":"LATE-WORD"}),
    )
    .await;
    assert!(status.is_success(), "{ack}");
    let marked = events_of(&f, brain, "handed_off");
    assert_eq!(marked.len(), 1);
    let successor: Uuid = marked[0]["to"].as_str().unwrap().parse().unwrap();
    let old_words: Vec<_> = events_of(&f, brain, "message")
        .into_iter()
        .filter(|e| e["text"] == "LATE-WORD")
        .collect();
    assert!(old_words.is_empty(), "the old client never got it");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !events_of(&f, successor, "message")
            .iter()
            .any(|e| e["role"] == "user" && e["text"] == "LATE-WORD")
        {
            crate::conversations::drain_agent_queue(&f.state).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the new brain gets the message");
}

#[tokio::test]
async fn a_handoff_is_refused_to_the_same_client_a_non_brain_and_an_unusable_endpoint() {
    let (f, brain, _, _, workers) = brain_with_work().await;
    let (status, same) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/brains/{brain}/handoff"),
        json!({ "provider": "codex", "endpoint_profile_id": f.endpoint("codex") }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{same}");
    let (status, wrong) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/brains/{brain}/handoff"),
        json!({ "provider": "claude_code", "endpoint_profile_id": f.endpoint("codex") }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
    assert_eq!(requirement_ids(&f, brain).len(), 2, "nothing moved");

    // A worker cannot hand itself off.
    let refused = agent_call(
        &f,
        &workers[0],
        "tendly_session",
        json!({ "action": "handoff", "provider": "claude_code", "endpoint_id": f.endpoint("claude_code") }),
    )
    .await;
    assert_eq!(refused["isError"], true, "{refused}");
}

#[tokio::test]
async fn the_brain_asks_to_hand_itself_off_and_the_person_confirms() {
    let (f, brain, requirement, _, _) = brain_with_work().await;
    let token = token_of(&f, brain);
    let mut events = f.state.activity.subscribe();

    // Declined: nothing happens.
    let ask = {
        let (app, token, endpoint) = (f.app(), token.clone(), f.endpoint("claude_code"));
        tokio::spawn(async move {
            agent_request(app, "POST", "/api/agent/call", Some(&token), Some("agent"),
                json!({"name":"tendly_session","arguments":{"action":"handoff","provider":"claude_code","endpoint_id":endpoint}})).await.1
        })
    };
    let request = next_event(&mut events, "request").await;
    assert!(
        request["title"]
            .as_str()
            .unwrap()
            .contains("Hand this super agent off"),
        "{request}"
    );
    call(
        f.app(),
        "POST",
        &format!(
            "/api/agent-activity/requests/{}",
            request["id"].as_str().unwrap()
        ),
        json!({"approve":false}),
    )
    .await;
    let declined = ask.await.unwrap();
    assert_eq!(declined["isError"], true, "{declined}");
    assert!(handoff_status(&f, brain).await["pending"].is_null());

    // Confirmed: it waits for the brain's turn (its own call is in it).
    say(&f, brain, "WAIT").await;
    wait_event(&f, brain, "turn", Some("running")).await;
    let ask = {
        let (app, token, endpoint) = (f.app(), token.clone(), f.endpoint("claude_code"));
        tokio::spawn(async move {
            agent_request(app, "POST", "/api/agent/call", Some(&token), Some("agent"),
                json!({"name":"tendly_session","arguments":{"action":"handoff","provider":"claude_code","endpoint_id":endpoint}})).await.1
        })
    };
    let request = next_event(&mut events, "request").await;
    call(
        f.app(),
        "POST",
        &format!(
            "/api/agent-activity/requests/{}",
            request["id"].as_str().unwrap()
        ),
        json!({"approve":true}),
    )
    .await;
    let queued = tool_text(&ask.await.unwrap());
    assert_eq!(queued["handoff"], "queued", "{queued}");
    assert_eq!(
        requirement_ids(&f, brain).len(),
        2,
        "not before the turn ends"
    );

    call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_event(&f, brain, "turn", Some("interrupted")).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while events_of(&f, brain, "handed_off").is_empty() {
            crate::conversations::run_due_restarts(&f.state).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("handed off after the turn");
    let successor: Uuid = events_of(&f, brain, "handed_off")[0]["to"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(requirement_ids(&f, successor), vec![requirement]);
}

#[tokio::test]
async fn brain_names_survive_prompts_and_copied_history() {
    let f = super::conversation_tests::chat_fixture();
    let (status, created) = call(
        f.app(),
        "POST",
        "/api/orchestrator/brains",
        json!({"provider":"codex","endpoint_profile_id":f.endpoint("codex")}),
    )
    .await;
    assert!(status.is_success(), "{created}");
    let brain: Uuid = serde_json::from_value(created["id"].clone()).unwrap();
    let name = || f.state.store.get_session(brain).unwrap().unwrap().title;
    assert_eq!(name(), "Super agent");
    say(
        &f,
        brain,
        "A long opening request which should never become a coordinator's name",
    )
    .await;
    wait_idle(&f, brain).await;
    assert_eq!(name(), "Super agent");
    f.state
        .store
        .update_session_title(brain, "My team")
        .unwrap();
    say(&f, brain, "Another request").await;
    wait_idle(&f, brain).await;
    assert_eq!(name(), "My team");
    let (status, result) = hand_off(&f, brain).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["session"]["title"], "My team");
    assert_eq!(name(), "My team");
    f.state.chats.shutdown().await;
}

mod in_place;
