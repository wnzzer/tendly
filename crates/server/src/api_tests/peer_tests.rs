//! Two machines paired with each other, over real HTTP.

use super::*;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

async fn serve(token: Option<&str>) -> (Fixture, SocketAddr) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let f = Fixture::new(address, token);
    let app = f.app();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (f, address)
}

/// `call`, addressed to a fixture bound somewhere other than 8787.
pub(super) async fn call_on(
    f: &Fixture,
    address: SocketAddr,
    method: &str,
    path: &str,
    value: Value,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", address.to_string())
        .header("x-tendly-client", "web")
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, "Bearer there-token")
        .body(Body::from(value.to_string()))
        .unwrap();
    let response = f.app().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn tool_text(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test]
async fn a_machine_pairs_by_invite_and_reaches_only_what_it_was_granted() {
    let (there, address) = serve(Some("there-token")).await;
    let workspace = there
        .state
        .store
        .create_workspace("shared", there.path.join("repo").to_str().unwrap())
        .unwrap();
    there
        .state
        .store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "remote work")
        .unwrap();
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);

    let code = there.state.peers.invite(peers::Grant::View);
    let link = format!("http://{address}/settings/machines#tendly-pair={code}");
    let (status, peer) = call(
        here.app(),
        "POST",
        "/api/peers",
        json!({ "invite": link, "grant": "spawn" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{peer}");
    assert_eq!(peer["granted"], "view");
    assert_eq!(peer["grant"], "spawn");
    let id = peer["id"].as_str().unwrap().to_owned();

    // The same invite does not pair a second machine.
    let other = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (status, refused) = call(
        other.app(),
        "POST",
        "/api/peers",
        json!({ "invite": link, "grant": "view" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");

    let (_, listed) = call(here.app(), "GET", "/api/peers", Value::Null).await;
    assert_eq!(listed["peers"][0]["online"], true, "{listed}");
    // The other side knows this machine, with what it said this one allows there.
    let (_, theirs) = call_on(&there, address, "GET", "/api/peers", Value::Null).await;
    assert_eq!(theirs["peers"][0]["grant"], "view", "{theirs}");
    assert_eq!(theirs["peers"][0]["granted"], "spawn");

    let (status, remote) = call(
        here.app(),
        "GET",
        &format!("/api/peers/{id}/sessions"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{remote}");
    assert_eq!(remote["workspaces"][0]["name"], "shared");
    assert_eq!(remote["sessions"][0]["title"], "remote work");
    // The sidebar asks every machine at once.
    let (status, all) = call(here.app(), "GET", "/api/peers/sessions", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{all}");
    let machine = &all["machines"][0];
    assert_eq!(
        (&machine["online"], &machine["granted"]),
        (&json!(true), &json!("view"))
    );
    assert_eq!(machine["sessions"][0]["title"], "remote work");

    // An agent here lists the workspaces there by naming the machine.
    let (_, listed) = call(
        here.app(),
        "POST",
        "/api/agent/call",
        json!({ "name": "tendly_list", "arguments": { "what": "workspaces", "machine": id } }),
    )
    .await;
    assert_eq!(listed["isError"], false, "{listed}");
    assert!(tool_text(&listed).contains("shared"));
    // Starting one there takes a session of this machine, and that machine's leave.
    let (_, spawned) = call(
        here.app(),
        "POST",
        "/api/agent/call",
        json!({ "name": "tendly_spawn", "arguments": { "provider": "codex", "prompt": "hi", "machine": id } }),
    )
    .await;
    assert_eq!(spawned["isError"], true);

    // View does not open its window; control does, once.
    let (status, _) = call(
        here.app(),
        "POST",
        &format!("/api/peers/{id}/open"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mine = theirs["peers"][0]["id"].as_str().unwrap();
    let (status, _) = call_on(
        &there,
        address,
        "PUT",
        &format!("/api/peers/{mine}"),
        json!({ "grant": "control" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, opened) = call(
        here.app(),
        "POST",
        &format!("/api/peers/{id}/open"),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let url = opened["url"].as_str().unwrap();
    let ticket = url.split("#tendly-ticket=").nth(1).unwrap();
    let sign_in = |ticket: String| async move {
        reqwest::Client::new()
            .post(format!("http://{address}/api/auth"))
            .header("x-tendly-client", "web")
            .json(&json!({ "ticket": ticket }))
            .send()
            .await
            .unwrap()
    };
    let signed = sign_in(ticket.to_owned()).await;
    assert_eq!(signed.status(), 200);
    assert!(signed.headers().get("set-cookie").is_some());
    assert_eq!(sign_in(ticket.to_owned()).await.status(), 401, "once only");

    // Its key opens the peer API there and nothing else.
    let saved: Value =
        serde_json::from_str(&fs::read_to_string(here.state.state_dir.join("peers.json")).unwrap())
            .unwrap();
    let key = saved[0]["token"].as_str().unwrap();
    let with_key = |path: &str| {
        reqwest::Client::new()
            .get(format!("http://{address}{path}"))
            .bearer_auth(key)
            .send()
    };
    assert_eq!(with_key("/api/peer/hello").await.unwrap().status(), 200);
    assert_eq!(with_key("/api/workspaces").await.unwrap().status(), 401);

    // Removing it here removes this machine there as well.
    let (status, _) = call(
        here.app(),
        "DELETE",
        &format!("/api/peers/{id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, theirs) = call_on(&there, address, "GET", "/api/peers", Value::Null).await;
    assert_eq!(theirs["peers"], json!([]));
    assert_eq!(with_key("/api/peer/hello").await.unwrap().status(), 401);
}

/// The super agents there are marked in what it lists, and one opens in its
/// own window, signed in once; nothing but an id says where in it.
#[tokio::test]
async fn a_super_agent_there_is_marked_and_opens_in_its_own_window() {
    let (there, address) = serve(Some("there-token")).await;
    let store = &there.state.store;
    let workspace = store
        .create_workspace("shared", there.path.join("repo").to_str().unwrap())
        .unwrap();
    let make = |title: &str| {
        store
            .create_session(workspace.id, ProviderKind::ClaudeCode, title)
            .unwrap()
            .id
    };
    let (brain, retired) = (make("Planner"), make("Retired"));
    for id in [brain, retired] {
        store
            .set_session_role(id, Some(tendly_domain::AgentRole::Brain))
            .unwrap();
    }
    store.set_session_archived(retired, true).unwrap();
    let worker = make("worker");
    store
        .set_session_role(worker, Some(tendly_domain::AgentRole::Worker))
        .unwrap();
    // Enough newer ones to push the super agent off the end of the list.
    for index in 0..205 {
        make(&format!("later {index}"));
    }
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, address, peers::Grant::View).await;

    let (_, all) = call(here.app(), "GET", "/api/peers/sessions", Value::Null).await;
    let sessions = all["machines"][0]["sessions"].as_array().unwrap();
    let marked: Vec<_> = sessions.iter().filter(|s| s["role"] == "brain").collect();
    assert_eq!(marked.len(), 1, "{marked:?}");
    assert_eq!(marked[0]["id"], json!(brain));
    assert_eq!(marked[0]["activity"], "stopped");
    assert!(
        sessions
            .iter()
            .all(|session| session.as_object().unwrap().contains_key("role")),
        "its absence says that the other machine is older"
    );

    let path = format!("/api/peers/{id}/open");
    let asked = json!({ "session_id": brain, "super_agent": true });
    let open = |body: Value| call(here.app(), "POST", &path, body);
    // Seeing its sessions, or starting some there, is not enough.
    let regrant = format!("/api/peers/{}", only(&there).id);
    let allow =
        |grant: &'static str| call_on(&there, address, "PUT", &regrant, json!({ "grant": grant }));
    for grant in ["view", "spawn"] {
        assert_eq!(allow(grant).await.0, StatusCode::OK);
        let (status, refused) = open(asked.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert!(refused.get("url").is_none());
    }
    assert_eq!(allow("control").await.0, StatusCode::OK);

    // Where to go is an id or nothing: no path, no address.
    for session in [
        json!("https://evil.example/"),
        json!("//evil.example"),
        json!("../settings/machines"),
        json!(format!("{brain}/../../x")),
        json!(format!("{brain}?next=//evil.example")),
        json!({ "path": "/" }),
    ] {
        let (status, answer) = open(json!({ "session_id": session, "super_agent": true })).await;
        assert!(status.is_client_error(), "{session}: {status}");
        assert!(answer.get("url").is_none(), "{session}: {answer}");
    }
    for field in ["url", "path", "next"] {
        let mut body = asked.clone();
        body[field] = json!("//evil.example");
        let (status, _) = open(body).await;
        assert!(status.is_client_error(), "{field}");
    }

    let (status, opened) = open(asked).await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let (page, ticket) = opened["url"]
        .as_str()
        .unwrap()
        .split_once("#tendly-ticket=")
        .unwrap();
    assert_eq!(
        page,
        format!("http://{address}/session/{brain}?orchestrator=1")
    );
    let sign_in = || {
        reqwest::Client::new()
            .post(format!("http://{address}/api/auth"))
            .header("x-tendly-client", "web")
            .json(&json!({ "ticket": ticket }))
            .send()
    };
    assert_eq!(sign_in().await.unwrap().status(), 200);
    assert_eq!(sign_in().await.unwrap().status(), 401, "once only");

    // Without one, as for an older version: its first page.
    let (_, home) = open(json!({ "super_agent": true })).await;
    let url = home["url"].as_str().unwrap();
    assert!(
        url.starts_with(&format!("http://{address}/#tendly-ticket=")),
        "{url}"
    );
}

/// A browser finds out whether a machine is within its reach by asking for its
/// health, which it may load from another machine's page, and nothing else.
#[tokio::test]
async fn only_its_health_may_be_loaded_by_another_machines_page() {
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    for (path, policy) in [
        ("/api/health", "cross-origin"),
        ("/api/auth", "same-origin"),
        ("/api/sessions", "same-origin"),
        ("/", "same-origin"),
    ] {
        let request = Request::builder()
            .uri(path)
            .header("host", "127.0.0.1:8787")
            .body(Body::empty())
            .unwrap();
        let answer = here.app().oneshot(request).await.unwrap();
        let headers = answer.headers();
        assert_eq!(headers["cross-origin-resource-policy"], policy, "{path}");
        assert!(!headers.contains_key("access-control-allow-origin"));
    }
}

/// A machine paired with a served one: what this one calls it, and the key it
/// presents there.
pub(super) async fn paired(
    here: &Fixture,
    there: &Fixture,
    address: SocketAddr,
    grant: peers::Grant,
) -> (String, String) {
    let code = there.state.peers.invite(grant);
    let (status, peer) = call(
        here.app(),
        "POST",
        "/api/peers",
        // The address as typed off a LAN, no scheme, and the code apart.
        json!({ "address": address.to_string(), "code": code.to_lowercase(), "grant": "view" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{peer}");
    let saved: Value =
        serde_json::from_str(&fs::read_to_string(here.state.state_dir.join("peers.json")).unwrap())
            .unwrap();
    let id = peer["id"].as_str().unwrap().to_owned();
    let key = saved
        .as_array()
        .unwrap()
        .iter()
        .find(|saved| saved["id"] == id.as_str())
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    (id, key)
}

/// What the machine at `address` answers a paired machine's call with.
async fn peer_call(address: SocketAddr, key: &str, name: &str, arguments: Value) -> Value {
    reqwest::Client::new()
        .post(format!("http://{address}/api/peer/call"))
        .header("x-tendly-client", "peer")
        .bearer_auth(key)
        .json(&json!({ "name": name, "arguments": arguments }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_key_reaches_only_as_far_as_its_grant_and_never_a_third_machine() {
    let (there, address) = serve(Some("there-token")).await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (_, key) = paired(&here, &there, address, peers::Grant::View).await;

    let listed = peer_call(
        address,
        &key,
        "tendly_list",
        json!({ "what": "workspaces" }),
    )
    .await;
    assert!(listed["ok"].is_array(), "{listed}");
    for (name, arguments) in [
        (
            "tendly_spawn",
            json!({ "provider": "codex", "prompt": "hi", "workspace": "x" }),
        ),
        ("tendly_session", json!({ "action": "list" })),
    ] {
        let refused = peer_call(address, &key, name, arguments).await;
        assert!(
            refused["error"].as_str().unwrap().contains("does not let"),
            "{name}: {refused}"
        );
    }
    let refused = peer_call(
        address,
        &key,
        "tendly_endpoint",
        json!({ "action": "list" }),
    )
    .await;
    assert!(
        refused["error"].as_str().unwrap().contains("not available"),
        "{refused}"
    );
    let refused = peer_call(
        address,
        &key,
        "tendly_list",
        json!({ "what": "workspaces", "machine": "else" }),
    )
    .await;
    assert!(
        refused["error"].as_str().unwrap().contains("third"),
        "{refused}"
    );

    // The key is not the deployment's token, whatever header comes with it.
    let client = reqwest::Client::new();
    for (method, path, client_header) in [
        (reqwest::Method::GET, "/api/peers", "web"),
        (reqwest::Method::POST, "/api/workspaces", "peer"),
        (reqwest::Method::POST, "/api/agent/call", "agent"),
    ] {
        let status = client
            .request(method.clone(), format!("http://{address}{path}"))
            .header("x-tendly-client", client_header)
            .bearer_auth(&key)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status, 401, "{method} {path}");
    }
    // And a paired machine's header opens nothing outside /api/peer/ for the token either.
    let status = client
        .post(format!("http://{address}/api/workspaces"))
        .header("x-tendly-client", "peer")
        .bearer_auth("there-token")
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status, 403);
    let ticket = client
        .post(format!("http://{address}/api/peer/ticket"))
        .header("x-tendly-client", "peer")
        .bearer_auth(&key)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(ticket, 403, "view does not open the window");
}

#[tokio::test]
async fn pairing_refuses_a_wrong_code_another_version_and_a_short_key() {
    let (there, address) = serve(Some("there-token")).await;
    let pair = |body: Value| async move {
        reqwest::Client::new()
            .post(format!("http://{address}/api/peer/pair"))
            .header("x-tendly-client", "peer")
            .json(&body)
            .send()
            .await
            .unwrap()
            .status()
    };
    let key = "k".repeat(40);
    let body = |code: &str, api: u64, token: &str| json!({ "code": code, "name": "here", "url": null, "token": token, "grant": "view", "peer_api": api });
    assert_eq!(pair(body("WRONGWRONG00", 1, &key)).await, 403);
    let code = there.state.peers.invite(peers::Grant::View);
    assert_eq!(pair(body(&code, 2, &key)).await, 409);
    let code = there.state.peers.invite(peers::Grant::View);
    assert_eq!(pair(body(&code, 1, "short")).await, 400);
    let (_, theirs) = call_on(&there, address, "GET", "/api/peers", Value::Null).await;
    assert_eq!(theirs["peers"], json!([]), "nothing was paired");
    // Pairing with oneself is refused before anything is sent.
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (status, _) = call(
        here.app(),
        "POST",
        "/api/peers",
        json!({ "invite": "not a link", "grant": "view" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_changed_grant_is_told_to_the_other_side() {
    let (there, address) = serve(Some("there-token")).await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, address, peers::Grant::View).await;
    let (status, changed) = call(
        here.app(),
        "PUT",
        &format!("/api/peers/{id}"),
        json!({ "grant": "control" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed["grant"], "control");
    let (_, theirs) = call_on(&there, address, "GET", "/api/peers", Value::Null).await;
    assert_eq!(theirs["peers"][0]["granted"], "control", "{theirs}");
    assert_eq!(
        theirs["peers"][0]["grant"], "view",
        "its own choice is unchanged"
    );
}

/// A peer that speaks plain HTTP so the test can interrupt an answer after
/// the request has arrived. Pairing itself gets one successful hello.
async fn probe_fixture(app: axum::Router) -> Fixture {
    let listener = listen("127.0.0.1:0".parse().unwrap()).await;
    let address = listener.local_addr().unwrap();
    let app = app.route(
        "/api/peer/pair",
        axum::routing::post(|| async {
            axum::Json(
                json!({"peer_api": 1, "name": "there", "token": "fixture", "grant": "control"}),
            )
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (status, _) = call(
        here.app(),
        "POST",
        "/api/peers",
        json!({"address": address.to_string(), "code": "test", "grant": "view"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    here
}

fn broken_answer() -> Body {
    Body::from_stream(futures_util::stream::once(async {
        Err::<String, _>(std::io::Error::other("connection lost"))
    }))
}

#[tokio::test]
async fn only_read_only_probes_retry_a_broken_answer() {
    use axum::routing::{get, post};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    let reads = Arc::new(AtomicUsize::new(0));
    let writes = Arc::new(AtomicUsize::new(0));
    let (reading, writing) = (reads.clone(), writes.clone());
    let app = axum::Router::new()
        .route(
            "/api/peer/hello",
            get(move || {
                let n = reading.fetch_add(1, SeqCst);
                async move {
                    match n {
                        0 | 2 => Body::from(r#"{"peer_api":1,"name":"there"}"#),
                        _ => broken_answer(),
                    }
                }
            }),
        )
        .route(
            "/api/peer/ticket",
            post(move || {
                writing.fetch_add(1, SeqCst);
                async { broken_answer() }
            }),
        );
    let here = probe_fixture(app).await;
    assert_eq!(reads.load(SeqCst), 1);
    assert_eq!(listed(&here).await["online"], true);
    assert_eq!(reads.load(SeqCst), 3);
    assert_eq!(listed(&here).await["online"], false);
    assert_eq!(reads.load(SeqCst), 5);

    let path = format!("/api/peers/{}/open", only(&here).id);
    let (status, _) = call(here.app(), "POST", &path, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(writes.load(SeqCst), 1);
}

#[tokio::test]
async fn a_stalled_tls_handshake_is_not_a_slow_reply() {
    let here = probe_fixture(
        axum::Router::new().route("/api/peer/hello", axum::routing::get(|| async { "{}" })),
    )
    .await;
    // TCP connects, but there is no TLS ServerHello.
    let silent = listen("127.0.0.1:0".parse().unwrap()).await;
    let address = silent.local_addr().unwrap();
    here.state.peers.amend(only(&here).id, |peer| {
        peer.url = Some(format!("https://{address}/"))
    });
    let peer = listed(&here).await;
    assert_eq!(peer["online"], false);
    assert!(
        peer["problem"]
            .as_str()
            .unwrap()
            .contains("connection timeout"),
        "{peer}"
    );
}

#[tokio::test]
async fn a_connected_but_silent_peer_gets_one_retry_within_the_list_budget() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let app = axum::Router::new()
        .route("/api/peer/hello", axum::routing::get(|| async { "{}" }))
        .route(
            "/api/peer/sessions",
            axum::routing::get(move || {
                count.fetch_add(1, SeqCst);
                std::future::pending::<StatusCode>()
            }),
        );
    let here = probe_fixture(app).await;
    let (_, listing) = tokio::time::timeout(
        Duration::from_secs(8),
        call(here.app(), "GET", "/api/peers/sessions", Value::Null),
    )
    .await
    .expect("the retry must not double the wait");
    let peer = &listing["machines"][0];
    assert_eq!(peer["online"], false);
    assert!(
        peer["problem"]
            .as_str()
            .unwrap()
            .contains("connection was established"),
        "{peer}"
    );
    assert_eq!(requests.load(SeqCst), 2);
}

#[tokio::test]
async fn a_machine_that_stopped_answering_is_shown_offline_and_says_why() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let there = Fixture::new(address, Some("there-token"));
    let app = there.app();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, address, peers::Grant::View).await;
    server.abort();
    let _ = server.await;

    let (status, listed) = call(here.app(), "GET", "/api/peers", Value::Null).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a dead machine does not break the list"
    );
    assert_eq!(listed["peers"][0]["online"], false);
    assert!(
        listed["peers"][0]["problem"]
            .as_str()
            .unwrap()
            .contains("cannot be reached"),
        "{listed}"
    );
    let (status, _) = call(
        here.app(),
        "GET",
        &format!("/api/peers/{id}/sessions"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, all) = call(here.app(), "GET", "/api/peers/sessions", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "the sidebar still gets the others");
    assert_eq!(all["machines"][0]["online"], false);
    assert!(
        all["machines"][0]["problem"]
            .as_str()
            .unwrap()
            .contains("cannot be reached")
    );
    let (_, answer) = call(
        here.app(),
        "POST",
        "/api/agent/call",
        json!({ "name": "tendly_list", "arguments": { "what": "sessions", "machine": id } }),
    )
    .await;
    assert_eq!(answer["isError"], true);
    assert!(tool_text(&answer).contains("cannot be reached"), "{answer}");
    // Removing it still works here, though it cannot be told.
    let (status, _) = call(
        here.app(),
        "DELETE",
        &format!("/api/peers/{id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

/// Where the machine adding is reached, as its page would say.
const HERE: &str = "http://here.tail1.ts.net";

/// A fixture behind its tailnet listener, with `tailscale serve` in front
/// saying the call comes from `caller`'s Tailscale account.
async fn serve_on_tailnet(account: &str, caller: &'static str) -> (Fixture, SocketAddr) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut f = Fixture::new(address, Some("there-token"));
    f.state.tailnet = crate::tailscale::Tailnet::new(&f.path, address.port());
    f.state.tailnet.signed_in_as(account);
    let app = f
        .app()
        .layer(axum::middleware::map_request(
            move |mut request: Request<Body>| async move {
                request
                    .headers_mut()
                    .insert("tailscale-user-login", caller.parse().unwrap());
                request
            },
        ))
        .layer(axum::Extension(security::ViaTailnet));
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });
    (f, address)
}

#[tokio::test]
async fn a_machine_of_the_same_tailscale_account_pairs_without_an_invite() {
    let (there, address) = serve_on_tailnet("me@example.com", "Me@example.com").await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (status, peer) = call(
        here.app(),
        "POST",
        "/api/peers",
        json!({ "url": format!("http://{address}/"), "grant": "view", "asked": "spawn", "origin": HERE }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{peer}");
    // Both grants were decided here, in one go.
    assert_eq!(
        (&peer["grant"], &peer["granted"]),
        (&json!("view"), &json!("spawn"))
    );
    let (_, theirs) = call_on(&there, address, "GET", "/api/peers", Value::Null).await;
    let back = &theirs["peers"][0];
    assert_eq!(
        (&back["grant"], &back["granted"]),
        (&json!("spawn"), &json!("view"))
    );

    // Pairing again replaces the pairing there rather than adding a second.
    here.state.peers.forget_all();
    let (status, _) = call(
        here.app(),
        "POST",
        "/api/peers",
        json!({ "url": format!("http://{address}/"), "grant": "control", "origin": HERE }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, theirs) = call_on(&there, address, "GET", "/api/peers", Value::Null).await;
    assert_eq!(theirs["peers"].as_array().unwrap().len(), 1);
    assert_eq!(theirs["peers"][0]["granted"], "control");
    assert_eq!(
        theirs["peers"][0]["grant"], "view",
        "nothing asked is the least"
    );
}

#[tokio::test]
async fn without_an_invite_another_account_or_another_listener_is_refused() {
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let pair = |address: SocketAddr| {
        call(
            here.app(),
            "POST",
            "/api/peers",
            json!({ "url": format!("http://{address}/"), "grant": "view", "asked": "control", "origin": HERE }),
        )
    };
    // Someone else's machine on a shared tailnet.
    let (there, address) = serve_on_tailnet("me@example.com", "else@example.com").await;
    let (status, refused) = pair(address).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("same Tailscale account")
    );
    let (_, theirs) = call_on(&there, address, "GET", "/api/peers", Value::Null).await;
    assert_eq!(theirs["peers"], json!([]));

    // The header means nothing off the tailnet listener, where anyone may send it.
    let (there, address) = serve(Some("there-token")).await;
    there.state.tailnet.signed_in_as("me@example.com");
    let request = Request::builder()
        .method("POST")
        .uri(format!("http://{address}/api/peer/pair"))
        .header("host", address.to_string())
        .header("tailscale-user-login", "me@example.com")
        .header("x-tendly-client", "peer")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({ "name": "forger", "url": null, "token": "tdp_".repeat(10), "grant": "view", "asked": "control", "peer_api": 1 })
                .to_string(),
        ))
        .unwrap();
    let response = there.app().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let (_, theirs) = call_on(&there, address, "GET", "/api/peers", Value::Null).await;
    assert_eq!(theirs["peers"], json!([]));

    // An address and an invite at once, or neither, is a mistake.
    let (status, _) = call(here.app(), "POST", "/api/peers", json!({ "grant": "view" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // And a machine the other could not call back is told to fix that first.
    let (_, address) = serve_on_tailnet("me@example.com", "me@example.com").await;
    let (status, refused) = call(
        here.app(),
        "POST",
        "/api/peers",
        json!({ "url": format!("http://{address}/"), "grant": "view" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(refused["error"].as_str().unwrap().contains("Remote access"));
}

/// Two machines, each serving; `here` holds a key `there` gave it with `grant`.
async fn paired_pair(
    grant: peers::Grant,
) -> ((Fixture, SocketAddr), (Fixture, SocketAddr), String) {
    let (there, there_at) = serve(Some("there-token")).await;
    let (here, here_at) = serve(Some("there-token")).await;
    let code = there.state.peers.invite(grant);
    let link = format!("http://{there_at}/settings/machines#tendly-pair={code}");
    let (status, peer) = call_on(
        &here,
        here_at,
        "POST",
        "/api/peers",
        json!({ "invite": link, "grant": "view" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{peer}");
    let id = peer["id"].as_str().unwrap().to_owned();
    ((there, there_at), (here, here_at), id)
}

#[tokio::test]
async fn a_session_there_is_used_from_here_with_full_control_and_only_then() {
    let ((there, there_at), (here, here_at), id) = paired_pair(peers::Grant::Control).await;
    let workspace = there
        .state
        .store
        .create_workspace("shared", there.path.join("repo").to_str().unwrap())
        .unwrap();
    let session = there
        .state
        .store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "remote work")
        .unwrap();

    // Read through this machine, signed in to nothing there.
    let path = format!("/api/machines/{id}/sessions/{}", session.id);
    let (status, seen) = call_on(&here, here_at, "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{seen}");
    assert_eq!(seen["title"], "remote work");

    // The rest of that machine is out of reach, even with full control.
    for refused in ["peers", "auth", "preferences", "machines/x/sessions/y"] {
        let (status, _) = call_on(
            &here,
            here_at,
            "GET",
            &format!("/api/machines/{id}/{refused}"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    }

    // A pane's socket goes the whole way and hears the conversation.
    let url = format!("ws://{here_at}{path}/chat/ws");
    let mut request = url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert(header::AUTHORIZATION, "Bearer there-token".parse().unwrap());
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    let greeting = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .expect("a greeting")
        .expect("an open socket")
        .unwrap();
    assert!(greeting.is_text(), "{greeting:?}");

    // A machine that lowers the grant ends it at once.
    let (_, theirs) = call_on(&there, there_at, "GET", "/api/peers", Value::Null).await;
    let their_id = theirs["peers"][0]["id"].as_str().unwrap();
    call_on(
        &there,
        there_at,
        "PUT",
        &format!("/api/peers/{their_id}"),
        json!({ "grant": "spawn" }),
    )
    .await;
    let (status, _) = call_on(&here, here_at, "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_key_opens_nothing_outside_the_peer_api_and_view_no_session() {
    let ((_there, there_at), (here, here_at), id) = paired_pair(peers::Grant::View).await;
    let text = std::fs::read_to_string(here.state.peers.file()).unwrap();
    let saved: Value = serde_json::from_str(&text).unwrap();
    let key = saved[0]["token"].as_str().unwrap();
    let outside = reqwest::Client::new()
        .get(format!("http://{there_at}/api/workspaces"))
        .bearer_auth(key)
        .send()
        .await
        .unwrap();
    assert_eq!(outside.status(), reqwest::StatusCode::UNAUTHORIZED);
    let (status, _) = call_on(
        &here,
        here_at,
        "GET",
        &format!("/api/machines/{id}/sessions/{id}"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// Listen at an address, waiting out a connection of another test's that
/// happens to hold the port.
pub(super) async fn listen(address: SocketAddr) -> tokio::net::TcpListener {
    for _ in 0..100 {
        if let Ok(listener) = tokio::net::TcpListener::bind(address).await {
            return listener;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{address} stayed in use");
}

/// Serve `there` on a port of its own, as `main` does; `0` for any port.
/// Aborted, the port is free again.
pub(super) async fn serve_at(
    there: &Fixture,
    port: u16,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = listen(SocketAddr::from(([127, 0, 0, 1], port))).await;
    let address = listener.local_addr().unwrap();
    let mut state = there.state.clone();
    state.security = security::Security::for_test(
        SocketAddr::from(([0, 0, 0, 0], address.port())),
        Some("there-token"),
    );
    let app = crate::peer_route::listening(crate::router(state));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (address, server)
}

/// A machine listening beyond loopback, which one of them is served here.
pub(super) async fn proving() -> (Fixture, SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = listen(SocketAddr::from(([127, 0, 0, 1], 0))).await;
    let address = listener.local_addr().unwrap();
    let there = Fixture::new(
        SocketAddr::from(([0, 0, 0, 0], address.port())),
        Some("there-token"),
    );
    let app = crate::peer_route::listening(there.app());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (there, address, server)
}

pub(super) async fn stop(server: tokio::task::JoinHandle<()>) {
    server.abort();
    let _ = server.await;
}

pub(super) async fn listed(here: &Fixture) -> Value {
    let (_, listed) = call(here.app(), "GET", "/api/peers", Value::Null).await;
    listed["peers"][0].clone()
}

type Heard = Arc<std::sync::Mutex<String>>;

/// Another machine at an address a paired one had: it keeps all it is sent,
/// and answers everything with `status`.
async fn stranger(address: SocketAddr, status: u16) -> (Heard, tokio::task::JoinHandle<()>) {
    let heard = Heard::default();
    let keep = heard.clone();
    let app = axum::Router::new().fallback(move |request: Request<Body>| {
        let keep = keep.clone();
        async move {
            let (parts, body) = request.into_parts();
            let body = to_bytes(body, 1024 * 1024).await.unwrap().to_vec();
            keep.lock().unwrap().push_str(&format!(
                "{} {} {:?} {}\n",
                parts.method,
                parts.uri,
                parts.headers,
                String::from_utf8_lossy(&body)
            ));
            let said = json!({ "ok": true, "name": "there", "peer_api": 1, "error": "no" });
            (StatusCode::from_u16(status).unwrap(), axum::Json(said))
        }
    });
    let listener = listen(address).await;
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (heard, server)
}

/// What is kept of the one machine `f` is paired with.
pub(super) fn only(f: &Fixture) -> peers::Peer {
    f.state.peers.list().remove(0)
}

#[tokio::test]
async fn a_stranger_at_a_paired_machines_address_is_sent_nothing_of_the_pairing() {
    let (there, address, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, key) = paired(&here, &there, address, peers::Grant::Control).await;
    assert_eq!(listed(&here).await["online"], true);
    assert_eq!(only(&here).old, Some(false));
    stop(server).await;

    // At once, with this machine's own address the same: what was proved a
    // moment ago says nothing of who is there now. Nor does a refusal say it
    // is an older version, for a pairing kept by one that knew nothing of it.
    let mut all = String::new();
    for (known, status) in [(Some(false), 200), (None, 401), (None, 404), (None, 200)] {
        here.state
            .peers
            .amend(id.parse().unwrap(), move |peer| peer.old = known);
        let (heard, server) = stranger(address, status).await;
        let peer = listed(&here).await;
        assert_eq!(peer["online"], false, "{peer}");
        let forwarded = format!("/api/machines/{id}/endpoint-profiles");
        let (status, _) = call(here.app(), "GET", &forwarded, Value::Null).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let changing = format!("/api/machines/{id}/sessions/x/messages");
        let (status, _) = call(here.app(), "POST", &changing, json!({})).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        all.push_str(&heard.lock().unwrap());
        stop(server).await;
    }
    assert!(all.contains("/api/peer/channel"), "{all}");
    for secret in [
        key.as_str(),
        &peers::digest(&key),
        "authorization",
        "/api/peer/hello",
        "/api/peer/proxy",
    ] {
        assert!(!all.contains(secret), "{secret} was sent: {all}");
    }

    // It comes back, and is known again.
    let (_, server) = serve_at(&there, address.port()).await;
    assert_eq!(listed(&here).await["online"], true);
    stop(server).await;
}

#[tokio::test]
async fn what_someone_in_between_passes_on_cannot_be_read_or_used_again() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (there, address, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, key) = paired(&here, &there, address, peers::Grant::View).await;
    stop(server).await;
    // The real machine, answering for the address it is reached at.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let real = listener.local_addr().unwrap();
    let app = crate::peer_route::listening(there.app());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // In between, at the very address: each connection's bytes, both ways.
    let listener = listen(address).await;
    let kept = Arc::new(std::sync::Mutex::new(Vec::<[Vec<u8>; 2]>::new()));
    let keep = kept.clone();
    let between = tokio::spawn(async move {
        while let Ok((near, _)) = listener.accept().await {
            let far = tokio::net::TcpStream::connect(real).await.unwrap();
            let which = {
                let mut keep = keep.lock().unwrap();
                keep.push(Default::default());
                keep.len() - 1
            };
            let (near, far) = (near.into_split(), far.into_split());
            for (way, (mut from, mut to)) in
                [(near.0, far.1), (far.0, near.1)].into_iter().enumerate()
            {
                let keep = keep.clone();
                tokio::spawn(async move {
                    let mut bytes = vec![0; 64 * 1024];
                    while let Ok(length @ 1..) = from.read(&mut bytes).await {
                        keep.lock().unwrap()[which][way].extend(&bytes[..length]);
                        if to.write_all(&bytes[..length]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    let grant = format!("/api/peers/{id}");
    let (status, _) = call(here.app(), "PUT", &grant, json!({ "grant": "control" })).await;
    assert_eq!(status, StatusCode::OK);
    let granted = |f: &Fixture| serde_json::to_value(only(f)).unwrap()["granted"].clone();
    assert_eq!(granted(&there), "control", "passed on, it works");

    let calls = kept.lock().unwrap().clone();
    assert!(!calls.is_empty());
    for bytes in calls.iter().flatten() {
        let text = String::from_utf8_lossy(bytes);
        for secret in [
            key.as_str(),
            "Bearer",
            "/api/peer/granted",
            "204 No Content",
        ] {
            assert!(!text.contains(secret), "{secret} could be read");
        }
    }
    // The same bytes once more change nothing.
    let (status, _) = call(here.app(), "PUT", &grant, json!({ "grant": "view" })).await;
    assert_eq!(status, StatusCode::OK);
    for [asked, _] in calls {
        let mut again = tokio::net::TcpStream::connect(real).await.unwrap();
        again.write_all(&asked).await.unwrap();
        let mut answer = vec![0; 4096];
        let _ = tokio::time::timeout(Duration::from_millis(300), async {
            while again.read(&mut answer).await.is_ok_and(|length| length > 0) {}
        })
        .await;
    }
    assert_eq!(granted(&there), "view");
    between.abort();
    stop(server).await;
}

#[tokio::test]
async fn an_older_version_is_called_as_before_only_when_it_said_so_itself() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // As one that has no channel: what it does not know is not found.
    let with_key = Arc::new(AtomicUsize::new(0));
    let count = with_key.clone();
    let (there, address, server) = proving().await;
    stop(server).await;
    let app = there.app().layer(axum::middleware::from_fn(
        move |mut request: Request<Body>, next: axum::middleware::Next| {
            let count = count.clone();
            async move {
                if request.headers().contains_key(header::AUTHORIZATION) {
                    count.fetch_add(1, Ordering::SeqCst);
                }
                if request.uri().path() == "/api/peer/channel" {
                    return axum::response::IntoResponse::into_response(StatusCode::NOT_FOUND);
                }
                request.headers_mut().remove("x-tendly-channel");
                next.run(request).await
            }
        },
    ));
    let listener = listen(address).await;
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, address, peers::Grant::View).await;
    let id = id.parse().unwrap();

    here.state.peers.amend(id, |peer| peer.old = None);
    let peer = listed(&here).await;
    assert_eq!(peer["online"], false, "{peer}");
    assert!(peer["problem"].as_str().unwrap().contains("Update Tendly"));

    // It calls here with its key, as an older version does.
    let mine = "tdp_of_the_older_machine_given_here";
    here.state
        .peers
        .amend(id, |peer| peer.inbound = peers::digest(mine));
    let calls = |channel: bool| {
        let mut request = Request::builder()
            .uri("/api/peer/hello")
            .header("host", "127.0.0.1:8787")
            .header(header::AUTHORIZATION, format!("Bearer {mine}"));
        if channel {
            request = request.header("x-tendly-channel", "1");
        }
        here.app().oneshot(request.body(Body::empty()).unwrap())
    };
    assert_eq!(calls(false).await.unwrap().status(), StatusCode::OK);
    assert_eq!(only(&here).old, Some(true));
    assert_eq!(listed(&here).await["online"], true);

    // Updated, it is held to that at once, whatever is said with its key later.
    assert_eq!(calls(true).await.unwrap().status(), StatusCode::OK);
    assert_eq!(calls(false).await.unwrap().status(), StatusCode::OK);
    assert_eq!(only(&here).old, Some(false));
    let before = with_key.load(Ordering::SeqCst);
    assert!(before > 0, "it was called without a channel until now");
    assert_eq!(listed(&here).await["online"], false);
    assert_eq!(with_key.load(Ordering::SeqCst), before, "no key was sent");
    stop(server).await;
}

#[tokio::test]
async fn an_address_set_there_later_is_used_before_the_one_paired_with() {
    let (there, first, main) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, first, peers::Grant::View).await;
    let id: uuid::Uuid = id.parse().unwrap();
    let (set, server) = serve_at(&there, 0).await;
    let set = format!("http://{set}/");
    let said = json!({ "url": set, "set": true, "lan": null });
    let route = |proved| crate::peer_route::Route {
        base: format!("http://{first}/"),
        secret: String::new(),
        channel: None,
        proved,
    };
    here.state
        .peers
        .amend(id, |peer| peer.lan = Some("http://192.168.0.5:1/".into()));
    crate::peer_route::consider_answer(&here.state, &only(&here), &route(false), &said);
    assert_eq!(only(&here).set, None, "not from what proved nothing");
    crate::peer_route::consider_answer(&here.state, &only(&here), &route(true), &said);
    assert_eq!(only(&here).lan, None);
    assert_eq!(
        only(&here).addresses(),
        [set.clone(), format!("http://{first}/")]
    );
    assert_eq!(listed(&here).await["url"], json!(set));
    // This one's own answer said that nothing is set any more.
    assert_eq!(only(&here).set, None);
    assert_eq!(
        listed(&here).await["url"],
        json!(format!("http://{first}/"))
    );
    stop(server).await;
    stop(main).await;
}

#[tokio::test]
async fn whether_a_machine_could_call_back_depends_on_where_it_is() {
    let f = Fixture::new("0.0.0.0:8787".parse().unwrap(), Some("there-token"));
    let at = "127.0.0.1:8787".parse().unwrap();
    let mut asked = Vec::new();
    for address in [
        "https://8.8.8.8/",
        "http://100.64.0.9:28789",
        "192.168.0.9:28789",
    ] {
        let body = json!({ "address": address, "origin": "http://localhost:8787" });
        let (status, answer) = call_on(&f, at, "POST", "/api/peers/back", body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        asked.push(answer["back"].as_bool().unwrap());
    }
    // The last one is as this machine's own network has it.
    let lan = crate::peer_route::local_ip("192.168.0.9".parse().unwrap())
        .is_some_and(crate::peer_route::is_lan);
    assert_eq!(asked, [false, false, lan]);
}

#[tokio::test]
async fn a_changed_grant_leaves_the_address_and_what_it_is_together() {
    let (there, first, main) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, first, peers::Grant::View).await;
    let (lan, server) = serve_at(&there, 0).await;
    let lan_url = format!("http://{lan}/");
    let at = lan_url.clone();
    here.state
        .peers
        .amend(id.parse().unwrap(), move |peer| peer.lan = Some(at));
    let path = format!("/api/peers/{id}");
    let (_, changed) = call(here.app(), "PUT", &path, json!({ "grant": "spawn" })).await;
    let shown = listed(&here).await;
    assert_eq!(changed["url"], json!(lan_url));
    assert_eq!(
        (&changed["url"], &changed["via"]),
        (&shown["url"], &shown["via"])
    );
    // Not told, it says neither, and the page keeps what it shows.
    stop(server).await;
    stop(main).await;
    let (status, changed) = call(here.app(), "PUT", &path, json!({ "grant": "view" })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed["grant"], "view");
    assert!(
        changed.get("url").is_none() && changed.get("via").is_none(),
        "{changed}"
    );
}

#[tokio::test]
async fn the_lan_is_used_while_it_answers_and_the_other_address_when_it_does_not() {
    let (there, anywhere, main) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, anywhere, peers::Grant::Control).await;
    let (lan, server) = serve_at(&there, 0).await;
    let lan_url = format!("http://{lan}/");
    let at = lan_url.clone();
    here.state
        .peers
        .amend(id.parse().unwrap(), move |peer| peer.lan = Some(at));
    assert_eq!(listed(&here).await["url"], json!(lan_url));

    // Gone between one call and the next, the very call goes the other way.
    stop(server).await;
    let other = json!(format!("http://{anywhere}/"));
    let peer = listed(&here).await;
    assert_eq!(
        (&peer["online"], &peer["url"]),
        (&json!(true), &other),
        "{peer}"
    );
    let forwarded = format!("/api/machines/{id}/endpoint-profiles");
    let (status, _) = call(here.app(), "GET", &forwarded, Value::Null).await;
    assert_eq!(status, StatusCode::OK);

    // What takes the connection and says nothing holds no one up for long,
    // and nobody at all once it is known.
    let silent = listen(lan).await;
    here.state.peers.lines().forget(id.parse().unwrap());
    let started = std::time::Instant::now();
    assert_eq!(listed(&here).await["url"], other);
    assert!(started.elapsed() < Duration::from_secs(3));
    here.state.peers.lines().age();
    for _ in 0..3 {
        let started = std::time::Instant::now();
        assert_eq!(listed(&here).await["url"], other);
        assert!(started.elapsed() < Duration::from_secs(1));
    }
    drop(silent);
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Back on the network, it is found alongside.
    let (_, server) = serve_at(&there, lan.port()).await;
    let mut found = false;
    for _ in 0..50 {
        here.state.peers.lines().age();
        found = listed(&here).await["url"] == json!(lan_url);
        if found {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(found, "back on the LAN");
    stop(server).await;
    stop(main).await;
}

#[tokio::test]
async fn a_lan_address_is_only_kept_when_it_could_be_one_and_proved_itself() {
    let (there, address, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (_, key) = paired(&here, &there, address, peers::Grant::View).await;
    let hello = |lan: &'static str| {
        reqwest::Client::new()
            .get(format!("http://{address}/api/peer/hello"))
            .header("x-tendly-lan", lan)
            .bearer_auth(&key)
            .send()
    };
    for lan in [
        "http://127.0.0.1:1/",
        "http://8.8.8.8:28789/",
        "https://192.168.0.5/",
        "http://100.64.0.1:28789/",
        "http://evil.example/",
        "nonsense",
    ] {
        assert_eq!(hello(lan).await.unwrap().status(), 200, "{lan}");
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let saved = fs::read_to_string(there.state.state_dir.join("peers.json")).unwrap();
    assert!(!saved.contains("\"lan\""), "{saved}");

    // It says it has none, as when it stops listening there.
    let id = there.state.peers.list()[0].id;
    there
        .state
        .peers
        .amend(id, |peer| peer.lan = Some("http://192.168.0.5:1/".into()));
    assert_eq!(hello("").await.unwrap().status(), 200);
    assert_eq!(there.state.peers.list()[0].lan, None);
    stop(server).await;
}

#[tokio::test]
async fn a_long_body_goes_through_a_channel_whole_both_ways() {
    let (there, address, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    paired(&here, &there, address, peers::Grant::View).await;
    stop(server).await;
    let echo = axum::Router::new()
        .route(
            "/api/peer/echo",
            axum::routing::post(|body: axum::body::Bytes| async move { body }),
        )
        .layer(axum::extract::DefaultBodyLimit::disable());
    let app = crate::peer_route::listening(there.app().merge(echo));
    let listener = listen(address).await;
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let long: Vec<u8> = (0..5_000_003u32).map(|n| (n % 251) as u8).collect();
    let mut walk = crate::peer_route::Walk::new(&here.state, &only(&here));
    let route = walk.next().await.unwrap();
    let request = reqwest::Client::new()
        .post(format!("{}api/peer/echo", route.base))
        .bearer_auth(&route.secret)
        .body(long.clone())
        .build()
        .unwrap();
    let answer = route.channel.unwrap().send(request).await.unwrap();
    assert_eq!(answer.status(), 200);
    assert!(answer.bytes().await.unwrap() == long, "as it was sent");
    stop(server).await;
}

#[tokio::test]
async fn a_paired_machine_cannot_pair_again_through_its_channel_as_another_account() {
    // Paired by invite to see sessions only, from someone else's account.
    let (there, address) = serve_on_tailnet("me@example.com", "you@example.com").await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    paired(&here, &there, address, peers::Grant::View).await;
    let ask = async |method: reqwest::Method, path: &str, body: Value| {
        let mut walk = crate::peer_route::Walk::new(&here.state, &only(&here));
        let route = walk.next().await.unwrap();
        let request = reqwest::Client::new()
            .request(method, format!("{}{path}", route.base))
            .bearer_auth(&route.secret)
            .header("x-tendly-client", "peer")
            // Its own word, which no Tailscale has looked at.
            .header("tailscale-user-login", "me@example.com")
            .json(&body)
            .build()
            .unwrap();
        route.channel.unwrap().send(request).await.unwrap().status()
    };
    assert_eq!(
        ask(reqwest::Method::GET, "api/peer/hello", json!({})).await,
        200,
        "the channel itself works"
    );
    let forged = json!({ "name": "forger", "url": null, "token": "tdp_".repeat(10), "grant": "view", "asked": "control", "peer_api": 1 });
    for path in ["api/peer/pair", "api/peer/p%61ir"] {
        let status = ask(reqwest::Method::POST, path, forged.clone()).await;
        assert!(status.is_client_error(), "{path}: {status}");
    }
    let kept = there.state.peers.list();
    assert_eq!(kept.len(), 1);
    assert!(peers::allowed(&kept[0], peers::Grant::Spawn).is_err());
}

#[tokio::test]
async fn an_invite_answers_with_a_link_for_each_address_and_one_code() {
    let invite = json!({ "grant": "view", "origin": "http://localhost:8787" });
    let mut alone = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (status, answer) = call(alone.app(), "POST", "/api/peers/invite", invite.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");

    // Tailscale is all there is, and the answer has why.
    alone.state.tailnet = crate::tailscale::Tailnet::new(&alone.path, 8787);
    alone.state.tailnet.live();
    let (status, answer) = call(alone.app(), "POST", "/api/peers/invite", invite.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (url, code) = (
        "https://here.tail1.ts.net/",
        answer["code"].as_str().unwrap(),
    );
    let link = format!("{url}#tendly-pair={code}");
    assert_eq!(
        (&answer["url"], &answer["link"]),
        (&json!(url), &json!(link))
    );
    assert_eq!(
        answer["links"],
        json!([{ "kind": "tailnet", "url": url, "link": link }])
    );
    assert_eq!(answer["loopback_only"], true);

    // Listening on the LAN as well, a page open at localhost has both.
    let mut both = Fixture::new("192.168.0.5:8787".parse().unwrap(), Some("there-token"));
    both.state.tailnet = crate::tailscale::Tailnet::new(&both.path, 8787);
    both.state.tailnet.live();
    let at = "192.168.0.5:8787".parse().unwrap();
    let (status, answer) = call_on(&both, at, "POST", "/api/peers/invite", invite).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let code = answer["code"].as_str().unwrap();
    let links = answer["links"].as_array().unwrap();
    let kinds: Vec<_> = links.iter().map(|link| &link["kind"]).collect();
    assert_eq!(kinds, ["lan", "tailnet"]);
    assert_eq!(links[0]["url"], "http://192.168.0.5:8787/");
    for link in links {
        let ends = format!("#tendly-pair={code}");
        assert!(link["link"].as_str().unwrap().ends_with(&ends), "{link}");
    }
    assert_eq!(answer["url"], url, "the one it always was");
    assert_eq!(answer["loopback_only"], false);
}

#[tokio::test]
async fn a_machine_on_this_lan_is_said_to_come_back_only_over_tailscale_when_it_is_so() {
    let (there, _, main) = proving().await;
    let (lan, server) = serve_at(&there, 0).await;
    let mut here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    here.state.tailnet = crate::tailscale::Tailnet::new(&here.path, 8787);
    let (id, _) = paired(&here, &there, lan, peers::Grant::View).await;
    // Met nowhere near, there is nothing to say of it.
    here.state.tailnet.live();
    assert_eq!(listed(&here).await["back_by_tailnet"], false);
    // As if paired at its LAN address, served on loopback here.
    here.state.peers.amend(id.parse().unwrap(), move |peer| {
        peer.url = Some("http://192.168.0.9:1/".into());
        peer.lan = Some(format!("http://{lan}/"));
    });
    let peer = listed(&here).await;
    assert_eq!(
        (&peer["online"], &peer["back_by_tailnet"]),
        (&json!(true), &json!(true)),
        "{peer}"
    );
    assert_eq!(peer["loopback_only"], false, "{peer}");
    // Without Tailscale it cannot come back at all, which is another matter.
    here.state.tailnet = crate::tailscale::Tailnet::new(&here.path, 8787);
    assert_eq!(listed(&here).await["back_by_tailnet"], false);
    stop(server).await;
    stop(main).await;
}

#[tokio::test]
async fn a_listing_says_that_a_machine_listens_on_itself_only_when_it_said_so() {
    let listener = listen(SocketAddr::from(([127, 0, 0, 1], 0))).await;
    let address = listener.local_addr().unwrap();
    // On loopback only, and served with the channel its word is proved on.
    let there = Fixture::new(address, Some("there-token"));
    let app = crate::peer_route::listening(there.app());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    paired(&here, &there, address, peers::Grant::View).await;
    here.state.peers.take_as_tailnet(only(&here).url.unwrap());
    let peer = listed(&here).await;
    assert_eq!(
        (&peer["online"], &peer["via"]),
        (&json!(true), &json!("tailnet")),
        "{peer}"
    );
    assert_eq!(
        (&peer["loopback_only"], &peer["back_by_tailnet"]),
        (&json!(true), &json!(false)),
        "{peer}"
    );
    stop(server).await;
}

#[tokio::test]
async fn an_invite_spent_through_one_link_is_spent_for_the_others() {
    let (mut there, address) = serve(Some("there-token")).await;
    there.state.tailnet = crate::tailscale::Tailnet::new(&there.path, address.port());
    there.state.tailnet.live();
    let body = json!({ "grant": "view", "origin": "http://192.168.0.9:8787" });
    let (status, invite) = call_on(&there, address, "POST", "/api/peers/invite", body).await;
    assert_eq!(status, StatusCode::OK, "{invite}");
    let links = invite["links"].as_array().unwrap();
    assert_eq!(links.len(), 2, "{invite}");
    // Neither address leads anywhere in a test: each link's code is used here.
    let mut answers = Vec::new();
    for link in links {
        let (_, code) = link["link"].as_str().unwrap().split_once('#').unwrap();
        let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        let body = json!({ "invite": format!("http://{address}/#{code}"), "grant": "view" });
        let (status, answer) = call(here.app(), "POST", "/api/peers", body).await;
        answers.push((status.is_success(), answer));
    }
    assert!(answers[0].0 && !answers[1].0, "{answers:?}");
    let refused = answers[1].1["error"].as_str().unwrap();
    assert!(refused.contains("invite"), "{refused}");
    assert_eq!(there.state.peers.list().len(), 1);
}

#[tokio::test]
async fn two_machines_paired_over_another_way_find_the_lan_they_are_both_on() {
    // Served on every address, as `tendly --lan` does.
    let listener = listen(SocketAddr::from(([0, 0, 0, 0], 0))).await;
    let port = listener.local_addr().unwrap().port();
    let there = Fixture::new(SocketAddr::from(([0, 0, 0, 0], port)), Some("there-token"));
    let Some(lan) = crate::peer_route::listening_lan(&there.state.security) else {
        return; // This machine is on no LAN.
    };
    let app = crate::peer_route::listening(there.app());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // Paired at an address that is no LAN's, as over Tailscale: neither has
    // met the other on one.
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let elsewhere = SocketAddr::from(([127, 0, 0, 1], port));
    paired(&here, &there, elsewhere, peers::Grant::View).await;
    let mut peer = Value::Null;
    for _ in 0..50 {
        peer = listed(&here).await;
        if peer["url"] == json!(lan) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        (&peer["online"], &peer["url"], &peer["via"]),
        (&json!(true), &json!(lan), &json!("lan")),
        "{peer}"
    );
    assert_eq!(only(&here).lan.as_deref(), Some(lan.as_str()));
    stop(server).await;
}

#[tokio::test]
async fn each_way_an_address_fails_has_its_own_reason_and_is_told_with_that_address() {
    let (there, address, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, key) = paired(&here, &there, address, peers::Grant::View).await;
    let id: uuid::Uuid = id.parse().unwrap();
    // Another address, where nothing is: it says the least.
    let closed = listen(SocketAddr::from(([127, 0, 0, 1], 0))).await;
    let nobody = format!("http://{}/", closed.local_addr().unwrap());
    drop(closed);
    let away = nobody.clone();
    here.state
        .peers
        .amend(id, move |peer| peer.away = Some(away));
    let at = json!(format!("http://{address}/"));
    let told = |peer: &Value, words: &str| {
        assert_eq!(
            (&peer["online"], &peer["url"]),
            (&json!(false), &at),
            "{peer}"
        );
        let problem = peer["problem"].as_str().unwrap();
        assert!(problem.contains(words), "{words}: {problem}");
        assert!(!problem.contains(&key), "{problem}");
        let unused = peer["unused"].as_array().unwrap();
        assert_eq!(unused.len(), 1, "{peer}");
        assert_eq!(unused[0]["url"], json!(nobody));
        let why = unused[0]["problem"].as_str().unwrap();
        assert!(why.contains("nothing answered"), "{why}");
    };

    // It runs, and was unpaired there without this machine hearing of it.
    there.state.peers.forget_all();
    told(&listed(&here).await, "the pairing was removed there");
    stop(server).await;
    for (status, words) in [
        (404, "older Tendly"),
        (401, "older Tendly"),
        (403, "TENDLY_ALLOWED_ORIGINS"),
        (502, "answered 502"),
    ] {
        here.state.peers.lines().forget(id);
        let (_, server) = stranger(address, status).await;
        told(&listed(&here).await, words);
        stop(server).await;
    }
    // What is no web server at all.
    here.state.peers.lines().forget(id);
    let listener = listen(address).await;
    let other = tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        while let Ok((mut socket, _)) = listener.accept().await {
            // Closing with the request unread resets the connection, and Windows
            // then drops the answer before it is read.
            let mut lines = BufReader::new(&mut socket).lines();
            while matches!(lines.next_line().await, Ok(Some(line)) if !line.is_empty()) {}
            let _ = socket.write_all(b"SSH-2.0-OpenSSH_9.9\r\n\r\n").await;
        }
    });
    told(&listed(&here).await, "not as Tendly does");
    stop(other).await;
}

#[tokio::test]
async fn reached_another_way_it_says_what_is_wrong_with_the_lan_address() {
    let (there, anywhere, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, anywhere, peers::Grant::View).await;
    let lan = "http://10.255.255.1:9/";
    here.state
        .peers
        .amend(id.parse().unwrap(), |peer| peer.lan = Some(lan.into()));
    let peer = listed(&here).await;
    assert_eq!(
        (&peer["online"], &peer["url"]),
        (&json!(true), &json!(format!("http://{anywhere}/"))),
        "{peer}"
    );
    let unused = &peer["unused"][0];
    assert_eq!(
        (&unused["url"], &unused["via"]),
        (&json!(lan), &json!("lan")),
        "{peer}"
    );
    assert!(
        unused["problem"]
            .as_str()
            .is_some_and(|why| !why.is_empty())
    );
    stop(server).await;
}

#[tokio::test]
async fn back_on_the_lan_nobody_waits_for_another_way_that_does_not_work_either() {
    let (there, lan, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, lan, peers::Grant::View).await;
    // As a tailnet address is where Tailscale is off: it takes the connection
    // and never gets anywhere.
    let silent = listen("127.0.0.1:0".parse().unwrap()).await;
    let away = format!("https://{}/", silent.local_addr().unwrap());
    here.state
        .peers
        .amend(id.parse().unwrap(), move |peer| peer.away = Some(away));
    stop(server).await;
    assert_eq!(listed(&here).await["online"], false);
    let (_, server) = serve_at(&there, lan.port()).await;
    let started = std::time::Instant::now();
    let peer = listed(&here).await;
    assert_eq!(
        (&peer["online"], &peer["url"]),
        (&json!(true), &json!(format!("http://{lan}/"))),
        "{peer}"
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    stop(server).await;
}

/// What takes the connection for a channel, reads the first message, and then
/// goes on as `how` says. Also counts the requests for anything else.
async fn broken_off(
    address: SocketAddr,
    how: &'static str,
) -> (
    Arc<std::sync::atomic::AtomicUsize>,
    tokio::task::JoinHandle<()>,
) {
    use tokio_tungstenite::tungstenite::Message;
    let others = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = others.clone();
    let listener = listen(address).await;
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let mut start = [0; 64];
            let length = stream.peek(&mut start).await.unwrap();
            if !start[..length].starts_with(b"GET /api/peer/channel") {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                continue;
            }
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            assert!(socket.next().await.unwrap().unwrap().is_binary());
            let _ = match how {
                "ends" => Ok(()),
                "closes" => socket.close(None).await,
                "resets" => {
                    socket.get_ref().set_zero_linger().unwrap();
                    Ok(())
                }
                "talks" => socket.send(Message::text("hello")).await,
                _ => socket.send(Message::binary(vec![7; 48])).await,
            };
        }
    });
    (others, server)
}

#[tokio::test]
async fn a_handshake_that_is_cut_off_is_not_told_as_a_refused_pairing() {
    let (there, address, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, address, peers::Grant::View).await;
    let id: uuid::Uuid = id.parse().unwrap();
    stop(server).await;
    for (how, words) in [
        ("ends", "Either the connection was cut, or the pairing"),
        ("closes", "Either the connection was cut, or the pairing"),
        ("resets", "the connection broke"),
        ("talks", "not as Tendly does"),
        ("answers with another key", "does not hold this pairing"),
    ] {
        here.state.peers.lines().forget(id);
        // Even one that once said it is older is sent no key when it is cut off.
        let older = matches!(how, "ends" | "closes" | "resets");
        here.state
            .peers
            .amend(id, move |peer| peer.old = Some(older));
        let (others, server) = broken_off(address, how).await;
        let peer = listed(&here).await;
        assert_eq!(peer["online"], false, "{how}: {peer}");
        assert_eq!(peer["url"], json!(format!("http://{address}/")));
        let problem = peer["problem"].as_str().unwrap();
        assert!(problem.contains(words), "{how}: {problem}");
        if words.starts_with("Either") {
            let steps = ["Try again", "look on that machine", "remove it here"];
            let at = steps.map(|step| problem.find(step).expect(step));
            assert!(at.is_sorted(), "{problem}");
        }
        assert_eq!(others.load(std::sync::atomic::Ordering::SeqCst), 0, "{how}");
        stop(server).await;
    }
}

#[tokio::test]
async fn when_the_time_for_all_addresses_is_over_what_is_known_of_each_is_kept() {
    let (there, address, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, address, peers::Grant::View).await;
    stop(server).await;
    // The first says what is wrong. The others take the connection and nothing
    // more, which is longer than there is time for.
    let nowhere = || listen("127.0.0.1:0".parse().unwrap());
    let (_, server) = stranger(address, 403).await;
    let silent = [nowhere().await, nowhere().await, nowhere().await];
    let at = silent
        .each_ref()
        .map(|silent| silent.local_addr().unwrap().to_string());
    let [lan, url, away] = [
        format!("http://{}/", at[0]),
        format!("http://{}/", at[1]),
        format!("https://{}/", at[2]),
    ];
    let kept = [lan.clone(), url.clone(), away.clone()];
    here.state.peers.amend(id.parse().unwrap(), move |peer| {
        peer.set = peer.url.replace(url);
        peer.lan = Some(lan);
        peer.away = Some(away);
    });
    let started = std::time::Instant::now();
    let peer = listed(&here).await;
    assert!(started.elapsed() < Duration::from_secs(8));
    assert_eq!(peer["online"], false, "{peer}");
    assert_eq!(peer["url"], json!(format!("http://{address}/")), "{peer}");
    let problem = peer["problem"].as_str().unwrap();
    assert!(problem.contains("(403)"), "{problem}");
    let unused = peer["unused"].as_array().unwrap();
    let told: Vec<_> = unused
        .iter()
        .map(|one| one["url"].as_str().unwrap())
        .collect();
    assert_eq!(told, kept, "{peer}");
    let ran_out = |one: &Value| one["problem"].as_str().unwrap().contains("ran out before");
    assert_eq!(
        unused.iter().map(ran_out).collect::<Vec<_>>(),
        [false, false, true],
        "only the one being tried then: {peer}"
    );
    stop(server).await;
}

/// What is listed of a machine whose LAN address answered 403 a moment ago,
/// when now none of its addresses says anything until the time for all is over.
/// The LAN address is come to again by then, unless there is `one_more`.
async fn silent_after_a_refusal(one_more: bool) -> (Value, String) {
    let (there, address, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, address, peers::Grant::View).await;
    let id: uuid::Uuid = id.parse().unwrap();
    let nowhere = || listen("127.0.0.1:0".parse().unwrap());
    let free = nowhere().await;
    let refusing = free.local_addr().unwrap();
    drop(free);
    let (_, refusal) = stranger(refusing, 403).await;
    let lan = format!("http://{refusing}/");
    let first = lan.clone();
    here.state
        .peers
        .amend(id, move |peer| peer.lan = Some(first));
    assert_eq!(listed(&here).await["online"], true);
    stop(refusal).await;
    stop(server).await;

    let _silent = [listen(refusing).await, listen(address).await];
    let (away, more) = (nowhere().await, nowhere().await);
    let last = format!("https://{}/", away.local_addr().unwrap());
    let set = one_more.then(|| format!("http://{}/", more.local_addr().unwrap()));
    let first = lan.clone();
    here.state.peers.amend(id, move |peer| {
        peer.set = set;
        peer.lan = Some(first);
        peer.away = Some(last);
    });
    (listed(&here).await, lan)
}

#[tokio::test]
async fn an_address_tried_again_when_the_time_is_over_is_not_told_as_it_failed_before() {
    let ((again, lan), (not_again, other)) =
        tokio::join!(silent_after_a_refusal(false), silent_after_a_refusal(true));
    for (peer, lan, words, not) in [
        (&again, lan, "ran out before", "(403)"),
        (&not_again, other, "(403)", "ran out before"),
    ] {
        assert_eq!(
            (&peer["online"], &peer["url"]),
            (&json!(false), &json!(lan)),
            "{peer}"
        );
        let problem = peer["problem"].as_str().unwrap();
        assert!(problem.contains(words), "{words}: {peer}");
        assert!(!problem.contains(not), "{not}: {peer}");
    }
    assert_eq!(again["unused"].as_array().unwrap().len(), 2, "{again}");
}

#[tokio::test]
async fn a_window_opens_on_the_lan_and_over_tailscale_when_that_is_asked_for() {
    let (mut there, address, server) = proving().await;
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (id, _) = paired(&here, &there, address, peers::Grant::Control).await;
    let path = format!("/api/peers/{id}/open");
    let open = |how: Value| call(here.app(), "POST", &path, how);
    // It has no such address: nothing to choose, and nothing else is opened.
    assert_eq!(listed(&here).await["tailnet_url"], Value::Null);
    let (status, said) = open(json!({ "over_tailnet": true })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{said}");

    // Remote access is turned on there, which it says itself.
    stop(server).await;
    there.state.tailnet = crate::tailscale::Tailnet::new(&there.path, address.port());
    there.state.tailnet.live();
    let (_, server) = serve_at(&there, address.port()).await;
    let tailnet = "https://here.tail1.ts.net/";
    here.state
        .peers
        .amend(id.parse().unwrap(), |peer| peer.away = Some(tailnet.into()));
    let lan = format!("http://{address}/");
    let peer = listed(&here).await;
    assert_eq!(
        (&peer["url"], &peer["tailnet_url"]),
        (&json!(lan), &json!(tailnet)),
        "{peer}"
    );
    // This machine reaches it on the LAN; whether the browser does is not
    // known here, so that stays the first and the other is there to choose.
    let mut tickets = Vec::new();
    for (how, base) in [
        (json!({}), lan.as_str()),
        (json!({ "over_tailnet": true }), tailnet),
    ] {
        let (status, opened) = open(how).await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        let (at, ticket) = opened["url"]
            .as_str()
            .unwrap()
            .split_once("#tendly-ticket=")
            .unwrap();
        assert_eq!(at, base);
        tickets.push(ticket.to_owned());
    }
    // One each: using one leaves the other good.
    for ticket in &tickets {
        for good in [true, false] {
            let sign_in = reqwest::Client::new()
                .post(format!("{lan}api/auth"))
                .header("x-tendly-client", "web")
                .json(&json!({ "ticket": ticket }));
            let status = sign_in.send().await.unwrap().status();
            assert_eq!(status.is_success(), good, "{status}");
        }
    }
    stop(server).await;
}

#[tokio::test]
async fn an_address_that_answers_a_pane_is_not_put_off_any_more() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    for socket in [false, true] {
        let app = axum::Router::new()
            .route(
                "/api/peer/proxy/sessions/{id}",
                axum::routing::get(|| async { "{}" }),
            )
            .route(
                "/api/peer/proxy/sessions/{id}/chat/ws",
                axum::routing::get(|socket: axum::extract::ws::WebSocketUpgrade| async {
                    socket.on_upgrade(|_| async {})
                }),
            );
        let here = probe_fixture(app).await;
        let id = only(&here).id;
        // Called without a handshake before it, as an HTTPS address is. There is
        // no certificate for one in a test: written so, it is not taken for
        // plain HTTP, and is called all the same.
        let scheme = if socket { "ws://" } else { "HTTP://" };
        let base = only(&here).url.unwrap().replace("http://", scheme);
        // Another address goes first, and nothing gets through there.
        let tried = Arc::new(AtomicUsize::new(0));
        let count = tried.clone();
        let listener = listen("127.0.0.1:0".parse().unwrap()).await;
        let lan = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while listener.accept().await.is_ok() {
                count.fetch_add(1, SeqCst);
            }
        });
        let (first, second) = (lan.clone(), base.clone());
        here.state.peers.amend(id, move |peer| {
            peer.lan = Some(first);
            peer.url = Some(second);
        });
        // Both failed a moment ago.
        let peer = only(&here);
        let mut walk = crate::peer_route::Walk::new(&here.state, &peer);
        walk.failed(&lan, "it was away".into());
        walk.failed(&base, "it was away".into());

        let page = listen("127.0.0.1:0".parse().unwrap()).await;
        let at = page.local_addr().unwrap();
        let app = here.app();
        tokio::spawn(async move { axum::serve(page, app).await.unwrap() });
        let mut before = Vec::new();
        for _ in 0..2 {
            let path = format!("{at}/api/machines/{id}/sessions/x");
            if socket {
                let url = format!("ws://{path}/chat/ws");
                let mut request = url.into_client_request().unwrap();
                let host = "127.0.0.1:8787".parse().unwrap();
                request.headers_mut().insert(header::HOST, host);
                tokio_tungstenite::connect_async(request).await.unwrap();
            } else {
                let asked = reqwest::Client::new()
                    .get(format!("http://{path}"))
                    .header(header::HOST, "127.0.0.1:8787")
                    .header("x-tendly-client", "web");
                assert_eq!(asked.send().await.unwrap().status(), 200);
            }
            before.push(tried.load(SeqCst));
        }
        assert_eq!(before, [1, 1], "the second goes straight to what answered");
    }
}

// ---- A machine that only the other one gets to: `peer_link`.

/// A machine that listens on itself only, without a token, paired with one it
/// gets to, which may do `grant` here. What the other calls it comes last.
struct Lent {
    mac: Fixture,
    there: Fixture,
    at: SocketAddr,
    server: tokio::task::JoinHandle<()>,
    id: String,
}

impl Lent {
    async fn new(grant: &str) -> Self {
        let (there, at, server) = proving().await;
        let mac = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        let (here, _) = paired(&mac, &there, at, peers::Grant::Control).await;
        let (status, _) = call(
            mac.app(),
            "PUT",
            &format!("/api/peers/{here}"),
            json!({ "grant": grant }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let id = only(&there).id.to_string();
        assert!(only(&there).addresses().is_empty(), "no way back");
        Self {
            mac,
            there,
            at,
            server,
            id,
        }
    }
    /// As a file of an older version has it: nothing is said of both ways.
    fn as_before(&mut self) {
        let file = self.mac.state.peers.file().to_owned();
        let mut saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        saved[0].as_object_mut().unwrap().remove("both_ways");
        fs::write(&file, saved.to_string()).unwrap();
        self.mac.state.peers = peers::Peers::new(&self.mac.state.state_dir);
    }
    fn keep(&self) {
        crate::peer_link::spawn(self.mac.state.clone());
    }
    fn link(&self) -> Option<Arc<crate::peer_link::Borrowed>> {
        let id = self.id.parse().unwrap();
        self.there.state.peers.standing().borrowed(id)
    }
    async fn up(&self) {
        until("a link", || self.link().is_some()).await;
    }
    async fn ask(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        call_on(&self.there, self.at, method, path, body).await
    }
    /// The other machine as this one's list has it.
    async fn seen(&self) -> Value {
        self.ask("GET", "/api/peers", Value::Null).await.1["peers"][0].clone()
    }
    async fn regrant(&self, grant: &str) {
        let id = only(&self.mac).id;
        let path = format!("/api/peers/{id}");
        let (status, _) = call(self.mac.app(), "PUT", &path, json!({ "grant": grant })).await;
        assert_eq!(status, StatusCode::OK);
    }
    /// A session of this machine, by the path the other uses it at.
    fn session(&self) -> String {
        let repo = self.mac.path.join("repo");
        let store = &self.mac.state.store;
        let workspace = store
            .create_workspace("shared", repo.to_str().unwrap())
            .unwrap();
        let session = store
            .create_session(workspace.id, ProviderKind::ClaudeCode, "work on the mac")
            .unwrap();
        format!("/api/machines/{}/sessions/{}", self.id, session.id)
    }
    /// A call of the other machine's on its link, with `key`.
    async fn over_link(&self, key: &str, method: &str, path: &str) -> StatusCode {
        let mut walk = crate::peer_route::Walk::new(&self.there.state, &only(&self.there));
        let route = walk.next().await.unwrap();
        assert!(route.borrowed());
        let request = reqwest::Client::new()
            .request(method.parse().unwrap(), format!("{}{path}", route.base))
            .bearer_auth(key)
            .header("x-tendly-client", "web")
            .build()
            .unwrap();
        route.channel.unwrap().send(request).await.unwrap().status()
    }
}

async fn until(what: &str, is: impl Fn() -> bool) {
    for _ in 0..500 {
        if is() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what} did not come");
}

/// Let time pass for all that waits, and go on by the real clock.
async fn pass(seconds: u64) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(seconds)).await;
    tokio::time::resume();
    tokio::time::sleep(Duration::from_millis(100)).await;
}

/// The key the machine paired with `f` presents to it is kept there.
fn key_of(f: &Fixture) -> String {
    only(f).token.unwrap()
}

#[tokio::test]
async fn a_machine_that_only_dials_out_is_used_over_the_connection_it_keeps() {
    let lent = Lent::new("control").await;
    let path = lent.session();
    assert_eq!(lent.seen().await["online"], Value::Null, "one way so far");
    lent.keep();
    lent.up().await;

    let seen = lent.seen().await;
    assert_eq!(
        (&seen["online"], &seen["via"], &seen["url"], &seen["link"]),
        (&json!(true), &json!("borrowed"), &Value::Null, &Value::Null),
        "{seen}"
    );
    let (_, all) = lent.ask("GET", "/api/peers/sessions", Value::Null).await;
    assert_eq!(
        all["machines"][0]["sessions"][0]["title"],
        "work on the mac"
    );
    let (status, session) = lent.ask("GET", &path, Value::Null).await;
    assert_eq!(
        (status, &session["title"]),
        (StatusCode::OK, &json!("work on the mac"))
    );
    // A file a session names, read only; one that holds credentials stays shut.
    fs::write(lent.mac.path.join("repo/notes.md"), "read me").unwrap();
    fs::create_dir(lent.mac.path.join("repo/.ssh")).unwrap();
    fs::write(lent.mac.path.join("repo/.ssh/id"), "key").unwrap();
    let workspace = session["workspace_id"].as_str().unwrap();
    let file = |name: &str| {
        let id = &lent.id;
        format!("/api/machines/{id}/workspaces/{workspace}/file?path={name}")
    };
    let (status, read) = lent.ask("GET", &file("notes.md"), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    let (status, _) = lent.ask("GET", &file(".ssh/id"), Value::Null).await;
    assert!(status.is_client_error(), "{status}");
    // A browser has no way there.
    let (status, open) = lent
        .ask("POST", &format!("/api/peers/{}/open", lent.id), json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{open}");

    // Away, it is told as away, and comes back by itself.
    let Lent { server, .. } = lent;
    stop(server).await;
    let lent = Lent {
        server: tokio::spawn(async {}),
        ..lent
    };
    lent.there
        .state
        .peers
        .standing()
        .cut_borrowed(lent.id.parse().unwrap());
    let seen = lent.seen().await;
    assert_eq!(seen["online"], false, "{seen}");
    assert!(seen["problem"].as_str().unwrap().contains("comes back"));
    let app = crate::peer_route::listening(lent.there.app());
    let listener = listen(lent.at).await;
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    lent.up().await;
    assert_eq!(lent.seen().await["online"], true);

    // Removed on the other machine, it hears of it on the link.
    let (status, _) = lent
        .ask("DELETE", &format!("/api/peers/{}", lent.id), Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    until("the word of it", || lent.mac.state.peers.list().is_empty()).await;
    assert!(lent.link().is_none());
    stop(server).await;
}

#[tokio::test]
async fn what_comes_over_a_link_is_never_this_machine_itself() {
    use crate::{peer_link::OverLink, peer_proxy::Proxied};
    let lent = Lent::new("control").await;
    let path = lent.session();
    lent.keep();
    lent.up().await;
    // What answers with this machine's keys, or changes what it may read.
    let (status, plan) = lent
        .ask("POST", &format!("{path}/launch-plan"), json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{plan}");
    assert!(plan.get("env").is_none());
    for method in ["GET", "POST", "DELETE"] {
        let roots = format!("/api/machines/{}/host/roots", lent.id);
        let (status, _) = lent.ask(method, &roots, json!({ "path": "/tmp" })).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} host/roots");
    }

    let key = key_of(&lent.there);
    let hello = "api/peer/hello";
    assert_eq!(lent.over_link(&key, "GET", hello).await, StatusCode::OK);
    // This server has no token, so on itself it asks for none.
    let (status, _) = call(lent.mac.app(), "GET", "/api/workspaces", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    for path in [
        "api/workspaces",
        "api/auth",
        "api/peer/pair",
        "api/peer/link",
    ] {
        let status = lent.over_link(&key, "GET", path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(
        lent.over_link("tdp_none", "GET", hello).await,
        StatusCode::UNAUTHORIZED
    );
    // Another machine's key, good as it is, on this machine's link.
    let (second, at, server) = proving().await;
    let code = second.state.peers.invite(peers::Grant::View);
    let (status, _) = call(
        lent.mac.app(),
        "POST",
        "/api/peers",
        json!({ "address": at.to_string(), "code": code, "grant": "control" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let theirs = key_of(&second);
    assert_eq!(
        lent.over_link(&theirs, "GET", hello).await,
        StatusCode::UNAUTHORIZED
    );
    stop(server).await;

    // The guard and the check itself, each alone.
    let marked = |path: &str, mark: fn(&mut Request<Body>)| {
        let mut request = Request::builder()
            .method(if path.ends_with("plan") {
                "POST"
            } else {
                "GET"
            })
            .uri(path)
            .header("host", "127.0.0.1:8787")
            .header("x-tendly-client", "web")
            .body(Body::empty())
            .unwrap();
        let from: SocketAddr = "127.0.0.1:50000".parse().unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(from));
        mark(&mut request);
        lent.mac.app().oneshot(request)
    };
    let over = |request: &mut Request<Body>| {
        request.extensions_mut().insert(OverLink);
    };
    let proxied = |request: &mut Request<Body>| {
        request.extensions_mut().insert(Proxied);
    };
    let status = marked("/api/workspaces", over).await.unwrap().status();
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "no token is not an open door"
    );
    let plan = path.replace(&format!("machines/{}/", lent.id), "") + "/launch-plan";
    let status = marked(&plan, proxied).await.unwrap().status();
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "from loopback, and not from here"
    );
    stop(lent.server).await;
}

#[tokio::test]
async fn a_link_carries_what_was_granted_and_a_lower_grant_ends_what_is_open() {
    let lent = Lent::new("view").await;
    let path = lent.session();
    lent.keep();
    lent.up().await;
    let spawn = || async {
        let arguments = json!({ "provider": "codex", "prompt": "hi", "workspace": "none" });
        let machine = only(&lent.there);
        let mut walk = crate::peer_route::Walk::new(&lent.there.state, &machine);
        let route = walk.next().await.unwrap();
        let request = reqwest::Client::new()
            .post(format!("{}api/peer/call", route.base))
            .bearer_auth(&route.secret)
            .header("x-tendly-client", "peer")
            .json(&json!({ "name": "tendly_spawn", "arguments": arguments }))
            .build()
            .unwrap();
        let answer = route.channel.unwrap().send(request).await.unwrap();
        let answer: Value = answer.json().await.unwrap();
        answer["error"].as_str().unwrap().to_owned()
    };
    // Looking.
    assert_eq!(lent.seen().await["granted"], "view");
    assert!(spawn().await.contains("does not let"));
    let (status, _) = lent.ask("GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Starting: refused now only for the workspace that is not there.
    lent.regrant("spawn").await;
    assert!(spawn().await.contains("no workspace"));
    let (status, _) = lent.ask("GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // All of it.
    lent.regrant("control").await;
    let mut request = format!("ws://{}{path}/chat/ws", lent.at)
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert(header::AUTHORIZATION, "Bearer there-token".parse().unwrap());
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    let greeting = tokio::time::timeout(Duration::from_secs(5), socket.next()).await;
    assert!(greeting.unwrap().unwrap().unwrap().is_text());

    let before = lent.link().unwrap();
    lent.regrant("spawn").await;
    let ended = async { while let Some(Ok(_)) = socket.next().await {} };
    tokio::time::timeout(Duration::from_secs(5), ended)
        .await
        .expect("what was open ends with the grant");
    until("another link", || {
        lent.link().is_some_and(|link| !Arc::ptr_eq(&link, &before))
    })
    .await;
    let (status, _) = lent.ask("GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    stop(lent.server).await;
}

#[tokio::test]
async fn what_an_older_version_granted_one_way_waits_for_the_person() {
    // Only to look: nobody has to be asked.
    let mut lent = Lent::new("view").await;
    lent.as_before();
    lent.keep();
    lent.up().await;
    stop(lent.server).await;

    for grant in ["spawn", "control"] {
        let mut lent = Lent::new(grant).await;
        lent.as_before();
        lent.keep();
        let waiting = || {
            let id = lent.id.parse().unwrap();
            lent.there.state.peers.standing().waiting(id)
        };
        until("the word that it waits", waiting).await;
        assert!(lent.link().is_none(), "{grant}");
        let seen = lent.seen().await;
        assert_eq!(
            (&seen["online"], &seen["link"]),
            (&Value::Null, &json!("waiting"))
        );
        assert_eq!(listed(&lent.mac).await["link"], "confirm", "{grant}");
        assert_eq!(only(&lent.mac).both_ways, None);

        // The same grant saved again is the yes.
        lent.regrant(grant).await;
        lent.up().await;
        assert_eq!(lent.seen().await["link"], Value::Null);
        assert_eq!(listed(&lent.mac).await["link"], Value::Null);
        stop(lent.server).await;
    }

    // One that got here by itself has had the use of it.
    let mut lent = Lent::new("control").await;
    lent.as_before();
    assert!(lent.mac.state.peers.must_confirm(&only(&lent.mac)));
    let request = Request::builder()
        .uri("/api/peer/hello")
        .header("host", "127.0.0.1:8787")
        .header("x-tendly-channel", "1")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", key_of(&lent.there)),
        )
        .body(Body::empty())
        .unwrap();
    let hello = lent.mac.app().oneshot(request).await.unwrap();
    assert_eq!(hello.status(), StatusCode::OK);
    assert!(!lent.mac.state.peers.must_confirm(&only(&lent.mac)));
    lent.keep();
    lent.up().await;
    stop(lent.server).await;
}

#[tokio::test]
async fn an_open_stream_nobody_reads_holds_up_no_other_and_nothing_is_done_twice() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let lent = Lent::new("control").await;
    let acts = Arc::new(AtomicUsize::new(0));
    let count = acts.clone();
    let app = axum::Router::new()
        .route(
            "/api/peer/big",
            axum::routing::get(|| async { vec![7u8; 4 << 20] }),
        )
        .route(
            "/api/peer/proxy/sessions/x/act",
            axum::routing::post(move || async move {
                count.fetch_add(1, Ordering::SeqCst);
                std::future::pending::<()>().await
            }),
        );
    lent.mac.state.peers.serve_with(app);
    lent.keep();
    lent.up().await;

    let big = || async {
        let mut walk = crate::peer_route::Walk::new(&lent.there.state, &only(&lent.there));
        let route = walk.next().await.unwrap();
        let request = reqwest::Client::new()
            .get(format!("{}api/peer/big", route.base))
            .bearer_auth(&route.secret)
            .build()
            .unwrap();
        route.channel.unwrap().send(request).await.unwrap()
    };
    let mut unread = Vec::new();
    for _ in 0..12 {
        unread.push(big().await);
    }
    let whole = tokio::time::timeout(Duration::from_secs(10), async {
        big().await.bytes().await.unwrap()
    });
    assert_eq!(whole.await.expect("not held up").len(), 4 << 20);
    drop(unread);

    // Cut while it is being done, it is told as failed and not sent again.
    let path = format!("/api/machines/{}/sessions/x/act", lent.id);
    let cut = async {
        until("the act", || acts.load(Ordering::SeqCst) == 1).await;
        let standing = lent.there.state.peers.standing();
        standing.cut_borrowed(lent.id.parse().unwrap());
    };
    let ((status, said), ()) = tokio::join!(lent.ask("POST", &path, json!({})), cut);
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
    let said = said["error"].as_str().unwrap();
    assert!(said.contains("may have been done"), "{said}");
    // With no link to open a stream on, nothing was sent, and it says no such thing.
    assert!(lent.link().is_none());
    let (status, said) = lent.ask("POST", &path, json!({})).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(
        said["error"],
        format!("{} cannot be reached", only(&lent.there).name)
    );
    lent.up().await;
    assert_eq!(big().await.status(), 200, "the next link works");
    assert_eq!(acts.load(Ordering::SeqCst), 1);
    stop(lent.server).await;
}

#[tokio::test]
async fn an_agent_is_told_when_what_it_asked_for_may_be_done_already() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let lent = Lent::new("control").await;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    lent.mac.state.peers.serve_with(axum::Router::new().route(
        "/api/peer/call",
        axum::routing::post(move || async move {
            count.fetch_add(1, Ordering::SeqCst);
            std::future::pending::<()>().await
        }),
    ));
    lent.keep();
    let there = &lent.there.state;
    let store = &there.store;
    let repo = lent.there.path.join("repo");
    let workspace = store.create_workspace("w", repo.to_str().unwrap()).unwrap();
    let session = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "asks")
        .unwrap();
    let mac = lent.id.parse().unwrap();
    there.peers.started(session.id, mac, "theirs");
    let ask = |action: &str| {
        let arguments =
            json!({ "machine": lent.id, "action": action, "id": "theirs", "text": "go on" });
        async move {
            let caller = crate::agent::Caller::Session(session.id);
            let asked = crate::peers::forward(there, caller, "tendly_session", &arguments).await;
            asked.unwrap_err().message
        }
    };
    for (n, action, unsure) in [(1, "message", true), (2, "result", false)] {
        lent.up().await;
        let cut = async {
            until("the call", || calls.load(Ordering::SeqCst) == n).await;
            there.peers.standing().cut_borrowed(mac);
        };
        let (said, ()) = tokio::join!(ask(action), cut);
        assert_eq!(said.contains("may have been done"), unsure, "{said}");
        // Never sent, it is only away.
        let said = ask(action).await;
        assert!(said.contains("cannot be reached"), "{said}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2, "nothing is sent again");
    stop(lent.server).await;
}

#[tokio::test]
async fn a_page_that_answers_for_a_machine_is_not_the_machine() {
    use axum::{response::Html, routing::get};
    let lent = Lent::new("view").await;
    lent.keep();
    lent.up().await;
    let serve = |app: axum::Router| async {
        let listener = listen("127.0.0.1:0".parse().unwrap()).await;
        let at = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{at}/")
    };
    // Called without a channel, as an address with a certificate is: what a
    // proxy there says to everyone comes back as an answer.
    let id = lent.id.parse().unwrap();
    let there = &lent.there.state;
    let point_at = |url: String| {
        there.peers.amend(id, |peer| {
            peer.url = Some(url);
            peer.old = Some(true);
        });
    };
    let reaches = || async { Box::pin(peers::reaches(there, &only(&lent.there))).await };
    for said in ["<html>Sign in</html>", "{}", r#"{"peer_api":1}"#] {
        let hello = get(move || async move { Html(said) });
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        let hello = hello.layer(axum::middleware::from_fn(
            move |request: Request<Body>, next: axum::middleware::Next| {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                next.run(request)
            },
        ));
        point_at(serve(axum::Router::new().route("/api/peer/hello", hello)).await);
        assert!(!reaches().await, "{said}");
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1, "{said}");
    }
    // The link is not given up for it.
    pass(60).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(lent.link().is_some_and(|link| !link.retired()));
    assert_eq!(lent.seen().await["via"], "borrowed");

    // An address after it that is the machine's own is still come to.
    let (at, server) = serve_at(&lent.mac, 0).await;
    there
        .peers
        .amend(id, |peer| peer.away = Some(format!("http://{at}/")));
    assert!(reaches().await);
    stop(server).await;
    stop(lent.server).await;
}

#[tokio::test]
async fn one_link_is_kept_for_a_pairing_and_not_many_are_made() {
    use crate::peer_link::{Asked, ask};
    let lent = Lent::new("view").await;
    let ask = || async { Box::pin(ask(&lent.mac.state, &only(&lent.mac))).await };
    let mut last: Option<Arc<crate::peer_link::Borrowed>> = None;
    let mut lines = Vec::new();
    for _ in 0..3 {
        let asked = ask().await;
        assert!(matches!(asked, Asked::Lent { .. }));
        lines.push(asked);
        until("the new link", || {
            lent.link()
                .is_some_and(|link| last.as_ref().is_none_or(|last| !Arc::ptr_eq(&link, last)))
        })
        .await;
        if let Some(last) = last.replace(lent.link().unwrap()) {
            assert!(last.open().await.is_err(), "the one before is cut");
        }
    }
    assert!(matches!(ask().await, Asked::Failed), "too many at once");
    pass(10).await;
    assert!(matches!(ask().await, Asked::Lent { .. }));
    // Offered outside a channel it is not taken, whoever asks.
    let outside = reqwest::Client::new()
        .get(format!("http://{}/api/peer/link", lent.at))
        .bearer_auth(key_of(&lent.mac))
        .header("connection", "upgrade")
        .header("upgrade", "tendly-link")
        .send()
        .await
        .unwrap();
    assert_eq!(outside.status(), 400);
    stop(lent.server).await;
}

#[tokio::test]
async fn a_machine_reached_directly_needs_no_link_and_gives_up_the_one_it_has() {
    use crate::peer_link::{Asked, ask};
    let lent = Lent::new("view").await;
    lent.keep();
    lent.up().await;
    // It serves where the other gets to as well, from now on.
    let (at, server) = serve_at(&lent.mac, 0).await;
    let id = lent.id.parse().unwrap();
    let there = &lent.there.state.peers;
    there.amend(id, |peer| peer.url = Some(format!("http://{at}/")));
    assert_eq!(lent.seen().await["via"], "borrowed", "nobody waits for it");
    let link = lent.link().unwrap();
    let open = link.open().await.unwrap();
    pass(60).await;
    until("the direct way", || link.retired()).await;
    let seen = lent.seen().await;
    assert_eq!(
        (&seen["online"], &seen["via"]),
        (&json!(true), &json!("other"))
    );
    pass(6).await;
    assert!(lent.link().is_some(), "what is open goes on");
    drop(open);
    pass(6).await;
    until("its end", || lent.link().is_none()).await;
    let asked = Box::pin(ask(&lent.mac.state, &only(&lent.mac))).await;
    assert!(matches!(asked, Asked::NotNeeded));
    assert!(lent.link().is_none());

    // Gone again, the next time it asks there is a link.
    stop(server).await;
    pass(60).await;
    lent.up().await;
    stop(lent.server).await;
}

#[tokio::test]
async fn an_older_version_is_asked_again_after_ten_minutes_or_once_it_was_updated() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let mut lent = Lent::new("control").await;
    lent.as_before();
    let there = lent.there.app();
    stop(std::mem::replace(&mut lent.server, tokio::spawn(async {}))).await;
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let updated = Arc::new(AtomicBool::new(false));
    let is_new = updated.clone();
    let app = there.layer(axum::middleware::from_fn(
        move |request: Request<Body>, next: axum::middleware::Next| {
            let (count, is_new) = (count.clone(), is_new.clone());
            async move {
                if request.uri().path() == "/api/peer/link" {
                    count.fetch_add(1, Ordering::SeqCst);
                    return axum::response::IntoResponse::into_response(StatusCode::NOT_FOUND);
                }
                let hello = request.uri().path() == "/api/peer/hello";
                let answer = next.run(request).await;
                if !hello || is_new.load(Ordering::SeqCst) {
                    return answer;
                }
                // An older one does not say what it speaks.
                let body = axum::body::to_bytes(answer.into_body(), 1 << 20).await;
                let mut said: Value = serde_json::from_slice(&body.unwrap()).unwrap();
                said.as_object_mut().unwrap().remove("channel").unwrap();
                axum::response::IntoResponse::into_response(axum::Json(said))
            }
        },
    ));
    let listener = listen(lent.at).await;
    let app = crate::peer_route::listening(app);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    lent.keep();
    let times = |n: usize| {
        let asked = asked.clone();
        move || asked.load(Ordering::SeqCst) == n
    };
    until("the question", times(1)).await;
    let id = only(&lent.mac).id;
    let standing = lent.mac.state.peers.standing();
    until("the answer", || standing.lacks(id)).await;
    let seen = listed(&lent.mac).await;
    assert_eq!(seen["online"], true, "all else is as before");
    assert_eq!(seen["link"], Value::Null, "nothing to allow yet");
    pass(9 * 60).await;
    assert!(times(1)());
    pass(61).await;
    until("the next question", times(2)).await;
    until("the answer", || standing.lacks(id)).await;

    // Updated, it is asked as soon as it is heard from.
    listed(&lent.mac).await;
    assert!(times(2)());
    updated.store(true, Ordering::SeqCst);
    listed(&lent.mac).await;
    until("the question to the new one", times(3)).await;

    // And one that calls here without keeping links is said to be older.
    let hello = |speaks: &'static str| {
        reqwest::Client::new()
            .get(format!("http://{}/api/peer/hello", lent.at))
            .bearer_auth(key_of(&lent.mac))
            .header("x-tendly-channel", speaks)
            .send()
    };
    assert_eq!(hello("1").await.unwrap().status(), 200);
    let seen = lent.seen().await;
    assert_eq!(
        (&seen["online"], &seen["link"]),
        (&Value::Null, &json!("old"))
    );
    assert_eq!(hello("2").await.unwrap().status(), 200);
    assert_eq!(lent.seen().await["link"], Value::Null);
    stop(server).await;
}

// ---- What a paired machine has open here, however it got here.

/// One terminal, and what is typed into it from several places.
struct Shell {
    there: Fixture,
    at: SocketAddr,
    server: tokio::task::JoinHandle<()>,
    session: String,
    process: Arc<tendly_runtime::RuntimeSession>,
}

/// A socket on it, whichever way it goes.
type Typing = tokio_tungstenite::WebSocketStream<Box<dyn crate::peer_route::Wire>>;

impl Shell {
    async fn new() -> Self {
        let (there, at, server) = proving().await;
        let store = &there.state.store;
        let repo = there.path.join("repo");
        let workspace = store
            .create_workspace("shared", repo.to_str().unwrap())
            .unwrap();
        let session = store
            .create_session(workspace.id, ProviderKind::Terminal, "shell")
            .unwrap();
        let (program, args) = waiting_process(&["-i"]);
        let process = there.state.runtime.start(
            session.id.to_string(),
            tendly_runtime::SpawnSpec {
                program,
                args,
                cwd: repo,
                env: BTreeMap::new(),
                env_remove: Vec::new(),
            },
        );
        let process = process.await.unwrap();
        Self {
            session: session.id.to_string(),
            there,
            at,
            server,
            process,
        }
    }
    /// A machine with full control here, and its key.
    async fn machine(&self) -> (Fixture, Uuid, String) {
        let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        let known: Vec<_> = self.ids();
        let (_, key) = paired(&here, &self.there, self.at, peers::Grant::Control).await;
        let id = self.ids().into_iter().find(|id| !known.contains(id));
        (here, id.unwrap(), key)
    }
    fn ids(&self) -> Vec<Uuid> {
        let all = self.there.state.peers.list();
        all.into_iter().map(|peer| peer.id).collect()
    }
    async fn open(&self, path: &str, key: &str, wire: Box<dyn crate::peer_route::Wire>) -> Typing {
        let url = format!("ws://{}{path}/{}/pty/ws", self.at, self.session);
        let mut request = url.into_client_request().unwrap();
        let bearer = format!("Bearer {key}").parse().unwrap();
        request.headers_mut().insert(header::AUTHORIZATION, bearer);
        let opened = tokio_tungstenite::client_async(request, wire).await;
        opened.unwrap().0
    }
    async fn wire(&self) -> Box<dyn crate::peer_route::Wire> {
        Box::new(tokio::net::TcpStream::connect(self.at).await.unwrap())
    }
    /// As over HTTPS or Tailscale: its key, on a connection nothing else marks.
    async fn by_key(&self, key: &str) -> Typing {
        self.open("/api/peer/proxy/sessions", key, self.wire().await)
            .await
    }
    /// Through a channel, as on a LAN.
    async fn by_channel(&self, here: &Fixture, key: &str) -> Typing {
        let mut walk = crate::peer_route::Walk::new(&here.state, &only(here));
        let route = walk.next().await.unwrap();
        let wire = route.channel.expect("a channel").stream();
        self.open("/api/peer/proxy/sessions", key, wire).await
    }
    /// The person's own, on that computer.
    async fn window(&self) -> Typing {
        self.open("/api/sessions", "there-token", self.wire().await)
            .await
    }
    /// Whether what is typed there is run.
    async fn runs(&self, socket: &mut Typing, word: &str) -> bool {
        let input = json!({ "type": "input", "data": announce("AD", word) }).to_string();
        let _ = socket.send(WsMessage::Text(input.into())).await;
        let done = format!("AD_{word}_READY");
        for _ in 0..40 {
            let said = self.process.snapshot().into_iter();
            let said: Vec<u8> = said
                .filter_map(|event| match event {
                    tendly_runtime::RuntimeEvent::Output { data, .. } => Some(data),
                    _ => None,
                })
                .flatten()
                .collect();
            if String::from_utf8_lossy(&said).contains(&done) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        false
    }
    fn open_here(&self) -> usize {
        self.there.state.peers.open_here().count()
    }
    async fn change(&self, method: &str, id: Uuid, body: Value) {
        let path = format!("/api/peers/{id}");
        let (status, said) = call_on(&self.there, self.at, method, &path, body).await;
        assert!(status.is_success(), "{said}");
    }
}

async fn closed(socket: &mut Typing) -> bool {
    let ended = async { while let Some(Ok(_)) = socket.next().await {} };
    tokio::time::timeout(Duration::from_secs(3), ended)
        .await
        .is_ok()
}

#[tokio::test]
async fn a_terminal_opened_directly_takes_nothing_more_once_full_control_is_over() {
    let shell = Shell::new().await;
    let (_other, _, other_key) = shell.machine().await;
    let mut others = shell.by_key(&other_key).await;
    let mut window = shell.window().await;
    for (n, end) in ["view", "spawn", "keys", "removed"].into_iter().enumerate() {
        let (here, id, key) = shell.machine().await;
        let mut lan = shell.by_channel(&here, &key).await;
        let mut https = shell.by_key(&key).await;
        assert!(shell.runs(&mut lan, &format!("LAN{n}")).await);
        assert!(shell.runs(&mut https, &format!("HTTPS{n}")).await);
        match end {
            "keys" => shell.there.state.peers.amend(id, |peer| {
                peer.inbound = crate::peers::digest("another key altogether");
            }),
            "removed" => shell.change("DELETE", id, Value::Null).await,
            grant => shell.change("PUT", id, json!({ "grant": grant })).await,
        }
        assert!(
            !shell.runs(&mut lan, &format!("LANAFTER{n}")).await,
            "{end}: typed through a channel"
        );
        assert!(
            !shell.runs(&mut https, &format!("HTTPSAFTER{n}")).await,
            "{end}: typed at an address"
        );
        assert!(closed(&mut lan).await && closed(&mut https).await, "{end}");
        until("nothing to be kept of them", || shell.open_here() == 1).await;
        // Nobody else's.
        assert!(shell.runs(&mut others, &format!("OTHER{n}")).await);
        assert!(shell.runs(&mut window, &format!("WINDOW{n}")).await);
    }
    assert!(shell.process.running());
    stop(shell.server).await;
}

#[tokio::test]
async fn what_a_machine_has_open_goes_on_while_it_may_and_is_forgotten_once_closed() {
    let shell = Shell::new().await;
    let (here, id, key) = shell.machine().await;
    let mut lan = shell.by_channel(&here, &key).await;
    let mut https = shell.by_key(&key).await;
    assert_eq!(shell.open_here(), 2);
    // Another name, another address, and what it may do saved again.
    let peers = &shell.there.state.peers;
    peers.amend(id, |peer| {
        peer.name = "renamed".into();
        peer.lan = Some("http://192.168.7.7:1/".into());
    });
    shell.change("PUT", id, json!({ "grant": "control" })).await;
    assert!(shell.runs(&mut lan, "LAN").await);
    assert!(shell.runs(&mut https, "HTTPS").await);

    // Closed by the caller, politely or not, or refused: nothing is kept.
    lan.close(None).await.unwrap();
    assert!(closed(&mut lan).await);
    drop(https);
    until("both to be forgotten", || shell.open_here() == 0).await;
    let missing = format!("ws://{}/api/peer/proxy/sessions/{id}/pty/ws", shell.at);
    let mut request = missing.into_client_request().unwrap();
    let bearer = format!("Bearer {key}").parse().unwrap();
    request.headers_mut().insert(header::AUTHORIZATION, bearer);
    match connect_async(request).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(answer)) => {
            assert_eq!(answer.status(), StatusCode::NOT_FOUND);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(shell.open_here(), 0);

    // Raised from less, it opens again.
    shell.change("PUT", id, json!({ "grant": "view" })).await;
    shell.change("PUT", id, json!({ "grant": "control" })).await;
    let mut again = shell.by_key(&key).await;
    assert!(shell.runs(&mut again, "AGAIN").await);
    stop(shell.server).await;
}

#[tokio::test]
async fn pairing_identity_is_optional_in_both_directions_with_version_one() {
    // An old caller sends no capability, and receives an ordinary pairing.
    let (there, address, server) = proving().await;
    let code = there.state.peers.invite(peers::Grant::Spawn);
    let body = json!({"code": code, "name": "Old", "url": null, "token": "k".repeat(40), "grant": "view", "peer_api": 1});
    let client = reqwest::Client::new();
    let reply: Value = client
        .post(format!("http://{address}/api/peer/pair"))
        .header("x-tendly-client", "peer")
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reply["peer_api"], 1);
    assert!(reply.get("identity").is_none());
    let hello: Value = client
        .get(format!("http://{address}/api/peer/hello"))
        .bearer_auth(reply["token"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hello["grant"], "spawn");
    assert!(hello.get("identity").is_none());
    stop(server).await;

    // An old recipient rejects unknown fields. It returns no identity proof.
    let app = axum::Router::new().route("/api/peer/pair", axum::routing::post(
        |headers: axum::http::HeaderMap, axum::Json(pair): axum::Json<Value>| async move {
            assert_eq!(headers["x-tendly-identity-version"], "1");
            assert_eq!(pair["peer_api"], 1);
            assert!(pair.as_object().unwrap().keys().all(|key|
                matches!(key.as_str(), "name" | "url" | "token" | "grant" | "code" | "peer_api")));
            axum::Json(json!({"peer_api":1, "name":"Old", "token":"o".repeat(40), "grant":"spawn"}))
        }))
        .route("/api/peer/hello", axum::routing::get(|| async {
            axum::Json(json!({"peer_api":1, "name":"Old", "grant":"spawn", "ticket_runs":1}))
        }));
    let listener = listen("127.0.0.1:0".parse().unwrap()).await;
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let here = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (status, _) = call(
        here.app(),
        "POST",
        "/api/peers",
        json!({"address":address.to_string(),"code":"test","grant":"view"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let old = only(&here).id;
    assert_eq!(listed(&here).await["online"], true);
    here.state.peers.forget_all();
    let (status, _) = call(
        here.app(),
        "POST",
        "/api/peers",
        json!({"address":address.to_string(),"code":"test","grant":"view"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(here.state.peers.replacement(old), None);
    stop(server).await;
}
