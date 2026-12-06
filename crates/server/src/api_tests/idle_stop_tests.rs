//! Putting idle helpers to sleep (crate::idle_stop): a worker whose ticket is
//! over and a reviewer with nothing left to review are stopped once idle, and
//! give up their places first when a start would hit the native-chat limit.
//! Everything that still needs them -- a repair round, a queued message, a
//! brain, the person's own session -- keeps them.

use super::agent_roles_tests::agent_call;
use super::conversation_tests::{chat_fixture, new_chat, wait_event};
use super::orchestrator_tests::{token_of, view_of};
use super::verifier_tests::{
    block_review, current_reviewer, pass_review, review_rounds, started, told,
};
use super::*;
use chrono::Utc;

/// Write the scheduling settings with `changes` applied.
async fn set(f: &Fixture, changes: Value) {
    let (_, mut settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    let settings = settings.as_object_mut().unwrap();
    for read_only in [
        "native_chats",
        "slots_in_use",
        "disk_readings",
        "endpoint_load",
    ] {
        settings.remove(read_only);
    }
    for (key, value) in changes.as_object().unwrap() {
        settings.insert(key.clone(), value.clone());
    }
    let (code, body) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        Value::Object(settings.clone()),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
}

/// Wait until nothing more is coming for a worker's conversation. A worker
/// whose turn ended without a report is asked once to report, from a task of
/// its own, and that second turn ends later -- stamping the end of its last
/// turn over whatever age a test gave it. Tendly has done with the worker
/// when it is idle and the last turn it recorded is one that asked for nothing
/// more.
async fn quiet(f: &Fixture, session: Uuid) {
    let is_worker =
        f.state.store.session_role(session).unwrap() == Some(tendly_domain::AgentRole::Worker);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let settled = f.state.chats.get(session).is_none_or(|chat| chat.idle())
                && (!is_worker
                    || f.state
                        .store
                        .last_worker_turn(session)
                        .unwrap()
                        .is_some_and(|turn| !turn.reminded));
            if settled {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the worker's reminder turn ends");
}

/// Make a session look idle since `minutes` ago, once it has stopped taking
/// turns of its own.
async fn idle_for(f: &Fixture, session: Uuid, minutes: i64) {
    quiet(f, session).await;
    f.state
        .chats
        .get(session)
        .expect("a running chat")
        .turn_ended_for_test(Utc::now() - chrono::Duration::minutes(minutes));
}

fn live(f: &Fixture, session: Uuid) -> bool {
    crate::agent::live(&f.state, session)
}

fn stop_reason(f: &Fixture, session: Uuid) -> Option<String> {
    f.state
        .store
        .get_session(session)
        .unwrap()
        .unwrap()
        .stop_reason
}

/// What the brain was told, oldest first.
fn brain_messages(f: &Fixture, brain: Uuid) -> Vec<String> {
    f.state
        .store
        .conversation(brain)
        .unwrap()
        .events
        .iter()
        .filter(|event| event["role"] == "user")
        .filter_map(|event| event["text"].as_str().map(str::to_owned))
        .collect()
}

/// A ticket whose review passed and that the person accepted: its worker and
/// reviewer are both done.
async fn delivered(f: &Fixture) -> (Uuid, String, String, Uuid, Uuid) {
    let (brain, requirement, ticket, worker, _) =
        started(f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let reviewer = current_reviewer(f, &requirement).await;
    wait_event(f, reviewer, "turn", Some("completed")).await;
    let round = review_rounds(f, reviewer)[0];
    let verdict = pass_review(f, reviewer, round, "Looks right").await;
    assert_eq!(verdict["isError"], false, "{verdict}");
    let view = view_of(f, &requirement).await;
    // A passed review is the last condition: the ticket is delivered by it.
    assert_eq!(view["tickets"][0]["stage"], "delivered", "{view}");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !f.state.chats.get(reviewer).is_some_and(|chat| chat.idle()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("reviewer becomes idle");
    (brain, requirement, ticket, worker, reviewer)
}

#[tokio::test]
async fn a_delivered_tickets_idle_worker_and_reviewer_sleep_and_resume() {
    let f = chat_fixture();
    let (brain, requirement, ticket, worker, reviewer) = delivered(&f).await;
    for _ in 0..3 {
        crate::scheduler::pass(&f.state).await;
    }
    let told_before = brain_messages(&f, brain).len();

    // Not yet: idle for less than the default 15 minutes.
    idle_for(&f, worker, 10).await;
    idle_for(&f, reviewer, 10).await;
    crate::idle_stop::sweep(&f.state).await;
    assert!(live(&f, worker) && live(&f, reviewer));
    #[cfg(unix)]
    {
        crate::disk::sweep_for_test(&f.state).await;
        assert!(
            live(&f, reviewer),
            "scratch reclaim preserves the idle timeout"
        );
    }
    let (_, settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    let idle = &settings["native_chats"]["idle_stop"];
    assert_eq!(idle["minutes"], 15, "{settings}");
    assert_eq!(idle["idle"], 2, "{settings}");
    let next = idle["next_secs"].as_u64().unwrap();
    assert!((4 * 60..=5 * 60).contains(&next), "{settings}");

    // Past it: both stopped, each with its reason.
    idle_for(&f, worker, 16).await;
    idle_for(&f, reviewer, 20).await;
    crate::idle_stop::sweep(&f.state).await;
    assert!(!live(&f, worker) && !live(&f, reviewer));
    let worker_record = f.state.store.get_session(worker).unwrap().unwrap();
    assert!(matches!(worker_record.status, SessionStatus::Stopped));
    let reason = worker_record.stop_reason.unwrap();
    assert!(reason.contains("16 min idle"), "{reason}");
    assert!(reason.contains("ticket A was delivered"), "{reason}");
    assert!(
        stop_reason(&f, reviewer)
            .unwrap()
            .contains("its review of A is concluded")
    );
    let view = view_of(&f, &requirement).await;
    assert_eq!(view["tickets"][0]["activity"], "stopped");
    assert!(
        view["tickets"][0]["worker_stop_reason"]
            .as_str()
            .is_some_and(|text| text.contains("delivered")),
        "{view}"
    );
    // The brain is not woken for it.
    for _ in 0..3 {
        crate::scheduler::pass(&f.state).await;
    }
    // The ticket's own reports may still reach it on their window; nothing
    // about the stop does.
    let told = brain_messages(&f, brain);
    for text in &told[told_before..] {
        let text = text.to_lowercase();
        assert!(
            !text.contains("stopped") && !text.contains("exited") && !text.contains("idle"),
            "{text}"
        );
    }

    // Resumed like any stopped session; the note goes with the stop.
    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{worker}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(live(&f, worker));
    assert_eq!(stop_reason(&f, worker), None);
    // A later review round can reuse the original reviewer and its history.
    let ticket = ticket.parse().unwrap();
    let mut record = f.state.store.ticket(ticket).unwrap().unwrap();
    record.stage = tendly_domain::TicketStage::Review;
    record.acceptance[0].met = false;
    record.acceptance[0].status = tendly_domain::AcceptanceStatus::Pending;
    f.state.store.update_ticket(&record).unwrap();
    crate::verifier::recheck_review(&f.state, ticket).await;
    assert_eq!(current_reviewer(&f, &requirement).await, reviewer);
    assert!(live(&f, reviewer));
    assert_eq!(stop_reason(&f, reviewer), None);
    assert_eq!(review_rounds(&f, reviewer).len(), 2);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn the_brain_resumes_a_delivered_worker_it_was_put_to_sleep() {
    let f = chat_fixture();
    let (brain, _, _, worker, _) = delivered(&f).await;
    idle_for(&f, worker, 30).await;
    crate::idle_stop::sweep(&f.state).await;
    assert!(!live(&f, worker));
    let sent = agent_call(
        &f,
        &token_of(&f, brain),
        "tendly_session",
        json!({ "action": "message", "id": worker, "text": "One more thing" }),
    )
    .await;
    assert_eq!(sent["isError"], false, "{sent}");
    told(&f, worker, &["One more thing"]).await;
    assert!(live(&f, worker));
    assert_eq!(stop_reason(&f, worker), None);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_repair_round_keeps_its_worker_and_reviewer() {
    let f = chat_fixture();
    let (_, requirement, _, worker, _) =
        started(&f, json!([{ "label": "Peer review", "kind": "review" }])).await;
    let reviewer = current_reviewer(&f, &requirement).await;
    wait_event(&f, reviewer, "turn", Some("completed")).await;
    let round = review_rounds(&f, reviewer)[0];
    let verdict = block_review(&f, reviewer, round, "fixture blocker").await;
    assert_eq!(verdict["isError"], false, "{verdict}");
    told(&f, worker, &["Fix only these items", "fixture blocker"]).await;
    wait_event(&f, worker, "turn", Some("completed")).await;

    idle_for(&f, worker, 60).await;
    idle_for(&f, reviewer, 60).await;
    crate::idle_stop::sweep(&f.state).await;
    // The worker of a ticket in review is the one repair sends blockers to,
    // and the reviewer is the one meant to recheck them.
    assert!(live(&f, worker), "the worker under repair is kept");
    assert!(live(&f, reviewer), "the reviewer of a repair round is kept");
    // Nor does the sweep that reclaims reviewers' scratch directories stop it.
    #[cfg(unix)]
    {
        crate::disk::sweep_for_test(&f.state).await;
        assert!(live(&f, reviewer), "scratch reclaim waits for the recheck");
    }
    // Nor do they make room for a start.
    set(
        &f,
        json!({ "native_chat_limit": crate::conversations::MIN_CHAT_LIMIT }),
    )
    .await;
    let _operations = f.state.operations.lock().await;
    assert_eq!(crate::idle_stop::make_room_locked(&f.state, 2).await, 0);
    assert!(live(&f, worker) && live(&f, reviewer));
    drop(_operations);
    assert_eq!(current_reviewer(&f, &requirement).await, reviewer);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn brains_own_sessions_and_awaited_helpers_are_kept() {
    let f = chat_fixture();
    let (brain, _, _, worker, reviewer) = delivered(&f).await;
    let own = new_chat(&f).await;
    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{own}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for session in [brain, own, worker, reviewer] {
        idle_for(&f, session, 600).await;
    }
    // A message a supervising agent queued for the worker waits for it.
    let queue = f.state.state_dir.join("agent-message-queue");
    std::fs::create_dir_all(&queue).unwrap();
    std::fs::write(
        queue.join(worker.to_string()),
        json!({ "id": Uuid::new_v4(), "text": "later" }).to_string(),
    )
    .unwrap();
    crate::idle_stop::sweep(&f.state).await;
    assert!(live(&f, brain), "a brain is never put to sleep");
    assert!(live(&f, own), "nor a session of the person's own");
    assert!(live(&f, worker), "a worker with a message waiting is kept");
    assert!(!live(&f, reviewer));
    std::fs::remove_file(queue.join(worker.to_string())).unwrap();

    // Turned off, nothing is stopped however long it idles.
    set(&f, json!({ "idle_stop_minutes": 0 })).await;
    crate::idle_stop::sweep(&f.state).await;
    assert!(live(&f, worker));
    let (_, settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    assert_eq!(settings["idle_stop_minutes"], 0);
    assert_eq!(settings["native_chats"]["idle_stop"]["minutes"], 0);
    // Out of range is refused.
    let (_, mut current) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    for read_only in [
        "native_chats",
        "slots_in_use",
        "disk_readings",
        "endpoint_load",
    ] {
        current.as_object_mut().unwrap().remove(read_only);
    }
    current["idle_stop_minutes"] = json!(crate::idle_stop::MAX_MINUTES + 1);
    let (code, _) = call(f.app(), "PUT", "/api/orchestrator/settings", current).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_cancelled_worker_waits_for_its_turn_approval_check_and_parked_message() {
    use tendly_domain::{Ref, RefEnvelope, RefKind, ReportState, TicketStage};
    use tendly_persistence::{MessageRoute, NewAsk, NewCheck, NewReport};

    let f = chat_fixture();
    let (_, _, ticket, worker, _) = started(&f, json!([])).await;
    let ticket = ticket.parse().unwrap();
    let mut record = f.state.store.ticket(ticket).unwrap().unwrap();
    record.stage = TicketStage::Cancelled;
    f.state.store.update_ticket(&record).unwrap();
    // Keep the same worker binding, but drive its runtime state without
    // racing the fixture client's asynchronous turn-completion events: let
    // the reminder turn end first, since a stopped client takes no more.
    quiet(&f, worker).await;
    f.state.chats.stop(worker).await.unwrap();
    let chat = conversations::ChatRuntime::stoppable_for_test();
    f.state.chats.register_for_test(worker, chat.clone());
    idle_for(&f, worker, 60).await;

    chat.busy_for_test(true);
    crate::idle_stop::sweep(&f.state).await;
    assert!(live(&f, worker), "an active turn keeps the process");
    chat.busy_for_test(false);

    chat.approval_for_test(true);
    crate::idle_stop::sweep(&f.state).await;
    assert!(live(&f, worker), "a pending approval keeps the process");
    chat.approval_for_test(false);

    let report = f
        .state
        .store
        .add_report(
            worker,
            NewReport {
                state: ReportState::Waiting,
                summary: "Watching for a tag",
                detail: None,
                question: Some("Is the tag ready?"),
            },
        )
        .unwrap();
    f.state
        .store
        .add_ask(
            report.id,
            worker,
            &NewAsk {
                options: &[],
                command: None,
                check: Some(NewCheck {
                    run: "git rev-parse --verify refs/tags/fixture",
                    expect: None,
                    every_seconds: 30,
                    until: Utc::now() + chrono::Duration::hours(1),
                }),
            },
        )
        .unwrap();
    crate::idle_stop::sweep(&f.state).await;
    assert!(live(&f, worker), "a watching check keeps the process");
    f.state.store.end_check(report.id, "stopped").unwrap();

    let message = MessageRoute {
        id: Uuid::new_v4(),
        refs: RefEnvelope {
            source_ref: Ref::person(),
            target_ref: Ref::uuid(RefKind::Ticket, ticket),
            caused_by: None,
            supersedes: None,
        },
        requested_session: None,
        allow_delivered_worker: false,
        steer: false,
        text: "Follow up later".into(),
        revision: None,
    };
    f.state
        .store
        .enqueue_message(&message, &json!({"delivery":"parked"}), &[], None)
        .unwrap();
    crate::idle_stop::sweep(&f.state).await;
    assert!(
        live(&f, worker),
        "a parked ticket message keeps the process"
    );
    f.state
        .store
        .finish_message(&message.reference(), "closed", Some("fixture done"), None)
        .unwrap();

    crate::idle_stop::sweep(&f.state).await;
    assert!(!live(&f, worker));
    assert!(stop_reason(&f, worker).unwrap().contains("was cancelled"));
    f.state.chats.shutdown().await;
}

/// Fill the native-chat places up to the limit with conversations nothing
/// may stop: no session behind them.
fn fill(f: &Fixture) -> Vec<Arc<conversations::ChatRuntime>> {
    let load = crate::conversations::chat_load(&f.state);
    (load.running..load.limit)
        .map(|_| {
            let runtime = conversations::ChatRuntime::stoppable_for_test();
            f.state
                .chats
                .register_for_test(Uuid::new_v4(), runtime.clone());
            runtime
        })
        .collect()
}

#[tokio::test]
async fn at_the_limit_the_helper_idle_longest_makes_room() {
    let f = chat_fixture();
    let (_, _, _, worker, reviewer) = delivered(&f).await;
    set(
        &f,
        json!({ "native_chat_limit": crate::conversations::MIN_CHAT_LIMIT }),
    )
    .await;
    // Both past the 15-minute wait; the worker idle longer.
    idle_for(&f, worker, 25).await;
    idle_for(&f, reviewer, 20).await;
    let _held = fill(&f);
    let waiting = new_chat(&f).await;
    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{waiting}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!live(&f, worker), "the one idle longest made room");
    assert!(live(&f, reviewer), "one place was enough");
    assert!(
        stop_reason(&f, worker)
            .unwrap()
            .contains("to make room under the native process limit")
    );
    let load = crate::conversations::chat_load(&f.state);
    assert_eq!(load.running, load.limit);
    assert_eq!(load.refused_secs_ago, None, "nothing was refused");

    // Just gone idle is not idle enough to give way: the start is refused.
    idle_for(&f, reviewer, 1).await;
    let another = new_chat(&f).await;
    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{another}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(live(&f, reviewer));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_running_tickets_worker_idle_for_hours_gives_way_only_at_the_limit() {
    let f = chat_fixture();
    let (_, requirement, ticket, worker, _) = started(&f, json!([])).await;
    // Sent back to work: the ticket runs again and its worker sits idle.
    let id: Uuid = ticket.parse().unwrap();
    let mut record = f.state.store.ticket(id).unwrap().unwrap();
    record.stage = tendly_domain::TicketStage::Running;
    f.state.store.update_ticket(&record).unwrap();
    idle_for(&f, worker, 180).await;
    crate::idle_stop::sweep(&f.state).await;
    assert!(
        live(&f, worker),
        "a running ticket's worker is not stopped on a timer"
    );
    let (_, settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    assert_eq!(
        settings["native_chats"]["idle_stop"]["idle"], 0,
        "{settings}"
    );

    set(
        &f,
        json!({ "native_chat_limit": crate::conversations::MIN_CHAT_LIMIT }),
    )
    .await;
    let _held = fill(&f);
    let waiting = new_chat(&f).await;
    let (status, body) = call(
        f.app(),
        "POST",
        &format!("/api/sessions/{waiting}/start"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!live(&f, worker));
    assert!(
        stop_reason(&f, worker)
            .unwrap()
            .contains("ticket A is still running")
    );
    // Its ticket is not marked held up by a stop Tendly made on purpose.
    crate::stall::sweep(&f.state).await.unwrap();
    let view = view_of(&f, &requirement).await;
    assert!(view["tickets"][0]["stall"].is_null(), "{view}");
    f.state.chats.shutdown().await;
}
