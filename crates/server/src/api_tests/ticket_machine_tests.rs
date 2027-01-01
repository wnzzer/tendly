//! Tickets that name another paired machine: what planning accepts, what it
//! asks that machine, and that none of them ever starts here.

use super::agent_roles_tests::{agent_call, names, running, tools_of};
use super::orchestrator_tests::{approved, brain_with_token, ticket, view_of};
use super::peer_tests::{call_on, listen, paired, proving, stop};
use super::*;
use std::collections::HashMap;
use tendly_domain::TicketStage;

/// A machine paired with `here`. It is this build behind a layer that decides
/// what its `hello` says of `ticket_runs`, which takes calls without a channel
/// so that the layer can read them.
struct There {
    f: Fixture,
    id: Uuid,
    address: SocketAddr,
    runs: Arc<std::sync::Mutex<Value>>,
    /// Requests it was sent, and the status its `hello` answers with instead.
    asked: Arc<std::sync::atomic::AtomicUsize>,
    hello: Arc<std::sync::Mutex<Option<StatusCode>>>,
    server: tokio::task::JoinHandle<()>,
}

async fn there(here: &Fixture, grant: peers::Grant) -> There {
    let (f, address, server) = proving().await;
    stop(server).await;
    let runs = Arc::new(std::sync::Mutex::new(json!(1)));
    let says = runs.clone();
    let asked = Arc::<std::sync::atomic::AtomicUsize>::default();
    let hello = Arc::<std::sync::Mutex<Option<StatusCode>>>::default();
    let (count, status) = (asked.clone(), hello.clone());
    let app = f.app().layer(axum::middleware::from_fn(
        move |mut request: Request<Body>, next: axum::middleware::Next| {
            let says = says.lock().unwrap().clone();
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let status = *status.lock().unwrap();
            async move {
                let path = request.uri().path().to_owned();
                if path == "/api/peer/channel" {
                    return axum::response::IntoResponse::into_response(StatusCode::NOT_FOUND);
                }
                if let Some(status) = status.filter(|_| path == "/api/peer/hello") {
                    return axum::response::IntoResponse::into_response(status);
                }
                request.headers_mut().remove("x-tendly-channel");
                let response = next.run(request).await;
                if path != "/api/peer/hello" || !response.status().is_success() {
                    return response;
                }
                let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
                let mut hello: Value = serde_json::from_slice(&body).unwrap();
                hello.as_object_mut().unwrap().remove("ticket_runs");
                if !says.is_null() {
                    hello["ticket_runs"] = says;
                }
                axum::response::IntoResponse::into_response(axum::Json(hello))
            }
        },
    ));
    let listener = listen(address).await;
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (id, _) = paired(here, &f, address, grant).await;
    let id = id.parse().unwrap();
    // Without a channel it is only called as a version that said it has none.
    here.state.peers.amend(id, |peer| peer.old = Some(true));
    let (_, listed) = call(here.app(), "GET", "/api/peers", Value::Null).await;
    let listed = listed["peers"].as_array().unwrap();
    let seen = listed.iter().find(|peer| peer["id"] == json!(id)).unwrap();
    assert_eq!(seen["online"], true, "{seen}");
    There {
        f,
        id,
        address,
        runs,
        asked,
        hello,
        server,
    }
}

fn here() -> Fixture {
    Fixture::new("127.0.0.1:8787".parse().unwrap(), None)
}

/// A ticket for `there`, on its own Codex endpoint.
fn remote(here: &Fixture, there: &There, key: &str) -> Value {
    let mut input = ticket(here, key, &[], "conclusion");
    input["machine"] = json!(there.id);
    input["endpoint_id"] = json!(there.f.endpoint("codex"));
    input
}

fn with(mut input: Value, changes: Value) -> Value {
    for (key, value) in changes.as_object().unwrap() {
        input[key] = value.clone();
    }
    input
}

async fn plan(f: &Fixture, token: &str, tickets: Value) -> Value {
    let arguments = json!({ "action": "plan", "title": "Elsewhere", "tickets": tickets });
    agent_call(f, token, "tendly_ticket", arguments).await
}

async fn update(f: &Fixture, token: &str, id: &Value, changes: Value) -> Value {
    let arguments = json!({ "action": "update", "ticket_id": id, "changes": changes });
    agent_call(f, token, "tendly_ticket", arguments).await
}

fn refused(result: &Value, words: &str) {
    assert_eq!(result["isError"], true, "{words}: {result}");
    let said = result["content"][0]["text"].as_str().unwrap();
    assert!(said.contains(words), "{words:?} is not in {said:?}");
}

fn record(f: &Fixture, id: &Value) -> tendly_domain::Ticket {
    let id = id.as_str().unwrap().parse().unwrap();
    f.state.store.ticket(id).unwrap().unwrap()
}

fn rename(f: &Fixture, id: Uuid, name: &str) {
    f.state.peers.amend(id, |peer| peer.name = name.into());
}

#[tokio::test]
async fn ticket_machine_is_kept_by_id_shown_with_its_name_and_can_be_cleared() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::Spawn).await;
    let name = f.state.peers.list()[0].name.clone();

    let named = with(
        remote(&f, &other, "A"),
        json!({ "machine": name.to_uppercase() }),
    );
    let planned = plan(&f, &token, json!([named, ticket(&f, "B", &[], "code")])).await;
    assert_eq!(planned["isError"], false, "{planned}");
    let planned = tool_text(&planned);
    assert_eq!(planned["warnings"], json!([]), "all of it was checked");
    let (a, b) = (&planned["tickets"][0]["id"], &planned["tickets"][1]["id"]);
    assert_eq!(record(&f, a).machine, Some(other.id));
    assert_eq!(record(&f, b).machine, None);

    let requirement = planned["requirement_id"].as_str().unwrap();
    let view = view_of(&f, requirement).await;
    assert_eq!(view["tickets"][0]["machine"], json!(other.id));
    assert_eq!(view["tickets"][0]["machine_name"], json!(name));
    assert_eq!(view["tickets"][0]["fallback_options"], json!([]));
    assert!(view["tickets"][1].get("machine").is_none());
    let list = tool_text(&agent_call(&f, &token, "tendly_ticket", json!({"action":"list"})).await);
    assert_eq!(
        list["requirements"][0]["tickets"][0]["machine_name"],
        json!(name)
    );
    let get = json!({ "action": "get", "ticket_id": a });
    let get = tool_text(&agent_call(&f, &token, "tendly_ticket", get).await);
    assert_eq!(get["tickets"][0]["machine"], json!(other.id));

    let added = json!({ "action": "add", "requirement_id": requirement, "ticket": remote(&f, &other, "C") });
    let added = agent_call(&f, &token, "tendly_ticket", added).await;
    assert_eq!(added["isError"], false, "{added}");
    assert_eq!(
        record(&f, &tool_text(&added)["added"]).machine,
        Some(other.id)
    );

    // Another machine is another set of endpoints: the old one does not stay.
    refused(
        &update(&f, &token, b, json!({ "machine": name })).await,
        "names no endpoint_id",
    );
    refused(
        &update(&f, &token, a, json!({ "machine": "" })).await,
        "names no endpoint_id",
    );
    let there_endpoint = other.f.endpoint("codex");
    let moved = json!({ "machine": name, "endpoint_id": there_endpoint });
    let moved = update(&f, &token, b, moved).await;
    assert_eq!(moved["isError"], false, "{moved}");
    assert_eq!(record(&f, b).machine, Some(other.id));
    // Named again, it did not move and keeps its endpoint.
    let same = update(&f, &token, b, json!({ "machine": name, "title": "Same" })).await;
    assert_eq!(same["isError"], false, "{same}");
    assert_eq!(record(&f, b).endpoint_id, Some(there_endpoint));
    let back = json!({ "machine": "", "endpoint_id": f.endpoint("codex") });
    let back = update(&f, &token, b, back).await;
    assert_eq!(back["isError"], false, "{back}");
    assert_eq!(record(&f, b).machine, None);

    // One that a worker had, queued again, has started.
    let worker = f
        .state
        .store
        .create_session(record(&f, b).workspace_id, ProviderKind::Codex, "worker")
        .unwrap();
    let mut started = record(&f, b);
    started.session_id = Some(worker.id);
    for stage in [TicketStage::Queued, TicketStage::Running] {
        started.stage = stage;
        f.state.store.update_ticket(&started).unwrap();
        let moved = json!({ "machine": name, "endpoint_id": there_endpoint });
        refused(&update(&f, &token, b, moved).await, "has started");
        assert_eq!(record(&f, b).machine, None);
    }
    stop(other.server).await;
}

#[tokio::test]
async fn ticket_machine_refuses_what_a_ticket_elsewhere_cannot_do() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::Spawn).await;
    let backup = f.endpoint("pi");
    let cases = [
        (
            json!({ "deliverable": "code", "push_to": ["test"] }),
            "cannot push",
        ),
        (json!({ "deliverable": "external" }), "something external"),
        (json!({ "deliverable": "release" }), "or a release"),
        (
            json!({ "deliverable": "code", "integration": true }),
            "integration",
        ),
        (
            json!({ "fallback_endpoints": [backup] }),
            "takes no fallback_endpoints",
        ),
        (
            json!({ "fallback_endpoints": [] }),
            "takes no fallback_endpoints",
        ),
        (
            json!({ "providers": ["codex"] }),
            "takes no fallback_endpoints",
        ),
        (json!({ "risk": "R2" }), "this one is R2"),
        (json!({ "risk": "R3" }), "this one is R3"),
        (json!({ "endpoint_id": null }), "names no endpoint_id"),
        (
            json!({ "endpoint_id": f.endpoint("codex") }),
            "not of this one's",
        ),
        (
            json!({ "endpoint_id": other.f.endpoint("pi") }),
            "is not for Codex",
        ),
        (
            json!({ "model": "no-such-model" }),
            "Model \"no-such-model\" is unavailable",
        ),
        (json!({ "effort": "enormous" }), "ffort"),
        (
            json!({ "machine": "nowhere" }),
            "No paired machine is called",
        ),
    ];
    for (changes, words) in &cases {
        let input = with(remote(&f, &other, "A"), changes.clone());
        refused(&plan(&f, &token, json!([input])).await, words);
    }
    // The same rules hold for a change to a planned ticket.
    let planned = tool_text(&plan(&f, &token, json!([remote(&f, &other, "A")])).await);
    let id = &planned["tickets"][0]["id"];
    let before = record(&f, id);
    for (changes, words) in &cases {
        if changes.get("endpoint_id").is_some_and(Value::is_null) {
            continue;
        }
        let mut changes = changes.clone();
        if changes.get("push_to").is_some() {
            changes["isolated"] = json!(true);
        }
        refused(&update(&f, &token, id, changes).await, words);
    }
    assert_eq!(record(&f, id), before, "a refused change saves nothing");
    // A local ticket takes its backup policy off before it goes elsewhere.
    let local = with(
        ticket(&f, "L", &[], "conclusion"),
        json!({ "fallback_endpoints": [] }),
    );
    let planned = tool_text(&plan(&f, &token, json!([local])).await);
    let id = &planned["tickets"][0]["id"];
    let there_endpoint = other.f.endpoint("codex");
    let go = json!({ "machine": other.id, "endpoint_id": there_endpoint });
    refused(
        &update(&f, &token, id, go.clone()).await,
        "takes no fallback",
    );
    let go = with(go, json!({ "fallback_endpoints": null, "providers": [] }));
    let went = update(&f, &token, id, go).await;
    assert_eq!(went["isError"], false, "{went}");
    stop(other.server).await;
}

/// A run on another machine is not told of Fast, so no ticket there has it.
#[tokio::test]
async fn ticket_machine_refuses_fast_and_drops_the_one_a_ticket_had() {
    const REFUSED: &str = "Tickets on a paired machine do not support Fast yet";
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::Spawn).await;
    let fast = json!({ "codex_fast": true });
    let asks = with(remote(&f, &other, "A"), fast.clone());
    refused(&plan(&f, &token, json!([asks.clone()])).await, REFUSED);

    let tickets = json!([
        with(remote(&f, &other, "A"), json!({ "codex_fast": false })),
        ticket(&f, "B", &[], "conclusion"),
        ticket(&f, "C", &[], "conclusion"),
    ]);
    let planned = tool_text(&plan(&f, &token, tickets).await);
    let [a, b, c] = [0, 1, 2].map(|at| &planned["tickets"][at]["id"]);
    let requirement = planned["requirement_id"].as_str().unwrap();
    let add = json!({ "action": "add", "requirement_id": requirement,
        "ticket": with(asks, json!({ "key": "D" })) });
    let added = agent_call(&f, &token, "tendly_ticket", add).await;
    refused(&added, REFUSED);
    refused(&update(&f, &token, a, fast.clone()).await, REFUSED);
    let endpoint = other.f.endpoint("codex");
    let executor = json!({ "provider": "codex", "endpoint_id": endpoint, "codex_fast": true });
    let path = format!("/api/orchestrator/tickets/{}/executor", a.as_str().unwrap());
    let (code, said) = call(f.app(), "PUT", &path, executor).await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{said}");
    assert!(said.to_string().contains(REFUSED), "{said}");

    // Moved there, one that had Fast here is Standard, and that is said.
    let change = |id: &Value, change: &dyn Fn(&mut tendly_domain::Ticket)| {
        let mut ticket = record(&f, id);
        change(&mut ticket);
        f.state.store.update_ticket(&ticket).unwrap();
    };
    change(b, &|ticket| ticket.codex_fast = true);
    let go = json!({ "machine": other.id, "endpoint_id": endpoint });
    refused(
        &update(&f, &token, b, with(go.clone(), fast.clone())).await,
        REFUSED,
    );
    let went = update(&f, &token, b, go).await;
    assert_eq!(went["isError"], false, "{went}");
    let note = tool_text(&went)["codex_fast_note"].to_string();
    assert!(note.contains("tickets on a paired machine"), "{went}");
    assert!(!record(&f, b).codex_fast);

    // The same for one that has started, by the tool and by the page.
    let worker = f
        .state
        .store
        .create_session(record(&f, c).workspace_id, ProviderKind::Codex, "worker")
        .unwrap();
    change(c, &|ticket| {
        ticket.codex_fast = true;
        ticket.stage = TicketStage::Running;
        ticket.session_id = Some(worker.id);
    });
    let go = json!({ "machine": other.id, "provider": "codex", "endpoint_id": endpoint });
    let tool = with(go.clone(), json!({ "action": "restart", "ticket_id": c }));
    let asked = agent_call(
        &f,
        &token,
        "tendly_ticket",
        with(tool, json!({ "codex_fast": true })),
    );
    refused(&asked.await, REFUSED);
    assert!(record(&f, c).codex_fast && record(&f, c).machine.is_none());
    let path = format!("/api/orchestrator/tickets/{}/restart", c.as_str().unwrap());
    let (code, said) = call(f.app(), "POST", &path, with(go.clone(), fast)).await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{said}");
    let (code, said) = call(f.app(), "POST", &path, go.clone()).await;
    assert_eq!(code, StatusCode::OK, "{said}");
    let note = said["codex_fast_note"].to_string();
    assert!(note.contains("tickets on a paired machine"), "{said}");
    assert!(!record(&f, c).codex_fast && record(&f, c).machine == Some(other.id));

    // One saved by a version that let it have Fast is not shown with it, and
    // is sent out anew without anyone choosing a speed.
    change(c, &|ticket| ticket.codex_fast = true);
    let view = view_of(&f, requirement).await;
    let shown = |view: &Value| {
        let tickets = view["tickets"].as_array().unwrap();
        let row = tickets.iter().find(|ticket| ticket["id"] == *c).unwrap();
        row["codex_fast"].clone()
    };
    assert_eq!(shown(&view), false);
    let list = tool_text(&agent_call(&f, &token, "tendly_ticket", json!({"action":"list"})).await);
    assert_eq!(shown(&list["requirements"][0]), false);
    let (code, said) = call(f.app(), "POST", &path, go).await;
    assert_eq!(code, StatusCode::OK, "{said}");
    assert!(!record(&f, c).codex_fast);
    stop(other.server).await;
}

#[tokio::test]
async fn ticket_machine_asks_that_machine_whether_it_takes_tickets() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::View).await;
    let one = json!([remote(&f, &other, "A")]);
    refused(&plan(&f, &token, one.clone()).await, "start sessions too");
    let mine = other.f.state.peers.list()[0].id;
    let regrant = format!("/api/peers/{mine}");
    let spawn = json!({ "grant": "spawn" });
    let (code, said) = call_on(&other.f, other.address, "PUT", &regrant, spawn).await;
    assert_eq!(code, StatusCode::OK, "{said}");
    for says in [Value::Null, json!(0), json!("1")] {
        *other.runs.lock().unwrap() = says;
        refused(&plan(&f, &token, one.clone()).await, "Update Tendly there");
    }
    *other.runs.lock().unwrap() = json!(1);
    let endpoint = other.f.endpoint("codex");
    let pause = |pause: Option<&tendly_domain::EndpointDisabled>| {
        let store = &other.f.state.store;
        assert!(store.set_endpoint_disabled(endpoint, pause).unwrap());
    };
    pause(Some(&tendly_domain::EndpointDisabled {
        at: chrono::Utc::now(),
        reason: None,
        until: None,
    }));
    refused(&plan(&f, &token, one.clone()).await, "It is disabled");
    pause(None);
    let planned = plan(&f, &token, one).await;
    assert_eq!(planned["isError"], false, "{planned}");
    stop(other.server).await;
}

#[tokio::test]
async fn ticket_machine_offline_is_planned_and_says_what_was_not_checked() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::Spawn).await;
    let input = remote(&f, &other, "A");
    let there_endpoint = other.f.endpoint("codex");
    other.server.abort();
    let _ = other.server.await;

    // What the ticket itself says is still checked.
    let pushes = with(
        input.clone(),
        json!({ "deliverable": "code", "push_to": ["test"] }),
    );
    refused(&plan(&f, &token, json!([pushes])).await, "cannot push");
    let unnamed = with(input.clone(), json!({ "endpoint_id": null }));
    refused(
        &plan(&f, &token, json!([unnamed])).await,
        "names no endpoint_id",
    );

    let planned = plan(
        &f,
        &token,
        json!([input.clone(), with(input.clone(), json!({"key":"B"}))]),
    )
    .await;
    assert_eq!(planned["isError"], false, "{planned}");
    let planned = tool_text(&planned);
    let warnings = planned["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 2, "{planned}");
    assert_eq!(warnings[1]["key"], "B");
    let said = warnings[0]["message"].as_str().unwrap();
    assert!(
        said.contains("did not answer") && said.contains("the endpoint"),
        "{said}"
    );

    let add = json!({ "action": "add", "requirement_id": planned["requirement_id"], "ticket": with(input, json!({"key":"C"})) });
    let added = tool_text(&agent_call(&f, &token, "tendly_ticket", add).await);
    assert!(
        added["warning"]
            .as_str()
            .unwrap()
            .contains("did not answer"),
        "{added}"
    );
    let id = &planned["tickets"][0]["id"];
    let updated = tool_text(&update(&f, &token, id, json!({ "effort": "low" })).await);
    assert!(
        updated["warning"]
            .as_str()
            .unwrap()
            .contains("did not answer"),
        "{updated}"
    );
    // The person's choice of executor goes by the same check, not this machine's.
    let (code, view) = call(
        f.app(),
        "PUT",
        &format!(
            "/api/orchestrator/tickets/{}/executor",
            id.as_str().unwrap()
        ),
        json!({ "provider": "codex", "endpoint_id": there_endpoint }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert!(view["warning"].as_str().unwrap().contains("did not answer"));
    assert_eq!(record(&f, id).machine, Some(other.id));
}

#[tokio::test]
async fn ticket_machine_never_starts_here_and_says_why() {
    let f = here();
    super::remote_dispatch_tests::commit(&f.path.join("repo"), "a.txt", "one");
    let (_, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::Spawn).await;
    let mut limits = crate::scheduler::settings(&f.state);
    limits.slots = 1;
    crate::scheduler::save_settings(&f.state, &limits)
        .await
        .unwrap();
    // Even where this machine has an endpoint of the same id that would do.
    let endpoint = other.f.endpoint("codex");
    let twin = other
        .f
        .state
        .store
        .get_endpoint_profile(endpoint)
        .unwrap()
        .unwrap();
    f.state.store.create_endpoint_profile(&twin).unwrap();

    let tickets = json!([remote(&f, &other, "A"), ticket(&f, "B", &[], "conclusion")]);
    let (requirement, ids) = approved(&f, &token, tickets).await;
    // Whether it can go there is asked beside the pass.
    let view = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            crate::scheduler::pass(&f.state).await;
            let view = view_of(&f, &requirement).await;
            if !view["tickets"][0]["blocked"].is_null() {
                return view;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the ticket says why it is not sent");
    let (a, b) = (&view["tickets"][0], &view["tickets"][1]);
    assert_eq!(
        (&a["stage"], &a["session_id"]),
        (&json!("queued"), &Value::Null),
        "{a}"
    );
    let blocked = a["blocked"].as_str().unwrap();
    assert!(blocked.contains("no workspace with this repository"), "{a}");
    assert_eq!(a["waiting_for"], Value::Null, "it is in no line for a slot");
    assert_eq!(a["quota_reserve"], Value::Null);
    // It took no slot: the only one went to the ticket after it.
    assert_ne!(b["session_id"], Value::Null, "{b}");

    // Whatever stage it is in, a restart does not start it here either.
    let mut moved = record(&f, &json!(ids["A"]));
    moved.stage = TicketStage::Running;
    f.state.store.update_ticket(&moved).unwrap();
    let restart = format!("/api/orchestrator/tickets/{}/restart", ids["A"]);
    let (code, said) = call(f.app(), "POST", &restart, Value::Null).await;
    assert_eq!(code, StatusCode::CONFLICT, "{said}");
    assert_eq!(said["error"], crate::remote_dispatch::NO_RESTART);
    assert_eq!(record(&f, &json!(ids["A"])).session_id, None);
    moved.stage = TicketStage::Queued;
    f.state.store.update_ticket(&moved).unwrap();

    // Unpaired, it still does not fall back to this machine.
    let (code, _) = call(
        f.app(),
        "DELETE",
        &format!("/api/peers/{}", other.id),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let a = &view["tickets"][0];
    assert_eq!(a["stage"], "queued");
    assert_eq!(a["machine_name"], Value::Null);
    assert!(
        a["blocked"].as_str().unwrap().contains("no longer paired"),
        "{a}"
    );
    stop(other.server).await;
}

#[tokio::test]
async fn ticket_machine_raised_to_r2_is_not_sent_there() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::Spawn).await;
    let (requirement, ids) = approved(&f, &token, json!([remote(&f, &other, "A")])).await;
    let id = json!(ids["A"]);
    refused(
        &update(&f, &token, &id, json!({ "risk": "R2" })).await,
        "this one is R2",
    );
    // The person may raise it; then it waits until the machine is changed.
    let (code, raised) = call(
        f.app(),
        "PUT",
        &format!("/api/orchestrator/tickets/{}/risk", ids["A"]),
        json!({ "risk": "R2", "reason": "touches sign-in" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{raised}");
    crate::scheduler::pass(&f.state).await;
    let view = view_of(&f, &requirement).await;
    let a = &view["tickets"][0];
    assert_eq!(
        (&a["stage"], &a["session_id"]),
        (&json!("queued"), &Value::Null)
    );
    assert!(
        a["blocked"].as_str().unwrap().contains("this one is R2"),
        "{a}"
    );
    // What has nothing to do with it can still change; a push cannot be added.
    let titled = update(&f, &token, &id, json!({ "title": "Clearer" })).await;
    assert_eq!(titled["isError"], false, "{titled}");
    let pushes = json!({ "isolated": true, "push_to": ["test"] });
    refused(&update(&f, &token, &id, pushes).await, "cannot push");
    let back = json!({ "machine": "", "endpoint_id": f.endpoint("codex") });
    let back = update(&f, &token, &id, back).await;
    assert_eq!(back["isError"], false, "{back}");
    stop(other.server).await;
}

#[tokio::test]
async fn ticket_machine_tools_are_the_brains_and_only_to_look() {
    let f = here();
    let (brain, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::Spawn).await;
    other
        .f
        .state
        .store
        .create_workspace("over there", other.f.path.join("repo").to_str().unwrap())
        .unwrap();
    let endpoint = other.f.endpoint("codex");
    let listed = names(&tools_of(&f, &token).await);
    assert!(listed.contains(&"tendly_machines".to_owned()));
    assert!(!listed.contains(&"tendly_spawn".to_owned()));

    let machines =
        || async { tool_text(&agent_call(&f, &token, "tendly_machines", json!({})).await) };
    let machine = machines().await["machines"][0].clone();
    assert_eq!(machine["id"], json!(other.id));
    assert_eq!(machine["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(machine["you_may"], "spawn");
    assert_eq!(machine["can_run_tickets"], true, "{machine}");
    assert_eq!(machine["tickets_problem"], Value::Null);
    *other.runs.lock().unwrap() = Value::Null;
    let machine = machines().await["machines"][0].clone();
    assert_eq!(machine["can_run_tickets"], false);
    assert!(
        machine["tickets_problem"]
            .as_str()
            .unwrap()
            .contains("Update Tendly")
    );

    for (what, words) in [
        ("workspaces", "over there".to_owned()),
        ("endpoints", endpoint.to_string()),
    ] {
        let look = json!({ "what": what, "machine": other.id });
        let seen = agent_call(&f, &token, "tendly_list", look).await;
        assert_eq!(seen["isError"], false, "{seen}");
        assert!(seen.to_string().contains(&words), "{seen}");
    }
    let spawn = json!({ "provider": "codex", "prompt": "x", "machine": other.id });
    refused(
        &agent_call(&f, &token, "tendly_spawn", spawn.clone()).await,
        "not available to this session",
    );

    let worker = f
        .state
        .store
        .create_session(brain.workspace_id, ProviderKind::Pi, "worker")
        .unwrap();
    f.state
        .store
        .set_session_role(worker.id, Some(tendly_domain::AgentRole::Worker))
        .unwrap();
    let theirs = running(&f, &worker).await;
    let listed = names(&tools_of(&f, &theirs).await);
    for (name, arguments) in [("tendly_machines", json!({})), ("tendly_spawn", spawn)] {
        assert!(!listed.contains(&name.to_owned()), "{name}");
        refused(
            &agent_call(&f, &theirs, name, arguments).await,
            "not available to this session",
        );
    }

    stop(other.server).await;
    let machine = machines().await["machines"][0].clone();
    assert_eq!(
        (&machine["reachable"], &machine["can_run_tickets"]),
        (&json!(false), &json!(false))
    );
    assert!(
        machine["tickets_problem"]
            .as_str()
            .unwrap()
            .contains("does not answer")
    );
}

#[tokio::test]
async fn ticket_machine_name_two_machines_have_needs_an_id() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let one = there(&f, peers::Grant::Spawn).await;
    let two = there(&f, peers::Grant::Spawn).await;
    // The names their `hello` gives are the same too: both run on this computer.
    rename(&f, one.id, "box");
    rename(&f, two.id, "Box");
    let named = with(remote(&f, &one, "A"), json!({ "machine": "box" }));
    refused(
        &plan(&f, &token, json!([named])).await,
        "More than one paired machine",
    );
    let planned = plan(&f, &token, json!([remote(&f, &two, "A")])).await;
    assert_eq!(planned["isError"], false, "{planned}");
    let id = &tool_text(&planned)["tickets"][0]["id"];
    assert_eq!(record(&f, id).machine, Some(two.id));
    stop(one.server).await;
    stop(two.server).await;
}

#[tokio::test]
async fn ticket_machine_left_out_keeps_endpoints_reserve_and_lists_as_they_were() {
    use crate::endpoint_routing::{Pool, candidates};
    let f = here();
    let (brain, token) = brain_with_token(&f).await;
    let own = f.endpoint("codex");
    let mut spare = f.state.store.get_endpoint_profile(own).unwrap().unwrap();
    (spare.id, spare.name) = (Uuid::new_v4(), "spare".into());
    f.state.store.create_endpoint_profile(&spare).unwrap();
    super::orchestrator_tests::reserve_balance(&f, own, 5.0, 0);
    let named = with(
        ticket(&f, "B", &[], "conclusion"),
        json!({ "fallback_endpoints": [spare.id] }),
    );
    let tickets = json!([ticket(&f, "A", &[], "conclusion"), named]);
    let planned = tool_text(&plan(&f, &token, tickets).await);
    let requirement = planned["requirement_id"].as_str().unwrap();
    let pool = Pool::load(&f.state).await.unwrap();
    let limits = crate::scheduler::settings(&f.state);
    let list = format!(
        "/api/orchestrator/requirements?brain_session_id={}&brief=true",
        brain.id
    );

    for index in 0..2 {
        let id = &planned["tickets"][index]["id"];
        let local = record(&f, id);
        // Its own endpoint, then the inferred or the named spare.
        assert_eq!(candidates(&local, &pool, &HashMap::new()), [own, spare.id]);
        let reserve = crate::quota_reserve::for_ticket(&f.state, &local, &limits, false).await;
        assert!(reserve.unwrap().unwrap().below_reserve);
        let view = view_of(&f, requirement).await["tickets"][index].clone();
        assert_eq!(view["fallback_options"][0]["id"], json!(spare.id));
        assert_eq!(view["quota_reserve"]["below_reserve"], true);
        assert!(view.get("machine").is_none() && view.get("machine_name").is_none());

        // The same ticket elsewhere: the endpoint of that id here has no say.
        let mut remote = local.clone();
        remote.machine = Some(Uuid::new_v4());
        assert!(candidates(&remote, &pool, &HashMap::new()).is_empty());
        let reserve = crate::quota_reserve::for_ticket(&f.state, &remote, &limits, false).await;
        assert!(reserve.unwrap().is_none());
    }

    // The list, read in full while open and from the ledger alone once over.
    let listed = || async {
        let (code, listed) = call(f.app(), "GET", &list, Value::Null).await;
        assert_eq!(code, StatusCode::OK, "{listed}");
        listed["requirements"][0]["tickets"].clone()
    };
    let mut elsewhere = record(&f, &planned["tickets"][1]["id"]);
    elsewhere.machine = Some(Uuid::new_v4());
    f.state.store.update_ticket(&elsewhere).unwrap();
    for over in [false, true] {
        if over {
            for ticket in planned["tickets"].as_array().unwrap() {
                let mut ticket = record(&f, &ticket["id"]);
                ticket.stage = TicketStage::Cancelled;
                f.state.store.update_ticket(&ticket).unwrap();
            }
            let mut done = f
                .state
                .store
                .requirement(requirement.parse().unwrap())
                .unwrap()
                .unwrap();
            done.status = tendly_domain::RequirementStatus::Cancelled;
            f.state.store.update_requirement(&done).unwrap();
        }
        let rows = listed().await;
        assert_eq!(rows[0].get("quota_reserve").is_none(), over, "{rows}");
        assert_eq!(rows[0]["endpoint_id"], json!(own));
        assert!(rows[0].get("machine").is_none() && rows[0].get("machine_name").is_none());
        assert_eq!(rows[1]["machine"], json!(elsewhere.machine));
        assert_eq!(rows[1]["machine_name"], Value::Null);
    }
}

#[tokio::test]
async fn ticket_machine_support_is_declared_by_this_version() {
    let f = here();
    let (other, address, server) = proving().await;
    let (_, key) = paired(&f, &other, address, peers::Grant::Spawn).await;
    let request = Request::builder()
        .uri("/api/peer/hello")
        .header("host", address.to_string())
        .header(header::AUTHORIZATION, format!("Bearer {key}"))
        .body(Body::empty())
        .unwrap();
    let response = other.app().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let hello: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(hello["peer_api"], 1);
    assert_eq!(hello["ticket_runs"], 1, "{hello}");
    // So two of this version have no problem, over the channel they really use.
    let (_, listed) = call(f.app(), "GET", "/api/peers", Value::Null).await;
    let peer = &listed["peers"][0];
    assert_eq!(peer["online"], true, "{peer}");
    assert_eq!(peer["tickets_problem"], Value::Null, "{peer}");
    stop(server).await;
}

/// The address `here` has for `other`: one where nothing listens, or its own.
fn away(here: &Fixture, other: &There, away: bool) {
    let port = if away { 1 } else { other.address.port() };
    let url = Some(format!("http://127.0.0.1:{port}/"));
    here.state.peers.amend(other.id, |peer| peer.url = url);
}

#[tokio::test]
async fn ticket_machine_named_again_is_checked_once_it_answers() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::View).await;
    let endpoint = other.f.endpoint("codex");
    away(&f, &other, true);
    let input = with(
        remote(&f, &other, "A"),
        json!({ "model": "some-model", "effort": "high" }),
    );
    let planned = tool_text(&plan(&f, &token, json!([input])).await);
    assert_eq!(
        planned["warnings"].as_array().unwrap().len(),
        1,
        "{planned}"
    );
    let id = &planned["tickets"][0]["id"];
    let before = record(&f, id);

    let same = [
        json!({ "machine": other.id, "endpoint_id": endpoint }),
        json!({ "machine": other.id }),
        json!({ "endpoint_id": endpoint }),
        json!({ "provider": "codex", "endpoint_id": endpoint }),
        json!({ "model": "some-model" }),
        json!({ "effort": "high" }),
    ];
    // Still away: that is said again, and the same values reset nothing.
    for changes in &same {
        let updated = tool_text(&update(&f, &token, id, changes.clone()).await);
        assert!(updated["warning"].is_string(), "{changes}: {updated}");
        let now = record(&f, id);
        assert_eq!(
            (now.machine, now.endpoint_id),
            (before.machine, before.endpoint_id)
        );
        assert_eq!((&now.model, &now.effort), (&before.model, &before.effort));
    }
    away(&f, &other, false);
    for changes in &same {
        refused(
            &update(&f, &token, id, changes.clone()).await,
            "start sessions too",
        );
    }
    // What has nothing to do with where it runs asks nothing there.
    let asked = || other.asked.load(std::sync::atomic::Ordering::SeqCst);
    let calls = asked();
    let titled = update(
        &f,
        &token,
        id,
        json!({ "title": "Clearer", "task": "Do it well" }),
    )
    .await;
    assert_eq!(titled["isError"], false, "{titled}");
    assert_eq!(asked(), calls);
    stop(other.server).await;
}

/// What `tendly_machines` and the page say of the one paired machine.
async fn seen(f: &Fixture, token: &str) -> (Value, Value) {
    let machines = agent_call(f, token, "tendly_machines", json!({})).await;
    let (_, listed) = call(f.app(), "GET", "/api/peers", Value::Null).await;
    (
        tool_text(&machines)["machines"][0].clone(),
        listed["peers"][0].clone(),
    )
}

/// It says why no ticket can be planned for it, and planning says the same.
async fn turned_away(f: &Fixture, token: &str, input: &Value) {
    let (machine, listed) = seen(f, token).await;
    assert_eq!(machine["can_run_tickets"], false, "{machine}");
    let problem = machine["tickets_problem"].as_str().unwrap();
    assert!(problem.contains("pair again"), "{problem}");
    assert_eq!(listed["online"], false);
    assert_eq!(listed["tickets_problem"], problem);
    refused(&plan(f, token, json!([input])).await, problem);
}

/// It is only away: a ticket for it can be planned.
async fn only_away(f: &Fixture, token: &str, input: &Value) {
    let (machine, listed) = seen(f, token).await;
    assert_eq!(machine["can_run_tickets"], false, "{machine}");
    let problem = machine["tickets_problem"].as_str().unwrap();
    assert!(problem.contains("can be planned"), "{problem}");
    assert_eq!(listed["online"], false);
    assert!(listed.get("tickets_problem").is_none(), "{listed}");
    let planned = plan(f, token, json!([input])).await;
    assert_eq!(planned["isError"], false, "{planned}");
    let planned = tool_text(&planned);
    assert_eq!(planned["warnings"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn ticket_machine_that_refuses_this_one_is_not_called_away() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::Spawn).await;
    let input = remote(&f, &other, "A");
    for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
        *other.hello.lock().unwrap() = Some(status);
        turned_away(&f, &token, &input).await;
    }
    *other.hello.lock().unwrap() = Some(StatusCode::BAD_GATEWAY);
    only_away(&f, &token, &input).await;
    *other.hello.lock().unwrap() = None;
    away(&f, &other, true);
    only_away(&f, &token, &input).await;
    stop(other.server).await;
}

#[tokio::test]
async fn ticket_machine_unpaired_there_is_told_from_away_over_a_channel_too() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let (other, address, server) = proving().await;
    let (id, _) = paired(&f, &other, address, peers::Grant::Spawn).await;
    let input = with(
        ticket(&f, "A", &[], "conclusion"),
        json!({ "machine": id, "endpoint_id": other.endpoint("codex") }),
    );
    // Its key opens no handshake there any more, so none is sent to be refused.
    other.state.peers.forget_all();
    turned_away(&f, &token, &input).await;
    stop(server).await;
    only_away(&f, &token, &input).await;

    // A proxy that answers for a Tendly that is not running.
    let listener = listen(address).await;
    let down = axum::Router::new().fallback(|| async { StatusCode::BAD_GATEWAY });
    let server = tokio::spawn(async move { axum::serve(listener, down).await.unwrap() });
    only_away(&f, &token, &input).await;
    stop(server).await;
}

#[tokio::test]
async fn ticket_machine_code_needs_a_worktree_of_its_own() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let other = there(&f, peers::Grant::Spawn).await;
    let shared = json!({ "deliverable": "code", "isolated": false });
    let code = |key: &str| with(remote(&f, &other, key), shared.clone());
    let words = "set isolated to true";
    refused(&plan(&f, &token, json!([code("A")])).await, words);

    // A conclusion needs none, and code here may still go without.
    let conclusion = with(remote(&f, &other, "A"), json!({ "isolated": false }));
    let own = with(ticket(&f, "B", &[], "code"), json!({ "isolated": false }));
    let isolated = with(remote(&f, &other, "C"), json!({ "deliverable": "code" }));
    let planned = plan(&f, &token, json!([conclusion, own, isolated])).await;
    assert_eq!(planned["isError"], false, "{planned}");
    let planned = tool_text(&planned);
    let add = json!({ "action": "add", "requirement_id": planned["requirement_id"], "ticket": code("D") });
    refused(&agent_call(&f, &token, "tendly_ticket", add).await, words);

    let id = |index: usize| &planned["tickets"][index]["id"];
    refused(
        &update(&f, &token, id(0), json!({ "deliverable": "code" })).await,
        words,
    );
    let go = json!({ "machine": other.id, "endpoint_id": other.f.endpoint("codex") });
    refused(&update(&f, &token, id(1), go).await, words);
    refused(
        &update(&f, &token, id(2), json!({ "isolated": false })).await,
        words,
    );
    let both = json!({ "deliverable": "code", "isolated": true });
    let both = update(&f, &token, id(0), both).await;
    assert_eq!(both["isError"], false, "{both}");
    stop(other.server).await;
}

#[tokio::test]
async fn ticket_machine_refuses_native_windows_before_dispatch_but_accepts_linux_on_that_host() {
    let f = here();
    let (_, token) = brain_with_token(&f).await;
    let (mut other, address, server) = proving().await;
    stop(server).await;
    other.state.platform = "windows";
    let (_, server) = super::peer_tests::serve_at(&other, address.port()).await;
    let (id, key) = paired(&f, &other, address, peers::Grant::Spawn).await;
    let mut input = ticket(&f, "A", &[], "conclusion");
    input["machine"] = json!(id);
    input["endpoint_id"] = json!(other.endpoint("codex"));
    let (machine, listed) = seen(&f, &token).await;
    assert_eq!(machine["can_run_tickets"], false);
    assert_eq!(listed["ticket_runs"], 0);
    assert_eq!(
        machine["tickets_problem"],
        crate::remote_runs::WINDOWS_PROBLEM
    );
    refused(&plan(&f, &token, json!([input])).await, "Native Windows");
    // An older sender that skipped hello still cannot place a ticket.
    let refused: Value = reqwest::Client::new()
        .post(format!("http://{address}/api/peer/runs/prepare"))
        .header("x-tendly-client", "peer")
        .bearer_auth(key)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(refused["code"], "unsupported_platform", "{refused}");
    stop(server).await;
    other.state.platform = "linux";
    let (_, server) = super::peer_tests::serve_at(&other, address.port()).await;
    rename(&f, id.parse().unwrap(), "Windows desktop");
    let (machine, _) = seen(&f, &token).await;
    assert_eq!(machine["can_run_tickets"], true, "{machine}");
    let planned = plan(&f, &token, json!([input])).await;
    assert_eq!(planned["isError"], false, "{planned}");
    stop(server).await;
}
