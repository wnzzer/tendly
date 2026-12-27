//! Between a worker's session being bound to its ticket and its task being
//! sent: nothing goes ahead of the task, and a start that fails there leaves
//! no worker behind (crate::agent_sessions::start_in).

use super::agent_roles_tests::agent_call;
use super::conversation_tests::wait_event;
use super::orchestrator_tests::{
    approved, stall_fixture, ticket, wait_for_message_delivery, wait_for_worker_idle,
};
use super::*;
use crate::agent_sessions::before_task;
use tendly_domain::{Ref, RefKind, SessionStatus, Ticket, TicketStage};

struct Started {
    f: Fixture,
    token: String,
    id: Uuid,
}

impl Started {
    async fn new() -> Self {
        let (f, _, token, _, _) = stall_fixture().await;
        let (_, ids) = approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
        let id = ids["A"].parse().unwrap();
        Self { f, token, id }
    }

    fn ticket(&self) -> Ticket {
        self.f.state.store.ticket(self.id).unwrap().unwrap()
    }

    /// Run the scheduler until the ticket has a session without its task.
    async fn launching(&self) -> (Uuid, Go, tokio::task::JoinHandle<()>) {
        let (there, go) = before_task::hold(&self.f.state);
        let state = self.f.state.clone();
        let pass = tokio::spawn(async move {
            crate::scheduler::pass(&state).await;
        });
        let session = there.await.unwrap();
        assert_eq!(self.ticket().session_id, Some(session));
        (session, go, pass)
    }

    /// The brain's message, as `tendly_session message` sends it.
    async fn brain_says(&self, arguments: Value) -> Value {
        let mut all = json!({ "action": "message" });
        for (key, value) in arguments.as_object().unwrap() {
            all[key] = value.clone();
        }
        tool_text(&agent_call(&self.f, &self.token, "tendly_session", all).await)
    }

    async fn person_says(&self, session: Uuid, how: &str, text: &str) -> Value {
        let (status, receipt) = call(
            self.f.app(),
            "POST",
            &format!("/api/sessions/{session}/conversation/{how}"),
            json!({ "id": Uuid::new_v4(), "content": text }),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{receipt}");
        receipt
    }

    async fn open(&self, session: Uuid) -> StatusCode {
        let uri = format!("/api/sessions/{session}/start");
        call(self.f.app(), "POST", &uri, json!({})).await.0
    }

    fn texts(&self, session: Uuid) -> Vec<String> {
        let events = self.f.state.store.conversation(session).unwrap().events;
        events
            .iter()
            .filter(|event| event["role"] == "user")
            .filter_map(|event| event["text"].as_str().map(str::to_owned))
            // The fixture's worker never reports, and is reminded to.
            .filter(|text| !text.starts_with("Your turn ended without"))
            .collect()
    }

    /// The sessions made for the ticket that have a client.
    fn working(&self) -> Vec<Uuid> {
        let store = &self.f.state.store;
        self.f
            .state
            .chats
            .sessions()
            .into_iter()
            .filter(|(id, chat)| {
                chat.running() && store.historical_ticket_id(*id).unwrap() == Some(self.id)
            })
            .map(|(id, _)| id)
            .collect()
    }

    /// The client is up and in a turn that is not the task's, so the task is
    /// refused: what was seen when a message went ahead of it.
    async fn occupied(&self, session: Uuid) {
        assert_eq!(self.open(session).await, StatusCode::OK);
        let chat = self.f.state.chats.get(session).unwrap();
        chat.busy_for_test(true);
    }

    fn ended_without_task(&self, session: Uuid) {
        assert!(!crate::agent::live(&self.f.state, session));
        assert!(self.texts(session).is_empty());
        let record = self.f.state.store.get_session(session).unwrap().unwrap();
        assert!(matches!(record.status, SessionStatus::Failed));
        let why = record.error.unwrap();
        assert!(why.contains("before it got its task"), "{why}");
        assert!(why.contains("Wait for the active turn"), "{why}");
    }

    async fn close(self) {
        self.f.state.chats.shutdown().await;
    }
}

type Go = std::sync::Arc<tokio::sync::Semaphore>;

fn waits(receipt: &Value) -> Uuid {
    assert_eq!(receipt["delivery"], "queued", "{receipt}");
    assert_eq!(receipt["sent"], false, "{receipt}");
    receipt["message_id"].as_str().unwrap().parse().unwrap()
}

#[tokio::test]
async fn messages_sent_while_a_worker_starts_follow_its_task_in_order() {
    let t = Started::new().await;
    let (worker, go, pass) = t.launching().await;
    // A page that has the session open already started its client.
    assert_eq!(t.open(worker).await, StatusCode::OK);

    let ticket = t.id.to_string();
    let target = Ref::uuid(RefKind::Ticket, t.id);
    let session = Ref::uuid(RefKind::Session, worker);
    let sent = [
        t.brain_says(json!({ "id": ticket, "text": "note 1", "mode": "steer" }))
            .await,
        t.brain_says(json!({ "id": ticket, "text": "note 2" }))
            .await,
        t.brain_says(json!({ "target_ref": target, "text": "note 3", "mode": "steer" }))
            .await,
        t.brain_says(json!({ "target_ref": session, "text": "note 4" }))
            .await,
        t.person_says(worker, "steer", "note 5").await,
        t.person_says(worker, "message", "note 6").await,
    ];
    let messages = sent.each_ref().map(waits);
    crate::conversations::drain_agent_queue(&t.f.state).await;
    assert!(t.texts(worker).is_empty());

    go.add_permits(1);
    pass.await.unwrap();
    for message in messages {
        wait_for_message_delivery(&t.f, message).await;
    }
    let said = t.texts(worker);
    assert!(said[0].starts_with("Ticket A:"), "{said:?}");
    let notes: Vec<_> = said[1..].iter().map(|text| text.trim()).collect();
    assert_eq!(
        notes,
        ["note 1", "note 2", "note 3", "note 4", "note 5", "note 6"]
    );
    assert_eq!(t.ticket().session_id, Some(worker));
    assert_eq!(t.working(), [worker]);
    t.close().await;
}

/// A restart asked for in between ends with a notice of its own, which must not
/// be the first thing the worker hears.
#[tokio::test]
async fn a_restart_asked_for_while_a_worker_starts_waits_for_the_turn_of_its_task() {
    let t = Started::new().await;
    let (worker, go, pass) = t.launching().await;
    assert_eq!(t.open(worker).await, StatusCode::OK);
    let client = t.f.state.chats.get(worker).unwrap();
    let ask = json!({ "action": "restart", "id": t.id.to_string(), "immediate": true });
    let said = tool_text(&agent_call(&t.f, &t.token, "tendly_session", ask).await);
    assert_eq!(said["restart"], "queued", "{said}");
    assert!(said["message"].as_str().unwrap().contains("its task"));
    let uri = format!("/api/sessions/{worker}/restart");
    let (status, said) = call(t.f.app(), "POST", &uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(said["restart"], "queued", "{said}");
    // Neither the queued restart nor anything said goes ahead.
    crate::conversations::run_due_restarts(&t.f.state).await;
    let early = "too early".to_owned();
    let refused = crate::conversations::say_if_running(&t.f.state, worker, early).await;
    assert!(refused.is_err());
    assert!(client.running() && client.idle(), "not restarted yet");
    assert!(t.texts(worker).is_empty());

    go.add_permits(1);
    pass.await.unwrap();
    let events = || t.f.state.store.conversation(worker).unwrap().events;
    tokio::time::timeout(Duration::from_secs(20), async {
        while !events().iter().any(|event| event["type"] == "restarted") {
            crate::conversations::run_due_restarts(&t.f.state).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("restarted after the turn");
    assert!(!client.running());
    // The task first, its turn to the end, and only then the restart. Its
    // notice may go with the next message, so it is not looked for alone.
    let events = events();
    let at = |wanted: &dyn Fn(&Value) -> bool| events.iter().position(wanted).unwrap();
    let said = at(&|event| event["role"] == "user");
    let text = events[said]["text"].as_str().unwrap();
    assert!(text.starts_with("Ticket A:"), "{text}");
    let ended = at(&|event| event["type"] == "turn" && event["status"] == "completed");
    let restarted = at(&|event| event["type"] == "restarted");
    assert!(said < ended && ended < restarted, "{events:?}");
    assert_eq!(t.ticket().session_id, Some(worker));
    t.close().await;
}

/// While its worktree is made it has events and no native session: that is no
/// conversation that cannot be continued.
#[tokio::test]
async fn a_restart_asked_for_while_a_worktree_is_prepared_waits_for_the_task() {
    let (f, _, token, _, _) = stall_fixture().await;
    let ready = f.path.join("setup-may-end");
    let workspace = f.state.store.list_workspaces().unwrap()[0].id;
    let command = format!(
        "until [ -e '{}' ]; do sleep 0.05; done",
        ready.to_string_lossy()
    );
    let (status, saved) = call(
        f.app(),
        "PATCH",
        &format!("/api/workspaces/{workspace}"),
        json!({ "worktree_setup": { "command": command } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    // From a commit that is here: there is no remote to fetch from.
    let mut work = ticket(&f, "A", &[], "conclusion");
    work["isolated"] = json!(true);
    let head = crate::workspace_io::valid_rev(&f.path.join("repo"), "HEAD").await;
    work["base"] = json!(head.map_err(|error| error.message).unwrap());
    let (_, ids) = approved(&f, &token, json!([work])).await;
    let id = ids["A"].parse().unwrap();
    let t = Started { f, token, id };
    crate::scheduler::pass(&t.f.state).await;
    let worker = t.ticket().session_id.unwrap();
    let record = || t.f.state.store.get_session(worker).unwrap().unwrap();
    let events = || t.f.state.store.conversation(worker).unwrap().events;
    let place = record().checkout_path.unwrap();
    assert!(crate::worktree_setup::preparing(&t.f.state, &place));
    assert!(record().provider_session_id.is_none() && !events().is_empty());

    let ask = json!({ "action": "restart", "id": t.id.to_string(), "immediate": true });
    let said = tool_text(&agent_call(&t.f, &t.token, "tendly_session", ask).await);
    assert_eq!(said["restart"], "queued", "{said}");
    let uri = format!("/api/sessions/{worker}/restart");
    let (status, said) = call(t.f.app(), "POST", &uri, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(said["restart"], "queued", "{said}");
    crate::conversations::run_due_restarts(&t.f.state).await;
    assert!(t.texts(worker).is_empty());

    fs::write(&ready, "").unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while !events().iter().any(|event| event["type"] == "restarted") {
            crate::conversations::run_due_restarts(&t.f.state).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("restarted after the turn");
    let events = events();
    let at = |wanted: &dyn Fn(&Value) -> bool| events.iter().position(wanted).unwrap();
    let said = at(&|event| event["role"] == "user");
    let text = events[said]["text"].as_str().unwrap();
    assert!(text.starts_with("Ticket A:"), "{text}");
    let ended = at(&|event| event["type"] == "turn" && event["status"] == "completed");
    let restarted = at(&|event| event["type"] == "restarted");
    assert!(said < ended && ended < restarted, "{events:?}");
    assert!(record().provider_session_id.is_some());
    assert_eq!(t.ticket().session_id, Some(worker));
    t.close().await;
}

/// Nothing recorded of it later makes a worker that never got its task one that
/// can be started, or keeps what was said to it from the next.
#[tokio::test]
async fn a_worker_that_never_got_its_task_stays_ended_when_it_is_stopped_again() {
    let t = Started::new().await;
    let (first, go, pass) = t.launching().await;
    let session = Ref::uuid(RefKind::Session, first);
    let note = waits(
        &t.brain_says(json!({ "target_ref": session, "text": "note 1" }))
            .await,
    );
    t.occupied(first).await;
    go.add_permits(1);
    pass.await.unwrap();
    t.ended_without_task(first);

    let stop = format!("/api/sessions/{first}/stop");
    for _ in 0..2 {
        let (status, said) = call(t.f.app(), "POST", &stop, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        t.ended_without_task(first);
    }
    let store = &t.f.state.store;
    store.set_session_auto_stopped(first, "idle").unwrap();
    store
        .set_session_status(first, SessionStatus::Running)
        .unwrap();
    store.reconcile_after_restart_keeping(&[]).unwrap();
    store
        .set_session_checkout(first, None, Some("main"), None, "main")
        .unwrap();
    store
        .switch_session_configuration_with_effort(first, None, None, None)
        .unwrap();
    t.ended_without_task(first);
    assert_eq!(t.open(first).await, StatusCode::CONFLICT);
    assert!(t.working().is_empty());

    crate::scheduler::retry_now(t.id);
    crate::scheduler::pass(&t.f.state).await;
    let second = t.ticket().session_id.unwrap();
    assert_ne!(second, first);
    wait_for_message_delivery(&t.f, note).await;
    let said = t.texts(second);
    assert!(said[0].starts_with("Ticket A:"), "{said:?}");
    assert_eq!(said[1].trim(), "note 1");
    t.ended_without_task(first);
    t.close().await;
}

#[tokio::test]
async fn a_worker_whose_task_could_not_be_sent_stops_and_its_messages_go_to_the_next() {
    let t = Started::new().await;
    let (first, go, pass) = t.launching().await;
    let ticket = t.id.to_string();
    let session = Ref::uuid(RefKind::Session, first);
    let messages = [
        waits(
            &t.brain_says(json!({ "id": ticket, "text": "note 1", "mode": "steer" }))
                .await,
        ),
        waits(
            &t.brain_says(json!({ "target_ref": session, "text": "note 2" }))
                .await,
        ),
        waits(&t.person_says(first, "message", "note 3").await),
    ];
    t.occupied(first).await;
    go.add_permits(1);
    pass.await.unwrap();

    t.ended_without_task(first);
    assert_eq!(t.ticket().stage, TicketStage::Queued);
    assert_eq!(t.ticket().session_id, None);
    assert!(t.working().is_empty());
    // Neither a page nor a message brings it back.
    assert_eq!(t.open(first).await, StatusCode::CONFLICT);
    let late = t
        .brain_says(json!({ "id": first, "text": "note 4", "mode": "steer" }))
        .await;
    assert_eq!(late["delivery"], "parked", "{late}");
    crate::conversations::drain_agent_queue(&t.f.state).await;
    assert!(t.working().is_empty());

    crate::scheduler::retry_now(t.id);
    crate::scheduler::pass(&t.f.state).await;
    let second = t.ticket().session_id.unwrap();
    assert_ne!(second, first);
    for message in messages {
        wait_for_message_delivery(&t.f, message).await;
    }
    wait_for_message_delivery(&t.f, late["message_id"].as_str().unwrap().parse().unwrap()).await;
    let said = t.texts(second);
    assert!(said[0].starts_with("Ticket A:"), "{said:?}");
    let notes: Vec<_> = said[1..].iter().map(|text| text.trim()).collect();
    assert_eq!(notes, ["note 1", "note 2", "note 3", "note 4"]);
    t.ended_without_task(first);
    assert_eq!(t.working(), [second]);
    t.close().await;
}

#[tokio::test]
async fn a_restarted_worker_gets_its_task_first_and_one_that_did_not_is_not_kept() {
    let t = Started::new().await;
    crate::scheduler::pass(&t.f.state).await;
    let old = t.ticket().session_id.unwrap();
    wait_event(&t.f, old, "turn", Some("completed")).await;
    wait_for_worker_idle(&t.f, old).await;

    let restart = || {
        let (app, uri) = (
            t.f.app(),
            format!("/api/orchestrator/tickets/{}/restart", t.id),
        );
        tokio::spawn(async move { call(app, "POST", &uri, Value::Null).await })
    };
    let (there, go) = before_task::hold(&t.f.state);
    let restarting = restart();
    let failed = there.await.unwrap();
    assert_eq!(t.ticket().session_id, Some(failed));
    let ticket = t.id.to_string();
    let note = t
        .brain_says(json!({ "id": ticket, "text": "note 1", "mode": "steer" }))
        .await;
    let first = waits(&note);
    t.occupied(failed).await;
    go.add_permits(1);
    let (status, refused) = restarting.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    t.ended_without_task(failed);
    assert!(t.working().is_empty());
    // A message does not start it without its task either.
    let note = t
        .brain_says(json!({ "id": ticket, "text": "note 2" }))
        .await;
    assert_eq!(note["delivery"], "parked", "{note}");
    assert!(t.working().is_empty());

    let (status, view) = restart().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{view}");
    let next = t.ticket().session_id.unwrap();
    wait_for_message_delivery(&t.f, first).await;
    wait_for_message_delivery(&t.f, note["message_id"].as_str().unwrap().parse().unwrap()).await;
    let said = t.texts(next);
    assert!(said[0].starts_with("Ticket A:"), "{said:?}");
    assert_eq!(said.len(), 3, "{said:?}");
    assert_eq!(t.working(), [next]);
    t.close().await;
}

#[tokio::test]
async fn a_start_given_up_halfway_leaves_no_worker_without_a_task() {
    let t = Started::new().await;
    let (worker, _go, pass) = t.launching().await;
    assert_eq!(t.open(worker).await, StatusCode::OK);
    pass.abort();
    tokio::time::timeout(Duration::from_secs(20), async {
        while crate::agent_sessions::starting(worker) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the start is wound up");
    assert!(t.working().is_empty());
    assert_eq!(t.open(worker).await, StatusCode::CONFLICT);
    t.close().await;
}

/// A session the caller started, which is no ticket's worker.
#[tokio::test]
async fn a_started_session_takes_nothing_before_its_task() {
    let (f, brain, _, _, _) = stall_fixture().await;
    f.state.agents.allow_spawning(brain);
    let (there, go) = before_task::hold(&f.state);
    let spawning = {
        let (state, endpoint) = (f.state.clone(), f.endpoint("codex"));
        tokio::spawn(async move {
            crate::agent_sessions::spawn(
                &state,
                crate::agent::Caller::Session(brain),
                &json!({ "provider": "codex", "prompt": "the task", "endpoint_id": endpoint }),
            )
            .await
        })
    };
    let child = there.await.unwrap();
    let uri = format!("/api/sessions/{child}/conversation/message");
    let early = json!({ "id": Uuid::new_v4(), "content": "too early" });
    let (status, refused) = call(f.app(), "POST", &uri, early).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], crate::agent_sessions::BEING_STARTED);
    go.add_permits(1);
    assert!(spawning.await.unwrap().is_ok());
    let events = wait_event(&f, child, "turn", Some("completed")).await;
    let said: Vec<_> = events.iter().filter(|e| e["role"] == "user").collect();
    assert_eq!(said.len(), 1);
    assert!(said[0]["text"].as_str().unwrap().contains("the task"));
    f.state.chats.shutdown().await;
}
