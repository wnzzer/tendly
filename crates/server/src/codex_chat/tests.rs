use super::*;

#[test]
fn codex_reads_flags_inline_or_separate_and_refuses_empty_values() {
    let init = |args: &[&str]| ChatInit {
        effort_default: false,
        full_trust: false,
        provider: "codex".into(),
        program: "codex".into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        cwd: "/fixture".into(),
        resume_id: None,
    };
    let launch = codex_launch(&init(&["-m=gpt-5", "--enable", "x"])).unwrap();
    assert_eq!(launch.thread.get("model"), Some(&json!("gpt-5")));
    assert_eq!(launch.args, ["app-server", "--enable", "x"]);
    for args in [&["-m", ""][..], &["-m="][..], &["--model"][..]] {
        assert_eq!(
            codex_launch(&init(args)).err().as_deref(),
            Some("Missing Codex launch option value."),
            "{args:?}"
        );
    }
    assert_eq!(
        codex_launch(&init(&["=x"])).err().as_deref(),
        Some("Unsupported Codex launch option in structured mode.")
    );
    assert_eq!(
        codex_launch(&init(&["resume", "abc", "--resume=abd"]))
            .err()
            .as_deref(),
        Some("Invalid or conflicting Codex resume ID.")
    );
    // Unlike Claude Code, an empty resume ID from the session is kept as given.
    let mut empty = init(&[]);
    empty.resume_id = Some(String::new());
    assert_eq!(codex_launch(&empty).unwrap().resume.as_deref(), Some(""));
}

#[test]
fn a_reviewer_launch_is_neither_read_only_nor_never_approving() {
    let init = ChatInit {
        effort_default: false,
        full_trust: false,
        provider: "codex".into(),
        program: "codex".into(),
        args: vec![],
        cwd: "/fixture".into(),
        resume_id: None,
    };
    let launch = codex_launch(&init).unwrap();
    assert_eq!(launch.args, ["app-server"]);
    assert!(launch.thread.get("sandbox").is_none());
    assert!(launch.thread.get("approvalPolicy").is_none());
    assert!(!launch.args.iter().any(|a| a.contains("read-only")));
}

#[test]
fn launch_arguments_translate_as_the_bridge_translates_them() {
    let init = |args: &[&str]| ChatInit {
        effort_default: false,
        full_trust: false,
        provider: "codex".into(),
        program: "codex".into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        cwd: "/fixture".into(),
        resume_id: None,
    };
    let launch = codex_launch(&init(&[
        "resume",
        "saved-thread",
        "-c",
        "approval_policy=\"on-request\"",
        "-c",
        "model_reasoning_effort=\"high\"",
        "--model",
        "chosen-model",
        "--no-alt-screen",
    ]))
    .unwrap();
    assert_eq!(
        launch.args,
        [
            "app-server",
            "-c",
            "approval_policy=\"on-request\"",
            "-c",
            "model_reasoning_effort=\"high\""
        ]
    );
    assert_eq!(launch.thread.get("model"), Some(&json!("chosen-model")));
    assert_eq!(launch.resume.as_deref(), Some("saved-thread"));
    assert_eq!(
        codex_launch(&init(&["--full-auto"])).unwrap_err(),
        "Unsupported Codex launch option in structured mode."
    );
    assert_eq!(
        codex_launch(&init(&["-a", "never"])).unwrap().args,
        ["app-server", "-c", "approval_policy=\"never\""]
    );
}

// Paths here are resolved as the platform does, as Node's `path.resolve`
// does for the bridge: these expectations are POSIX ones.
#[cfg(unix)]
#[test]
fn scopes_report_access_and_what_lies_outside_the_workspace() {
    let scope = crate::native_chat::approval_scope(
        "/work",
        Some("write"),
        &[
            json!("/work/a"),
            json!("../etc/passwd"),
            json!("/tmp/x"),
            json!("/tmp/x"),
        ],
        None,
    )
    .unwrap();
    assert_eq!(
        scope,
        json!({"access":"write","outside":["/etc/passwd","/tmp/x"]})
    );
    assert_eq!(
        crate::native_chat::approval_scope("/work", Some("teleport"), &[], None),
        None
    );
}

#[test]
fn models_are_listed_as_codex_describes_them() {
    let models = codex_models(&json!({"data":[{"id":"a","displayName":"A","isDefault":true,"supportedReasoningEfforts":[{"reasoningEffort":"low"},"high"]},{"id":"b"},{"id":"c","hidden":true}]})).unwrap();
    assert_eq!(
        models,
        vec![
            json!({"id":"a","name":"A","isDefault":true,"efforts":["low","high"]}),
            json!({"id":"b","name":"b"})
        ]
    );
}

#[test]
fn replies_are_told_apart_from_requests_and_carry_the_stated_error() {
    assert_eq!(
        json_rpc_reply(&json!({"id": 1, "method": "item/started"})),
        None,
        "a request, not a reply"
    );
    assert_eq!(
        json_rpc_reply(&json!({"result": {}})),
        None,
        "no id to match"
    );
    assert_eq!(
        json_rpc_reply(&json!({"id": 7, "result": {"ok": true}})),
        Some((json!(7), Ok(json!({"ok": true}))))
    );
    assert_eq!(
        json_rpc_reply(&json!({"id": "a"})),
        Some((json!("a"), Ok(Value::Null)))
    );
    assert_eq!(
        json_rpc_reply(&json!({"id": 2, "error": {"code": -1, "message": "denied"}})),
        Some((json!(2), Err(json!("denied"))))
    );
    // An error without a message is passed on whole.
    assert_eq!(
        json_rpc_reply(&json!({"id": 3, "error": {"code": -1}})),
        Some((json!(3), Err(json!({"code": -1}))))
    );
}

#[test]
fn an_item_is_failed_running_or_completed() {
    for (item, status) in [
        (json!({"status": "failed"}), "failed"),
        (json!({"status": "declined"}), "failed"),
        (json!({"status": "cancelled"}), "failed"),
        (json!({"status": "completed", "success": false}), "failed"),
        (json!({"status": "inProgress"}), "running"),
        (json!({"status": "completed"}), "completed"),
        (json!({}), "completed"),
    ] {
        assert_eq!(item_status(&item), status, "{item}");
    }
}

#[test]
fn streamed_command_output_is_forwarded_on_growth_or_a_pause_not_every_delta() {
    use std::time::Duration;
    // Enough new output since the last update, however recent: send it.
    assert!(should_emit_output(OUTPUT_EMIT_BYTES, Duration::ZERO));
    assert!(should_emit_output(
        OUTPUT_EMIT_BYTES + 1,
        Duration::from_millis(1)
    ));
    // A small trickle that just went out waits rather than flooding.
    assert!(!should_emit_output(
        OUTPUT_EMIT_BYTES - 1,
        Duration::from_millis(1)
    ));
    assert!(!should_emit_output(0, Duration::ZERO));
    // But a slow trickle still shows once the interval has passed.
    assert!(should_emit_output(1, OUTPUT_EMIT_INTERVAL));
    assert!(should_emit_output(
        0,
        OUTPUT_EMIT_INTERVAL + Duration::from_millis(1)
    ));
}

#[test]
fn request_keys_keep_one_and_quoted_one_apart() {
    assert_eq!(request_key(&json!(1)), "number:1");
    assert_eq!(request_key(&json!("1")), "string:1");
    assert_ne!(request_key(&json!(1)), request_key(&json!("1")));
    assert_eq!(request_key(&Value::Null), "object:null");
    assert_eq!(request_key(&json!(true)), "boolean:true");
}

#[test]
fn absolute_paths_are_found_anywhere_in_a_request_up_to_a_limit() {
    let mut found = Vec::new();
    paths_in(
        &json!({"cwd": "/work", "changes": [{"path": "C:\\Users\\a.txt"}, {"path": "relative.txt"}], "n": 3}),
        &mut found,
        0,
    );
    assert_eq!(found, [json!("/work"), json!("C:\\Users\\a.txt")]);
    let mut many = Vec::new();
    paths_in(
        &json!((0..40).map(|i| format!("/p{i}")).collect::<Vec<_>>()),
        &mut many,
        0,
    );
    assert_eq!(many.len(), 16, "no more than sixteen are collected");
    let mut deep = Vec::new();
    paths_in(&json!([[[[[[[["/too/deep"]]]]]]]]), &mut deep, 0);
    assert!(deep.is_empty(), "nesting past six levels is not searched");
}

/// A Codex conversation writing into a channel, on thread `main`, in a turn
/// app-server has started as `t1`.
fn in_a_turn() -> (Codex, tokio::sync::mpsc::UnboundedReceiver<Value>) {
    let (events, received) = tokio::sync::mpsc::unbounded_channel();
    let (inputs, _inputs) = tokio::sync::mpsc::unbounded_channel();
    let protocol = Protocol {
        frame: json_rpc_frame,
        reply: json_rpc_reply,
        client_name: "Codex",
        exited: "Codex app-server exited.",
        permission_modes: None,
    };
    let core = Core::new(
        &BTreeMap::new(),
        &[],
        &protocol,
        events,
        inputs,
        std::sync::Arc::new(std::sync::Mutex::new(None)),
    );
    let mut codex = client(core);
    codex.core.native_session_id = Some("main".into());
    codex.core.open_turn("turn".into());
    codex.on_notification(
        json!({"method":"turn/started","params":{"threadId":"main","turn":{"id":"t1"}}}),
    );
    (codex, received)
}

fn breakdown(input: i64, cached: i64, output: i64) -> Value {
    json!({"inputTokens":input,"cachedInputTokens":cached,"outputTokens":output,"totalTokens":input+output})
}

/// One request's report: `last` that request, `total` the thread's sum.
fn spent(codex: &mut Codex, thread: &str, turn: &str, last: Value, total: Value) {
    codex.on_notification(json!({"method":"thread/tokenUsage/updated","params":{
        "threadId":thread,"turnId":turn,
        "tokenUsage":{"last":last,"total":total,"modelContextWindow":258400}}}));
}

fn turn_usage(
    codex: &mut Codex,
    received: &mut tokio::sync::mpsc::UnboundedReceiver<Value>,
) -> Vec<Value> {
    codex.on_notification(json!({"method":"turn/completed","params":{"threadId":"main","turn":{"id":"t1","status":"completed"}}}));
    let mut seen = Vec::new();
    while let Ok(event) = received.try_recv() {
        if event["type"] == "usage" && event.get("turn").is_some() {
            seen.push(event["turn"].clone());
        }
    }
    seen
}

#[test]
fn a_turn_spends_every_request_it_made_not_only_its_last() {
    let (mut codex, mut received) = in_a_turn();
    // A resumed thread: its total already holds an earlier session's 50k.
    spent(
        &mut codex,
        "main",
        "t1",
        breakdown(10_000, 8_000, 100),
        breakdown(60_000, 40_000, 1_100),
    );
    spent(
        &mut codex,
        "main",
        "t1",
        breakdown(12_000, 9_000, 200),
        breakdown(72_000, 49_000, 1_300),
    );
    // The same report again adds nothing.
    spent(
        &mut codex,
        "main",
        "t1",
        breakdown(12_000, 9_000, 200),
        breakdown(72_000, 49_000, 1_300),
    );
    spent(
        &mut codex,
        "main",
        "t1",
        breakdown(15_000, 14_000, 300),
        breakdown(87_000, 63_000, 1_600),
    );
    assert_eq!(
        turn_usage(&mut codex, &mut received),
        vec![json!({"input":37_000,"output":600,"cached":31_000})]
    );
}

#[test]
fn the_next_turn_counts_from_where_the_last_one_ended() {
    let (mut codex, mut received) = in_a_turn();
    spent(
        &mut codex,
        "main",
        "t1",
        breakdown(10_000, 0, 100),
        breakdown(10_000, 0, 100),
    );
    assert_eq!(turn_usage(&mut codex, &mut received).len(), 1);
    // Compaction between turns moves the total, but belongs to no turn.
    spent(
        &mut codex,
        "main",
        "",
        breakdown(5_000, 0, 500),
        breakdown(15_000, 0, 600),
    );
    codex.core.open_turn("again".into());
    codex.on_notification(
        json!({"method":"turn/started","params":{"threadId":"main","turn":{"id":"t1"}}}),
    );
    spent(
        &mut codex,
        "main",
        "t1",
        breakdown(20_000, 15_000, 50),
        breakdown(35_000, 15_000, 650),
    );
    assert_eq!(
        turn_usage(&mut codex, &mut received),
        vec![json!({"input":20_000,"output":50,"cached":15_000})]
    );
}

#[test]
fn a_sub_agents_thread_is_spent_by_the_turn_that_started_it() {
    let (mut codex, mut received) = in_a_turn();
    spent(
        &mut codex,
        "main",
        "t1",
        breakdown(10_000, 0, 100),
        breakdown(10_000, 0, 100),
    );
    spent(
        &mut codex,
        "child",
        "c1",
        breakdown(3_000, 1_000, 40),
        breakdown(3_000, 1_000, 40),
    );
    spent(
        &mut codex,
        "child",
        "c1",
        breakdown(4_000, 3_000, 60),
        breakdown(7_000, 4_000, 100),
    );
    // A report of an earlier turn of the session's own thread is not this one's.
    spent(
        &mut codex,
        "main",
        "t0",
        breakdown(9_000, 0, 9),
        breakdown(19_000, 0, 109),
    );
    assert_eq!(
        turn_usage(&mut codex, &mut received),
        vec![json!({"input":17_000,"output":200,"cached":4_000})]
    );
}

#[test]
fn a_total_that_falls_or_is_missing_leaves_only_the_last_request() {
    let before = breakdown(90_000, 80_000, 900);
    let update = json!({"last":breakdown(5_000, 4_000, 50),"total":breakdown(5_000, 4_000, 50)});
    assert_eq!(
        usage_step(Some(&before), &update),
        Spent {
            input: 5_000,
            output: 50,
            cached: 4_000
        }
    );
    let update = json!({"last":breakdown(6_000, 0, 60)});
    assert_eq!(
        usage_step(Some(&before), &update),
        Spent {
            input: 6_000,
            output: 60,
            cached: 0
        }
    );
    assert_eq!(usage_step(None, &json!({})), Spent::default());
}

#[test]
fn codex_fast_requires_a_verified_protocol_and_the_selected_models_priority_tier() {
    let (mut codex, mut events) = in_a_turn();
    codex.models = codex_models(&json!({"data":[
        {"id":"gpt-6.3-astra","serviceTiers":[{"id":"priority","name":"Fast"}]},
        {"id":"other","serviceTiers":[{"id":"ultra","name":"Ultrafast"}]}
    ]}));
    codex.default_model = Some("gpt-6.3-astra".into());
    codex.core.turns[0].extra.fast = true;
    for (version, supported) in [
        ("unknown", false),
        ("tendly/0.166.0", false),
        ("tendly/0.167.0 (Linux)", true),
    ] {
        codex.per_turn_speed = speed::per_turn_speed(&json!({"userAgent":version}));
        codex.update_speed_support();
        let mut params = Map::new();
        codex.turn_speed(0, &mut params);
        assert_eq!(
            params.get("serviceTierForTurn") == Some(&json!("priority")),
            supported
        );
        assert_eq!(codex.speed.lock().unwrap().sent_fast, Some(supported));
    }
    codex.default_model = Some("other".into());
    codex.update_speed_support();
    let mut params = Map::new();
    codex.turn_speed(0, &mut params);
    assert_eq!(params["serviceTierForTurn"], "default");
    assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
        event["message"]
            .as_str()
            .is_some_and(|message| message.contains("uses Standard"))
    }));
}

/// A client whose list is Codex's own, on an endpoint that lists `no-fast` with
/// tiers but no Fast, and says nothing of any other model.
fn on_an_endpoint() -> (Codex, tokio::sync::mpsc::UnboundedReceiver<Value>) {
    let silent = json!({"data": [{"id": "gpt-6.3-astra"}, {"id": "no-fast", "serviceTiers": []}]});
    on_an_endpoint_listing(Some(silent))
}

fn on_an_endpoint_listing(
    rows: Option<Value>,
) -> (Codex, tokio::sync::mpsc::UnboundedReceiver<Value>) {
    use crate::ticket_models::EndpointFast;
    let (mut codex, events) = in_a_turn();
    codex.per_turn_speed = true;
    codex.models = codex_models(&json!({"data":[
        {"id":"gpt-6.3-astra","serviceTiers":[{"id":"priority","name":"Fast"}]},
        {"id":"gpt-6.3-astra-lite","serviceTiers":[]},
        {"id":"no-fast","serviceTiers":[{"id":"priority","name":"Fast"}]}
    ]}));
    codex
        .speed
        .lock()
        .unwrap()
        .set_endpoint(EndpointFast::fixture(rows));
    codex.core.turns[0].extra.fast = true;
    (codex, events)
}

fn said(events: &mut tokio::sync::mpsc::UnboundedReceiver<Value>) -> String {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|event| event["message"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn codex_fast_on_an_api_endpoint_is_sent_for_the_models_codex_knows() {
    let (mut codex, mut events) = on_an_endpoint();
    // What 0.179 puts in the request, by the model's name.
    for (model, sent, unknown) in [
        ("gpt-6.3-astra", true, false),
        ("gpt-6.3-astra-custom", true, false),
        ("acme/gpt-6.3-astra", true, false),
        ("a/b/gpt-6.3-astra", false, true),
        ("my-private-model", false, true),
        // The longest name it matches decides, and that one has no Fast.
        ("gpt-6.3-astra-lite-2", false, false),
        // The endpoint has listed its tiers, and Fast is not one.
        ("no-fast", false, false),
    ] {
        codex.default_model = Some(model.into());
        codex.update_speed_support();
        let mut params = Map::new();
        codex.turn_speed(0, &mut params);
        let tier = if sent { "priority" } else { "default" };
        assert_eq!(params["serviceTierForTurn"], tier, "{model}");
        let speed = codex.speed.lock().unwrap().clone();
        assert_eq!(speed.supported, Some(sent), "{model}");
        assert_eq!(speed.sent_fast, Some(sent), "{model}");
        assert_eq!(speed.unstated, sent, "{model}");
        assert_eq!(speed.unknown_model, unknown, "{model}");
        let said = said(&mut events);
        assert_eq!(said.contains("uses Standard"), !sent, "{model}: {said}");
        assert_eq!(said.contains("does not know"), unknown, "{model}: {said}");
    }
}

#[test]
fn codex_fast_of_an_account_goes_by_its_own_list_alone() {
    let (mut codex, _events) = on_an_endpoint();
    codex.speed.lock().unwrap().endpoint = None;
    for (model, supported) in [
        ("gpt-6.3-astra", true),
        ("gpt-6.3-astra-custom", false),
        ("my-private-model", false),
    ] {
        codex.default_model = Some(model.into());
        codex.update_speed_support();
        let speed = codex.speed.lock().unwrap().clone();
        assert_eq!(speed.supported, Some(supported), "{model}");
        assert!(!speed.unstated && !speed.unknown_model, "{model}");
    }
}

#[test]
fn codex_fast_follows_the_endpoints_list_as_it_is_now() {
    let row = |tiers: Value| json!({"data": [{"id": "gpt-6.3-astra", "service_tiers": tiers}]});
    let fast = json!([{"id": "priority", "name": "Fast"}]);
    let (mut codex, mut events) = on_an_endpoint_listing(Some(row(fast.clone())));
    codex.default_model = Some("gpt-6.3-astra".into());
    codex.update_speed_support();
    // The list is read again between turns, and nobody opens the control.
    for (tiers, sent) in [
        (fast.clone(), "priority"),
        (json!([]), "default"),
        (json!([{"id": "flex", "name": "Flex"}]), "default"),
        (fast, "priority"),
    ] {
        let endpoint = codex.speed.lock().unwrap().endpoint.clone().unwrap();
        endpoint.list(row(tiers.clone()));
        let mut params = Map::new();
        codex.turn_speed(0, &mut params);
        assert_eq!(params["serviceTierForTurn"], sent, "{tiers}");
        let record = std::iter::from_fn(|| events.try_recv().ok())
            .find_map(|event| event.get("codex_speed").cloned());
        assert_eq!(record.is_some(), sent == "default", "{tiers}");
        if let Some(record) = record {
            assert_eq!(record["reason"], "endpoint_no_fast");
            assert_eq!(record["model"], "gpt-6.3-astra");
        }
    }
}

#[tokio::test]
async fn a_fast_turn_waits_for_a_list_not_read_yet() {
    for answered in [true, false] {
        let (mut codex, mut events) = on_an_endpoint_listing(None);
        let (sender, mut inputs) = tokio::sync::mpsc::unbounded_channel();
        codex.core.inputs = sender;
        codex.default_model = Some("gpt-6.3-astra".into());
        codex.update_speed_support();
        let endpoint = codex.speed.lock().unwrap().endpoint.clone().unwrap();
        codex.ask = Some(std::sync::Arc::new(move || {
            let endpoint = endpoint.clone();
            Box::pin(async move {
                if answered {
                    endpoint.list(json!({"data": [{"id": "gpt-6.3-astra"}]}));
                }
            })
        }));
        assert!(codex.waits_for_endpoint(0) && codex.waits_for_endpoint(0));
        let crate::native_chat::Input::Speed(turn) = inputs.recv().await.unwrap() else {
            panic!("the endpoint was not asked");
        };
        codex.endpoint_answered(turn);
        assert!(!codex.waits_for_endpoint(0), "asked once a turn");
        assert!(inputs.try_recv().is_err());
        let mut params = Map::new();
        codex.turn_speed(0, &mut params);
        let tier = if answered { "priority" } else { "default" };
        assert_eq!(params["serviceTierForTurn"], tier);
        assert_eq!(said(&mut events).contains("could not be read"), !answered);
        assert_eq!(codex.speed.lock().unwrap().unread, !answered);
    }
    // Standard waits for nothing.
    let (mut codex, _events) = on_an_endpoint_listing(None);
    codex.core.turns[0].extra.fast = false;
    codex.update_speed_support();
    assert!(!codex.waits_for_endpoint(0));
}

#[test]
fn a_refused_codex_fast_is_named_and_the_next_standard_turn_leaves_it_out() {
    let (mut codex, mut events) = on_an_endpoint();
    codex.default_model = Some("gpt-6.3-astra".into());
    codex.update_speed_support();
    codex.turn_speed(0, &mut Map::new());
    // As 0.179 reports a gateway's 400.
    codex.on_notification(json!({"method":"turn/completed","params":{"threadId":"main","turn":{
        "id":"t1","status":"failed","error":{"message":"{\"error\":{\"message\":\"Unsupported parameter: service_tier\"}}"}
    }}}));
    let told = said(&mut events);
    assert!(told.contains("The endpoint refused Fast"), "{told}");
    assert!(!told.contains("Unsupported parameter"), "{told}");
    assert!(codex.speed.lock().unwrap().failed);
    // Nothing was sent again by itself.
    assert!(codex.core.active.is_none());

    let turn = codex.core.open_turn("next".into());
    let mut params = Map::new();
    codex.turn_speed(turn, &mut params);
    assert_eq!(params["serviceTierForTurn"], "default");
    let speed = codex.speed.lock().unwrap().clone();
    assert!(!speed.failed && speed.sent_fast == Some(false));
    // Any other failure is not laid on the endpoint.
    codex.speed.lock().unwrap().sent_fast = Some(true);
    codex.failed_speed("stream disconnected");
    assert!(said(&mut events).contains("Fast request failed"));
}

#[test]
fn resumed_usage_is_a_baseline_until_the_new_turn_starts() {
    let (mut codex, mut received) = in_a_turn();
    codex.launch = Some(Launch {
        args: vec![],
        resume: Some("main".into()),
        thread: Map::new(),
    });
    codex.core.turns[0].extra.native_turn = None;
    spent(
        &mut codex,
        "main",
        "old",
        breakdown(100, 0, 4),
        breakdown(100, 0, 4),
    );
    while let Ok(event) = received.try_recv() {
        assert_ne!(event["type"], "usage");
    }
    codex.on_notification(
        json!({"method":"turn/started","params":{"threadId":"main","turn":{"id":"t1"}}}),
    );
    spent(
        &mut codex,
        "main",
        "t1",
        breakdown(200, 0, 8),
        breakdown(300, 0, 12),
    );
    assert_eq!(
        turn_usage(&mut codex, &mut received),
        vec![json!({"input":200,"output":8,"cached":0})]
    );
}
