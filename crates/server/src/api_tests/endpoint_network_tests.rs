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
    for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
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
async fn a_proxy_in_the_environment_carries_every_query_before_the_saved_one() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let mut answer = models();
    answer["left"] = json!(40);
    let (named, through_named) = web(200, answer.clone()).await;
    let (saved, through_saved) = web(200, answer).await;
    let key = secret(&f, "TENDLY_SECRET_NET", "fixture-key").await;
    for name in ["HTTPS_PROXY", "https_proxy"] {
        let fields = json!({
            "endpoint_url": "http://gateway.invalid", "proxy_url": saved,
            "environment": {name: literal(&named), "ANTHROPIC_API_KEY": key},
        });
        let id = create(&f, "claude_code", fields.clone()).await;
        assert_eq!(list(&f, &id).await.0, StatusCode::OK);
        assert_eq!(check(&f, "claude_code", fields).await.1[0]["status"], "ok");
        let view = balance(&f, &id, "http://billing.invalid/left").await;
        assert_eq!(view["reading"]["value"], "40", "{view}");
        let asked = taken(&through_named);
        let uris: Vec<_> = asked.iter().map(|asked| asked.uri.as_str()).collect();
        assert_eq!(
            uris,
            [
                "http://gateway.invalid/v1/models",
                "http://gateway.invalid/v1/messages",
                "http://billing.invalid/left"
            ]
        );
        assert!(taken(&through_saved).is_empty());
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
    let unset = json!({"kind": "unset"});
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
        (
            json!({"HTTP_PROXY": unset, "HTTPS_PROXY": unset, "ALL_PROXY": unset}),
            true,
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

/// Claude Code sends each key variable it has in its own header, to
/// `ANTHROPIC_BASE_URL` (checked against 2.1.358): so what a launch leaves in
/// those variables is what the queries must send.
#[tokio::test]
async fn queries_send_what_a_claude_session_would_whatever_is_set_together() {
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
        // A saved key with an address, a key of its own name, and another.
        json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED"}),
        json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED",
            "environment": {"ANTHROPIC_BASE_URL": literal(&env)}}),
        json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED",
            "environment": {"ANTHROPIC_API_KEY": api}}),
        json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED",
            "environment": {"ANTHROPIC_AUTH_TOKEN": token}}),
        json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED", "key_header": bearer,
            "environment": {"ANTHROPIC_AUTH_TOKEN": token, "ANTHROPIC_BASE_URL": literal(&env)}}),
        json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED",
            "environment": {"ANTHROPIC_API_KEY": {"kind": "unset"}}}),
        json!({"endpoint_url": saved, "environment": {"ANTHROPIC_API_KEY": api, "ANTHROPIC_AUTH_TOKEN": token}}),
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
        let (used, other) = if spec.env["ANTHROPIC_BASE_URL"] == env {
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
    // Beside a saved endpoint its own configuration names the address, and the
    // key variable it reads is the one the environment replaced.
    let fields = json!({"endpoint_url": saved, "secret_ref": "env:TENDLY_SECRET_SAVED", "environment": both});
    let id = create(&f, "codex", fields).await;
    assert_eq!(list(&f, &id).await.0, StatusCode::OK);
    assert_eq!(
        taken(&at_saved)[0].header("authorization"),
        Some("Bearer env-key")
    );
    assert!(taken(&at_env).is_empty());
}

#[tokio::test]
async fn saving_other_settings_drops_what_the_earlier_ones_read() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (gateway, _) = web(200, json!({"data": [{"id": "from-direct"}], "left": 40})).await;
    let (proxy, _) = web(200, json!({"data": [{"id": "from-proxy"}], "left": 70})).await;
    let key = secret(&f, "TENDLY_SECRET_NET", "fixture-key").await;
    let id = create(&f, "claude_code", json!({"endpoint_url": gateway,
        "environment": {"ANTHROPIC_API_KEY": key, "HTTP_PROXY": {"kind": "unset"}, "ALL_PROXY": {"kind": "unset"}, "HTTPS_PROXY": {"kind": "unset"}}})).await;
    let path = format!("/api/endpoint-profiles/{id}");
    assert_eq!(list(&f, &id).await.1["models"][0]["id"], "from-direct");
    balance(&f, &id, &format!("{gateway}/left")).await;

    // Something the queries do not use: the reading stands.
    let same = json!({"environment": {"ANTHROPIC_API_KEY": key, "HTTP_PROXY": {"kind": "unset"}, "ALL_PROXY": {"kind": "unset"}, "HTTPS_PROXY": {"kind": "unset"}, "OTHER": literal("1")}});
    assert_eq!(call(f.app(), "PATCH", &path, same).await.0, StatusCode::OK);
    let (_, view) = call(f.app(), "GET", &format!("{path}/balance"), Value::Null).await;
    assert_eq!(view["reading"]["value"], "40");

    let changed = json!({"environment": {"ANTHROPIC_API_KEY": key, "HTTPS_PROXY": literal(&proxy), "NO_PROXY": literal("other.test")}});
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
