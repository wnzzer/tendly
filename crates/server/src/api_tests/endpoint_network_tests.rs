//! What Tendly's own balance and model queries send for an endpoint, over
//! stand-in endpoints and proxies, and that it is what a session would.
use super::*;
use crate::test_clients::{Asked, web};

fn models() -> Value {
    json!({"data": [{"id": "fixture-model"}]})
}
fn literal(value: &str) -> Value {
    json!({"kind": "literal", "value": value})
}
/// Nothing of the shell the tests run in decides where a request goes.
fn no_proxy_at_all(mut environment: Value) -> Value {
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        environment[name] = json!({"kind": "unset"});
    }
    environment
}
async fn secret(f: &Fixture, name: &str, value: &str) -> Value {
    let path = format!("/api/secrets/{name}");
    let (status, _) = call(f.app(), "PUT", &path, json!({"value": value})).await;
    assert_eq!(status, StatusCode::OK);
    json!({"kind": "secret_ref", "reference": format!("env:{name}")})
}
async fn create(f: &Fixture, provider: &str, fields: Value) -> String {
    let mut body = json!({"name": "network", "provider": provider});
    for (key, value) in fields.as_object().unwrap() {
        body[key] = value.clone();
    }
    let (status, profile) = call(f.app(), "POST", "/api/endpoint-profiles", body).await;
    assert_eq!(status, StatusCode::CREATED, "{profile}");
    profile["id"].as_str().unwrap().to_owned()
}
async fn list(f: &Fixture, id: &str) -> (StatusCode, Value) {
    let path = format!("/api/endpoint-profiles/{id}/models");
    call(f.app(), "GET", &path, Value::Null).await
}
async fn check(f: &Fixture, provider: &str, fields: Value) -> (StatusCode, Value) {
    let mut profile = json!({"name": "network", "provider": provider});
    for (key, value) in fields.as_object().unwrap() {
        profile[key] = value.clone();
    }
    let body = json!({"profile": profile, "models": ["fixture-model"]});
    call(f.app(), "POST", "/api/endpoint-profiles/probe-models", body).await
}
/// Save a balance query for `url` and run it.
async fn balance(f: &Fixture, id: &str, url: &str) -> Value {
    let path = format!("/api/endpoint-profiles/{id}/balance");
    let config = json!({"unit": {"kind": "percentage"}, "query_url": url,
        "auth": {"kind": "header", "name": "X-Key", "value": "{key}"},
        "script": "return {value: (await ctx.request()).left};"});
    let (status, view) = call(f.app(), "PUT", &path, config).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (status, view) = call(f.app(), "POST", &format!("{path}/query"), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    view
}
fn taken(asked: &std::sync::Mutex<Vec<Asked>>) -> Vec<Asked> {
    std::mem::take(&mut asked.lock().unwrap())
}

#[tokio::test]
async fn a_proxy_in_the_environment_carries_every_query_where_a_session_reads_it() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let mut answer = models();
    answer["left"] = json!(40);
    let (named, through_named) = web(200, answer.clone()).await;
    let (saved, through_saved) = web(200, answer).await;
    let key = secret(&f, "TENDLY_SECRET_NET", "fixture-key").await;
    // Claude Code reads the lowercase name first, and a launch puts the saved
    // proxy there too: only the same name replaces it.
    for (name, proxy_url, named_counts) in [
        ("https_proxy", Some(&saved), true),
        ("HTTPS_PROXY", Some(&saved), false),
        ("HTTPS_PROXY", None, true),
    ] {
        let mut fields = json!({
            "endpoint_url": "http://gateway.invalid", "proxy_url": proxy_url,
            "environment": {"ANTHROPIC_API_KEY": key},
        });
        if proxy_url.is_none() {
            fields["environment"] = no_proxy_at_all(fields["environment"].take());
        }
        fields["environment"][name] = literal(&named);
        let id = create(&f, "claude_code", fields.clone()).await;
        assert_eq!(list(&f, &id).await.0, StatusCode::OK);
        assert_eq!(check(&f, "claude_code", fields).await.1[0]["status"], "ok");
        let view = balance(&f, &id, "http://billing.invalid/left").await;
        assert_eq!(view["reading"]["value"], "40", "{view}");
        let (used, other) = if named_counts {
            (&through_named, &through_saved)
        } else {
            (&through_saved, &through_named)
        };
        let asked = taken(used);
        let uris: Vec<_> = asked.iter().map(|asked| asked.uri.as_str()).collect();
        assert_eq!(
            uris,
            [
                "http://gateway.invalid/v1/models",
                "http://gateway.invalid/v1/messages",
                "http://billing.invalid/left"
            ]
        );
        assert!(taken(other).is_empty());
    }

    // The saved proxy alone still carries them all.
    let fields = json!({"endpoint_url": "http://gateway.invalid", "proxy_url": saved,
        "secret_ref": "env:TENDLY_SECRET_NET"});
    let id = create(&f, "claude_code", fields.clone()).await;
    assert_eq!(list(&f, &id).await.0, StatusCode::OK);
    assert_eq!(check(&f, "claude_code", fields).await.1[0]["status"], "ok");
    balance(&f, &id, "http://billing.invalid/left").await;
    assert_eq!(taken(&through_saved).len(), 3);
}

#[tokio::test]
async fn an_exempt_or_removed_proxy_leaves_the_query_direct() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let mut answer = models();
    answer["left"] = json!(40);
    let (gateway, direct) = web(200, answer.clone()).await;
    let (proxy, proxied) = web(200, answer).await;
    secret(&f, "TENDLY_SECRET_NET", "fixture-key").await;
    for (environment, goes_direct) in [
        (
            json!({"HTTPS_PROXY": literal(&proxy), "NO_PROXY": literal("127.0.0.1")}),
            true,
        ),
        (
            json!({"HTTPS_PROXY": literal(&proxy), "no_proxy": literal("a.test, 127.0.0.1")}),
            true,
        ),
        (
            json!({"HTTPS_PROXY": literal(&proxy), "NO_PROXY": literal("other.test")}),
            false,
        ),
        (json!({"NO_PROXY": literal("127.0.0.1")}), true),
        (no_proxy_at_all(json!({})), true),
        // The saved proxy is still under the lowercase names.
        (
            json!({"HTTP_PROXY": {"kind": "unset"}, "HTTPS_PROXY": {"kind": "unset"}, "ALL_PROXY": {"kind": "unset"}}),
            false,
        ),
    ] {
        let fields = json!({"endpoint_url": gateway, "proxy_url": proxy,
            "secret_ref": "env:TENDLY_SECRET_NET", "environment": environment});
        let id = create(&f, "claude_code", fields.clone()).await;
        assert_eq!(list(&f, &id).await.0, StatusCode::OK);
        assert_eq!(check(&f, "claude_code", fields).await.1[0]["status"], "ok");
        balance(&f, &id, &format!("{gateway}/left")).await;
        let counts = (taken(&direct).len(), taken(&proxied).len());
        let expected = if goes_direct { (3, 0) } else { (0, 3) };
        assert_eq!(counts, expected, "{environment}");
    }
}

#[tokio::test]
async fn a_key_kept_in_the_environment_authenticates_balance_and_models() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let mut answer = models();
    answer["left"] = json!(40);
    let (gateway, asked) = web(200, answer).await;
    let reference = secret(&f, "TENDLY_SECRET_NET", "fixture-key").await;
    for (provider, name, header, sent) in [
        (
            "claude_code",
            "ANTHROPIC_AUTH_TOKEN",
            "authorization",
            "Bearer fixture-key",
        ),
        (
            "claude_code",
            "ANTHROPIC_API_KEY",
            "x-api-key",
            "fixture-key",
        ),
        (
            "codex",
            "OPENAI_API_KEY",
            "authorization",
            "Bearer fixture-key",
        ),
        ("gemini", "GEMINI_API_KEY", "x-goog-api-key", "fixture-key"),
    ] {
        let fields = json!({"endpoint_url": gateway, "environment": no_proxy_at_all(json!({name: reference}))});
        let id = create(&f, provider, fields.clone()).await;
        assert_eq!(list(&f, &id).await.0, StatusCode::OK, "{name}");
        assert_eq!(
            check(&f, provider, fields).await.1[0]["status"],
            "ok",
            "{name}"
        );
        let view = balance(&f, &id, &format!("{gateway}/left")).await;
        assert_eq!(view["reading"]["value"], "40", "{view}");
        let asked = taken(&asked);
        assert_eq!(asked.len(), 3);
        assert_eq!(asked[0].header(header), Some(sent));
        assert_eq!(asked[1].header(header), Some(sent));
        assert_eq!(asked[2].header("x-key"), Some("fixture-key"));
        assert!(
            asked[2].header(header).is_none(),
            "only where the query puts it"
        );
    }
}

#[tokio::test]
async fn a_missing_key_reference_names_only_the_variable_and_sends_nothing() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (gateway, asked) = web(200, models()).await;
    let fields = json!({"endpoint_url": gateway, "environment": {
        "ANTHROPIC_AUTH_TOKEN": {"kind": "secret_ref", "reference": "env:TENDLY_SECRET_GONE"}}});
    let id = create(&f, "claude_code", fields.clone()).await;
    let view = balance(&f, &id, &format!("{gateway}/left")).await;
    let expected = "Secret reference for ANTHROPIC_AUTH_TOKEN is not configured on the server";
    assert_eq!(view["error"], expected);
    let (status, body) = list(&f, &id).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains(expected), "{body}");
    let (status, body) = check(&f, "claude_code", fields).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains(expected), "{body}");
    assert!(taken(&asked).is_empty());
}

/// Claude Code sends a key variable in its own header, to `ANTHROPIC_BASE_URL`
/// (checked against 2.1.358): where an endpoint has one key, what a launch
/// leaves in those variables is what the queries must send.
#[tokio::test]
async fn queries_send_what_a_claude_session_with_one_key_would() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (saved, at_saved) = web(200, models()).await;
    let (env, at_env) = web(200, models()).await;
    secret(&f, "TENDLY_SECRET_SAVED", "saved-key").await;
    let api = secret(&f, "TENDLY_SECRET_API", "env-api-key").await;
    let token = secret(&f, "TENDLY_SECRET_TOKEN", "env-token").await;
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let bearer = json!({"name": "Authorization", "value": "Bearer {key}"});
    for fields in [
        // An address with no key.
        json!({"environment": {"ANTHROPIC_BASE_URL": literal(&env)}}),
        // A saved key, with the saved address or the environment's alone.
        json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED"}),
        json!({"secret_ref": "env:TENDLY_SECRET_SAVED",
            "environment": {"ANTHROPIC_BASE_URL": literal(&env)}}),
        json!({"secret_ref": "env:TENDLY_SECRET_SAVED", "key_header": bearer,
            "environment": {"ANTHROPIC_BASE_URL": literal(&env)}}),
        // Saved together, and the same address named again.
        json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED",
            "environment": {"ANTHROPIC_BASE_URL": literal(&format!("{saved}/"))}}),
        // A key in the environment, with either.
        json!({"endpoint_url": saved, "environment": {"ANTHROPIC_API_KEY": api}}),
        json!({"environment": {"ANTHROPIC_AUTH_TOKEN": token, "ANTHROPIC_BASE_URL": literal(&env)}}),
    ] {
        let mut fields = fields;
        fields["environment"] =
            no_proxy_at_all(fields.get("environment").cloned().unwrap_or(json!({})));
        let id = create(&f, "claude_code", fields.clone()).await;
        let session = f
            .state
            .store
            .create_session_with_profile(
                workspace.id,
                ProviderKind::ClaudeCode,
                "session",
                Some(id.parse().unwrap()),
            )
            .unwrap();
        let spec = launch::build(&f.state, &session, f.path.join("repo")).unwrap();
        let key = spec.env.get("ANTHROPIC_API_KEY").cloned();
        let bearer = spec
            .env
            .get("ANTHROPIC_AUTH_TOKEN")
            .map(|token| format!("Bearer {token}"));
        assert_eq!(list(&f, &id).await.0, StatusCode::OK, "{fields}");
        assert_eq!(
            check(&f, "claude_code", fields.clone()).await.1[0]["status"],
            "ok"
        );
        let (used, other) = if spec.env["ANTHROPIC_BASE_URL"].starts_with(&env) {
            (taken(&at_env), taken(&at_saved))
        } else {
            (taken(&at_saved), taken(&at_env))
        };
        assert_eq!((used.len(), other.len()), (2, 0), "{fields}");
        for asked in used {
            assert_eq!(asked.header("x-api-key"), key.as_deref(), "{fields}");
            assert_eq!(asked.header("authorization"), bearer.as_deref(), "{fields}");
        }
    }
}

#[tokio::test]
async fn a_codex_address_without_a_key_changes_nothing_and_with_one_keeps_it() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (env, at_env) = web(200, models()).await;
    let (saved, at_saved) = web(200, models()).await;
    secret(&f, "TENDLY_SECRET_SAVED", "saved-key").await;
    let key = secret(&f, "TENDLY_SECRET_ENV", "env-key").await;
    crate::test_clients::codex(
        &f.state.state_dir,
        &json!({"model/list": {"data": [{"id": "built-in", "model": "built-in", "displayName": "Built in"}]}}),
    );
    let id = create(
        &f,
        "codex",
        json!({"environment": no_proxy_at_all(json!({"OPENAI_BASE_URL": literal(&env)}))}),
    )
    .await;
    let _ = list(&f, &id).await;
    assert!(
        taken(&at_env).is_empty(),
        "Codex itself reads no address there"
    );
    let both = no_proxy_at_all(json!({"OPENAI_BASE_URL": literal(&env), "OPENAI_API_KEY": key}));
    let id = create(&f, "codex", json!({"environment": both})).await;
    assert_eq!(list(&f, &id).await.0, StatusCode::OK);
    assert_eq!(
        taken(&at_env)[0].header("authorization"),
        Some("Bearer env-key")
    );
    // A saved endpoint and key are a pair of their own beside those two.
    let fields = json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED", "environment": both});
    let id = create(&f, "codex", fields).await;
    assert_eq!(list(&f, &id).await.0, StatusCode::OK);
    assert_eq!(
        taken(&at_saved)[0].header("authorization"),
        Some("Bearer saved-key")
    );
    assert!(taken(&at_env).is_empty());
}

#[tokio::test]
async fn a_saved_key_comes_first_and_no_other_goes_with_it() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let mut answer = models();
    answer["left"] = json!(40);
    let (gateway, asked) = web(200, answer).await;
    secret(&f, "TENDLY_SECRET_SAVED", "saved-key").await;
    let other = secret(&f, "TENDLY_SECRET_OTHER", "other-key").await;
    let unset = json!({"kind": "unset"});
    for (provider, environment) in [
        ("claude_code", json!({"ANTHROPIC_API_KEY": other})),
        ("claude_code", json!({"ANTHROPIC_AUTH_TOKEN": other})),
        ("claude_code", json!({"ANTHROPIC_API_KEY": unset})),
        ("codex", json!({"OPENAI_API_KEY": other})),
        ("codex", json!({"OPENAI_API_KEY": unset})),
        ("gemini", json!({"GEMINI_API_KEY": other})),
    ] {
        let fields = json!({"endpoint_url": gateway, "secret_ref": "env:TENDLY_SECRET_SAVED",
            "environment": no_proxy_at_all(environment)});
        let id = create(&f, provider, fields.clone()).await;
        assert_eq!(list(&f, &id).await.0, StatusCode::OK, "{fields}");
        assert_eq!(
            check(&f, provider, fields.clone()).await.1[0]["status"],
            "ok"
        );
        balance(&f, &id, &format!("{gateway}/left")).await;
        let asked = taken(&asked);
        assert_eq!(asked.len(), 3);
        for asked in &asked {
            let sent = format!(
                "{:?}",
                asked
                    .headers
                    .values()
                    .map(|v| v.to_str().unwrap())
                    .collect::<Vec<_>>()
            );
            assert!(
                sent.contains("saved-key") && !sent.contains("other-key"),
                "{fields} {sent}"
            );
        }
    }
    // Two keys in the environment: the one the client prefers, alone.
    let both = no_proxy_at_all(json!({"ANTHROPIC_AUTH_TOKEN": other,
        "ANTHROPIC_API_KEY": secret(&f, "TENDLY_SECRET_THIRD", "third-key").await}));
    let id = create(
        &f,
        "claude_code",
        json!({"endpoint_url": gateway, "environment": both}),
    )
    .await;
    assert_eq!(list(&f, &id).await.0, StatusCode::OK);
    let asked = taken(&asked);
    assert_eq!(asked[0].header("authorization"), Some("Bearer other-key"));
    assert!(asked[0].header("x-api-key").is_none());
}

#[tokio::test]
async fn a_key_is_never_sent_to_an_address_that_came_with_another() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (saved, at_saved) = web(200, models()).await;
    let (env, at_env) = web(200, models()).await;
    secret(&f, "TENDLY_SECRET_SAVED", "saved-key").await;
    let key = secret(&f, "TENDLY_SECRET_ENV", "env-key").await;
    let claude =
        no_proxy_at_all(json!({"ANTHROPIC_BASE_URL": literal(&env), "ANTHROPIC_AUTH_TOKEN": key}));
    let gemini =
        no_proxy_at_all(json!({"GOOGLE_GEMINI_BASE_URL": literal(&env), "GEMINI_API_KEY": key}));
    let codex = no_proxy_at_all(json!({"OPENAI_BASE_URL": literal(&env), "OPENAI_API_KEY": key}));
    let unset = json!({"kind": "unset"});
    let pair = |environment: Value| {
        json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED",
            "environment": no_proxy_at_all(environment)})
    };
    for (provider, fields) in [
        (
            "claude_code",
            json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED", "environment": claude}),
        ),
        (
            "claude_code",
            json!({"secret_ref": "env:TENDLY_SECRET_SAVED", "environment": claude}),
        ),
        (
            "gemini",
            json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED", "environment": gemini}),
        ),
        // No other key is needed for that: the saved one belongs to the saved
        // address, whether the environment names another or takes it away.
        (
            "claude_code",
            pair(json!({"ANTHROPIC_BASE_URL": literal(&env), "ANTHROPIC_API_KEY": unset})),
        ),
        (
            "claude_code",
            pair(json!({"ANTHROPIC_BASE_URL": literal(&env)})),
        ),
        ("claude_code", pair(json!({"ANTHROPIC_BASE_URL": unset}))),
        (
            "claude_code",
            json!({"endpoint_url": saved, "environment": no_proxy_at_all(json!({
            "ANTHROPIC_BASE_URL": unset, "ANTHROPIC_API_KEY": literal("env-key")}))}),
        ),
        (
            "gemini",
            pair(json!({"GOOGLE_GEMINI_BASE_URL": literal(&env)})),
        ),
        // Codex goes to the saved address, which this key did not come with.
        (
            "codex",
            json!({"endpoint_url": saved, "environment": codex}),
        ),
    ] {
        let id = create(&f, provider, fields.clone()).await;
        let (status, body) = list(&f, &id).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{fields}");
        assert!(body.to_string().contains("wrong address"), "{body}");
        assert_eq!(check(&f, provider, fields).await.0, StatusCode::BAD_REQUEST);
    }
    assert!(taken(&at_saved).is_empty() && taken(&at_env).is_empty());
}

#[tokio::test]
async fn an_address_kept_as_a_secret_is_used_and_never_told() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (gateway, asked) = web(200, models()).await;
    let address = secret(
        &f,
        "TENDLY_SECRET_ADDRESS",
        &format!("{gateway}/private-tenant"),
    )
    .await;
    let key = secret(&f, "TENDLY_SECRET_NET", "fixture-key").await;
    let fields = json!({"environment": no_proxy_at_all(
        json!({"ANTHROPIC_BASE_URL": address, "ANTHROPIC_API_KEY": key}))});
    let id = create(&f, "claude_code", fields.clone()).await;
    let saved = list(&f, &id).await;
    let cached = list(&f, &id).await;
    let mut draft = fields.clone();
    draft["name"] = json!("draft");
    draft["provider"] = json!("claude_code");
    let drafted = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles/discover-models",
        draft.clone(),
    )
    .await;
    let checked = check(&f, "claude_code", fields).await;
    let plan = call(f.app(), "POST", "/api/endpoint-profiles/probe-plan", draft).await;
    for (status, body) in [&saved, &cached, &drafted, &checked, &plan] {
        assert_eq!(*status, StatusCode::OK, "{body}");
        let text = body.to_string();
        assert!(
            !text.contains("private-tenant") && !text.contains(&gateway),
            "{text}"
        );
    }
    assert_eq!(saved.1["source_url"], "environment:ANTHROPIC_BASE_URL");
    let uris: Vec<_> = taken(&asked).into_iter().map(|asked| asked.uri).collect();
    assert_eq!(
        uris,
        [
            "/private-tenant/v1/models",
            "/private-tenant/v1/models",
            "/private-tenant/v1/messages"
        ]
    );
}

/// A key typed as a plain value, through the routes a person's client uses.
#[tokio::test]
async fn a_key_written_out_works_and_is_kept_only_as_a_reference() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let mut answer = models();
    answer["left"] = json!(40);
    let (gateway, asked) = web(200, answer).await;
    for (provider, name, header, prefix) in [
        (
            "claude_code",
            "ANTHROPIC_AUTH_TOKEN",
            "authorization",
            "Bearer ",
        ),
        ("codex", "OPENAI_API_KEY", "authorization", "Bearer "),
        ("gemini", "GEMINI_API_KEY", "x-goog-api-key", ""),
    ] {
        let written = |key: &str| {
            json!({"name": "written", "provider": provider, "endpoint_url": gateway,
            "environment": no_proxy_at_all(json!({name: literal(key)}))})
        };
        // A draft is asked about without storing anything.
        let before = crate::secrets::list(&f.state.state_dir).len();
        let draft = written("draft-key");
        let (status, body) = call(
            f.app(),
            "POST",
            "/api/endpoint-profiles/discover-models",
            draft.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(!body.to_string().contains("draft-key"));
        let (_, body) = check(&f, provider, draft).await;
        assert_eq!(body[0]["status"], "ok", "{body}");
        assert!(!body.to_string().contains("draft-key"));
        assert_eq!(crate::secrets::list(&f.state.state_dir).len(), before);
        let drafts = taken(&asked);
        assert_eq!(drafts.len(), 2);
        for asked in drafts {
            assert_eq!(
                asked.header(header),
                Some(format!("{prefix}draft-key").as_str())
            );
        }

        // Saved, then replaced: a reference each time, and the newer key counts.
        let id = create(&f, provider, written("first-key")).await;
        let path = format!("/api/endpoint-profiles/{id}");
        for key in ["first-key", "second-key"] {
            if key == "second-key" {
                let change = json!({"environment": written(key)["environment"]});
                let (status, body) = call(f.app(), "PATCH", &path, change).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                assert!(!body.to_string().contains(key));
            }
            let (_, shown) = call(f.app(), "GET", &path, Value::Null).await;
            assert_eq!(shown["environment"][name]["kind"], "secret_ref");
            assert!(!shown.to_string().contains(key));
            assert_eq!(list(&f, &id).await.0, StatusCode::OK);
            let view = balance(&f, &id, &format!("{gateway}/left")).await;
            assert_eq!(view["reading"]["value"], "40", "{view}");
            let asked = taken(&asked);
            assert_eq!(
                asked[0].header(header),
                Some(format!("{prefix}{key}").as_str())
            );
            assert_eq!(asked[1].header("x-key"), Some(key));
        }
    }
    // Any other name that looks like a secret still needs a reference.
    let (status, _) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({"name": "other", "provider": "codex",
        "environment": {"OTHER_API_KEY": literal("x")}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// An endpoint that names a key not set yet must not come to use another's.
#[tokio::test]
async fn a_key_written_out_never_answers_for_a_name_already_referred_to() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (other, at_other) = web(200, models()).await;
    let id = create(&f, "codex", json!({"endpoint_url": other, "environment": no_proxy_at_all(json!({
        "OPENAI_API_KEY": {"kind": "secret_ref", "reference": "env:TENDLY_SECRET_RELAY_OPENAI_API_KEY"}}))})).await;
    let relay = |key: String| {
        let app = f.app();
        async move {
            let body = json!({"name": "Relay", "provider": "codex", "endpoint_url": "http://relay.invalid",
                "environment": {"OPENAI_API_KEY": literal(&key)}});
            let (status, saved) = call(app, "POST", "/api/endpoint-profiles", body).await;
            assert_eq!(status, StatusCode::CREATED, "{saved}");
            let reference = saved["environment"]["OPENAI_API_KEY"]["reference"]
                .as_str()
                .unwrap()
                .to_owned();
            (reference, key)
        }
    };
    // Saved at once under one name: each keeps its own key.
    let saved =
        futures_util::future::join_all((0..8).map(|n| relay(format!("relay-key-{n}")))).await;
    for (reference, key) in &saved {
        assert_eq!(
            &crate::secrets::resolve_reference(&f.state.state_dir, reference).unwrap(),
            key
        );
    }
    assert_eq!(list(&f, &id).await.0, StatusCode::BAD_REQUEST);
    assert!(taken(&at_other).is_empty());
}

#[tokio::test]
async fn a_change_to_an_endpoint_deleted_meanwhile_fails_and_keeps_no_key() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    secret(&f, "TENDLY_SECRET_KEPT", "kept").await;
    let id = create(&f, "codex", json!({"endpoint_url": "http://relay.invalid"}))
        .await
        .parse()
        .unwrap();
    let mut profile = f.state.store.get_endpoint_profile(id).unwrap().unwrap();
    profile.environment =
        serde_json::from_value(json!({"OPENAI_API_KEY": literal("new-key")})).unwrap();
    assert!(f.state.store.delete_endpoint_profile(id).unwrap());
    let before = crate::secrets::list(&f.state.state_dir);
    assert!(
        crate::profile_routes::save_changed(&f.state, &mut profile)
            .await
            .is_err()
    );
    assert_eq!(crate::secrets::list(&f.state.state_dir), before);
    assert!(f.state.store.get_endpoint_profile(id).unwrap().is_none());
}

/// Name by name, what a session is started with is what the queries go by.
#[tokio::test]
async fn proxy_variables_are_those_a_launch_leaves() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let (saved, named) = ("http://127.0.0.1:1002", literal("http://127.0.0.1:1001"));
    let unset = json!({"kind": "unset"});
    const NAMES: [&str; 8] = [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ];
    for provider in ["claude_code", "codex"] {
        for proxy_url in [None, Some(saved)] {
            for environment in [
                json!({}),
                json!({"HTTPS_PROXY": named}),
                json!({"https_proxy": named}),
                json!({"HTTPS_PROXY": unset}),
                json!({"https_proxy": unset, "HTTP_PROXY": named}),
                json!({"NO_PROXY": literal("a.test"), "all_proxy": unset}),
            ] {
                let fields = json!({"endpoint_url": "http://gateway.invalid", "proxy_url": proxy_url, "environment": environment});
                let id = create(&f, provider, fields.clone()).await.parse().unwrap();
                let profile = f.state.store.get_endpoint_profile(id).unwrap().unwrap();
                let session = f
                    .state
                    .store
                    .create_session_with_profile(
                        workspace.id,
                        profile.provider,
                        "session",
                        Some(id),
                    )
                    .unwrap();
                let spec = launch::build(&f.state, &session, f.path.join("repo")).unwrap();
                let network =
                    crate::endpoint_network::Network::of(&f.state.state_dir, &profile).unwrap();
                let mut queried: std::collections::BTreeMap<_, _> = network.variables().collect();
                for name in NAMES {
                    let launched = match spec.env.get(name) {
                        Some(value) => Some(Some(value.as_str())),
                        None => spec
                            .env_remove
                            .iter()
                            .any(|removed| removed == name)
                            .then_some(None),
                    };
                    assert_eq!(queried.remove(name), launched, "{provider} {name} {fields}");
                }
            }
        }
    }
}

#[tokio::test]
async fn saving_other_settings_drops_what_the_earlier_ones_read() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (gateway, _) = web(200, json!({"data": [{"id": "from-direct"}], "left": 40})).await;
    let (proxy, _) = web(200, json!({"data": [{"id": "from-proxy"}], "left": 70})).await;
    let key = secret(&f, "TENDLY_SECRET_NET", "fixture-key").await;
    let id = create(&f, "claude_code", json!({"endpoint_url": gateway,
        "environment": {"ANTHROPIC_API_KEY": key, "http_proxy": {"kind": "unset"}, "https_proxy": {"kind": "unset"}, "all_proxy": {"kind": "unset"}, "HTTP_PROXY": {"kind": "unset"}, "ALL_PROXY": {"kind": "unset"}, "HTTPS_PROXY": {"kind": "unset"}}})).await;
    let path = format!("/api/endpoint-profiles/{id}");
    assert_eq!(list(&f, &id).await.1["models"][0]["id"], "from-direct");
    balance(&f, &id, &format!("{gateway}/left")).await;

    // Something the queries do not use: the reading stands.
    let same = json!({"environment": {"ANTHROPIC_API_KEY": key, "http_proxy": {"kind": "unset"}, "https_proxy": {"kind": "unset"}, "all_proxy": {"kind": "unset"}, "HTTP_PROXY": {"kind": "unset"}, "ALL_PROXY": {"kind": "unset"}, "HTTPS_PROXY": {"kind": "unset"}, "OTHER": literal("1")}});
    assert_eq!(call(f.app(), "PATCH", &path, same).await.0, StatusCode::OK);
    let (_, view) = call(f.app(), "GET", &format!("{path}/balance"), Value::Null).await;
    assert_eq!(view["reading"]["value"], "40");

    let changed = json!({"environment": {"ANTHROPIC_API_KEY": key, "https_proxy": literal(&proxy), "no_proxy": literal("other.test")}});
    assert_eq!(
        call(f.app(), "PATCH", &path, changed).await.0,
        StatusCode::OK
    );
    let (_, view) = call(f.app(), "GET", &format!("{path}/balance"), Value::Null).await;
    assert!(
        view["reading"].is_null() && view["config"].is_object(),
        "{view}"
    );
    let (_, view) = call(
        f.app(),
        "POST",
        &format!("{path}/balance/query"),
        Value::Null,
    )
    .await;
    assert_eq!(view["reading"]["value"], "70", "no cooldown from before");
    assert_eq!(list(&f, &id).await.1["models"][0]["id"], "from-proxy");

    // The value behind an unchanged reference counts too.
    let profile = f
        .state
        .store
        .get_endpoint_profile(id.parse().unwrap())
        .unwrap()
        .unwrap();
    let before = crate::endpoint_health::Key::new(&f.state, &profile);
    secret(&f, "TENDLY_SECRET_NET", "another-key").await;
    assert_ne!(before, crate::endpoint_health::Key::new(&f.state, &profile));
}

/// A worker's reports go straight to Tendly on this machine, on loopback and
/// where it is bound to another of the machine's addresses, whatever proxy and
/// exemptions its endpoint has. The whole way: the endpoint as saved, the
/// environment its launch gets, and the relay started with that.
#[tokio::test]
async fn a_worker_behind_a_proxy_still_reaches_tendly_here() {
    use crate::mcp::tests::{RELAY_CHILD, own_address};
    let heard = json!({"content": [{"type": "text", "text": "heard"}]});
    // The IPv6 loopback where this machine has one.
    let six: std::net::IpAddr = std::net::Ipv6Addr::LOCALHOST.into();
    let six = std::net::TcpListener::bind((six, 0)).is_ok().then_some(six);
    let addresses = [
        Some(std::net::Ipv4Addr::LOCALHOST.into()),
        six,
        own_address(),
    ];
    for address in addresses.into_iter().flatten() {
        let (tendly, reported) = crate::test_clients::web_at(address, 200, heard.clone()).await;
        let (proxy, through_proxy) = web(502, json!({})).await;
        let bound = tendly.strip_prefix("http://").unwrap().parse().unwrap();
        let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        // The same state where the workers find it: listening at that address.
        let mut listening = f.state.clone();
        listening.security = crate::security::Security::for_test(bound, None);
        let workspace = register(&f).await;
        for fields in [
            json!({"proxy_url": proxy}),
            json!({"proxy_url": proxy, "environment": {"NO_PROXY": literal("internal.test")}}),
            json!({"environment": {"HTTP_PROXY": literal(&proxy), "HTTPS_PROXY": literal(&proxy),
                "NO_PROXY": literal("internal.test,.corp.test")}}),
            json!({"environment": {"http_proxy": literal(&proxy), "all_proxy": literal(&proxy),
                "no_proxy": literal("internal.test")}}),
        ] {
            for provider in ["claude_code", "codex", "gemini", "pi"] {
                let mut fields = fields.clone();
                fields["environment"]["FIXTURE_ENDPOINT"] = literal("1");
                let id = create(&f, provider, fields.clone()).await;
                let path = format!("/api/workspaces/{workspace}/sessions");
                let wanted =
                    json!({"title": "worker", "provider": provider, "endpoint_profile_id": id});
                let (status, created) = call(f.app(), "POST", &path, wanted).await;
                assert_eq!(status, StatusCode::CREATED, "{created}");
                let session = created["id"].as_str().unwrap().parse().unwrap();
                let session = f.state.store.get_session(session).unwrap().unwrap();
                let spec = launch::build(&listening, &session, f.path.join("repo")).unwrap();
                assert_eq!(spec.env["TENDLY_URL"], tendly);
                assert!(spec.env.values().any(|value| *value == proxy), "{fields}");
                let mut relay = tokio::process::Command::new(std::env::current_exe().unwrap());
                relay.args([
                    "--exact",
                    "mcp::tests::the_relay_of_a_launch",
                    "--nocapture",
                ]);
                for name in &spec.env_remove {
                    relay.env_remove(name);
                }
                let output = relay
                    .envs(&spec.env)
                    .env(RELAY_CHILD, "1")
                    .output()
                    .await
                    .unwrap();
                let said = String::from_utf8_lossy(&output.stdout);
                assert!(
                    output.status.success() && said.contains("1 passed"),
                    "{provider} {address} {fields}: {said}{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let asked = taken(&reported);
                assert_eq!(asked.len(), 1);
                assert_eq!(asked[0].uri, "/api/agent/call");
                assert_eq!(
                    asked[0].header("authorization"),
                    Some(format!("Bearer {}", spec.env["TENDLY_AGENT_TOKEN"]).as_str())
                );
                assert!(taken(&through_proxy).is_empty(), "{provider} {fields}");
            }
        }
    }
}

/// Tendly bound to the IPv6 loopback alone, or to every address over IPv6, is
/// reached at the address a worker is given, and answers to it.
#[tokio::test]
async fn tendly_on_ipv6_answers_where_its_workers_are_sent() {
    for bound in ["[::1]:0", "[::]:0"] {
        let Ok(listener) = tokio::net::TcpListener::bind(bound).await else {
            eprintln!("skipped: this machine cannot bind {bound}");
            continue;
        };
        let address = listener.local_addr().unwrap();
        let mut f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        let token = Some("secret".to_owned());
        f.state.security = crate::security::Security::new(address, token).unwrap();
        let url = f.state.security.local_url();
        assert_eq!(url, format!("http://[::1]:{}", address.port()));
        let app = f.app();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let ask = client.get(format!("{url}/api/sessions"));
        let answer = ask.bearer_auth("secret").send().await.unwrap();
        assert_eq!(answer.status(), 200, "{bound}");
        server.abort();
    }
}

/// An endpoint whose key and address do not go together cannot list its models,
/// and still runs: it is not called unusable, and only a ticket that names a
/// model nobody can confirm is refused, with the reason.
#[tokio::test]
async fn an_unpaired_address_is_no_reason_to_call_the_endpoint_unusable() {
    use super::orchestrator_tests::{brain_with_token, ticket};
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (_, token) = brain_with_token(&f).await;
    secret(&f, "TENDLY_SECRET_NET", "fixture-key").await;
    let id = create(
        &f,
        "claude_code",
        json!({"endpoint_url": "http://saved.invalid", "secret_ref": "env:TENDLY_SECRET_NET",
            "environment": {"ANTHROPIC_BASE_URL": literal("http://other.invalid")}}),
    )
    .await;
    let plan = async |model: Value| {
        let mut input = ticket(&f, "A", &[], "conclusion");
        input["provider"] = json!("claude_code");
        input["endpoint_id"] = json!(id);
        input["model"] = model;
        let arguments = json!({"action": "plan", "title": "Work", "tickets": [input]});
        super::agent_roles_tests::agent_call(&f, &token, "tendly_ticket", arguments).await
    };
    let said = plan(json!("fixture-model")).await;
    assert_eq!(said["isError"], true, "{said}");
    let text = said["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("ANTHROPIC_BASE_URL") && text.contains("wrong address"),
        "{text}"
    );
    let said = plan(Value::Null).await;
    assert_ne!(said["isError"], true, "{said}");
    let (_, listed) = call(f.app(), "GET", "/api/endpoint-profiles", Value::Null).await;
    let found = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == json!(id));
    assert_eq!(found.unwrap()["usable"], true, "{listed}");
}
