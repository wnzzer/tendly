//! Reviewers and repairs take slots like workers do (crate::slots).

use super::agent_roles_tests::agent_call;
use super::conversation_tests::{chat_fixture, codex_profile, new_chat, wait_event};
use super::orchestrator_tests::{git, token_of, view_of};
use super::verifier_tests::{
    block_review, claude_profile, pass_review, review_rounds, said_to, told, wait_reviewer_idle,
    worker_review_report,
};
use super::*;
use crate::endpoint_routing::{Pool, Start};
use crate::slots::Work;
use std::collections::HashMap;
use tendly_domain::{AcceptanceStatus, Ticket, TicketStage};

const SETTINGS: &str = "/api/orchestrator/settings";

/// A plan of Codex tickets whose only other client is the endpoint "Claude".
struct Plan {
    brain: Uuid,
    requirement: String,
    claude: Uuid,
    ids: HashMap<String, Uuid>,
}

async fn limits(f: &Fixture, settings: Value) {
    let (status, saved) = call(f.app(), "PUT", SETTINGS, settings).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
}

/// Each ticket is reviewed by a reviewer that stays in its turn.
fn reviewed(f: &Fixture, key: &str) -> Value {
    json!({ "key": key, "title": format!("Change {key}"), "task": "Do it", "provider": "codex",
            "endpoint_id": f.endpoint("codex"), "deliverable": "code", "review": true,
            "acceptance": [{ "label": "Peer review SIMULATE_REVIEW_BUSY", "kind": "review" }] })
}

fn plain(f: &Fixture, key: &str) -> Value {
    json!({ "key": key, "title": format!("Change {key}"), "task": "Do it", "provider": "codex",
            "endpoint_id": f.endpoint("codex"), "deliverable": "conclusion", "acceptance": [] })
}

async fn plan(f: &Fixture, tickets: impl FnOnce(&Fixture) -> Value) -> Plan {
    codex_profile(f).await;
    let claude = claude_profile(f).await;
    let repo = f.path.join("repo");
    git(&repo, &["checkout", "-qb", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "start"]);
    let brain = new_chat(f).await;
    let role = format!("/api/sessions/{brain}/role");
    call(f.app(), "PUT", &role, json!({ "role": "brain" })).await;
    let start = format!("/api/sessions/{brain}/start");
    call(f.app(), "POST", &start, json!({})).await;
    let planned = tool_text(
        &agent_call(
            f,
            &token_of(f, brain),
            "tendly_ticket",
            json!({ "action": "plan", "title": "Slots", "tickets": tickets(f) }),
        )
        .await,
    );
    let requirement = planned["requirement_id"].as_str().unwrap().to_owned();
    let ids = planned["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|ticket| {
            let id = ticket["id"].as_str().unwrap().parse().unwrap();
            (ticket["key"].as_str().unwrap().to_owned(), id)
        })
        .collect();
    let approve = format!("/api/orchestrator/requirements/{requirement}/approve");
    let (status, view) = call(f.app(), "POST", &approve, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    Plan {
        brain,
        requirement,
        claude,
        ids,
    }
}

impl Plan {
    fn ticket(&self, f: &Fixture, key: &str) -> Ticket {
        f.state.store.ticket(self.ids[key]).unwrap().unwrap()
    }

    fn worker(&self, f: &Fixture, key: &str) -> Uuid {
        self.ticket(f, key).session_id.unwrap()
    }

    /// The reviewer of the round under way.
    fn round(&self, f: &Fixture, key: &str) -> Option<tendly_domain::ReviewRound> {
        let ticket = self.ticket(f, key);
        let condition = &ticket.acceptance[0];
        (condition.status == AcceptanceStatus::Running)
            .then(|| condition.review_retry.as_ref()?.round)
            .flatten()
    }

    async fn view(&self, f: &Fixture, key: &str) -> Value {
        let id = self.ids[key].to_string();
        let view = view_of(f, &self.requirement).await;
        view["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|ticket| ticket["id"] == id.as_str())
            .unwrap()
            .clone()
    }

    /// Commit in the worker's worktree and report ready.
    async fn hand_over(&self, f: &Fixture, key: &str, text: &str) {
        let worker = self.worker(f, key);
        let session = f.state.store.get_session(worker).unwrap().unwrap();
        let worktree = PathBuf::from(session.checkout_path.unwrap());
        std::fs::write(worktree.join("feature.txt"), text).unwrap();
        git(&worktree, &["add", "feature.txt"]);
        git(&worktree, &["commit", "-qm", text]);
        worker_review_report(f, worker, "ready", text).await;
    }

    /// Pass the running review, whose reviewer then ends its turn.
    async fn pass(&self, f: &Fixture, key: &str) {
        let round = self.round(f, key).unwrap();
        let result = pass_review(f, round.reviewer, round.id, "Fine").await;
        assert_eq!(result["isError"], false, "{result}");
        end_turn(f, round.reviewer).await;
    }
}

async fn end_turn(f: &Fixture, session: Uuid) {
    let path = format!("/api/sessions/{session}/conversation/interrupt");
    let (status, reply) = call(f.app(), "POST", &path, Value::Null).await;
    assert!(status.is_success(), "{reply}");
    wait_reviewer_idle(f, session).await;
}

/// Who holds a slot, as the scheduler counts it; the settings view must say
/// the same.
async fn holders(f: &Fixture) -> Vec<(String, Work, Option<Uuid>)> {
    let mut held: Vec<_> = crate::slots::holders(&f.state)
        .await
        .unwrap()
        .into_iter()
        .map(|holder| (holder.key, holder.work, holder.endpoint_id))
        .collect();
    held.sort_by(|a, b| a.0.cmp(&b.0));
    let (_, settings) = call(f.app(), "GET", SETTINGS, Value::Null).await;
    let shown = &settings["slots_in_use"];
    let count = |work| held.iter().filter(|holder| holder.1 == work).count();
    assert_eq!(shown["total"], held.len(), "{shown}");
    assert_eq!(shown["reviews"], count(Work::Review), "{shown}");
    assert_eq!(shown["repairs"], count(Work::Repair), "{shown}");
    held
}

/// A review that waits for a slot has failed nothing and told nobody.
async fn waits_quietly(f: &Fixture, plan: &Plan, key: &str, kind: &str) {
    let ticket = plan.ticket(f, key);
    assert_eq!(ticket.stage, TicketStage::Review);
    let condition = &ticket.acceptance[0];
    assert_eq!(condition.status, AcceptanceStatus::Pending);
    assert_eq!(condition.output, None);
    let retry = condition.review_retry.as_ref().unwrap();
    assert!(retry.requested);
    assert!(retry.endpoints.is_empty());
    assert!(retry.last_failure.is_none());
    assert_eq!(retry.repair_attempts, 0);
    let view = plan.view(f, key).await;
    assert_eq!(view["waiting_for"]["kind"], kind, "{view}");
    assert_eq!(view["blocked"], Value::Null, "{view}");
    assert!(!said_to(f, plan.brain, "No verifier could review"));
}

#[tokio::test]
async fn one_slot_runs_work_review_repair_and_second_review_in_turn_before_a_new_ticket() {
    let f = chat_fixture();
    limits(&f, json!({ "slots": 1 })).await;
    let plan = plan(&f, |f| json!([reviewed(f, "A"), plain(f, "B")])).await;
    let codex = Some(f.endpoint("codex"));
    crate::scheduler::pass(&f.state).await;
    let worker = plan.worker(&f, "A");
    wait_event(&f, worker, "turn", Some("completed")).await;
    assert_eq!(holders(&f).await, [("A".into(), Work::Worker, codex)]);
    let queued = async |f: &Fixture| {
        crate::scheduler::pass(&f.state).await;
        assert_eq!(plan.ticket(f, "B").stage, TicketStage::Queued);
    };
    queued(&f).await;

    // The report frees the slot, and the review has it at once, counted on
    // the reviewer's own endpoint.
    plan.hand_over(&f, "A", "first").await;
    let reviewing = [("A".to_owned(), Work::Review, Some(plan.claude))];
    assert_eq!(holders(&f).await, reviewing);
    queued(&f).await;

    // Blocked: the repair takes the slot over from the review.
    let round = plan.round(&f, "A").unwrap();
    let issue = "SIMULATE_STALL while repairing";
    let verdict = block_review(&f, round.reviewer, round.id, issue).await;
    assert_eq!(verdict["isError"], false, "{verdict}");
    told(&f, worker, &["Fix only these items", issue]).await;
    end_turn(&f, round.reviewer).await;
    assert_eq!(holders(&f).await, [("A".into(), Work::Repair, codex)]);
    queued(&f).await;

    // Reported from inside the turn, as workers do: the turn still runs, but
    // its slot is the second review's.
    plan.hand_over(&f, "A", "second").await;
    assert!(!f.state.chats.get(worker).unwrap().idle());
    let second = plan.round(&f, "A").unwrap();
    assert_ne!(second.id, round.id);
    assert_eq!(holders(&f).await, reviewing);
    queued(&f).await;

    plan.pass(&f, "A").await;
    end_turn(&f, worker).await;
    crate::scheduler::pass(&f.state).await;
    assert_eq!(plan.ticket(&f, "A").stage, TicketStage::Delivered);
    assert_eq!(holders(&f).await, [("B".into(), Work::Worker, codex)]);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_review_waits_for_a_full_endpoint_and_starts_by_itself_or_on_another() {
    let f = chat_fixture();
    let tickets = |f: &Fixture| json!([reviewed(f, "A"), reviewed(f, "B"), reviewed(f, "C")]);
    let plan = plan(&f, tickets).await;
    let claude = plan.claude;
    limits(
        &f,
        json!({ "slots": 8, "per_endpoint": { (claude.to_string()): 1 } }),
    )
    .await;
    crate::scheduler::pass(&f.state).await;
    for key in ["A", "B", "C"] {
        wait_event(&f, plan.worker(&f, key), "turn", Some("completed")).await;
    }
    plan.hand_over(&f, "A", "a").await;
    plan.hand_over(&f, "B", "b").await;
    assert!(plan.round(&f, "A").is_some());
    for _ in 0..3 {
        waits_quietly(&f, &plan, "B", "endpoint_slots").await;
        crate::scheduler::pass(&f.state).await;
    }
    let (_, settings) = call(f.app(), "GET", SETTINGS, Value::Null).await;
    let load = settings["endpoint_load"]
        .as_array()
        .unwrap()
        .iter()
        .find(|load| load["id"] == claude.to_string())
        .unwrap()
        .clone();
    assert_eq!(
        (&load["running"], &load["reviewing"]),
        (&json!(1), &json!(1))
    );

    // Room on the endpoint starts it without another report.
    plan.pass(&f, "A").await;
    crate::scheduler::pass(&f.state).await;
    let round = plan.round(&f, "B").unwrap();
    assert_eq!(review_rounds(&f, round.reviewer), [round.id]);
    assert_eq!(plan.view(&f, "B").await["waiting_for"], Value::Null);

    // While it is full again, another eligible endpoint with room is used.
    let (status, other) = call(
        f.app(),
        "POST",
        "/api/endpoint-profiles",
        json!({ "name": "Alternate Codex", "provider": "codex", "model": "fixture-alt",
                "environment": { "FIXTURE_AUTH": { "kind": "literal", "value": "test" } } }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{other}");
    plan.hand_over(&f, "C", "c").await;
    let round = plan.round(&f, "C").unwrap();
    let reviewer = f.state.store.get_session(round.reviewer).unwrap().unwrap();
    assert_eq!(
        reviewer.endpoint_profile_id.unwrap().to_string(),
        other["id"].as_str().unwrap()
    );
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_freed_slot_goes_to_the_waiting_review_before_a_new_ticket() {
    let f = chat_fixture();
    limits(&f, json!({ "slots": 2 })).await;
    let tickets = |f: &Fixture| json!([reviewed(f, "A"), reviewed(f, "B"), plain(f, "C")]);
    let plan = plan(&f, tickets).await;
    crate::scheduler::pass(&f.state).await;
    for key in ["A", "B"] {
        wait_event(&f, plan.worker(&f, key), "turn", Some("completed")).await;
    }
    plan.hand_over(&f, "A", "a").await;
    // Lowered below what runs: nothing is stopped, nothing new starts.
    limits(&f, json!({ "slots": 1 })).await;
    crate::scheduler::pass(&f.state).await;
    assert_eq!(holders(&f).await.len(), 2);
    plan.hand_over(&f, "B", "b").await;
    waits_quietly(&f, &plan, "B", "global_slots").await;

    plan.pass(&f, "A").await;
    assert!(holders(&f).await.is_empty());
    // Free, but not for a new ticket.
    let pool = Pool::load(&f.state).await.unwrap();
    let settings = crate::scheduler::settings(&f.state);
    let requirement = plan.requirement.parse().unwrap();
    let refused = pool.room(&settings, requirement, Start::New).unwrap_err();
    assert_eq!(refused.kind, "review_first");
    assert!(pool.room(&settings, requirement, Start::Review).is_ok());
    crate::scheduler::pass(&f.state).await;
    assert_eq!(
        holders(&f).await,
        [("B".into(), Work::Review, Some(plan.claude))]
    );
    assert_eq!(plan.ticket(&f, "C").stage, TicketStage::Queued);
    plan.pass(&f, "B").await;
    crate::scheduler::pass(&f.state).await;
    assert_eq!(plan.ticket(&f, "C").stage, TicketStage::Running);
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_reviewer_counts_for_its_requirement_and_only_while_it_works() {
    let f = chat_fixture();
    limits(&f, json!({ "slots": 4, "per_requirement": 1 })).await;
    let plan = plan(&f, |f| json!([reviewed(f, "A"), plain(f, "B")])).await;
    crate::scheduler::pass(&f.state).await;
    wait_event(&f, plan.worker(&f, "A"), "turn", Some("completed")).await;
    plan.hand_over(&f, "A", "a").await;
    crate::scheduler::pass(&f.state).await;
    let waiting = plan.view(&f, "B").await["waiting_for"].clone();
    assert_eq!(waiting["kind"], "requirement_slots", "{waiting}");
    assert_eq!(
        (&waiting["used"], &waiting["limit"]),
        (&json!(1), &json!(1))
    );

    // Idle, though its client runs and it gave no verdict.
    let reviewer = plan.round(&f, "A").unwrap().reviewer;
    end_turn(&f, reviewer).await;
    assert!(f.state.chats.get(reviewer).is_some());
    assert!(holders(&f).await.is_empty());
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn a_repair_waits_for_a_slot_without_spending_an_attempt() {
    let f = chat_fixture();
    limits(&f, json!({ "slots": 2 })).await;
    let tickets = |f: &Fixture| json!([reviewed(f, "A"), plain(f, "B")]);
    let plan = plan(&f, tickets).await;
    let codex = f.endpoint("codex").to_string();
    crate::scheduler::pass(&f.state).await;
    let worker = plan.worker(&f, "A");
    wait_event(&f, worker, "turn", Some("completed")).await;
    plan.hand_over(&f, "A", "a").await;
    limits(
        &f,
        json!({ "slots": 2, "per_endpoint": { (codex.clone()): 1 } }),
    )
    .await;
    // B's worker fills the endpoint A's worker needs.
    let round = plan.round(&f, "A").unwrap();
    block_review(&f, round.reviewer, round.id, "SIMULATE_STALL fix").await;
    crate::scheduler::pass(&f.state).await;
    let view = plan.view(&f, "A").await;
    assert_eq!(view["waiting_for"]["kind"], "endpoint_slots", "{view}");
    let repair = |f: &Fixture| {
        let ticket = plan.ticket(f, "A");
        let retry = ticket.acceptance[0].review_retry.clone().unwrap();
        (retry.repair_attempts, retry.repair_message.is_some())
    };
    assert_eq!(repair(&f), (0, false));

    limits(&f, json!({ "slots": 2, "per_endpoint": { (codex): 2 } })).await;
    crate::scheduler::pass(&f.state).await;
    assert_eq!(repair(&f), (1, true));
    told(&f, worker, &["Fix only these items"]).await;
    assert_eq!(plan.view(&f, "A").await["waiting_for"], Value::Null);
    let held = holders(&f).await;
    assert!(held.iter().any(|holder| holder.1 == Work::Repair));
    f.state.chats.shutdown().await;
}

#[tokio::test]
async fn slots_are_counted_right_after_a_restart() {
    let mut f = chat_fixture();
    let database = f.path.join("slots.sqlite");
    f.state.store = Arc::new(Store::open(&database).unwrap());
    limits(&f, json!({ "slots": 2 })).await;
    let tickets = |f: &Fixture| json!([reviewed(f, "A"), plain(f, "B"), plain(f, "C")]);
    let plan = plan(&f, tickets).await;
    crate::scheduler::pass(&f.state).await;
    wait_event(&f, plan.worker(&f, "A"), "turn", Some("completed")).await;
    plan.hand_over(&f, "A", "a").await;
    let both = [
        ("A".to_owned(), Work::Review, Some(plan.claude)),
        ("B".to_owned(), Work::Worker, Some(f.endpoint("codex"))),
    ];
    assert_eq!(holders(&f).await, both);

    // Not `reopen_chat_store`: the round's timer still holds the old store.
    let old = plan.round(&f, "A").unwrap();
    f.state.chats.shutdown_and_join().await;
    f.state.chats = Default::default();
    f.state.slots = Default::default();
    f.state.store = Arc::new(Store::open(&database).unwrap());
    // The reviewer went with the old server and holds nothing. The running
    // ticket does until it is found held up.
    assert_eq!(holders(&f).await, both[1..]);

    // Losing the reviewer backs its endpoint off; a recheck clears that.
    crate::verifier::retry_reviews(&f.state).await.unwrap();
    f.state.store.clear_endpoint_outcomes(plan.claude).unwrap();
    let recheck = format!("/api/orchestrator/tickets/{}/recheck", plan.ids["A"]);
    let (status, view) = call(f.app(), "POST", &recheck, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_ne!(plan.round(&f, "A").unwrap().id, old.id);
    assert_eq!(holders(&f).await, both);
    f.state.chats.shutdown().await;
}
