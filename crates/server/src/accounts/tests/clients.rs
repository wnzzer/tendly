//! Each client's own account interface, against stand-in clients and answers.

use super::*;
use crate::test_clients;

fn codex_answers() -> Value {
    json!({
        "account/read": {"account": {"type": "chatgpt", "email": "fixture@example.invalid", "planType": "pro", "accessToken": "NEVER_SHOWN"}},
        "account/rateLimits/read": {
            "rateLimits": {"primary": {"usedPercent": 25, "windowDurationMins": 300, "resetsAt": 1900000000}},
            "rateLimitResetCredits": {"availableCount": 2, "credits": [{"id": "credit-1", "status": "available"}]},
        },
        "account/login/start": {"loginId": "login-1", "verificationUrl": "https://auth.openai.com/codex/device", "userCode": "ABCD"},
        "account/rateLimitResetCredit/consume": {"outcome": "reset"},
    })
}

async fn codex_account(answers: &Value) -> (Fixture, AccountRecord) {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Codex).await;
    test_clients::codex(&f.root, answers);
    let record = record(&f.state, account.id).unwrap();
    (f, record)
}
fn reset(key: &str, retry_authorized: bool) -> Job {
    Job::ResetQuota {
        idempotency_key: key.into(),
        credit_id: Some("credit-1".into()),
        retry_authorized,
    }
}

#[tokio::test]
async fn codex_reads_show_only_display_fields() {
    let (f, record) = codex_account(&codex_answers()).await;
    let id = record.id;
    run_operation(
        &f.state,
        record,
        Job::Read {
            refresh_token: true,
        },
    )
    .await
    .unwrap();
    let shown = view(&f.state, id).unwrap();
    assert_eq!(shown.status, "signed_in");
    assert_eq!(shown.email.as_deref(), Some("fixture@example.invalid"));
    assert_eq!(shown.plan.as_deref(), Some("pro"));
    assert!(shown.capabilities.quota && shown.capabilities.reset_quota);
    let primary = serde_json::to_value(shown.limits.as_ref().unwrap().primary.as_ref()).unwrap();
    assert_eq!(
        primary,
        json!({"used_percent": 25.0, "window_minutes": 300.0, "resets_at": 1900000000, "window_kind": "five_hour", "mapping_basis": "duration_minutes"})
    );
    assert!(
        !serde_json::to_string(&shown)
            .unwrap()
            .contains("NEVER_SHOWN")
    );
    let asked = test_clients::requests(&f.root);
    assert_eq!(asked[0]["method"], "initialize");
    assert_eq!(asked[1]["method"], "initialized");
    assert_eq!(asked[2]["params"], json!({"refreshToken": true}));
}

#[tokio::test]
async fn codex_answers_it_cannot_read_are_never_a_sign_in_state_or_zero_usage() {
    for account in [json!({}), json!({"account": {}}), json!({"account": false})] {
        let mut answers = codex_answers();
        answers["account/read"] = account;
        let (f, record) = codex_account(&answers).await;
        let id = record.id;
        let read = Job::Read {
            refresh_token: false,
        };
        run_operation(&f.state, record, read).await.unwrap();
        let shown = view(&f.state, id).unwrap();
        assert_eq!(shown.status, "unknown");
        assert!(shown.error.unwrap().contains("does not support"));
    }
    let mut answers = codex_answers();
    answers["account/rateLimits/read"] = json!({"$error": -32601});
    let (f, record) = codex_account(&answers).await;
    let id = record.id;
    let read = Job::Read {
        refresh_token: false,
    };
    run_operation(&f.state, record, read).await.unwrap();
    let shown = view(&f.state, id).unwrap();
    assert_eq!(shown.status, "signed_in");
    assert!(shown.limits.is_none() && !shown.capabilities.quota);
    let error = shown.error.unwrap();
    assert!(error.contains("unavailable") && !error.contains("private"));
}

#[tokio::test]
async fn codex_sign_in_waits_for_the_official_completion_and_cancels_officially() {
    let mut answers = codex_answers();
    let start = answers["account/login/start"].clone();
    let completed = |id: &str, success: bool| json!({"method": "account/login/completed", "params": {"loginId": id, "success": success}});
    answers["account/login/start"] = json!({"$then": [completed("login-1", true), start]});
    let (f, record) = codex_account(&answers).await;
    let (id, login) = (record.id, Job::Login { device: true });
    run_operation(&f.state, record, login).await.unwrap();
    assert_eq!(view(&f.state, id).unwrap().status, "signed_in");
    let asked = test_clients::requests(&f.root);
    assert_eq!(asked[2]["params"], json!({"type": "chatgptDeviceCode"}));

    // Another attempt's completion does not end this one; the page's cancel does.
    answers["account/login/start"] = json!({"$then": [completed("other", true), start]});
    answers["account/read"] = json!({"account": null});
    let (f, record) = codex_account(&answers).await;
    let id = record.id;
    let Json(pending) = login_for_test(&f, id).await;
    assert_eq!(pending.status, "login_pending");
    let shown = pending.login.unwrap();
    assert_eq!(shown.url, "https://auth.openai.com/codex/device");
    assert_eq!(shown.user_code.as_deref(), Some("ABCD"));
    let ended = cancel_login(State(f.state.clone()), RoutePath(id))
        .await
        .unwrap()
        .0;
    assert_eq!(ended.status, "signed_out");
    let methods = test_clients::methods(&f.root);
    assert!(methods.contains(&"account/login/cancel".into()));
    assert!(!methods.contains(&"account/logout".into()));

    // A page that is not the provider's is never offered.
    answers["account/login/start"] =
        json!({"loginId": "login-1", "authUrl": "https://auth.openai.com.evil.invalid/"});
    let (f, record) = codex_account(&answers).await;
    let (id, login) = (record.id, Job::Login { device: false });
    run_operation(&f.state, record, login).await.unwrap();
    let shown = view(&f.state, id).unwrap();
    assert_eq!(
        (shown.status.as_str(), shown.login.is_none()),
        ("error", true)
    );
}
async fn login_for_test(f: &Fixture, id: Uuid) -> Json<AccountView> {
    let input = serde_json::from_value(json!({"mode": "device"})).unwrap();
    login(State(f.state.clone()), RoutePath(id), Json(input))
        .await
        .unwrap()
}

#[tokio::test]
async fn a_codex_credit_is_consumed_only_when_official_and_durably_authorized() {
    const CONSUME: &str = "account/rateLimitResetCredit/consume";
    let (f, record) = codex_account(&codex_answers()).await;
    let id = record.id;
    run_operation(&f.state, record.clone(), reset("same-key", false))
        .await
        .unwrap();
    let asked = test_clients::requests(&f.root);
    let consumed = asked.iter().find(|r| r["method"] == CONSUME).unwrap();
    assert_eq!(
        consumed["params"],
        json!({"idempotencyKey": "same-key", "creditId": "credit-1"})
    );
    let shown = view(&f.state, id).unwrap();
    assert_eq!(shown.reset_outcome.as_deref(), Some("reset"));
    // The windows are the official ones read again, never cleared here.
    assert_eq!(shown.limits.unwrap().primary.unwrap().used_percent, 25.0);
    assert_eq!(reset_keys(&f.state, id).unwrap(), ["same-key"]);

    // Where the key cannot be recorded, nothing is consumed.
    let (f, record) = codex_account(&codex_answers()).await;
    let directory = directory(&f.state, record.id).unwrap();
    fs::write(directory.join("quota-reset-attempts.json"), "damaged").unwrap();
    run_operation(&f.state, record.clone(), reset("unwritable", false))
        .await
        .unwrap();
    assert_eq!(view(&f.state, record.id).unwrap().status, "error");
    assert!(!test_clients::methods(&f.root).contains(&CONSUME.into()));

    // With no official credit left only an already authorized key may ask.
    let mut answers = codex_answers();
    answers["account/rateLimits/read"] = json!({"rateLimitResetCredits": {"availableCount": 0}});
    answers[CONSUME] = json!({"outcome": "alreadyRedeemed"});
    let (f, record) = codex_account(&answers).await;
    run_operation(&f.state, record.clone(), reset("new-key", false))
        .await
        .unwrap();
    assert!(!test_clients::methods(&f.root).contains(&CONSUME.into()));
    run_operation(&f.state, record.clone(), reset("old-key", true))
        .await
        .unwrap();
    let shown = view(&f.state, record.id).unwrap();
    assert_eq!(shown.reset_outcome.as_deref(), Some("alreadyRedeemed"));
}

#[test]
fn codex_windows_and_credits_are_named_only_when_the_client_says_so() {
    let limits = codex::parse_limits(&json!({"rateLimits": {
        "primary": {"usedPercent": 10, "windowDurationMins": 301},
        "secondary": {"usedPercent": 20, "windowDurationMins": 10080},
    }}));
    assert!(limits.primary.unwrap().window_kind.is_none());
    assert!(matches!(
        limits.secondary.unwrap().window_kind,
        Some(WindowKind::Weekly)
    ));
    assert!(limits.reset_credits.is_none() && limits.reset_credits_source.is_none());
    let limits = codex::parse_limits(&json!({"rateLimitResetCredits": {"availableCount": 1.5}}));
    assert!(limits.reset_credits.is_none() && limits.reset_credit_details.is_none());
    let limits = codex::parse_limits(
        &json!({"rateLimitResetCredits": {"availableCount": 3, "credits": [
            {"id": "a", "status": "available", "expiresAt": null, "title": "Forever"},
            {"id": "b", "status": "redeemed", "expiresAt": 1800000000},
            {"id": "c", "status": "available", "expiresAt": 1900000000, "title": null},
            {"id": "d", "status": "available", "expiresAt": 1850000000, "grantedAt": 1700000000},
        ]}}),
    );
    assert_eq!(
        serde_json::to_value(limits.reset_credit_details).unwrap(),
        json!([
            {"expires_at": 1850000000.0, "granted_at": 1700000000.0},
            {"expires_at": 1900000000.0},
            {"expires_at": null, "title": "Forever"},
        ])
    );
}

// ---- Claude Code ----

#[test]
fn claude_windows_keep_their_official_names_and_never_invent_a_percentage() {
    let limits = claude::parse_oauth_limits(&json!({
        "five_hour": {"utilization": 1, "resets_at": "2026-11-25T16:14:10.500Z"},
        "seven_day": {"utilization": 140},
    }));
    let primary = limits.primary.unwrap();
    assert_eq!(primary.used_percent, 1.0, "one percent, not all of it");
    assert_eq!(primary.resets_at.unwrap(), json!(1795623250.5));
    assert!(limits.secondary.is_none());
    let limits = claude::parse_captured_limits(&json!({"rate_limits": {
        "five_hour": {"used_percentage": 12.5, "resets_at": 1900000000},
        "seven_day": {"used_percentage": null},
    }}));
    let primary = limits.primary.unwrap();
    assert_eq!(primary.resets_at.unwrap(), json!(1900000000));
    assert!(matches!(
        primary.mapping_basis,
        Some(WindowMappingBasis::StatusLineWindow)
    ));
    assert!(limits.secondary.is_none());
    for nothing in [json!(null), json!([]), json!({"rate_limits": "x"})] {
        assert!(claude::parse_captured_limits(&nothing).primary.is_none());
    }
}

#[test]
fn claude_plans_credentials_and_retry_hints_are_read_as_written() {
    let profile = |kind: &str, tier: &str| json!({"organization": {"organization_type": kind, "rate_limit_tier": tier}});
    let (plan, tier) =
        claude::parse_profile(&profile("claude_max", "default_claude_max_20x")).unwrap();
    assert_eq!(plan, "max 20x");
    assert_eq!(tier, r#"["claude_max","default_claude_max_20x"]"#);
    assert_eq!(
        claude::parse_profile(&profile("claude_max", "new"))
            .unwrap()
            .0,
        "max"
    );
    assert_eq!(
        claude::parse_profile(&profile("claude_pro", "x"))
            .unwrap()
            .0,
        "pro"
    );
    assert!(claude::parse_profile(&profile("claude_pro", "")).is_none());

    let token = |stored: Value| claude::parse_credential(&stored);
    assert_eq!(
        token(json!({"claudeAiOauth": {"accessToken": " a "}})).as_deref(),
        Some("a")
    );
    assert_eq!(token(json!({"access_token": "b"})).as_deref(), Some("b"));
    assert_eq!(token(json!({"claudeAiOauth": {"accessToken": " "}})), None);

    let now = chrono::DateTime::parse_from_rfc3339("2026-12-25T00:00:00Z")
        .unwrap()
        .to_utc();
    for (header, seconds) in [
        ("120", Some(120)),
        ("999999", Some(86400)),
        ("-5", Some(0)),
        ("Fri, 25 Dec 2026 00:01:00 GMT", Some(60)),
        ("Thu, 24 Dec 2026 00:00:00 GMT", Some(0)),
        ("soon", None),
        ("", None),
    ] {
        assert_eq!(claude::retry_after(header, now), seconds, "{header}");
    }
}

/// A local stand-in for the official endpoint, answering `usage` with `status`
/// and `body`; what it was sent is kept.
async fn endpoint(status: u16, body: Value) -> (String, Arc<Mutex<Vec<(String, String)>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    let app = Router::new().fallback(move |request: Request<Body>| {
        let (kept, body) = (kept.clone(), body.clone());
        async move {
            let path = request.uri().path().to_owned();
            let header = |name: &str| {
                request.headers()[name].to_str().unwrap().to_owned()
            };
            kept.lock().unwrap().push((
                path.clone(),
                format!("{} {}", header("user-agent"), header("authorization")),
            ));
            if path == "/profile" {
                let profile = json!({"organization": {"organization_type": "claude_max", "rate_limit_tier": "default_claude_max_5x"}});
                return (StatusCode::OK, [("retry-after", "0")], Json(profile));
            }
            (
                StatusCode::from_u16(status).unwrap(),
                [("retry-after", "90")],
                Json(body),
            )
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, seen)
}

#[tokio::test]
async fn a_claude_usage_check_asks_as_the_client_and_says_why_it_failed() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::ClaudeCode).await;
    test_clients::install(
        &f.root,
        "claude",
        r#"
const args = process.argv.slice(2).join(' ');
if (args === '--version') console.log('2.1.358 (Claude Code)');
else if (args === 'auth status --json') console.log(JSON.stringify({ loggedIn: true, email: 'a@example.invalid', subscriptionType: 'max' }));
else process.exit(1);
"#,
    );
    let home = PathBuf::from(&account.storage_path);
    let record = record(&f.state, account.id).unwrap();
    let check = async |api: &str| {
        let (_, reference) = pin(&f.state, &format!("account:{}", account.id)).unwrap();
        let operation = Operation {
            state: &f.state,
            record: &record,
            generation: Uuid::new_v4(),
            spec: account_spec(&f.root, &ProviderKind::ClaudeCode, &reference, home.clone()),
            reference,
            cancel: None,
            ready: None,
        };
        claude::usage(&operation, api).await.unwrap()
    };
    let (good, seen) = endpoint(200, json!({"five_hour": {"utilization": 42}})).await;

    // Without a credential of the account's own nothing is asked, and the
    // host's is not borrowed.
    let report = check(&good).await;
    assert_eq!(report.status, "signed_in");
    assert_eq!(report.usage.unwrap().availability, "capture_missing");
    assert!(seen.lock().unwrap().is_empty());

    let stored =
        json!({"claudeAiOauth": {"accessToken": "fixture-token", "refreshToken": "never-sent"}});
    fs::write(home.join(".credentials.json"), stored.to_string()).unwrap();
    let report = check(&good).await;
    assert_eq!(report.limits.unwrap().primary.unwrap().used_percent, 42.0);
    assert_eq!(report.plan.as_deref(), Some("max 5x"));
    let usage = report.usage.unwrap();
    assert_eq!(usage.availability, "available");
    assert_eq!(usage.source.as_deref(), Some("claude_oauth_usage"));
    for (_, sent) in seen.lock().unwrap().iter() {
        assert_eq!(sent, "claude-code/2.1.358 Bearer fixture-token");
    }

    for (status, availability) in [
        (429, "rate_limited"),
        (401, "unauthorized"),
        (302, "query_failed"),
        (500, "query_failed"),
    ] {
        let (api, seen) = endpoint(status, json!({"error": "provider-diagnostic"})).await;
        let report = check(&api).await;
        let usage = report.usage.as_ref().unwrap();
        assert_eq!(usage.availability, availability);
        assert_eq!(usage.retry_after_seconds, Some(90));
        assert!(!format!("{report:?}").contains("provider-diagnostic"));
        assert_eq!(seen.lock().unwrap().len(), 2, "never retried");
    }

    // A capture is still better than an error, and says how old it is.
    fs::create_dir(home.join("tendly")).unwrap();
    let now = chrono::Utc::now().timestamp();
    let (limited, _) = endpoint(429, json!({})).await;
    for (age, availability) in [(60, "available"), (7200, "stale")] {
        let capture =
            json!({"rate_limits": {"five_hour": {"used_percentage": 7}}, "captured_at": now - age});
        fs::write(home.join("tendly/statusline.json"), capture.to_string()).unwrap();
        let report = check(&limited).await;
        assert_eq!(report.limits.unwrap().primary.unwrap().used_percent, 7.0);
        let usage = report.usage.unwrap();
        assert_eq!(usage.availability, availability);
        assert_eq!(usage.source.as_deref(), Some("status_line_capture"));
    }
}

// ---- Pi and Antigravity ----

#[tokio::test]
async fn pi_is_signed_in_when_its_file_names_a_provider() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Pi).await;
    let read = async || {
        let record = record(&f.state, account.id).unwrap();
        let job = Job::Read {
            refresh_token: false,
        };
        run_operation(&f.state, record, job).await.unwrap();
        view(&f.state, account.id).unwrap()
    };
    assert_eq!(read().await.status, "signed_out");
    let stored = json!({"anthropic": {"key": "SECRET"}, "bad name!": {}});
    fs::write(
        Path::new(&account.storage_path).join("auth.json"),
        stored.to_string(),
    )
    .unwrap();
    let shown = read().await;
    assert_eq!(shown.status, "signed_in");
    assert_eq!(shown.plan.as_deref(), Some("anthropic"));
}

#[test]
fn agy_quota_is_read_from_its_own_models_windows() {
    let limits = gemini::parse_quota(
        "Gemini Models\tWeekly Limit Remaining\t23%\t2026-12-08T06:23:25Z\n\
         Gemini Models\tFive Hour Limit Remaining\t100%\t1970-01-01T00:00:00Z\n\
         Claude and GPT models\tWeekly Limit Remaining\t40%\t2026-11-26T12:55:41Z\n\
         not a quota line\n",
    );
    let (primary, secondary) = (limits.primary.unwrap(), limits.secondary.unwrap());
    assert_eq!(primary.used_percent, 0.0);
    assert!(primary.resets_at.is_none(), "not started, rather than 1970");
    assert_eq!(secondary.used_percent, 77.0);
    assert_eq!(secondary.resets_at, Some(json!(1796711005)));
    assert!(gemini::parse_quota("").primary.is_none());
}

#[tokio::test]
async fn agy_tells_signed_out_from_failed_and_its_diagnostics_stay_private() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Gemini).await;
    let home = PathBuf::from(&account.storage_path);
    let run = async |script: &str| {
        test_clients::install(&f.root, "agy", script);
        let record = record(&f.state, account.id).unwrap();
        run_operation(&f.state, record, Job::Usage).await.unwrap();
        view(&f.state, account.id).unwrap()
    };
    let shown = run("console.error('Error: Please sign in to view account usage. Launch it.'); process.exitCode = 1;").await;
    assert_eq!(shown.status, "signed_out");
    let shown = run("console.error('proxy refused, private-data'); process.exitCode = 1;").await;
    assert_eq!(shown.usage.unwrap().availability, "query_failed");
    let error = shown.error.unwrap();
    assert!(error.contains("exited with 1") && !error.contains("private-data"));
    let shown = run("console.log('No usage report')").await;
    assert_eq!(shown.usage.unwrap().availability, "not_reported");
    let shown = run("console.log('x'.repeat(100000))").await;
    assert!(shown.error.unwrap().contains("output limit"));

    let older = r"
if (process.argv[2] === 'usage') { console.error('Error: unknown subcommand: usage'); process.exitCode = 1; }
else console.log('Gemini Models\tFive Hour Limit Remaining\t60%\t1970-01-01T00:00:00Z');
";
    assert_eq!(run(older).await.status, "signed_out");
    fs::create_dir(home.join("antigravity-cli")).unwrap();
    let token = json!({"token": {"access_token": "secret"}, "id_token_email": "a@example.com"});
    fs::write(
        home.join("antigravity-cli/antigravity-oauth-token"),
        token.to_string(),
    )
    .unwrap();
    let shown = run(older).await;
    assert_eq!(shown.status, "signed_in");
    assert_eq!(shown.email.as_deref(), Some("a@example.com"));
    assert_eq!(shown.limits.unwrap().primary.unwrap().used_percent, 40.0);
}
