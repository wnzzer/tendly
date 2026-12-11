use super::*;
use std::io::Write;

fn write(path: &Path, lines: &[Value]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for line in lines {
        writeln!(file, "{line}").unwrap();
    }
}

#[test]
fn transcripts_of_both_clients_are_counted_once_each() {
    let home = std::env::temp_dir().join(format!("tendly-usage-{}", uuid::Uuid::new_v4()));
    let claude = home.join("projects/-repo/c1.jsonl");
    let reply = serde_json::json!({"type":"assistant","timestamp":"2026-10-01T10:00:00Z","sessionId":"c1","cwd":"/repo","requestId":"r1",
        "message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":10,"cache_read_input_tokens":1000,"output_tokens":100,
        "cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":200},"output_tokens_details":{"thinking_tokens":40}}}});
    // The same reply logged twice is one call.
    write(&claude, &[reply.clone(), reply]);
    let codex = home.join("sessions/2026/10/01/rollout.jsonl");
    let count = |total: u64, input: u64| {
        serde_json::json!({"timestamp":"2026-10-01T11:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{
        "total_token_usage":{"total_tokens":total},"last_token_usage":{"input_tokens":input,"cached_input_tokens":60,"output_tokens":5,"reasoning_output_tokens":2}}}})
    };
    write(
        &codex,
        &[
            serde_json::json!({"timestamp":"2026-10-01T11:00:00Z","type":"session_meta","payload":{"id":"x1","cwd":"/repo"}}),
            serde_json::json!({"timestamp":"2026-10-01T11:00:00Z","type":"turn_context","payload":{"model":"house-model-x","cwd":"/repo"}}),
            count(105, 100),
            // A repeated running total is a rate-limit update, not a call.
            count(105, 100),
        ],
    );
    let homes = vec![(home.clone(), None)];
    let calls = collect(&homes, ..);
    assert_eq!(calls.len(), 2);
    let from = DateTime::parse_from_rfc3339("2026-10-01T00:00:00Z")
        .unwrap()
        .timestamp();
    let mut links = HashMap::new();
    links.insert(
        "c1".to_string(),
        SessionLink {
            id: "s1".into(),
            title: "Fixture".into(),
        },
    );
    let result = report(
        &calls,
        from,
        from + 86_400,
        480,
        &links,
        &Prices::default(),
        &Filter::default(),
    );
    assert_eq!(result.totals.calls, 2);
    assert_eq!(result.totals.tokens.cache_read, 1060);
    assert_eq!(
        result.totals.tokens.input,
        10 + 40,
        "Codex's cached input is split out of its input"
    );
    assert_eq!(result.totals.tokens.cache_write_1h, 200);
    // Opus 5.5: 10 x $4 + 200 x $8 + 1000 x $0.20 + 100 x $20, per million.
    assert!((result.totals.cost - (40.0 + 1600.0 + 200.0 + 2000.0) / 1e6).abs() < 1e-12);
    assert_eq!(
        result.totals.unpriced,
        40 + 60 + 5,
        "a model without a published price has no cost"
    );
    let linked = result
        .conversations
        .iter()
        .find(|row| row.conversation == "c1")
        .unwrap();
    assert_eq!(linked.session_id.as_deref(), Some("s1"));
    assert_eq!(
        result.days.len(),
        2,
        "both local days the range touches have a row"
    );

    // An appended line is all a second read costs, and it is counted.
    write(&codex, &[count(300, 150)]);
    assert_eq!(collect(&homes, ..).len(), 3);
    std::fs::remove_dir_all(home).ok();
}

#[test]
fn ranged_collection_keeps_the_comparison_window_and_dedupes_before_filtering() {
    let home = std::env::temp_dir().join(format!("tendly-usage-{}", uuid::Uuid::new_v4()));
    let from = DateTime::parse_from_rfc3339("2026-10-01T00:00:00Z")
        .unwrap()
        .timestamp();
    let to = from + 600;
    let before = previous_start(from, to);
    let reply = |id: &str, at| {
        serde_json::json!({
            "type": "assistant", "timestamp": DateTime::from_timestamp(at, 0).unwrap().to_rfc3339(),
            "sessionId": "c1", "cwd": "/repo", "requestId": id,
            "message": {"id": id, "model": "claude-opus-5-5", "usage": {"input_tokens": 15}}
        })
    };
    // Two homes guarantee source order, regardless of filesystem directory order.
    let first = home.join("first");
    let second = home.join("second");
    write(
        &first.join("projects/repo/c1.jsonl"),
        &[reply("copy", before - 1)],
    );
    let path = second.join("projects/repo/c1.jsonl");
    write(
        &path,
        &[
            reply("copy", from),
            reply("current", from),
            reply("end", to),
            reply("comparison", before),
        ],
    );
    let homes = [(first.clone(), None), (second, None)];
    warm_transcripts(&homes);
    let calls = collect_report(&homes, before..to);
    assert_eq!(
        calls.iter().map(|call| call.at).collect::<Vec<_>>(),
        [from, before]
    );
    let result = report(
        &calls,
        from,
        to,
        0,
        &HashMap::new(),
        &Prices::default(),
        &Filter::default(),
    );
    assert_eq!(result.totals.calls, 1);
    assert_eq!(result.previous.calls, 1);

    // Clients can append an event with an earlier timestamp after a report.
    write(&path, &[reply("late", from - 1)]);
    assert_eq!(collect_report(&homes, before..to).len(), 3);
    // When the source with the original goes away, its copy becomes visible.
    std::fs::remove_file(first.join("projects/repo/c1.jsonl")).unwrap();
    assert_eq!(collect_report(&homes, before..to).len(), 4);
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn messages_activity_and_filters() {
    let home = std::env::temp_dir().join(format!("tendly-usage-{}", uuid::Uuid::new_v4()));
    let claude = home.join("projects/-repo/c2.jsonl");
    let user = |uuid: &str, at: &str, content: Value| serde_json::json!({"type":"user","uuid":uuid,"timestamp":at,"sessionId":"c2","cwd":"/repo/app","message":{"role":"user","content":content}});
    let reply = |id: &str, at: &str| {
        serde_json::json!({"type":"assistant","timestamp":at,"sessionId":"c2","cwd":"/repo/app","requestId":id,
        "message":{"id":id,"model":"claude-sonnet-5-5","usage":{"input_tokens":100,"output_tokens":10}}})
    };
    write(
        &claude,
        &[
            user(
                "u1",
                "2026-10-01T10:00:00Z",
                Value::String("Build it".into()),
            ),
            reply("m1", "2026-10-01T10:01:00Z"),
            // A tool result comes back as a user line; the person did not type it.
            user(
                "u2",
                "2026-10-01T10:02:00Z",
                serde_json::json!([{"type":"tool_result","content":"ok"}]),
            ),
            user(
                "u3",
                "2026-10-01T10:20:00Z",
                serde_json::json!([{"type":"text","text":"Now test it"}]),
            ),
            reply("m2", "2026-10-01T10:21:00Z"),
        ],
    );
    let calls = collect(&[(home.clone(), None)], ..);
    let from = DateTime::parse_from_rfc3339("2026-10-01T00:00:00Z")
        .unwrap()
        .timestamp();
    let all = report(
        &calls,
        from,
        from + 86_400,
        0,
        &HashMap::new(),
        &Prices::default(),
        &Filter::default(),
    );
    assert_eq!(all.totals.user_messages, 2);
    assert_eq!(all.totals.calls, 2);
    assert_eq!(
        all.totals.active_minutes, 10,
        "two separate five-minute slots"
    );
    assert_eq!(all.duration_seconds, 21 * 60);
    assert_eq!(all.options.projects, vec!["/repo/app".to_string()]);
    let elsewhere = Filter {
        project: Some("/other".into()),
        ..Filter::default()
    };
    assert_eq!(
        report(
            &calls,
            from,
            from + 86_400,
            0,
            &HashMap::new(),
            &Prices::default(),
            &elsewhere
        )
        .totals
        .total,
        0
    );
    let parent = Filter {
        project: Some("/repo".into()),
        model: Some("claude-sonnet-5-5".into()),
        ..Filter::default()
    };
    let narrowed = report(
        &calls,
        from,
        from + 86_400,
        0,
        &HashMap::new(),
        &Prices::default(),
        &parent,
    );
    assert_eq!(
        (narrowed.totals.calls, narrowed.totals.user_messages),
        (2, 2),
        "a project includes its subdirectories"
    );
    std::fs::remove_dir_all(home).ok();
}

#[test]
fn a_user_price_wins_and_an_unpriced_model_gains_a_cost() {
    let mut prices = Prices::default();
    prices.models.insert(
        "gpt-6-astra".into(),
        Price {
            input: 1.0,
            output: 8.0,
            cache_read: 0.1,
            cache_write: None,
            cache_write_1h: None,
        },
    );
    let tokens = Tokens {
        input: 1_000_000,
        output: 1_000_000,
        cache_read: 1_000_000,
        ..Tokens::default()
    };
    assert_eq!(
        prices.cost_of(ProviderKind::Codex, "GPT-6-Astra", &tokens),
        Some(9.1)
    );
    assert!(
        prices
            .of("claude-opus-5-5")
            .is_some_and(|(_, custom)| !custom)
    );
    assert_eq!(
        prices.cost_of(ProviderKind::ClaudeCode, "mystery-model", &tokens),
        None
    );
}

#[test]
fn gpt_is_priced_and_only_claude_pays_extra_to_cache() {
    let prices = Prices::default();
    let writes = Tokens {
        cache_write_5m: 1_000_000,
        ..Tokens::default()
    };
    let gpt = prices.of("gpt-5.5").expect("GPT has a published price").0;
    assert_eq!(gpt.cache_write, None);
    assert_eq!(
        prices.cost_of(ProviderKind::Codex, "gpt-5.5-codex", &writes),
        Some(gpt.input),
        "a Codex cache write costs plain input"
    );
    let opus = prices.of("claude-opus-5-5").unwrap().0;
    assert_eq!(
        prices.cost_of(ProviderKind::ClaudeCode, "claude-opus-5-5", &writes),
        opus.cache_write,
        "Claude pays the listed write price"
    );
    // A price the user set without a write price keeps the old rule on Claude.
    let mut custom = Prices::default();
    custom.models.insert(
        "claude-house".into(),
        Price {
            input: 2.0,
            output: 0.0,
            cache_read: 0.0,
            cache_write: None,
            cache_write_1h: None,
        },
    );
    assert_eq!(
        custom.cost_of(ProviderKind::ClaudeCode, "claude-house", &writes),
        Some(2.5)
    );
}

#[test]
fn without_a_learned_size_the_window_is_extrapolated_and_unsure() {
    let (total, remaining, total_cost, remaining_cost, low) = estimate(25.0, 2_000_000, 10.0, None);
    assert_eq!((total, remaining), (Some(8_000_000), Some(6_000_000)));
    assert_eq!((total_cost, remaining_cost), (Some(40.0), Some(30.0)));
    assert!(low);
    assert_eq!(estimate(0.0, 10, 0.0, None).0, None);
}

#[test]
fn a_reset_time_is_read_in_seconds_milliseconds_or_rfc3339() {
    use serde_json::json;
    assert_eq!(epoch(&json!(1_791_077_410)), Some(1_791_077_410));
    // A number too large to be seconds is milliseconds.
    assert_eq!(epoch(&json!(1_791_077_410_500u64)), Some(1_791_077_410));
    assert_eq!(epoch(&json!("2026-10-04T11:00:00Z")), Some(1_791_111_600));
    assert_eq!(epoch(&json!("1791077410")), Some(1_791_077_410));
    assert_eq!(epoch(&json!("soon")), None);
    assert_eq!(epoch(&Value::Null), None);
}

#[test]
fn what_is_left_is_the_unused_share_of_the_largest_window_seen() {
    let mut history = Vec::new();
    assert_eq!(window_size(5.0, 2_000_000, 1.0), None, "too coarse");
    // Used alone: 2M at 20% shows a window of about 9.8M.
    learn(
        &mut history,
        1_000,
        window_size(19.5, 1_950_000, 9.75).unwrap(),
    );
    // The next window, shared with another device: the logs see less.
    learn(
        &mut history,
        20_000,
        window_size(39.5, 1_000_000, 5.0).unwrap(),
    );
    // The same window read again, its reset a few seconds off.
    learn(
        &mut history,
        20_030,
        window_size(49.5, 1_100_000, 5.5).unwrap(),
    );
    assert_eq!(history.len(), 2);
    let size = capacity(&history).unwrap();
    assert_eq!(size, (9_750_000, 48.75));
    // Half used, whoever used it: half the window is left.
    let (total, remaining, _, remaining_cost, low) = estimate(50.0, 300_000, 1.0, Some(size));
    assert_eq!((total, remaining), (Some(9_750_000), Some(4_875_000)));
    assert_eq!(remaining_cost, Some(24.375));
    assert!(!low);
    // A fresh window, nothing logged here yet, is all left.
    assert_eq!(estimate(0.0, 0, 0.0, Some(size)).1, Some(9_750_000));
    for at in 2..10 {
        learn(&mut history, at * 20_000, (1, 0.0));
    }
    assert_eq!(history.len(), LEARNED_WINDOWS);
}

#[test]
fn a_window_counts_only_what_its_percentage_has_seen() {
    // A week read at 18% an hour ago: use since then is not in that 18%.
    let (from, read_at) = (1_000, 5_000);
    assert!(!covered_by_reading(999, from, read_at), "before the window");
    assert!(covered_by_reading(from, from, read_at));
    assert!(covered_by_reading(read_at, from, read_at));
    assert!(
        !covered_by_reading(read_at + 1, from, read_at),
        "after the reading"
    );
    // Had it been counted, the week would look half again as large.
    let seen = window_size(18.0, 520_000_000, 260.0).unwrap();
    let with_later = window_size(18.0, 780_000_000, 390.0).unwrap();
    assert!(with_later.0 > seen.0 * 14 / 10);
}

#[test]
fn a_window_counts_only_what_was_used_since_the_plan_changed() {
    let mut learned: HashMap<String, Vec<Learned>> = HashMap::new();
    let mut plans = HashMap::new();
    // Read for the first time with nothing learned: held all along.
    assert_eq!(plan_since(&mut plans, &learned, "a", "pro", 100), 0);
    assert_eq!(plan_since(&mut plans, &learned, "a", "pro", 200), 0);
    // An upgrade starts the count at the reading that saw it, and keeps it.
    assert_eq!(plan_since(&mut plans, &learned, "a", "max", 300), 300);
    assert_eq!(plan_since(&mut plans, &learned, "a", "max", 400), 300);
    // An account first read after a change: sizes learned only under another plan.
    learned.insert("b/secondary/pro".into(), Vec::new());
    learned.insert("b/primary/".into(), Vec::new());
    assert_eq!(plan_since(&mut plans, &learned, "b", "max", 500), 500);
    // One already learned under this plan has held it.
    learned.insert("c/primary/pro".into(), Vec::new());
    learned.insert("c/primary/max".into(), Vec::new());
    assert_eq!(plan_since(&mut plans, &learned, "c", "max", 600), 0);
}

#[test]
fn prices_exist_only_for_published_models() {
    let prices = Prices::default();
    let listed = |model: &str| {
        prices
            .of(model)
            .map(|(price, _)| (price.input, price.output, price.cache_read))
    };
    assert_eq!(listed("claude-opus-5-5"), Some((4.0, 20.0, 0.20)));
    assert_eq!(listed("claude-fable-5-1"), Some((10.0, 50.0, 0.25)));
    assert_eq!(
        listed("claude-sonnet-4-5-20250929"),
        Some((3.0, 15.0, 0.30))
    );
    // Retired models LiteLLM no longer lists keep their published price.
    assert_eq!(listed("claude-opus-4-1-20250805"), Some((15.0, 75.0, 1.50)));
    assert_eq!(listed("claude-3-5-haiku-20241022"), Some((0.8, 4.0, 0.08)));
    assert_eq!(listed("gpt-5.5"), Some((5.0, 30.0, 0.5)));
    assert_eq!(listed("house-model-x"), None, "no published price");
}

#[test]
fn a_codex_account_reads_its_limits_from_the_newest_session_log() {
    let home = std::env::temp_dir().join(format!("tendly-codex-limits-{}", uuid::Uuid::new_v4()));
    let day = home.join("sessions/2026/10/04");
    std::fs::create_dir_all(&day).unwrap();
    let line = |at: &str, used: f64| {
        serde_json::json!({"timestamp":at,"type":"event_msg","payload":{"type":"token_count","info":null,
            "rate_limits":{"primary":{"used_percent":used,"window_minutes":10080,"resets_at":1791077410},"secondary":null,"plan_type":"plus"}}})
        .to_string()
    };
    std::fs::write(
        day.join("rollout.jsonl"),
        [
            line("2026-10-04T10:00:00Z", 9.0),
            line("2026-10-04T11:00:00Z", 11.0),
            "{\"type\":\"session_meta\"}".into(),
        ]
        .join("\n"),
    )
    .unwrap();
    let logged = crate::adapters::adapter(ProviderKind::Codex)
        .unwrap()
        .logged_limits(&home)
        .expect("a reading");
    let primary = logged.limits.primary.unwrap();
    assert_eq!(primary.used_percent, 11.0, "the last reading wins");
    assert_eq!(primary.window_minutes, Some(10080.0));
    assert!(logged.limits.secondary.is_none());
    assert_eq!(logged.plan.as_deref(), Some("plus"));
    assert_eq!(logged.observed_at, 1791111600);
    assert!(
        crate::adapters::adapter(ProviderKind::Codex)
            .unwrap()
            .logged_limits(&home.join("missing"))
            .is_none()
    );
    std::fs::remove_dir_all(home).ok();
}

#[test]
fn speed_and_failures_come_from_what_each_client_logs() {
    let home = std::env::temp_dir().join(format!("tendly-usage-{}", uuid::Uuid::new_v4()));
    let claude = home.join("projects/-repo/c3.jsonl");
    let base = |kind: &str, uuid: &str, at: &str| serde_json::json!({"type":kind,"uuid":uuid,"timestamp":at,"sessionId":"c3","cwd":"/repo"});
    let mut request = base("api-request", "q1", "2026-10-01T10:00:00.000Z");
    request["id"] = "req-1".into();
    request["params"] = serde_json::json!({"model":"claude-opus-5-5"});
    let reply = |at: &str| {
        let mut line = base("assistant", "a1", at);
        line["requestId"] = "r1".into();
        line["requestRef"] = "req-1".into();
        line["message"] = serde_json::json!({"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":200}});
        line
    };
    let mut retry = base("system", "e1", "2026-10-01T10:05:00Z");
    retry["subtype"] = "api_error".into();
    let mut failure = base("assistant", "e2", "2026-10-01T10:06:00Z");
    failure["isApiErrorMessage"] = true.into();
    failure["message"] = serde_json::json!({"id":"x","model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0}});
    // Thinking ends at two seconds, the reply at four: four seconds it took.
    write(
        &claude,
        &[
            request,
            reply("2026-10-01T10:00:02.000Z"),
            reply("2026-10-01T10:00:04.000Z"),
            retry,
            failure,
        ],
    );
    let pi = home.join("sessions/--repo--/p1.jsonl");
    let message = |id: &str, sent: i64, at: &str, stop: &str, error: Option<&str>| {
        serde_json::json!({"type":"message","id":id,"timestamp":at,"message":{"role":"assistant","model":"glm-5.3-flash",
            "timestamp":sent,"stopReason":stop,"errorMessage":error,"usage":{"input":5,"output":100}}})
    };
    let sent = DateTime::parse_from_rfc3339("2026-10-01T11:00:00Z")
        .unwrap()
        .timestamp_millis();
    write(
        &pi,
        &[
            serde_json::json!({"type":"session","id":"p1","timestamp":"2026-10-01T11:00:00Z","cwd":"/repo"}),
            message("1", sent, "2026-10-01T11:00:01.000Z", "stop", None),
            message(
                "2",
                sent,
                "2026-10-01T11:00:02Z",
                "error",
                Some("Request timed out."),
            ),
            // The person stopping a reply is not the endpoint failing.
            message(
                "3",
                sent,
                "2026-10-01T11:00:03Z",
                "error",
                Some("This operation was aborted"),
            ),
        ],
    );
    let calls = collect(&[(home.clone(), None)], ..);
    let from = DateTime::parse_from_rfc3339("2026-10-01T00:00:00Z")
        .unwrap()
        .timestamp();
    let result = report(
        &calls,
        from,
        from + 86_400,
        0,
        &HashMap::new(),
        &Prices::default(),
        &Filter::default(),
    );
    let row = |model: &str| result.models.iter().find(|row| row.model == model).unwrap();
    let opus = &row("claude-opus-5-5").bucket;
    assert_eq!(opus.calls, 1, "a reply logged block by block is one call");
    assert_eq!((opus.timed_output, opus.timed_ms), (200, 4000));
    assert_eq!(
        (opus.answered, opus.failed, opus.retried),
        (1, 1, 1),
        "a failure is put down to the model last asked for"
    );
    let glm = &row("glm-5.3-flash").bucket;
    assert_eq!((glm.timed_output, glm.timed_ms), (100, 1000));
    assert_eq!((glm.answered, glm.failed), (1, 1));
    assert_eq!(glm.calls, 2, "a stopped reply still spent its tokens");
    std::fs::remove_dir_all(home).ok();
}

#[test]
fn a_short_window_never_has_more_left_than_the_week() {
    let row = |window, minutes, remaining: u64, cost: f64, low| Allowance {
        account_id: "a".into(),
        account: "a".into(),
        provider: ProviderKind::ClaudeCode,
        plan: None,
        window,
        window_minutes: minutes,
        used_percent: 2.0,
        window_start: 0,
        resets_at: Some(1),
        used_tokens: 1,
        used_cost: 0.0,
        estimated_total_tokens: None,
        estimated_remaining_tokens: Some(remaining),
        estimated_total_cost: None,
        estimated_remaining_cost: Some(cost),
        low_confidence: low,
        observed_at: None,
        stale: false,
    };
    // Five hours extrapolated from 2% comes out larger than the week holds.
    let mut rows = [
        row("primary", 300.0, 552_000_000, 123.0, true),
        row("secondary", 10_080.0, 95_800_000, 57.31, false),
    ];
    bound_by_longer(&mut rows);
    assert_eq!(rows[0].estimated_remaining_tokens, Some(95_800_000));
    assert_eq!(rows[0].estimated_remaining_cost, Some(57.31));
    assert!(!rows[0].low_confidence);
    assert_eq!(rows[1].estimated_remaining_tokens, Some(95_800_000));
    // Within the week, the short window keeps its own figure.
    let mut rows = [
        row("primary", 300.0, 20_000_000, 12.0, false),
        row("secondary", 10_080.0, 95_800_000, 57.31, false),
    ];
    bound_by_longer(&mut rows);
    assert_eq!(rows[0].estimated_remaining_tokens, Some(20_000_000));
    assert_eq!(rows[0].estimated_remaining_cost, Some(12.0));
}

/// A Codex rollout: its conversation and directory once, then one token count.
fn rollout(conversation: &str, input: u64) -> Vec<Value> {
    vec![
        serde_json::json!({"timestamp":"2026-10-01T11:00:00Z","type":"session_meta","payload":{"id":conversation,"cwd":"/repo"}}),
        serde_json::json!({"timestamp":"2026-10-01T11:00:00Z","type":"turn_context","payload":{"model":"house-model-x","cwd":"/repo"}}),
        serde_json::json!({"timestamp":"2026-10-01T11:00:01Z","type":"event_msg","payload":{"type":"token_count","info":{
            "total_token_usage":{"total_tokens":input},"last_token_usage":{"input_tokens":input,"cached_input_tokens":0,"output_tokens":1,"reasoning_output_tokens":0}}}}),
    ]
}

#[test]
fn a_sessions_configuration_revisions_are_homes_of_that_session() {
    let state = std::env::temp_dir().join(format!("tendly-usage-{}", uuid::Uuid::new_v4()));
    let session = state.join("sessions/s1");
    // A session moved to a worktree, then given another endpoint: its client
    // homes are numbered 2 and 7, and 1 was never written.
    let codex = session.join("configurations/2/sessions/2026/10/01/rollout.jsonl");
    write(&codex, &rollout("x2", 100));
    let claude = session.join("configurations/7/projects/-repo/c7.jsonl");
    write(
        &claude,
        &[
            serde_json::json!({"type":"assistant","timestamp":"2026-10-01T10:00:00Z","sessionId":"c7","cwd":"/repo",
            "message":{"id":"m7","model":"claude-opus-5-5","usage":{"input_tokens":10,"output_tokens":2}}}),
        ],
    );
    let pi = session.join("configurations/7/sessions/--repo--/p7.jsonl");
    write(
        &pi,
        &[
            serde_json::json!({"type":"session","id":"p7","timestamp":"2026-10-01T12:00:00Z","cwd":"/repo"}),
            serde_json::json!({"type":"message","id":"1","timestamp":"2026-10-01T12:00:01Z","message":{"role":"assistant","model":"glm-5.3-flash","usage":{"input":5,"output":1}}}),
        ],
    );
    // Anything but a revision number is not a home.
    write(
        &session.join("configurations/notes/leftover.jsonl"),
        &rollout("x9", 900),
    );

    let homes = super::handlers::state_homes(&state);
    let named = |revision: &str| {
        homes
            .iter()
            .any(|(home, name)| home.ends_with(revision) && name.as_deref() == Some("s1"))
    };
    assert!(named("configurations/2"), "a revision is a home");
    assert!(named("configurations/7"));
    assert!(named("s1"), "and so is the session's own directory");
    assert!(
        !homes.iter().any(|(home, _)| home.ends_with("notes")),
        "a name that is not a number is not a revision"
    );

    let calls = collect(&homes, ..);
    assert_eq!(calls.len(), 3, "one call from each client's home");
    assert!(
        calls
            .iter()
            .all(|call| call.home_session.as_deref() == Some("s1")),
        "every revision is attributed to its session"
    );
    let from = DateTime::parse_from_rfc3339("2026-10-01T00:00:00Z")
        .unwrap()
        .timestamp();
    let result = report(
        &calls,
        from,
        from + 86_400,
        0,
        &HashMap::new(),
        &Prices::default(),
        &Filter::default(),
    );
    assert_eq!(result.totals.tokens.input, 100 + 10 + 5);
    assert_eq!(result.totals.calls, 3);
    std::fs::remove_dir_all(state).ok();
}

#[test]
fn a_transcript_under_a_session_is_counted_once() {
    let state = std::env::temp_dir().join(format!("tendly-usage-{}", uuid::Uuid::new_v4()));
    let session = state.join("sessions/s1");
    // Written before the first configuration change, and after it.
    write(
        &session.join("sessions/2026/10/01/rollout.jsonl"),
        &rollout("x1", 100),
    );
    let moved = session.join("configurations/1");
    write(
        &moved.join("sessions/2026/10/02/rollout.jsonl"),
        &rollout("x1", 100),
    );

    let mut homes = super::handlers::state_homes(&state);
    assert_eq!(
        collect(&homes, ..).len(),
        2,
        "each file is one call, top level and revision alike"
    );
    // A session pointed at a directory the scan already has, as a resumed one
    // can be, must not read that home twice.
    homes.push((moved.clone(), Some(Arc::from("s1"))));
    assert_eq!(collect(&homes, ..).len(), 2);
    std::fs::remove_dir_all(state).ok();
}
