//! In-place changes use the same transport and ledger fixtures as handoffs.
use super::*;
use tendly_domain::{AgentRole, Ref, RefKind};

async fn switch(f: &Fixture, brain: Uuid, provider: &str, revision: u64) -> (StatusCode, Value) {
    call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/brains/{brain}/switch"),
        json!({"provider":provider,"endpoint_profile_id":f.endpoint(provider),
               "configuration_revision":revision,"confirmed":true}),
    )
    .await
}

fn briefs(f: &Fixture, brain: Uuid) -> Vec<Value> {
    events_of(f, brain, "message")
        .into_iter()
        .filter(|e| {
            e["role"] == "user"
                && e["text"]
                    .as_str()
                    .unwrap()
                    .starts_with("[Tendly] You continue as the same super agent")
        })
        .collect()
}

#[tokio::test]
async fn round_trip_keeps_the_brain_workers_inbox_and_reply_authors() {
    let (f, brain, requirement, finished, workers) = brain_with_work().await;
    set_brain_window(&f, 0).await;
    let store = &f.state.store;
    let before = store
        .update_session_title(brain, "My team")
        .unwrap()
        .unwrap();
    let old_runtime = f.state.chats.get(brain).unwrap();
    let tickets = view_of(&f, &requirement).await["tickets"].clone();
    say(&f, brain, "ECHO_CONTENT remember MANGO").await;
    wait_idle(&f, brain).await;
    inbox_report(&f, &workers[1], "ready", "Already seen").await;
    crate::scheduler::pass(&f.state).await;
    wait_idle(&f, brain).await;
    let permission = format!("/api/sessions/{brain}/conversation/permission");
    assert_eq!(
        call(f.app(), "POST", &permission, json!({"mode":"danger"}))
            .await
            .0,
        StatusCode::ACCEPTED
    );
    let old_token = token_of(&f, brain);
    for (revision, provider) in [(0, "claude_code"), (1, "codex")] {
        let (status, result) = switch(&f, brain, provider, revision).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["switch"], "done");
        assert!(result["error"].is_null(), "{result}");
        wait_idle(&f, brain).await;
        let current = store.get_session(brain).unwrap().unwrap();
        assert_eq!(current.provider.as_str(), provider);
        assert_eq!(current.endpoint_profile_id, Some(f.endpoint(provider)));
        assert_eq!(current.configuration_revision, revision + 1);
        assert_eq!(current.workspace_id, before.workspace_id);
        assert_eq!(current.checkout_path, before.checkout_path);
        assert_eq!(current.title, "My team");
        assert_eq!(
            current.environment,
            current.endpoint_snapshot.as_ref().unwrap().environment
        );
        assert!(current.resume_source_id.is_none() && current.native_source_id.is_none());
        assert!(!old_runtime.running());
        assert_eq!(
            store.sessions_with_role(AgentRole::Brain, false).unwrap(),
            vec![brain]
        );
        assert_eq!(store.brain_handoff_links(brain).unwrap(), (None, None));
        assert_eq!(
            crate::conversations::start_permission(&f.state, &current, false)
                .await
                .unwrap(),
            None
        );
        assert_eq!(briefs(&f, brain).len(), revision as usize + 1);
        let summary = briefs(&f, brain).pop().unwrap();
        assert!(summary["text"].as_str().unwrap().contains(&requirement));
        assert!(!summary["text"].as_str().unwrap().contains(&finished));
        assert!(events_of(&f, brain, "message").iter().any(|e| {
            e["role"] == "assistant"
                && e["text"]
                    .as_str()
                    .is_some_and(|s| s.contains("MANGO") && s.contains("You continue as"))
        }));
        assert!(store.pending_reports(brain, 10).unwrap().is_empty());
        let after = view_of(&f, &requirement).await;
        for (i, row) in tickets.as_array().unwrap().iter().enumerate() {
            assert_eq!(row["session_id"], after["tickets"][i]["session_id"]);
        }
        say(&f, brain, "continue here").await;
        wait_idle(&f, brain).await;
    }
    assert!(
        agent_call(&f, &old_token, "tendly_ticket", json!({"action":"list"})).await["isError"]
            != false
    );
    let replies = events_of(&f, brain, "message");
    for provider in ["codex", "claude_code"] {
        assert!(
            replies
                .iter()
                .any(|e| e["role"] == "assistant" && e["provider"] == provider)
        );
    }
    assert_eq!(events_of(&f, brain, "configuration").len(), 2);
    inbox_report(&f, &workers[0], "ready", "After round trip").await;
    crate::scheduler::pass(&f.state).await;
    wait_idle(&f, brain).await;
    let reports = inbox_messages(&f, brain);
    assert_eq!(
        reports
            .iter()
            .filter(|s| s.contains("Already seen"))
            .count(),
        1
    );
    assert_eq!(
        reports
            .iter()
            .filter(|s| s.contains("After round trip"))
            .count(),
        1
    );
    f.state.chats.shutdown().await;
}

async fn queued_messages(scheduler_first: bool) {
    let (f, brain, token, _, _) = stall_fixture().await;
    let (requirement, ids) =
        approved(&f, &token, json!([ticket(&f, "A", &[], "conclusion")])).await;
    let mention = Ref::uuid(RefKind::Ticket, ids["A"].parse().unwrap());
    let target = Ref::uuid(RefKind::Requirement, requirement.parse().unwrap());
    let path = format!("/api/sessions/{brain}/conversation/message");
    let first = json!({"id":Uuid::new_v4(),"content":"first","target_ref":target,"mentions":[mention],"configuration_revision":0});
    let second = json!({"id":Uuid::new_v4(),"content":"second","target_ref":target,"configuration_revision":0});
    say(&f, brain, "WAIT").await;
    wait_event(&f, brain, "turn", Some("running")).await;
    assert_eq!(
        call(f.app(), "POST", &path, first.clone()).await.1["delivery"],
        "queued"
    );
    let (_, plan) = switch(&f, brain, "claude_code", 0).await;
    assert_eq!(plan["switch"], "queued", "{plan}");
    assert_eq!(
        switch(&f, brain, "claude_code", 0).await.0,
        StatusCode::CONFLICT
    );
    if scheduler_first {
        assert_eq!(
            call(f.app(), "POST", &path, second.clone()).await.1["delivery"],
            "queued"
        );
    }
    call(
        f.app(),
        "POST",
        &format!("/api/sessions/{brain}/conversation/interrupt"),
        json!({}),
    )
    .await;
    wait_idle(&f, brain).await;
    if !scheduler_first {
        let (status, ack) = call(f.app(), "POST", &path, second.clone()).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{ack}");
        assert_eq!(briefs(&f, brain).len(), 1);
    }
    crate::conversations::run_due_restarts(&f.state).await;
    assert_eq!(briefs(&f, brain).len(), 1);
    let duplicate = call(f.app(), "POST", &path, first.clone()).await.1;
    assert_eq!(duplicate["duplicate"], true, "{duplicate}");
    let stale = json!({"id":Uuid::new_v4(),"content":"stale","configuration_revision":0});
    assert_eq!(
        call(f.app(), "POST", &path, stale).await.0,
        StatusCode::CONFLICT
    );
    wait_idle(&f, brain).await;
    let third = json!({"id":Uuid::new_v4(),"content":"third","configuration_revision":1});
    assert_eq!(
        call(f.app(), "POST", &path, third.clone()).await.1["delivery"],
        "queued"
    );
    for _ in 0..4 {
        wait_idle(&f, brain).await;
        crate::conversations::drain_agent_queue(&f.state).await;
    }
    let user: Vec<_> = events_of(&f, brain, "message")
        .into_iter()
        .filter(|e| e["role"] == "user")
        .collect();
    assert_eq!(user.len(), 5, "{user:?}");
    assert_eq!(user[2]["id"], first["id"]);
    assert_eq!(user[2]["refs"]["target_ref"], json!(target));
    assert_eq!(user[2]["mentions"][0]["ref"], json!(mention));
    assert_eq!(user[3]["id"], second["id"]);
    assert_eq!(user[4]["id"], third["id"]);
    assert!(f.state.store.pending_messages(None, 10).unwrap().is_empty());
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn scheduler_first_preserves_accepted_messages() {
    queued_messages(true).await;
}
#[tokio::test]
async fn message_first_preserves_accepted_messages() {
    queued_messages(false).await;
}

#[tokio::test]
async fn cancel_approval_and_invalidated_endpoint_leave_the_client_alone() {
    let (f, brain, _, _, _) = stall_fixture().await;
    let runtime = f.state.chats.get(brain).unwrap();
    runtime.approval_for_test(true);
    assert_eq!(
        switch(&f, brain, "claude_code", 0).await.0,
        StatusCode::CONFLICT
    );
    runtime.approval_for_test(false);
    runtime.busy_for_test(true);
    assert_eq!(
        switch(&f, brain, "claude_code", 0).await.1["switch"],
        "queued"
    );
    let path = format!("/api/orchestrator/brains/{brain}/switch");
    assert_eq!(
        call(f.app(), "DELETE", &path, Value::Null).await.1["cancelled"],
        true
    );
    assert!(handoff_status(&f, brain).await["switch_pending"].is_null());
    assert_eq!(
        switch(&f, brain, "claude_code", 0).await.1["switch"],
        "queued"
    );
    assert_eq!(hand_off(&f, brain).await.0, StatusCode::CONFLICT);
    runtime.approval_for_test(true);
    runtime.busy_for_test(false);
    crate::conversations::run_due_restarts(&f.state).await;
    assert!(handoff_status(&f, brain).await["switch_pending"].is_object());
    f.state
        .store
        .delete_endpoint_profile(f.endpoint("claude_code"))
        .unwrap();
    runtime.approval_for_test(false);
    crate::conversations::run_due_restarts(&f.state).await;
    assert!(runtime.idle() && runtime.running());
    assert!(handoff_status(&f, brain).await["switch_pending"].is_null());
    assert!(events_of(&f, brain, "configuration").is_empty());
    assert!(!events_of(&f, brain, "error").is_empty());
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn concurrent_requests_only_commit_one_boundary() {
    let (f, brain, _, _, _) = stall_fixture().await;
    let (a, b) = tokio::join!(
        switch(&f, brain, "claude_code", 0),
        switch(&f, brain, "gemini", 0)
    );
    assert!(
        matches!(
            (a.0, b.0),
            (StatusCode::OK, StatusCode::CONFLICT) | (StatusCode::CONFLICT, StatusCode::OK)
        ),
        "{a:?} {b:?}"
    );
    assert_eq!(briefs(&f, brain).len(), 1);
    assert_eq!(events_of(&f, brain, "configuration").len(), 1);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn failed_launch_stays_on_the_target_without_replaying_and_can_switch_back() {
    let (mut f, brain, _, _, _) = stall_fixture().await;
    let original = f.state.chat_fixture.replace(f.path.join("missing.mjs"));
    let (status, result) = switch(&f, brain, "claude_code", 0).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["session"]["provider"], "claude_code");
    assert_eq!(result["session"]["status"], "failed");
    assert!(result["error"].is_string());
    crate::conversations::run_due_restarts(&f.state).await;
    assert_eq!(
        switch(&f, brain, "claude_code", 0).await.0,
        StatusCode::CONFLICT
    );
    assert!(briefs(&f, brain).is_empty());
    f.state.chat_fixture = original;
    let (_, result) = switch(&f, brain, "codex", 1).await;
    assert!(result["error"].is_null(), "{result}");
    assert_eq!(briefs(&f, brain).len(), 1);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn same_client_switch_uses_the_new_endpoint_and_refuses_a_blocked_launch() {
    let (f, brain, _, _, spare) = stall_fixture().await;
    let path = format!("/api/orchestrator/brains/{brain}/switch");
    let plan = json!({"provider":"codex","endpoint_profile_id":spare["id"],"configuration_revision":0,"confirmed":true});
    let mut blocked = f
        .state
        .store
        .get_endpoint_profile(f.endpoint("claude_code"))
        .unwrap()
        .unwrap();
    blocked.permission_mode = "blocked".into();
    f.state.store.update_endpoint_profile(&blocked).unwrap();
    assert_eq!(
        switch(&f, brain, "claude_code", 0).await.0,
        StatusCode::BAD_REQUEST
    );
    let mut wrong = plan.clone();
    wrong["confirmed"] = json!(false);
    assert_eq!(
        call(f.app(), "POST", &path, wrong).await.0,
        StatusCode::BAD_REQUEST
    );
    assert!(f.state.chats.get(brain).unwrap().running());
    let (status, result) = call(f.app(), "POST", &path, plan).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let session = &result["session"];
    assert_eq!(session["id"], json!(brain));
    assert_eq!(session["endpoint_profile_id"], spare["id"]);
    assert_eq!(session["environment"]["FIXTURE_AUTH"]["value"], "spare");
    assert!(session["environment"]["OLD_ACCOUNT_VALUE"].is_null());
    assert_eq!(briefs(&f, brain).len(), 1);
    f.state.chats.shutdown().await;
}
