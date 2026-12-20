//! End-to-end allowance readings from isolated, synthetic Codex homes.
use super::*;
use chrono::{DateTime, Utc};

fn event(at: i64, plan: &str, reset: i64, used: u64, tokens: u64) -> Value {
    json!({
        "timestamp": DateTime::from_timestamp(at, 0).unwrap().to_rfc3339(),
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {"last_token_usage": {"input_tokens": tokens}},
            "rate_limits": {
                "limit_id": "codex", "plan_type": plan,
                "secondary": {"window_minutes": 10080, "resets_at": reset, "used_percent": used}
            }
        }
    })
}

fn append(account: &AccountView, events: &[Value]) {
    let dir = Path::new(&account.storage_path).join("sessions");
    fs::create_dir_all(&dir).unwrap();
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("rollout.jsonl"))
        .unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"turn_context","payload":{"model":"gpt-5.5"}})
    )
    .unwrap();
    for event in events {
        writeln!(file, "{event}").unwrap();
    }
}

async fn get(f: &Fixture, uri: &str) -> Value {
    let response = crate::usage::routes()
        .with_state(f.state.clone())
        .oneshot(Request::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 100_000).await.unwrap()).unwrap()
}

async fn read(f: &Fixture, percent: u64) -> Value {
    let mut response = get(f, "/api/usage/allowance").await;
    let result = response.as_array_mut().unwrap();
    assert_eq!(result.len(), 1);
    let row = result.pop().unwrap();
    assert_eq!(row["used_percent"].as_f64(), Some(percent as f64));
    row
}

fn unknown(row: &Value) {
    for field in [
        "estimated_total_tokens",
        "estimated_remaining_tokens",
        "estimated_total_cost",
        "estimated_remaining_cost",
    ] {
        assert!(row[field].is_null(), "{field}: {row}");
    }
    assert_eq!(row["low_confidence"], true);
}

#[tokio::test]
async fn codex_relearns_from_logged_plan_baseline_and_keeps_official_figures() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Codex).await;
    let since = Utc::now().timestamp() - 300;
    let reset = since + 300_000;
    let id = account.id.to_string();
    fs::write(
        f.root.join("allowance-plans.json"),
        json!({&id: {"tier":"plus", "since":since}}).to_string(),
    )
    .unwrap();
    // Even a legacy high-water mark larger than the corrected result must go.
    fs::write(
        f.root.join("allowance-capacity.json"),
        json!({
            format!("{id}/secondary/plus"): [
                {"resets_at":reset, "tokens":614438785, "cost":3072.19},
                {"resets_at":reset-604800, "tokens":9000000000_u64, "cost":45000.0}
            ]
        })
        .to_string(),
    )
    .unwrap();
    let mut baseline = event(since, "plus", reset, 8, 0);
    baseline["payload"]["info"] = Value::Null;
    append(
        &account,
        &[
            event(since - 100, "plus", reset, 7, 143_519_982),
            baseline,
            event(since + 100, "plus", reset + 20, 13, 82_949_236),
        ],
    );
    let first = read(&f, 13).await;
    assert_eq!(first["used_tokens"], 82_949_236);
    assert_eq!(get(&f, "/api/usage").await["totals"]["total"], 226_469_218);
    assert_eq!(
        (first["used_tokens"].as_u64().unwrap() as f64 / 0.135) as u64,
        614_438_785
    );
    let total = (82_949_236.0 / 0.06) as u64;
    assert!(total > 2 * 614_438_785);
    assert_eq!(first["estimated_total_tokens"], total);
    assert_eq!(
        first["estimated_remaining_tokens"],
        (total as f64 * 0.87) as u64
    );
    let cost = 82_949_236.0 * 5e-6 / 0.06;
    assert!((first["estimated_total_cost"].as_f64().unwrap() - cost).abs() < 1e-8);
    assert!((first["estimated_remaining_cost"].as_f64().unwrap() - cost * 0.87).abs() < 1e-8);

    append(
        &account,
        &[event(since + 200, "plus", reset, 14, 13_330_046)],
    );
    let next = read(&f, 14).await;
    assert_eq!(get(&f, "/api/usage").await["totals"]["total"], 239_799_264);
    assert_eq!(next["used_tokens"], 96_279_282);
    assert_eq!(next["estimated_total_tokens"], total);
    assert_eq!(
        next["estimated_remaining_tokens"],
        (total as f64 * 0.86) as u64
    );
    assert!((next["estimated_remaining_cost"].as_f64().unwrap() - cost * 0.86).abs() < 1e-8);
    assert_eq!(
        next,
        read(&f, 14).await,
        "reloading persisted history is idempotent"
    );
}

#[tokio::test]
async fn codex_changes_plan_with_or_without_a_reset_and_never_revives_old_sizes() {
    for (from, to) in [("plus", "pro"), ("pro", "plus")] {
        for reset_on_switch in [false, true] {
            let f = Fixture::new();
            let account = f.create(ProviderKind::Codex).await;
            let at = Utc::now().timestamp() - 300;
            let reset = at + 300_000;
            append(
                &account,
                &[
                    event(at, from, reset, 5, 0),
                    event(at + 10, from, reset, 15, 110_000),
                ],
            );
            assert_eq!(read(&f, 15).await["estimated_total_tokens"], 1_000_000);
            let (new_reset, base) = if reset_on_switch {
                (reset + 3000, 0)
            } else {
                (reset, 15)
            };
            // The first observation on the new tier is not the time it
            // changed. None of the usage at or before it can be attributed.
            append(&account, &[event(at + 20, to, new_reset, base, 9_000_000)]);
            unknown(&read(&f, base).await);
            append(&account, &[event(at + 30, to, new_reset, base + 1, 10_000)]);
            unknown(&read(&f, base + 1).await);
            append(
                &account,
                &[event(at + 40, to, new_reset, base + 10, 12_000)],
            );
            let expected = (22_000.0 / if base == 0 { 0.105 } else { 0.11 }) as u64;
            assert_eq!(
                read(&f, base + 10).await["estimated_total_tokens"],
                expected
            );
            append(
                &account,
                &[event(at + 50, from, new_reset, base + 12, 8_000_000)],
            );
            unknown(&read(&f, base + 12).await);
            append(
                &account,
                &[event(at + 60, from, new_reset, base + 22, 11_000)],
            );
            assert_eq!(read(&f, base + 22).await["estimated_total_tokens"], 100_000);
        }
    }
}

#[tokio::test]
async fn codex_starts_over_at_rollover_early_reset_or_percent_drop() {
    for (old_end, new_end, previous, next) in [
        (15, 604815, 90, 2),       // Normal weekly boundary.
        (300_000, 604815, 20, 25), // Early reset with no visible drop.
        (300_000, 300_020, 20, 1), // Drop despite a nearly unchanged reset.
    ] {
        let f = Fixture::new();
        let account = f.create(ProviderKind::Codex).await;
        let at = Utc::now().timestamp() - 300;
        append(
            &account,
            &[
                event(at, "plus", at + old_end, previous, 1_000_000),
                event(at + 10, "plus", at + old_end, previous + 1, 2_000_000),
                event(at + 20, "plus", at + new_end, next, 3_000_000),
            ],
        );
        unknown(&read(&f, next).await);
        append(
            &account,
            &[event(at + 40, "plus", at + new_end - 10, next + 10, 11_000)],
        );
        assert_eq!(read(&f, next + 10).await["estimated_total_tokens"], 100_000);
    }
}

#[tokio::test]
async fn codex_needs_a_matching_baseline_even_when_an_old_estimate_exists() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Codex).await;
    let at = Utc::now().timestamp() - 300;
    let reset = at + 300_000;
    fs::write(
        f.root.join("allowance-capacity.json"),
        json!({
            format!("{}/secondary/plus", account.id): [
                {"resets_at":reset, "tokens":614438785, "cost":3072.19}
            ]
        })
        .to_string(),
    )
    .unwrap();
    append(&account, &[event(at, "plus", reset, 13, 82_949_236)]);
    unknown(&read(&f, 13).await);
    append(&account, &[event(at + 10, "plus", reset, 14, 13_330_046)]);
    unknown(&read(&f, 14).await);
    // A downgrade and return between allowance requests is visible in logs.
    append(
        &account,
        &[
            event(at + 20, "free", reset, 15, 500_000),
            event(at + 30, "plus", reset, 25, 500_000),
        ],
    );
    unknown(&read(&f, 25).await);
    let mut other = event(at + 40, "plus", reset, 30, 500_000);
    other["payload"]["rate_limits"]["limit_id"] = json!("other");
    append(
        &account,
        &[other, event(at + 50, "plus", reset, 35, 500_000)],
    );
    unknown(&read(&f, 35).await);
    let mut other_window = event(at + 60, "plus", reset, 45, 500_000);
    let limits = &mut other_window["payload"]["rate_limits"];
    limits["primary"] = limits["secondary"].take();
    append(&account, &[other_window]);
    unknown(&read(&f, 45).await);
    append(&account, &[event(at + 70, "plus", reset, 55, 500_000)]);
    unknown(&read(&f, 55).await);
}

#[tokio::test]
async fn codex_checked_anchor_survives_restart_and_is_scoped_to_one_account() {
    let mut f = Fixture::new();
    let mut account = f.create(ProviderKind::Codex).await;
    let at = Utc::now().timestamp() - 300;
    let reset = at + 200_000;
    // No transcript contains this anchor. After a restart only the new
    // allowance file can pair it with subsequent use.
    account.plan = Some("plus".into());
    account.checked_at = Some(DateTime::from_timestamp(at, 0).unwrap().to_rfc3339());
    account.limits = Some(
        serde_json::from_value(json!({
            "secondary": {"window_minutes":10080,"resets_at":reset,"used_percent":8}
        }))
        .unwrap(),
    );
    f.state
        .accounts
        .inner
        .lock()
        .unwrap()
        .views
        .insert(account.id, account.clone());
    unknown(&read(&f, 8).await);
    f.state.accounts = AccountManager::default();
    let other = f.create(ProviderKind::Codex).await;
    append(&account, &[event(at + 30, "plus", reset, 18, 11_000)]);
    append(&other, &[event(at + 30, "plus", reset, 18, 22_000)]);
    let result = get(&f, "/api/usage/allowance").await;
    let rows = result.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["used_percent"], 18.0);
        if row["account_id"] == account.id.to_string() {
            assert_eq!(row["estimated_total_tokens"], 100_000);
        } else {
            unknown(row);
        }
    }
}
