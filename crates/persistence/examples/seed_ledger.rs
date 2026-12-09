//! Fills a database with a large super agent ledger, for measuring the
//! screens that show it (PERF-UI): one brain, `REQUIREMENTS` requirements and
//! `TICKETS` tickets, each with 3-5 worker reports, a progress note, review
//! notes and a 2-3 KB task, plus a brain conversation.
//!
//!   cargo run --release -p tendly-persistence --example seed_ledger -- \
//!       <tendly.db> <workspace dir> <requirements> <tickets>
//!
//! Never point it at a real installation's database.
use chrono::{Duration, Utc};
use serde_json::{Value, json};
use tendly_domain::{AgentRole, ProviderKind, ReportState, Requirement, Ticket};
use tendly_persistence::{NewReport, ProgressUpdate, Store};
use uuid::Uuid;

fn filler(seed: usize, bytes: usize) -> String {
    let words = [
        "worker",
        "ticket",
        "requirement",
        "review",
        "scheduler",
        "ledger",
        "verify",
        "commit",
        "branch",
        "server",
        "panel",
        "render",
        "latency",
        "budget",
        "endpoint",
        "report",
    ];
    let mut text = String::with_capacity(bytes + 16);
    let mut i = seed;
    while text.len() < bytes {
        text.push_str(words[i % words.len()]);
        text.push(if i.is_multiple_of(13) { '\n' } else { ' ' });
        i = i.wrapping_mul(31).wrapping_add(7);
    }
    text
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, db, root, requirements, tickets] = args.as_slice() else {
        eprintln!("usage: seed_ledger <tendly.db> <workspace dir> <requirements> <tickets>");
        std::process::exit(2);
    };
    let requirements: usize = requirements.parse().expect("requirements");
    let tickets: usize = tickets.parse().expect("tickets");
    let store = Store::open(db).expect("open");
    let workspace = store.create_workspace("perf", root).expect("workspace");
    let brain = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "Super agent")
        .expect("brain");
    store
        .set_session_role(brain.id, Some(AgentRole::Brain))
        .unwrap();
    for i in 0..400 {
        let role = if i % 2 == 0 { "user" } else { "assistant" };
        store
            .append_conversation_event(
                brain.id,
                json!({"type":"message","id":format!("m{i}"),"role":role,"text":filler(i, 600)}),
            )
            .unwrap();
    }
    let start = Utc::now() - Duration::days(30);
    let mut made = 0;
    for r in 0..requirements {
        // Most are long done; a tail is under way, a few drafts and cancelled.
        let status = match r * 100 / requirements {
            0..=79 => "done",
            80..=91 => "active",
            92..=95 => "cancelled",
            _ => "draft",
        };
        let at = start + Duration::minutes(r as i64 * 10);
        let requirement: Requirement = serde_json::from_value(json!({
            "id": Uuid::new_v4(), "brain_session_id": brain.id,
            "title": format!("Requirement {r}: {}", filler(r, 40).trim()),
            "goal": filler(r + 1, 800), "priority": 0, "status": status,
            "acceptance": [{"label": "The person checks it", "kind": "person", "met": status == "done"}],
            "created_at": at, "updated_at": at,
        }))
        .unwrap();
        let count = (tickets - made) / (requirements - r);
        let mut planned = Vec::new();
        for k in 0..count {
            let n = made + k;
            let stage = match status {
                "done" => "delivered",
                "cancelled" => "cancelled",
                "draft" => "draft",
                _ => ["delivered", "running", "review", "queued", "delivered"][k % 5],
            };
            let review_at = at + Duration::minutes(5);
            let ticket: Ticket = serde_json::from_value(json!({
                "id": Uuid::new_v4(), "requirement_id": requirement.id,
                "key": format!("T{n}"), "title": format!("Ticket {n} {}", filler(n, 30).trim()),
                "task": filler(n, 2048 + (n % 3) * 512),
                "deliverable": "code", "stage": stage, "provider": "claude_code",
                "endpoint_id": null, "model": null, "effort": null,
                "workspace_id": workspace.id, "isolated": true, "base": "origin/main", "push_to": [],
                "scope": ["crates/server/src"], "depends_on": [],
                "acceptance": [
                    {"label": "cargo test", "kind": "command", "run": "cargo test -p x",
                     "met": stage == "delivered", "status": if stage == "delivered" {"passed"} else {"pending"},
                     "output": filler(n + 3, 2048)},
                    {"label": "Cross-review", "kind": "review", "met": stage == "delivered",
                     "status": if stage == "delivered" {"passed"} else {"pending"},
                     "verifier": {"session_id": Uuid::new_v4(), "verdict": "pass",
                                  "summary": filler(n + 5, 600), "issues": [filler(n + 6, 300)],
                                  "suggestions": [filler(n + 7, 300)], "at": review_at}},
                    {"label": "Diff reviewed", "kind": "person", "met": stage == "delivered"},
                ],
                "session_id": null, "created_by": "brain",
                "created_at": at, "updated_at": at,
            }))
            .unwrap();
            planned.push(ticket);
        }
        store.create_plan(&requirement, &planned).unwrap();
        for (k, mut ticket) in planned.into_iter().enumerate() {
            let n = made + k;
            if ticket.stage == tendly_domain::TicketStage::Draft
                || ticket.stage == tendly_domain::TicketStage::Queued
            {
                continue;
            }
            let worker = store
                .create_session(
                    workspace.id,
                    ProviderKind::ClaudeCode,
                    &format!("{} worker", ticket.key),
                )
                .unwrap();
            store
                .set_session_role(worker.id, Some(AgentRole::Worker))
                .unwrap();
            store.set_agent_parent(worker.id, brain.id).unwrap();
            ticket.session_id = Some(worker.id);
            store.update_ticket(&ticket).unwrap();
            for i in 0..(3 + n % 3) {
                let last = i == 2 + n % 3;
                let state = if last && ticket.stage != tendly_domain::TicketStage::Running {
                    ReportState::Ready
                } else {
                    ReportState::Progress
                };
                let summary = filler(n + i, 120);
                let detail = filler(n * 7 + i, 1500);
                store
                    .add_report(
                        worker.id,
                        NewReport {
                            state,
                            summary: &summary,
                            detail: Some(&detail),
                            question: None,
                        },
                    )
                    .unwrap();
            }
            store
                .update_progress_note(
                    worker.id,
                    &ProgressUpdate {
                        done: Some(filler(n, 400)),
                        current: Some(filler(n + 1, 200)),
                        next: Some(filler(n + 2, 200)),
                        findings: Some(filler(n + 3, 400)),
                        uncommitted: None,
                    },
                )
                .unwrap();
            if n % 2 == 0 {
                let reviewer = store
                    .create_session(
                        workspace.id,
                        ProviderKind::Codex,
                        &format!("{} review", ticket.key),
                    )
                    .unwrap();
                store
                    .set_session_role(reviewer.id, Some(AgentRole::Reviewer))
                    .unwrap();
                store.set_agent_parent(reviewer.id, worker.id).unwrap();
            }
        }
        made += count;
    }
    let summary: Value = json!({"brain": brain.id, "workspace": workspace.id, "requirements": requirements, "tickets": made});
    println!("{summary}");
}
