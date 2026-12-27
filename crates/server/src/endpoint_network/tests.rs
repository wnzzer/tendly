//! The settings themselves, without sending anything. What queries send with
//! them is in api_tests/endpoint_network_tests.rs and accounts/tests/clients.rs.
use super::*;
use serde_json::json;

const NAMED: &str = "http://127.0.0.1:1001";
const SAVED: &str = "http://127.0.0.1:1002";
const SERVER: &str = "http://127.0.0.1:1003";

fn profile(provider: &str, fields: Value) -> EndpointProfile {
    let mut value = json!({
        "id": uuid::Uuid::new_v4(), "name": "fixture", "provider": provider,
        "endpoint_url": null, "model": null, "permission_mode": "native", "secret_ref": null,
        "created_at": "2026-11-11T00:00:00Z",
    });
    for (key, field) in fields.as_object().unwrap() {
        value[key] = field.clone();
    }
    serde_json::from_value(value).unwrap()
}
fn literal(value: &str) -> Value {
    json!({"kind": "literal", "value": value})
}
fn nowhere() -> std::path::PathBuf {
    std::env::temp_dir().join("tendly-endpoint-network-has-no-secrets")
}
fn network(profile: &EndpointProfile) -> Network {
    Network::of(&nowhere(), profile).unwrap()
}
/// The proxy a request to `url` takes, as `Route` prints it, when the server's
/// own environment names one for everything.
fn way(network: &Network, url: &str, otherwise: Otherwise) -> String {
    let server =
        |name: &str| (name == "HTTPS_PROXY" || name == "HTTP_PROXY").then(|| SERVER.into());
    let route = network
        .route_from(&Url::parse(url).unwrap(), otherwise, &server)
        .unwrap();
    match (route.ambient, route.proxy) {
        (true, None) => "ambient".into(),
        (false, None) => "direct".into(),
        (false, Some(proxy)) => format!("{proxy:?}"),
        (true, Some(_)) => unreachable!(),
    }
}

#[test]
fn an_endpoint_that_names_nothing_keeps_each_querys_own_default() {
    let network = network(&profile(
        "claude_code",
        json!({"environment": {"OTHER": literal("1")}}),
    ));
    let url = "https://example.test/";
    assert_eq!(way(&network, url, Otherwise::Inherit), "ambient");
    assert_eq!(way(&network, url, Otherwise::Direct), "direct");
    assert_eq!(
        network.variables().count(),
        0,
        "a client is started as before"
    );
}

#[test]
fn a_named_proxy_wins_in_either_case_and_a_removed_one_is_gone() {
    let url = "https://example.test/";
    for provider in ["claude_code", "codex", "gemini", "pi"] {
        for name in ["HTTPS_PROXY", "https_proxy"] {
            let network = network(&profile(
                provider,
                json!({"proxy_url": SAVED, "environment": {name: literal(NAMED)}}),
            ));
            let way = way(&network, url, Otherwise::Inherit);
            assert!(way.contains("1001") && !way.contains("1002"), "{way}");
        }
        // Removed alone: ALL_PROXY of the saved proxy still covers it.
        let gone = |names: &[&str]| {
            let environment: serde_json::Map<_, _> = names
                .iter()
                .map(|name| ((*name).to_owned(), json!({"kind": "unset"})))
                .collect();
            network(&profile(
                provider,
                json!({"proxy_url": SAVED, "environment": environment}),
            ))
        };
        let all = gone(&["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"]);
        assert_eq!(way(&all, url, Otherwise::Inherit), "direct");
        assert_eq!(way(&all, url, Otherwise::Direct), "direct");
    }
    // Without a saved proxy, removing also takes the server's own away.
    let network = network(&profile(
        "claude_code",
        json!({"environment": {"HTTPS_PROXY": {"kind": "unset"}, "http_proxy": {"kind": "unset"}}}),
    ));
    assert_eq!(way(&network, url, Otherwise::Inherit), "direct");
}

#[test]
fn what_the_server_exports_is_read_only_where_a_session_would() {
    let network = network(&profile(
        "codex",
        json!({"environment": {"NO_PROXY": literal("other.test")}}),
    ));
    let url = "https://example.test/";
    assert!(way(&network, url, Otherwise::Inherit).contains("1003"));
    assert_eq!(way(&network, url, Otherwise::Direct), "direct");
}

#[test]
fn a_proxy_that_cannot_be_used_is_named_and_not_quoted() {
    let network = network(&profile(
        "claude_code",
        json!({"environment": {"HTTPS_PROXY": literal("socks5://10.1.2.3:1080")}}),
    ));
    let url = Url::parse("https://example.test/").unwrap();
    let error = network
        .route(&url, Otherwise::Direct)
        .err()
        .unwrap()
        .message;
    assert!(
        error.contains("HTTPS_PROXY") && !error.contains("10.1.2.3"),
        "{error}"
    );
}

#[test]
fn exemptions_are_read_as_clients_write_them() {
    let url = Url::parse("https://api.example.test/").unwrap();
    assert_eq!(
        exemptions(
            "a.test b.test,*.example.test api.example.test:443 c.test:8080",
            &url
        ),
        "a.test,b.test,.example.test,api.example.test"
    );
    assert_eq!(exemptions("*", &url), "*");
    assert_eq!(exemptions("::1", &url), "::1");
}

#[test]
fn claude_settings_give_up_only_proxies_and_never_an_error() {
    let directory = std::env::temp_dir().join(format!("tendly-settings-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let file = directory.join("settings.json");
    let write = |text: &str| std::fs::write(&file, text).unwrap();
    assert!(claude_settings(&directory, true).is_empty(), "no file");
    write(&json!({"apiKeyHelper": "SECRET-A", "env": {
        "HTTPS_PROXY": NAMED, "no_proxy": "x.test", "HTTP_PROXY": 7, "ALL_PROXY": "socks5://h:1",
        "ANTHROPIC_AUTH_TOKEN": "SECRET-B", "ANTHROPIC_BASE_URL": "http://elsewhere.test",
    }}).to_string());
    let read = claude_settings(&directory, true);
    assert_eq!(
        read.into_iter().collect::<Vec<_>>(),
        [
            ("HTTPS_PROXY".into(), NAMED.into()),
            ("no_proxy".into(), "x.test".to_owned())
        ]
    );
    for broken in ["", "{\"env\":", "[]", "{\"env\": 3}", "{}"] {
        write(broken);
        assert!(claude_settings(&directory, true).is_empty(), "{broken}");
    }
    let padding = " ".repeat(MAX_SETTINGS as usize);
    write(&format!(
        "{}{padding}",
        json!({"env": {"HTTPS_PROXY": NAMED}})
    ));
    assert!(claude_settings(&directory, true).is_empty(), "too large");
    #[cfg(unix)]
    {
        // An account of its own is never led to another directory's file.
        let elsewhere = directory.join("host.json");
        std::fs::write(
            &elsewhere,
            json!({"env": {"HTTPS_PROXY": NAMED}}).to_string(),
        )
        .unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &file).unwrap();
        assert!(claude_settings(&directory, true).is_empty());
        assert_eq!(claude_settings(&directory, false).len(), 1);
    }
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn claude_settings_take_their_place_as_claude_code_gives_it_to_them() {
    let directory = std::env::temp_dir().join(format!("tendly-settings-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let url = "https://api.anthropic.com/";
    let settle = |fields: Value, env: Value| {
        std::fs::write(
            directory.join("settings.json"),
            json!({"env": env}).to_string(),
        )
        .unwrap();
        let network =
            network(&profile("claude_code", fields)).with_claude_settings(&directory, true);
        way(&network, url, Otherwise::Direct)
    };
    let file = json!({"HTTPS_PROXY": "http://127.0.0.1:1004"});
    assert!(settle(json!({}), file.clone()).contains("1004"), "alone");
    assert!(
        settle(json!({"proxy_url": SAVED}), file.clone()).contains("1002"),
        "the saved proxy sets the lowercase name too, which is read first"
    );
    let named = json!({"environment": {"https_proxy": literal(NAMED)}});
    assert!(
        settle(named, file.clone()).contains("1001"),
        "another case, read first"
    );
    let named = json!({"environment": {"HTTPS_PROXY": literal(NAMED)}});
    assert!(
        settle(named, file).contains("1004"),
        "the same name: the file replaces it"
    );
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn keys_follow_the_variables_a_launch_would_leave() {
    let directory = std::env::temp_dir().join(format!("tendly-keys-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    crate::secrets::store(&directory, "TENDLY_SECRET_SAVED", "saved").unwrap();
    let keys = |provider: &str, fields: Value| -> Vec<(String, Option<String>)> {
        session_keys(&directory, &profile(provider, fields))
            .unwrap()
            .into_iter()
            .map(|(key, header)| (key, header.map(|header| header.name)))
            .collect()
    };
    let own = |key: &str| (key.to_owned(), None);
    let named = |key: &str, header: &str| (key.to_owned(), Some(header.to_owned()));
    let saved = "env:TENDLY_SECRET_SAVED";
    let both = json!({"ANTHROPIC_API_KEY": literal("a"), "ANTHROPIC_AUTH_TOKEN": literal("t")});

    assert!(keys("claude_code", json!({})).is_empty());
    assert_eq!(
        keys("claude_code", json!({"environment": both})),
        [named("t", "Authorization"), named("a", "x-api-key")]
    );
    assert_eq!(
        keys("claude_code", json!({"secret_ref": saved})),
        [own("saved")]
    );
    // Of the same name: the environment replaces the saved key, or removes it.
    assert_eq!(
        keys(
            "claude_code",
            json!({"secret_ref": saved, "environment": {"ANTHROPIC_API_KEY": literal("a")}})
        ),
        [named("a", "x-api-key")]
    );
    assert!(
        keys(
            "claude_code",
            json!({"secret_ref": saved, "environment": {"ANTHROPIC_API_KEY": {"kind": "unset"}}})
        )
        .is_empty()
    );
    // Of another: Claude Code sends both, and the saved one still counts first.
    assert_eq!(
        keys(
            "claude_code",
            json!({"secret_ref": saved, "environment": {"ANTHROPIC_AUTH_TOKEN": literal("t")}})
        ),
        [own("saved"), named("t", "Authorization")]
    );
    let token = json!({"name": "X-Token", "value": "{key}"});
    assert_eq!(
        keys(
            "claude_code",
            json!({"secret_ref": saved, "key_header": token, "environment": {"ANTHROPIC_AUTH_TOKEN": literal("t")}})
        ),
        [named("saved", "X-Token"), named("t", "Authorization")]
    );
    // Codex sends one key: the variable its configuration names.
    let codex = json!({"OPENAI_API_KEY": literal("o"), "CODEX_API_KEY": literal("c")});
    assert_eq!(
        keys("codex", json!({"secret_ref": saved, "environment": codex})),
        [own("o")]
    );
    assert_eq!(
        keys(
            "codex",
            json!({"secret_ref": saved, "environment": {"CODEX_API_KEY": literal("c")}})
        ),
        [own("saved")]
    );
    assert_eq!(
        keys(
            "codex",
            json!({"secret_ref": saved, "key_header": token, "environment": codex})
        ),
        [named("saved", "X-Token")]
    );
    assert_eq!(keys("codex", json!({"environment": codex}))[0], own("o"));
    assert_eq!(
        keys(
            "gemini",
            json!({"secret_ref": saved, "environment": {"GEMINI_API_KEY": literal("g")}})
        ),
        [own("g")]
    );
    std::fs::remove_dir_all(&directory).unwrap();
}

/// The form refuses a key written out, so this is the way of one only here.
#[tokio::test]
async fn a_key_written_out_is_sent_like_a_referenced_one() {
    let (gateway, asked) = crate::test_clients::web(200, json!({})).await;
    let profile = profile(
        "claude_code",
        json!({"endpoint_url": gateway, "environment": {
            "ANTHROPIC_AUTH_TOKEN": literal("written-key"), "NO_PROXY": literal("*")}}),
    );
    let url = Url::parse(&gateway).unwrap();
    let route = network(&profile).route(&url, Otherwise::Inherit).unwrap();
    let client = route.client(reqwest::Client::builder()).build().unwrap();
    let connection = connection(&nowhere(), &profile).unwrap();
    connection.authorize(client.get(url)).send().await.unwrap();
    let asked = asked.lock().unwrap();
    assert_eq!(asked[0].header("authorization"), Some("Bearer written-key"));
    assert!(asked[0].header("x-api-key").is_none());
}

#[test]
fn an_address_in_the_environment_is_used_where_a_session_uses_it() {
    let address = |provider: &str, fields: Value| {
        connection(&nowhere(), &profile(provider, fields)).map(|c| c.profile.endpoint_url)
    };
    let env = Some("https://env.test".to_owned());
    let saved = Some("https://saved.test".to_owned());
    let claude = json!({"ANTHROPIC_BASE_URL": literal("https://env.test")});
    assert_eq!(
        address("claude_code", json!({"environment": claude})).unwrap(),
        env
    );
    assert_eq!(
        address(
            "claude_code",
            json!({"endpoint_url": "https://saved.test", "environment": claude})
        )
        .unwrap(),
        env
    );
    // Codex reads no address there, but a key beside one is that address's.
    let codex = json!({"OPENAI_BASE_URL": literal("https://env.test")});
    assert_eq!(
        address("codex", json!({"environment": codex})).unwrap(),
        None
    );
    assert_eq!(
        address(
            "codex",
            json!({"endpoint_url": "https://saved.test", "environment": codex})
        )
        .unwrap(),
        saved
    );
    let keyed =
        json!({"OPENAI_BASE_URL": literal("https://env.test"), "OPENAI_API_KEY": literal("k")});
    assert_eq!(
        address("codex", json!({"environment": keyed})).unwrap(),
        env
    );
    let gemini = json!({"GOOGLE_GEMINI_BASE_URL": literal("https://env.test")});
    assert_eq!(
        address("gemini", json!({"environment": gemini})).unwrap(),
        None
    );
    assert_eq!(
        address(
            "gemini",
            json!({"endpoint_url": "https://saved.test", "environment": gemini})
        )
        .unwrap(),
        env
    );
    // The same rules as an endpoint typed into the form.
    let error = address(
        "claude_code",
        json!({"environment": {"ANTHROPIC_BASE_URL": literal("ftp://u:hidden@env.test")}}),
    )
    .unwrap_err();
    assert!(!error.message.contains("hidden"));
}
