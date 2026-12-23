//! A ticket waiting for acceptance whose worker has stopped, sent back for
//! changes: "Have it fixed", then "Restart and deliver".

use super::agent_roles_tests::agent_call;
use super::conversation_tests::{chat_fixture, wait_event};
use super::orchestrator_tests::{
    git, stop_idle, token_of, view_of, wait_for_message_delivery, wait_for_worker_idle,
};
use super::verifier_tests::{
    block_review, current_reviewer, pass_review, review_rounds, started, wait_reviewer_idle,
    worker_review_report,
};
use super::*;
use tendly_domain::{AcceptanceStatus, Ref, RefKind, Ticket, TicketStage};

struct Handed {
    f: Fixture,
    requirement: String,
    id: Uuid,
    brain: Uuid,
    worker: Uuid,
    worktree: PathBuf,
}

impl Handed {
    async fn new(acceptance: Value) -> Self {
        let f = chat_fixture();
        let (brain, requirement, ticket, worker, worktree) = started(&f, acceptance).await;
        let id = ticket.parse().unwrap();
        let handed = Self {
            f,
            requirement,
            id,
            brain,
            worker,
            worktree,
        };
        assert_eq!(handed.ticket().stage, TicketStage::Review);
        handed
    }

    fn ticket(&self) -> Ticket {
        self.f.state.store.ticket(self.id).unwrap().unwrap()
    }

    fn set(&self, change: impl FnOnce(&mut Ticket)) {
        let mut ticket = self.ticket();
        change(&mut ticket);
        self.f.state.store.update_ticket(&ticket).unwrap();
    }

    /// The message the page sends first; no worker runs, so it is kept.
    async fn ask(&self, text: &str) -> Uuid {
        let id = Uuid::new_v4();
        let target = Ref::uuid(RefKind::Ticket, self.id);
        let (status, receipt) = call(
            self.f.app(),
            "POST",
            &format!("/api/sessions/{}/conversation/message", self.worker),
            json!({ "id": id, "target_ref": target, "content": text }),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{receipt}");
        assert_eq!(receipt["delivery"], "parked", "{receipt}");
        id
    }

    /// The page's restart, naming the worker it showed as stopped.
    async fn restart(&self) -> (StatusCode, Value) {
        call(
            self.f.app(),
            "POST",
            &format!("/api/orchestrator/tickets/{}/restart", self.id),
            json!({ "session_id": self.worker }),
        )
        .await
    }

    fn user_texts(&self, session: Uuid) -> Vec<String> {
        self.f
            .state
            .store
            .conversation(session)
            .unwrap()
            .events
            .iter()
            .filter(|event| event["role"] == "user")
            .filter_map(|event| event["text"].as_str().map(str::to_owned))
            .collect()
    }

    fn delivery(&self, message: Uuid) -> Value {
        self.f
            .state
            .store
            .message_status(&Ref::uuid(RefKind::Message, message))
            .unwrap()
            .unwrap()["delivery"]
            .clone()
    }
}

#[tokio::test]
async fn work_sent_back_to_a_stopped_worker_goes_on_in_its_checkout_and_is_reviewed_again() {
    let t = Handed::new(json!([
        { "label": "Peer review", "kind": "review" },
        { "label": "Feature exists", "kind": "file", "path": "feature.txt" },
        { "label": "The person looked", "kind": "person" },
    ]))
    .await;
    let reviewer = current_reviewer(&t.f, &t.requirement).await;
    wait_event(&t.f, reviewer, "turn", Some("completed")).await;
    // Seen and confirmed, before the review found something.
    let old_report = view_of(&t.f, &t.requirement).await["tickets"][0]["last_report"]["id"].clone();
    assert!(old_report.is_i64(), "{old_report}");
    let (status, reply) = call(
        t.f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{}/acceptance/2", t.id),
        json!({ "met": true, "report_id": old_report }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    // The automatic repairs are used up, so it waits for the person.
    t.set(|ticket| {
        ticket.acceptance[0]
            .review_retry
            .as_mut()
            .unwrap()
            .repair_attempts = 2;
    });
    let round = review_rounds(&t.f, reviewer)[0];
    let verdict = block_review(&t.f, reviewer, round, "the total is wrong").await;
    assert_eq!(verdict["isError"], false, "{verdict}");
    let before = t.ticket();
    let checkout = |worker| {
        let session = t.f.state.store.get_session(worker).unwrap().unwrap();
        (session.checkout_path, session.checkout_branch)
    };
    stop_idle(&t.f, t.worker).await;

    let message = t.ask("Fix the total, please").await;
    let (status, reply) = t.restart().await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let after = t.ticket();
    let worker = after.session_id.unwrap();
    assert_ne!(worker, t.worker);
    assert_eq!(after.stage, TicketStage::Running);
    assert_eq!(checkout(worker), checkout(t.worker));
    assert_eq!(after.endpoint_id, before.endpoint_id);
    assert_eq!(after.restarts.len(), 1);
    // Nothing decided about the old version counts for the next one.
    for condition in &after.acceptance {
        assert_eq!(
            condition.status,
            AcceptanceStatus::Pending,
            "{}",
            condition.label
        );
        assert!(!condition.met, "{}", condition.label);
    }
    let retry = after.acceptance[0].review_retry.as_ref().unwrap();
    assert_eq!((retry.rounds.len(), retry.round.is_none()), (1, true));
    assert_eq!(retry.repair_attempts, 2);
    let (status, refused) = call(
        t.f.app(),
        "POST",
        &format!("/api/orchestrator/tickets/{}/accept", t.id),
        json!({ "report_id": old_report, "force": true, "reason": "stale page" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");

    // The message reaches the new worker once, after a brief that says why.
    wait_for_message_delivery(&t.f, message).await;
    wait_for_worker_idle(&t.f, worker).await;
    crate::conversations::drain_agent_queue(&t.f.state).await;
    let said = t.user_texts(worker);
    assert!(said[0].contains("sent the work back"), "{}", said[0]);
    assert!(said[0].contains("the total is wrong"), "{}", said[0]);
    assert_eq!(
        said.iter()
            .filter(|text| text.contains("Fix the total, please"))
            .count(),
        1,
        "{said:?}"
    );

    // Ready again: the checks and the review run again, on the new commit.
    std::fs::write(t.worktree.join("feature.txt"), "right total").unwrap();
    git(&t.worktree, &["commit", "-qam", "Correct the total"]);
    worker_review_report(&t.f, worker, "ready", "total corrected").await;
    let again = t.ticket();
    assert_eq!(again.stage, TicketStage::Review);
    assert!(again.acceptance[1].met);
    assert!(!again.acceptance[2].met);
    let review = again.acceptance[0].review_retry.as_ref().unwrap();
    let next = review.round.as_ref().unwrap();
    assert_ne!(next.id, round);
    let passed = pass_review(&t.f, next.reviewer, next.id, "Fine now").await;
    assert_eq!(passed["isError"], false, "{passed}");
    assert_eq!(t.ticket().stage, TicketStage::Review);
    t.f.state.chats.shutdown().await;
}

#[tokio::test]
async fn sending_work_back_ends_the_review_under_way_and_its_verdict_counts_for_nothing() {
    let t = Handed::new(json!([{ "label": "Peer review", "kind": "review" }])).await;
    let reviewer = current_reviewer(&t.f, &t.requirement).await;
    wait_event(&t.f, reviewer, "turn", Some("completed")).await;
    wait_reviewer_idle(&t.f, reviewer).await;
    let round = review_rounds(&t.f, reviewer)[0];
    let token = token_of(&t.f, reviewer);
    stop_idle(&t.f, t.worker).await;
    let (status, reply) = t.restart().await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert!(!crate::agent::live(&t.f.state, reviewer));
    let late = agent_call(
        &t.f,
        &token,
        "tendly_verdict",
        json!({ "condition": 0, "verdict": "pass", "review_round": round, "summary": "Fine" }),
    )
    .await;
    assert_eq!(late["isError"], true, "{late}");
    let ticket = t.ticket();
    assert_eq!(ticket.stage, TicketStage::Running);
    assert!(!ticket.acceptance[0].met);
    t.f.state.chats.shutdown().await;
}

#[tokio::test]
async fn sending_work_back_twice_starts_one_worker_and_delivers_once() {
    let t = Handed::new(json!([{ "label": "Look", "kind": "person" }])).await;
    stop_idle(&t.f, t.worker).await;
    let message = t.ask("Once only").await;
    let ((first, one), (second, two)) = tokio::join!(t.restart(), t.restart());
    // The one that comes second is refused while the first runs, or finds it done.
    assert!(
        first == StatusCode::OK || second == StatusCode::OK,
        "{one} {two}"
    );
    let worker = t.ticket().session_id.unwrap();
    let (status, late) = t.restart().await;
    assert_eq!(status, StatusCode::OK, "{late}");
    let ticket = t.ticket();
    assert_eq!(ticket.session_id, Some(worker));
    assert_eq!(ticket.restarts.len(), 1);
    wait_for_message_delivery(&t.f, message).await;
    crate::conversations::drain_agent_queue(&t.f.state).await;
    assert_eq!(
        t.user_texts(worker)
            .iter()
            .filter(|text| text.contains("Once only"))
            .count(),
        1
    );
    t.f.state.chats.shutdown().await;
}

#[tokio::test]
async fn work_sent_back_waits_for_a_slot_and_keeps_its_message() {
    let t = Handed::new(json!([{ "label": "Look", "kind": "person" }])).await;
    stop_idle(&t.f, t.worker).await;
    let message = t.ask("When there is room").await;
    let endpoint = t.ticket().endpoint_id.unwrap();
    let taken = |other: Ticket| {
        t.f.state.slots.reserve(crate::slots::Holder::new(
            &other,
            crate::slots::Work::Worker,
            Some(endpoint),
        ))
    };
    let (status, saved) = call(
        t.f.app(),
        "PUT",
        "/api/orchestrator/settings",
        json!({ "slots": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let mut other = t.ticket();
    other.id = Uuid::new_v4();
    let busy = taken(other);
    let (status, reply) = t.restart().await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    crate::scheduler::pass(&t.f.state).await;
    let queued = t.ticket();
    assert_eq!(queued.stage, TicketStage::Queued);
    assert_eq!(queued.session_id, Some(t.worker));
    assert_eq!(t.delivery(message), "parked");

    drop(busy);
    crate::scheduler::pass(&t.f.state).await;
    let resumed = t.ticket();
    assert_eq!(resumed.stage, TicketStage::Running);
    let worker = resumed.session_id.unwrap();
    assert_ne!(worker, t.worker);
    wait_for_message_delivery(&t.f, message).await;
    assert!(t.user_texts(worker)[0].contains("sent the work back"));
    t.f.state.chats.shutdown().await;
}

#[tokio::test]
async fn only_the_person_sends_back_handed_over_work_and_only_from_a_stopped_worker() {
    let t = Handed::new(json!([{ "label": "Look", "kind": "person" }])).await;
    let refused = async |reason: &str| {
        let before = t.ticket();
        let (status, reply) = t.restart().await;
        assert_eq!(status, StatusCode::CONFLICT, "{reply}");
        assert_eq!(reply["error"], reason, "{reply}");
        assert_eq!(t.ticket(), before);
    };
    wait_for_worker_idle(&t.f, t.worker).await;
    refused("The ticket's worker is still running; send it a message instead of restarting it.")
        .await;
    stop_idle(&t.f, t.worker).await;
    let message = t.ask("Kept through a refusal").await;
    let by_brain = agent_call(
        &t.f,
        &token_of(&t.f, t.brain),
        "tendly_ticket",
        json!({ "action": "restart", "ticket_id": t.id }),
    )
    .await;
    assert_eq!(by_brain["isError"], true, "{by_brain}");
    assert_eq!(t.ticket().stage, TicketStage::Review);
    for (stage, reason) in [
        (
            TicketStage::Draft,
            "The ticket is not started yet or is queued; there is no worker to restart.",
        ),
        (
            TicketStage::Queued,
            "The ticket is not started yet or is queued; there is no worker to restart.",
        ),
        (
            TicketStage::Delivered,
            "The ticket is already delivered or cancelled; its worker is not restarted.",
        ),
        (
            TicketStage::Cancelled,
            "The ticket is already delivered or cancelled; its worker is not restarted.",
        ),
    ] {
        t.set(|ticket| ticket.stage = stage);
        refused(reason).await;
        assert_eq!(t.delivery(message), "parked");
    }
    t.f.state.chats.shutdown().await;
}
