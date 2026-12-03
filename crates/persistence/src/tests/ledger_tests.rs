use super::*;
use tendly_domain::{
    Acceptance, AcceptanceCheck, Deliverable, Requirement, RequirementStatus, Ticket, TicketStage,
};

fn ticket(requirement: &Requirement, workspace: WorkspaceId, key: &str) -> Ticket {
    Ticket {
        id: Uuid::new_v4(),
        requirement_id: requirement.id,
        key: key.to_owned(),
        title: format!("Ticket {key}"),
        task: "Do it".to_owned(),
        deliverable: Deliverable::Code,
        stage: TicketStage::Draft,
        provider: ProviderKind::Codex,
        endpoint_id: None,
        model: None,
        effort: None,
        workspace_id: workspace,
        isolated: true,
        base: None,
        review_base: None,
        review: None,
        push_to: Vec::new(),
        scope: vec!["src/".to_owned()],
        depends_on: Vec::new(),
        acceptance: Acceptance::defaults(Deliverable::Code),
        session_id: None,
        created_by: "brain".to_owned(),
        stall: None,
        restarts: Vec::new(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

#[test]
fn a_plan_round_trips_and_its_tickets_keep_their_order() {
    let store = Store::open(":memory:").unwrap();
    let workspace = store.create_workspace("fixture", "/fixture").unwrap();
    let brain = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "Brain")
        .unwrap();
    let now = Utc::now();
    let requirement = Requirement {
        id: Uuid::new_v4(),
        brain_session_id: brain.id,
        title: "Onboarding".to_owned(),
        goal: "Guide new writers".to_owned(),
        priority: 1,
        status: RequirementStatus::Draft,
        acceptance: vec![Acceptance {
            workspace: None,
            label: "Tests pass".to_owned(),
            check: AcceptanceCheck::Command {
                run: "cargo test".to_owned(),
            },
            met: false,
            met_at: None,
            status: tendly_domain::AcceptanceStatus::Pending,
            checked_at: None,
            output: None,
            manual: false,
            judged_by: None,
            run_as: None,
            verifier: None,
            reruns: 0,
        }],
        created_at: now,
        updated_at: now,
    };
    let first = ticket(&requirement, workspace.id, "A");
    let mut second = ticket(&requirement, workspace.id, "B");
    second.depends_on = vec![first.id];
    store
        .create_plan(&requirement, &[first.clone(), second.clone()])
        .unwrap();
    let third = ticket(&requirement, workspace.id, "C");
    store.add_ticket(&third).unwrap();

    assert_eq!(
        store.requirement(requirement.id).unwrap().unwrap(),
        requirement
    );
    assert_eq!(
        store.requirements_of(brain.id).unwrap(),
        vec![requirement.clone()]
    );
    let keys: Vec<String> = store
        .tickets_of(requirement.id)
        .unwrap()
        .into_iter()
        .map(|ticket| ticket.key)
        .collect();
    assert_eq!(keys, ["A", "B", "C"]);
    assert_eq!(store.ticket(second.id).unwrap().unwrap(), second);

    let worker = store
        .create_session(workspace.id, ProviderKind::Codex, "Worker")
        .unwrap();
    let mut running = second.clone();
    running.stage = TicketStage::Running;
    running.session_id = Some(worker.id);
    store.update_ticket(&running).unwrap();
    assert_eq!(
        store.ticket_of_session(worker.id).unwrap().unwrap(),
        running
    );

    // A worker session going away leaves its ticket, without the session.
    store.set_session_archived(worker.id, true).unwrap();
    assert!(store.delete_session(worker.id).unwrap());
    assert_eq!(store.ticket(second.id).unwrap().unwrap().session_id, None);

    // A duplicate key in one requirement is refused, and the plan with it.
    let other = Requirement {
        id: Uuid::new_v4(),
        ..requirement.clone()
    };
    let twice = [
        ticket(&other, workspace.id, "A"),
        ticket(&other, workspace.id, "A"),
    ];
    assert!(store.create_plan(&other, &twice).is_err());
    assert_eq!(store.requirement(other.id).unwrap(), None);

    // The brain going away takes its requirements and their tickets.
    store.set_session_archived(brain.id, true).unwrap();
    assert!(store.delete_session(brain.id).unwrap());
    assert_eq!(store.requirement(requirement.id).unwrap(), None);
    assert_eq!(store.ticket(first.id).unwrap(), None);
}
