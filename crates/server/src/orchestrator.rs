//! The super agent's ledger, as the brain and the person reach it
//! (docs/super-agent.md): the brain plans requirements and their tickets with
//! `tendly_ticket`; the person approves the start, accepts what is handed
//! over and checks off conditions over HTTP. How far a requirement is (its
//! stages, the steps still between it and done, its conditions) is worked
//! out here from the ledger, never taken from the brain.

use crate::agent::{Caller, tool};
use crate::{ApiError, AppState, db};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::{get, post},
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use tendly_domain::{
    Acceptance, AcceptanceCheck, Deliverable, ProviderKind, ReportState, Requirement,
    RequirementId, RequirementStatus, SessionId, Ticket, TicketId, TicketStage,
};
use uuid::Uuid;

/// The most tickets one requirement holds: more is a plan to split.
const TICKETS_LIMIT: usize = 30;
const TITLE_LIMIT: usize = 200;
const GOAL_LIMIT: usize = 4_000;
const TASK_LIMIT: usize = 20_000;
const CONDITIONS_LIMIT: usize = 10;

/// One change to the ledger at a time: each reads a requirement, decides and
/// writes it back, and the brain and the person may act at once.
pub(crate) static CHANGES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn tool_definition() -> Value {
    let acceptance = json!({
        "type": "array",
        "maxItems": CONDITIONS_LIMIT,
        "description": "Conditions that must be met for it to count as done. kind command: `run` must exit 0 in its directory; file: `path` must exist; person: the person confirms; review: another client's review finds nothing blocking. Default: one person check.",
        "items": {
            "type": "object",
            "properties": {
                "label": { "type": "string" },
                "kind": { "type": "string", "enum": ["command", "file", "person", "review"] },
                "run": { "type": "string" },
                "path": { "type": "string" }
            },
            "required": ["label", "kind"]
        }
    });
    let ticket = json!({
        "type": "object",
        "properties": {
            "key": { "type": "string", "description": "Short name within the requirement, like A or api." },
            "title": { "type": "string" },
            "task": { "type": "string", "description": "The complete, self-contained task its worker is sent: it sees nothing else." },
            "provider": { "type": "string", "enum": ProviderKind::AGENTS.map(|kind| kind.as_str()) },
            "deliverable": { "type": "string", "enum": ["code", "file", "conclusion", "external"], "description": "What it hands over. Default code." },
            "depends_on": { "type": "array", "items": { "type": "string" }, "description": "Keys of tickets in the same requirement that must be delivered first." },
            "endpoint_id": { "type": "string", "description": "Endpoint profile for its client, chosen by balance (tendly_list endpoints). Default: the person's default." },
            "model": { "type": "string" },
            "isolated": { "type": "boolean", "description": "A worktree and branch of its own. Default true for code." },
            "scope": { "type": "array", "items": { "type": "string" }, "description": "Paths it expects to change." },
            "acceptance": acceptance
        },
        "required": ["key", "title", "task", "provider"]
    });
    tool(
        "tendly_ticket",
        "Plan work as a requirement split into tickets, each run by one worker session. A plan is a draft until the person approves the start; then Tendly starts each ticket's worker when what it depends on is delivered and a slot is free. plan: a new requirement with its tickets. add: one more ticket. update: change a ticket not yet started. cancel: a ticket, or a whole requirement. list: your requirements and how far each is. get: one requirement with its tickets.",
        json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["plan", "add", "update", "cancel", "list", "get"] },
                "title": { "type": "string", "description": "plan: the requirement's title." },
                "goal": { "type": "string", "description": "plan: what it is for and what done looks like." },
                "priority": { "type": "integer", "description": "plan: higher goes first. Default 0." },
                "acceptance": acceptance,
                "tickets": { "type": "array", "maxItems": TICKETS_LIMIT, "items": ticket, "description": "plan: the tickets." },
                "ticket": ticket,
                "requirement_id": { "type": "string", "description": "add, cancel, get." },
                "ticket_id": { "type": "string", "description": "update, cancel." },
                "changes": { "type": "object", "description": "update: the ticket fields to change, as in a plan's tickets, except key." }
            },
            "required": ["action"],
            "additionalProperties": false
        }),
    )
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Call {
    Plan {
        title: String,
        #[serde(default)]
        goal: String,
        #[serde(default)]
        priority: i64,
        acceptance: Option<Vec<Acceptance>>,
        tickets: Vec<TicketInput>,
    },
    Add {
        requirement_id: RequirementId,
        ticket: TicketInput,
    },
    Update {
        ticket_id: TicketId,
        changes: Changes,
    },
    Cancel {
        ticket_id: Option<TicketId>,
        requirement_id: Option<RequirementId>,
    },
    List,
    Get {
        requirement_id: RequirementId,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TicketInput {
    key: String,
    title: String,
    task: String,
    provider: String,
    deliverable: Option<Deliverable>,
    #[serde(default)]
    depends_on: Vec<String>,
    endpoint_id: Option<Uuid>,
    model: Option<String>,
    isolated: Option<bool>,
    #[serde(default)]
    scope: Vec<String>,
    acceptance: Option<Vec<Acceptance>>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Changes {
    title: Option<String>,
    task: Option<String>,
    provider: Option<String>,
    deliverable: Option<Deliverable>,
    depends_on: Option<Vec<String>>,
    endpoint_id: Option<Uuid>,
    model: Option<String>,
    isolated: Option<bool>,
    scope: Option<Vec<String>>,
    acceptance: Option<Vec<Acceptance>>,
}

fn bounded(name: &str, value: &str, limit: usize) -> Result<(), ApiError> {
    if value.trim().is_empty() {
        return Err(ApiError::bad(format!("{name} is empty")));
    }
    if value.chars().count() > limit {
        return Err(ApiError::bad(format!(
            "{name} is longer than {limit} characters"
        )));
    }
    Ok(())
}

/// Conditions as the plan gave them, none of them met: only Tendly and the
/// person decide that.
fn conditions(
    given: Option<Vec<Acceptance>>,
    fallback: Vec<Acceptance>,
) -> Result<Vec<Acceptance>, ApiError> {
    let Some(given) = given else {
        return Ok(fallback);
    };
    if given.len() > CONDITIONS_LIMIT {
        return Err(ApiError::bad(format!(
            "At most {CONDITIONS_LIMIT} acceptance conditions"
        )));
    }
    given
        .into_iter()
        .map(|mut condition| {
            bounded("An acceptance label", &condition.label, TITLE_LIMIT)?;
            match &condition.check {
                AcceptanceCheck::Command { run } => bounded("run", run, TITLE_LIMIT)?,
                AcceptanceCheck::File { path } => bounded("path", path, TITLE_LIMIT)?,
                AcceptanceCheck::Person | AcceptanceCheck::Review => {}
            }
            condition.met = false;
            condition.met_at = None;
            Ok(condition)
        })
        .collect()
}

fn provider(name: &str) -> Result<ProviderKind, ApiError> {
    ProviderKind::parse_agent(name)
        .ok_or_else(|| ApiError::bad(format!("provider must be {}", ProviderKind::agent_names())))
}

async fn check_endpoint(
    state: &AppState,
    endpoint: Option<Uuid>,
    provider: ProviderKind,
) -> Result<(), ApiError> {
    let Some(id) = endpoint else { return Ok(()) };
    let profile = db(state, move |store| store.get_endpoint_profile(id))
        .await?
        .ok_or_else(|| ApiError::bad(format!("No endpoint profile {id}")))?;
    if profile.provider != provider {
        return Err(ApiError::bad(format!(
            "Endpoint {} is for {}, not {}",
            profile.name,
            profile.provider.label(),
            provider.label()
        )));
    }
    Ok(())
}

/// A new ticket from what the plan says, its dependencies already resolved.
async fn new_ticket(
    state: &AppState,
    requirement: &Requirement,
    workspace: tendly_domain::WorkspaceId,
    input: TicketInput,
    depends_on: Vec<TicketId>,
    created_by: &str,
) -> Result<Ticket, ApiError> {
    bounded("key", &input.key, 40)?;
    bounded("title", &input.title, TITLE_LIMIT)?;
    bounded("task", &input.task, TASK_LIMIT)?;
    let provider = provider(&input.provider)?;
    check_endpoint(state, input.endpoint_id, provider).await?;
    let deliverable = input.deliverable.unwrap_or(Deliverable::Code);
    let now = Utc::now();
    Ok(Ticket {
        id: Uuid::new_v4(),
        requirement_id: requirement.id,
        key: input.key.trim().to_owned(),
        title: input.title,
        task: input.task,
        deliverable,
        stage: if requirement.status == RequirementStatus::Active {
            TicketStage::Queued
        } else {
            TicketStage::Draft
        },
        provider,
        endpoint_id: input.endpoint_id,
        model: input.model.filter(|model| !model.trim().is_empty()),
        workspace_id: workspace,
        isolated: input.isolated.unwrap_or(deliverable == Deliverable::Code),
        scope: input.scope,
        depends_on,
        acceptance: conditions(input.acceptance, Acceptance::defaults(deliverable))?,
        session_id: None,
        created_by: created_by.to_owned(),
        created_at: now,
        updated_at: now,
    })
}

/// Ticket ids for the keys a ticket depends on.
fn resolve(
    keys: &[String],
    known: &HashMap<String, TicketId>,
    own: &str,
) -> Result<Vec<TicketId>, ApiError> {
    let mut ids = Vec::new();
    for key in keys {
        if key == own {
            return Err(ApiError::bad(format!("Ticket {own} depends on itself")));
        }
        let id = known.get(key).ok_or_else(|| {
            ApiError::bad(format!(
                "Ticket {own} depends on {key}, which is not in the requirement"
            ))
        })?;
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    Ok(ids)
}

/// An error naming a ticket in a dependency cycle, if there is one.
fn acyclic(tickets: &[Ticket]) -> Result<(), ApiError> {
    let by_id: HashMap<TicketId, &Ticket> = tickets.iter().map(|t| (t.id, t)).collect();
    // 0 unseen, 1 on the current path, 2 done.
    let mut mark: HashMap<TicketId, u8> = HashMap::new();
    fn visit(
        id: TicketId,
        by_id: &HashMap<TicketId, &Ticket>,
        mark: &mut HashMap<TicketId, u8>,
    ) -> Result<(), String> {
        match mark.get(&id) {
            Some(2) => return Ok(()),
            Some(1) => return Err(by_id.get(&id).map(|t| t.key.clone()).unwrap_or_default()),
            _ => {}
        }
        mark.insert(id, 1);
        if let Some(ticket) = by_id.get(&id) {
            for dependency in &ticket.depends_on {
                visit(*dependency, by_id, mark)?;
            }
        }
        mark.insert(id, 2);
        Ok(())
    }
    for ticket in tickets {
        visit(ticket.id, &by_id, &mut mark)
            .map_err(|key| ApiError::bad(format!("Ticket {key} is in a dependency cycle")))?;
    }
    Ok(())
}

fn live(ticket: &Ticket) -> bool {
    ticket.stage != TicketStage::Cancelled
}

/// How far a requirement is, from its tickets and conditions.
pub fn progress(requirement: &Requirement, tickets: &[Ticket]) -> Value {
    let counted: Vec<&Ticket> = tickets.iter().filter(|t| live(t)).collect();
    let mut stages: HashMap<&'static str, usize> = HashMap::new();
    for ticket in &counted {
        let name = match ticket.stage {
            TicketStage::Draft => "draft",
            TicketStage::Queued => "queued",
            TicketStage::Running => "running",
            TicketStage::Review => "review",
            TicketStage::Delivered => "delivered",
            TicketStage::Cancelled => "cancelled",
        };
        *stages.entry(name).or_default() += 1;
    }
    let estimate = if counted.is_empty() {
        0.0
    } else {
        counted.iter().map(|t| t.stage.weight()).sum::<f64>() / counted.len() as f64
    };
    let (path, off_path) = critical_path(tickets);
    let conditions = requirement
        .acceptance
        .iter()
        .chain(counted.iter().flat_map(|t| t.acceptance.iter()));
    let (met, total) = conditions.fold((0, 0), |(met, total), c| (met + c.met as usize, total + 1));
    json!({
        "tickets": counted.len(),
        "delivered": stages.get("delivered").copied().unwrap_or(0),
        "stages": stages,
        // By stage, and says so: not a measure of the work itself.
        "estimate": (estimate * 100.0).round() / 100.0,
        "critical_path": path,
        "off_path": off_path,
        "acceptance": { "met": met, "total": total },
        "requirement_acceptance": {
            "met": requirement.acceptance.iter().filter(|c| c.met).count(),
            "total": requirement.acceptance.len(),
        },
    })
}

/// The longest chain of tickets still to deliver, first step first, and the
/// undelivered tickets not on it.
fn critical_path(tickets: &[Ticket]) -> (Vec<String>, Vec<String>) {
    let open: HashMap<TicketId, &Ticket> = tickets
        .iter()
        .filter(|t| live(t) && t.stage != TicketStage::Delivered)
        .map(|t| (t.id, t))
        .collect();
    // For each open ticket, the longest open chain ending in it.
    fn chain(
        id: TicketId,
        open: &HashMap<TicketId, &Ticket>,
        memo: &mut HashMap<TicketId, Vec<TicketId>>,
        depth: usize,
    ) -> Vec<TicketId> {
        if let Some(known) = memo.get(&id) {
            return known.clone();
        }
        let mut best = Vec::new();
        // Cycles are refused when planned; the depth bound is a backstop.
        if depth <= open.len() {
            for dependency in &open[&id].depends_on {
                if open.contains_key(dependency) {
                    let candidate = chain(*dependency, open, memo, depth + 1);
                    if candidate.len() > best.len() {
                        best = candidate;
                    }
                }
            }
        }
        best.push(id);
        memo.insert(id, best.clone());
        best
    }
    let mut memo = HashMap::new();
    let mut longest: Vec<TicketId> = Vec::new();
    // In plan order, so ties go to the earlier ticket.
    for ticket in tickets.iter().filter(|t| open.contains_key(&t.id)) {
        let candidate = chain(ticket.id, &open, &mut memo, 0);
        if candidate.len() > longest.len() {
            longest = candidate;
        }
    }
    let on: HashSet<TicketId> = longest.iter().copied().collect();
    let key = |id: &TicketId| open[id].key.clone();
    let off = tickets
        .iter()
        .filter(|t| open.contains_key(&t.id) && !on.contains(&t.id))
        .map(|t| t.key.clone())
        .collect();
    (longest.iter().map(key).collect(), off)
}

fn ticket_view(ticket: &Ticket, keys: &HashMap<TicketId, String>) -> Value {
    let mut view = serde_json::to_value(ticket).unwrap_or_default();
    view["start_error"] = json!(crate::scheduler::start_error(ticket.id));
    view["depends_on_keys"] = json!(
        ticket
            .depends_on
            .iter()
            .filter_map(|id| keys.get(id))
            .collect::<Vec<_>>()
    );
    view
}

/// A requirement with its tickets and how far it is.
fn requirement_view(requirement: &Requirement, tickets: &[Ticket]) -> Value {
    let keys: HashMap<TicketId, String> = tickets.iter().map(|t| (t.id, t.key.clone())).collect();
    json!({
        "requirement": requirement,
        "tickets": tickets.iter().map(|t| ticket_view(t, &keys)).collect::<Vec<_>>(),
        "progress": progress(requirement, tickets),
    })
}

/// What the person's screen needs besides: each worker's latest report,
/// whether its last turn ended without one, what it is doing now, and the
/// worktree it works in.
async fn person_view(
    state: &AppState,
    requirement: &Requirement,
    tickets: &[Ticket],
) -> Result<Value, ApiError> {
    let mut view = requirement_view(requirement, tickets);
    for (index, ticket) in tickets.iter().enumerate() {
        let Some(session) = ticket.session_id else {
            continue;
        };
        let report = db(state, move |store| store.reports(session, 1))
            .await?
            .pop();
        let turn = db(state, move |store| store.last_worker_turn(session)).await?;
        let worker = db(state, move |store| store.get_session(session)).await?;
        let entry = &mut view["tickets"][index];
        entry["last_report"] = json!(report);
        entry["unreported"] = json!(turn.is_some_and(|turn| !turn.reported));
        entry["activity"] = json!(crate::agent_sessions::activity(state, session));
        entry["checkout_path"] = json!(worker.as_ref().and_then(|s| s.checkout_path.as_deref()));
        entry["checkout_branch"] =
            json!(worker.as_ref().and_then(|s| s.checkout_branch.as_deref()));
    }
    Ok(view)
}

/// The short form the brain lists: no tasks, no conditions.
fn summary_view(requirement: &Requirement, tickets: &[Ticket]) -> Value {
    json!({
        "id": requirement.id,
        "title": requirement.title,
        "status": requirement.status,
        "priority": requirement.priority,
        "tickets": tickets.iter().map(|t| json!({
            "id": t.id, "key": t.key, "title": t.title, "stage": t.stage,
            "provider": t.provider, "session_id": t.session_id,
        })).collect::<Vec<_>>(),
        "progress": progress(requirement, tickets),
    })
}

async fn load(state: &AppState, id: RequirementId) -> Result<(Requirement, Vec<Ticket>), ApiError> {
    let requirement = db(state, move |store| store.requirement(id))
        .await?
        .ok_or_else(|| ApiError::missing("Requirement"))?;
    let tickets = db(state, move |store| store.tickets_of(id)).await?;
    Ok((requirement, tickets))
}

/// A requirement the calling brain planned.
async fn owned(
    state: &AppState,
    brain: SessionId,
    id: RequirementId,
) -> Result<(Requirement, Vec<Ticket>), ApiError> {
    let (requirement, tickets) = load(state, id).await?;
    if requirement.brain_session_id != brain {
        return Err(ApiError::missing("Requirement"));
    }
    Ok((requirement, tickets))
}

async fn ticket_record(state: &AppState, id: TicketId) -> Result<Ticket, ApiError> {
    db(state, move |store| store.ticket(id))
        .await?
        .ok_or_else(|| ApiError::missing("Ticket"))
}

async fn save_ticket(state: &AppState, mut ticket: Ticket) -> Result<Ticket, ApiError> {
    ticket.updated_at = Utc::now();
    let saved = ticket.clone();
    db(state, move |store| store.update_ticket(&ticket)).await?;
    Ok(saved)
}

async fn save_requirement(
    state: &AppState,
    mut requirement: Requirement,
) -> Result<Requirement, ApiError> {
    requirement.updated_at = Utc::now();
    let saved = requirement.clone();
    db(state, move |store| store.update_requirement(&requirement)).await?;
    Ok(saved)
}

/// A requirement whose tickets are all delivered and whose conditions are
/// all met is done; the brain cannot say so itself.
async fn settle(state: &AppState, id: RequirementId) -> Result<(), ApiError> {
    let (mut requirement, tickets) = load(state, id).await?;
    if requirement.status != RequirementStatus::Active {
        return Ok(());
    }
    let counted: Vec<&Ticket> = tickets.iter().filter(|t| live(t)).collect();
    let done = !counted.is_empty()
        && counted.iter().all(|t| t.stage == TicketStage::Delivered)
        && requirement.acceptance.iter().all(|c| c.met);
    if done {
        requirement.status = RequirementStatus::Done;
        save_requirement(state, requirement).await?;
    }
    Ok(())
}

/// The brain's `tendly_ticket`; the scheduler then looks at what changed.
pub async fn call(state: &AppState, caller: Caller, arguments: &Value) -> Result<Value, ApiError> {
    let outcome = brain_call(state, caller, arguments).await;
    crate::scheduler::wake();
    outcome
}

async fn brain_call(
    state: &AppState,
    caller: Caller,
    arguments: &Value,
) -> Result<Value, ApiError> {
    let Caller::Session(brain) = caller else {
        return Err(ApiError::bad("Only the coordinating session plans tickets"));
    };
    let call: Call = serde_json::from_value(arguments.clone())
        .map_err(|error| ApiError::bad(format!("tendly_ticket: {error}")))?;
    let _change = CHANGES.lock().await;
    match call {
        Call::Plan {
            title,
            goal,
            priority,
            acceptance,
            tickets,
        } => plan(state, brain, title, goal, priority, acceptance, tickets).await,
        Call::Add {
            requirement_id,
            ticket,
        } => {
            let (requirement, existing) = owned(state, brain, requirement_id).await?;
            if matches!(
                requirement.status,
                RequirementStatus::Done | RequirementStatus::Cancelled
            ) {
                return Err(ApiError::conflict("That requirement is closed"));
            }
            if existing.len() >= TICKETS_LIMIT {
                return Err(ApiError::bad(format!(
                    "A requirement holds at most {TICKETS_LIMIT} tickets"
                )));
            }
            if existing.iter().any(|t| t.key == ticket.key.trim()) {
                return Err(ApiError::bad(format!(
                    "The requirement already has a ticket {}",
                    ticket.key
                )));
            }
            let known: HashMap<String, TicketId> =
                existing.iter().map(|t| (t.key.clone(), t.id)).collect();
            let depends_on = resolve(&ticket.depends_on, &known, ticket.key.trim())?;
            let workspace = crate::session_record(state, brain).await?.workspace_id;
            let created =
                new_ticket(state, &requirement, workspace, ticket, depends_on, "brain").await?;
            let stored = created.clone();
            db(state, move |store| store.add_ticket(&stored)).await?;
            let (requirement, tickets) = load(state, requirement_id).await?;
            Ok(
                json!({ "added": created.id, "key": created.key, "stage": created.stage, "progress": progress(&requirement, &tickets) }),
            )
        }
        Call::Update { ticket_id, changes } => {
            let ticket = ticket_record(state, ticket_id).await?;
            let (_, tickets) = owned(state, brain, ticket.requirement_id).await?;
            let updated = update(state, ticket, &tickets, changes).await?;
            Ok(json!({ "updated": updated.id, "stage": updated.stage }))
        }
        Call::Cancel {
            ticket_id,
            requirement_id,
        } => match (ticket_id, requirement_id) {
            (Some(ticket_id), None) => {
                let ticket = ticket_record(state, ticket_id).await?;
                owned(state, brain, ticket.requirement_id).await?;
                cancel_ticket(state, ticket).await
            }
            (None, Some(requirement_id)) => {
                owned(state, brain, requirement_id).await?;
                cancel_requirement(state, requirement_id).await
            }
            _ => Err(ApiError::bad("cancel takes ticket_id or requirement_id")),
        },
        Call::List => {
            let requirements = db(state, move |store| store.requirements_of(brain)).await?;
            let mut views = Vec::new();
            for requirement in requirements {
                let id = requirement.id;
                let tickets = db(state, move |store| store.tickets_of(id)).await?;
                views.push(summary_view(&requirement, &tickets));
            }
            let mut listed = json!({ "requirements": views });
            if crate::scheduler::settings(state).paused {
                listed["dispatch"] =
                    json!("paused by the person: queued tickets do not start until they resume it");
            }
            Ok(listed)
        }
        Call::Get { requirement_id } => {
            let (requirement, tickets) = owned(state, brain, requirement_id).await?;
            let mut view = requirement_view(&requirement, &tickets);
            for (index, ticket) in tickets.iter().enumerate() {
                let Some(session) = ticket.session_id else {
                    continue;
                };
                if let Some(worker) = db(state, move |store| store.get_session(session)).await? {
                    let entry = &mut view["tickets"][index];
                    entry["checkout_path"] = json!(worker.checkout_path);
                    entry["checkout_branch"] = json!(worker.checkout_branch);
                }
            }
            Ok(view)
        }
    }
}

async fn plan(
    state: &AppState,
    brain: SessionId,
    title: String,
    goal: String,
    priority: i64,
    acceptance: Option<Vec<Acceptance>>,
    inputs: Vec<TicketInput>,
) -> Result<Value, ApiError> {
    bounded("title", &title, TITLE_LIMIT)?;
    if goal.chars().count() > GOAL_LIMIT {
        return Err(ApiError::bad(format!(
            "goal is longer than {GOAL_LIMIT} characters"
        )));
    }
    if inputs.is_empty() {
        return Err(ApiError::bad("A plan needs at least one ticket"));
    }
    if inputs.len() > TICKETS_LIMIT {
        return Err(ApiError::bad(format!(
            "A requirement holds at most {TICKETS_LIMIT} tickets; split the work into several requirements"
        )));
    }
    let session = crate::session_record(state, brain).await?;
    let now = Utc::now();
    let requirement = Requirement {
        id: Uuid::new_v4(),
        brain_session_id: brain,
        title,
        goal,
        priority,
        status: RequirementStatus::Draft,
        acceptance: conditions(acceptance, Vec::new())?,
        created_at: now,
        updated_at: now,
    };
    // Every ticket gets its id first, so any may depend on any other.
    let mut known: HashMap<String, TicketId> = HashMap::new();
    for input in &inputs {
        let key = input.key.trim().to_owned();
        if known.insert(key.clone(), Uuid::new_v4()).is_some() {
            return Err(ApiError::bad(format!("Two tickets are called {key}")));
        }
    }
    let mut tickets = Vec::new();
    for input in inputs {
        let key = input.key.trim().to_owned();
        let depends_on = resolve(&input.depends_on, &known, &key)?;
        let mut ticket = new_ticket(
            state,
            &requirement,
            session.workspace_id,
            input,
            depends_on,
            "brain",
        )
        .await?;
        ticket.id = known[&key];
        tickets.push(ticket);
    }
    acyclic(&tickets)?;
    let (stored, stored_tickets) = (requirement.clone(), tickets.clone());
    db(state, move |store| {
        store.create_plan(&stored, &stored_tickets)
    })
    .await?;
    Ok(json!({
        "requirement_id": requirement.id,
        "status": requirement.status,
        "tickets": tickets.iter().map(|t| json!({ "key": t.key, "id": t.id })).collect::<Vec<_>>(),
        "next": "A draft: the person approves the start in Tendly. Tell them briefly what you planned; the plan itself is shown to them.",
    }))
}

async fn update(
    state: &AppState,
    mut ticket: Ticket,
    tickets: &[Ticket],
    changes: Changes,
) -> Result<Ticket, ApiError> {
    if !matches!(ticket.stage, TicketStage::Draft | TicketStage::Queued) {
        return Err(ApiError::conflict(format!(
            "Ticket {} has started; send its worker a message instead, or cancel it",
            ticket.key
        )));
    }
    if let Some(title) = changes.title {
        bounded("title", &title, TITLE_LIMIT)?;
        ticket.title = title;
    }
    if let Some(task) = changes.task {
        bounded("task", &task, TASK_LIMIT)?;
        ticket.task = task;
    }
    if let Some(name) = changes.provider {
        ticket.provider = provider(&name)?;
        // An endpoint is for one client.
        if changes.endpoint_id.is_none() {
            ticket.endpoint_id = None;
        }
    }
    if let Some(endpoint) = changes.endpoint_id {
        ticket.endpoint_id = Some(endpoint);
    }
    check_endpoint(state, ticket.endpoint_id, ticket.provider).await?;
    if let Some(deliverable) = changes.deliverable {
        if changes.acceptance.is_none() && deliverable != ticket.deliverable {
            ticket.acceptance = Acceptance::defaults(deliverable);
        }
        ticket.deliverable = deliverable;
    }
    if let Some(model) = changes.model {
        ticket.model = Some(model).filter(|model| !model.trim().is_empty());
    }
    if let Some(isolated) = changes.isolated {
        ticket.isolated = isolated;
    }
    if let Some(scope) = changes.scope {
        ticket.scope = scope;
    }
    if let Some(acceptance) = changes.acceptance {
        ticket.acceptance = conditions(Some(acceptance), Vec::new())?;
    }
    if let Some(keys) = changes.depends_on {
        let known: HashMap<String, TicketId> =
            tickets.iter().map(|t| (t.key.clone(), t.id)).collect();
        ticket.depends_on = resolve(&keys, &known, &ticket.key)?;
        let mut all: Vec<Ticket> = tickets
            .iter()
            .filter(|t| t.id != ticket.id)
            .cloned()
            .collect();
        all.push(ticket.clone());
        acyclic(&all)?;
    }
    save_ticket(state, ticket).await
}

async fn cancel_ticket(state: &AppState, mut ticket: Ticket) -> Result<Value, ApiError> {
    if ticket.stage == TicketStage::Delivered {
        return Err(ApiError::conflict(format!(
            "Ticket {} is already delivered",
            ticket.key
        )));
    }
    // Its worker, if any, is left as it is: the person may still want it.
    ticket.stage = TicketStage::Cancelled;
    let requirement = ticket.requirement_id;
    let saved = save_ticket(state, ticket).await?;
    settle(state, requirement).await?;
    Ok(json!({ "cancelled": saved.id, "key": saved.key }))
}

async fn cancel_requirement(state: &AppState, id: RequirementId) -> Result<Value, ApiError> {
    let (mut requirement, tickets) = load(state, id).await?;
    if requirement.status == RequirementStatus::Done {
        return Err(ApiError::conflict("That requirement is done"));
    }
    for mut ticket in tickets {
        if !matches!(
            ticket.stage,
            TicketStage::Delivered | TicketStage::Cancelled
        ) {
            ticket.stage = TicketStage::Cancelled;
            save_ticket(state, ticket).await?;
        }
    }
    requirement.status = RequirementStatus::Cancelled;
    save_requirement(state, requirement).await?;
    Ok(json!({ "cancelled": id }))
}

// The person's side, outside /api/agent/: a session's token cannot approve
// its own plan or accept its own work.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/orchestrator/requirements", get(list_requirements))
        .route("/api/orchestrator/requirements/{id}", get(get_requirement))
        .route("/api/orchestrator/requirements/{id}/approve", post(approve))
        .route(
            "/api/orchestrator/requirements/{id}/cancel",
            post(cancel_requirement_route),
        )
        .route(
            "/api/orchestrator/requirements/{id}/acceptance/{index}",
            post(check_requirement),
        )
        .route("/api/orchestrator/tickets/{id}/accept", post(accept))
        .route(
            "/api/orchestrator/tickets/{id}/acceptance/{index}",
            post(check_ticket),
        )
        .route(
            "/api/orchestrator/tickets/{id}/cancel",
            post(cancel_ticket_route),
        )
        .route(
            "/api/orchestrator/tickets/{id}/executor",
            axum::routing::put(set_executor),
        )
        .route(
            "/api/orchestrator/brains",
            get(list_brains).post(create_brain),
        )
        .route(
            "/api/orchestrator/settings",
            get(get_settings).put(put_settings),
        )
}

#[derive(Deserialize)]
struct BrainQuery {
    brain_session_id: SessionId,
}

async fn list_requirements(
    State(state): State<AppState>,
    Query(query): Query<BrainQuery>,
) -> Result<Json<Value>, ApiError> {
    let brain = query.brain_session_id;
    let requirements = db(&state, move |store| store.requirements_of(brain)).await?;
    let mut views = Vec::new();
    for requirement in requirements {
        let id = requirement.id;
        let tickets = db(&state, move |store| store.tickets_of(id)).await?;
        views.push(person_view(&state, &requirement, &tickets).await?);
    }
    Ok(Json(json!({ "requirements": views })))
}

async fn get_requirement(
    State(state): State<AppState>,
    Path(id): Path<RequirementId>,
) -> Result<Json<Value>, ApiError> {
    let (requirement, tickets) = load(&state, id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

/// The person lets a planned requirement start: its drafts are queued.
async fn approve(
    State(state): State<AppState>,
    Path(id): Path<RequirementId>,
) -> Result<Json<Value>, ApiError> {
    let _change = CHANGES.lock().await;
    let (mut requirement, tickets) = load(&state, id).await?;
    if requirement.status != RequirementStatus::Draft {
        return Err(ApiError::conflict("Only a draft is approved"));
    }
    for mut ticket in tickets {
        if ticket.stage == TicketStage::Draft {
            ticket.stage = TicketStage::Queued;
            save_ticket(&state, ticket).await?;
        }
    }
    requirement.status = RequirementStatus::Active;
    save_requirement(&state, requirement).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

async fn cancel_requirement_route(
    State(state): State<AppState>,
    Path(id): Path<RequirementId>,
) -> Result<Json<Value>, ApiError> {
    let _change = CHANGES.lock().await;
    cancel_requirement(&state, id).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

async fn cancel_ticket_route(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
) -> Result<Json<Value>, ApiError> {
    let _change = CHANGES.lock().await;
    let ticket = ticket_record(&state, id).await?;
    let requirement = ticket.requirement_id;
    cancel_ticket(&state, ticket).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecutorInput {
    provider: String,
    /// None: the person's default endpoint for that client.
    #[serde(default)]
    endpoint_id: Option<Uuid>,
}

/// The person picks who runs a ticket that has not started: the client and
/// its endpoint, before or after approving. A new client starts on its
/// endpoint's default model, since a model is one client's.
async fn set_executor(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
    Json(input): Json<ExecutorInput>,
) -> Result<Json<Value>, ApiError> {
    let _change = CHANGES.lock().await;
    let mut ticket = ticket_record(&state, id).await?;
    if !matches!(ticket.stage, TicketStage::Draft | TicketStage::Queued) {
        return Err(ApiError::conflict(format!(
            "Ticket {} has started; cancel it and add another to run it elsewhere",
            ticket.key
        )));
    }
    let provider = provider(&input.provider)?;
    check_endpoint(&state, input.endpoint_id, provider).await?;
    if provider != ticket.provider {
        ticket.model = None;
    }
    ticket.provider = provider;
    ticket.endpoint_id = input.endpoint_id;
    ticket.updated_at = chrono::Utc::now();
    let requirement = ticket.requirement_id;
    db(&state, move |store| store.update_ticket(&ticket)).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckInput {
    met: bool,
}

/// `{"met": false}` takes a tick back; no body, or `null`, sets it.
fn met_from(body: &[u8]) -> Result<bool, ApiError> {
    match serde_json::from_slice::<Option<CheckInput>>(body) {
        _ if body.iter().all(u8::is_ascii_whitespace) => Ok(true),
        Ok(input) => Ok(input.is_none_or(|input| input.met)),
        Err(error) => Err(ApiError::bad(error.to_string())),
    }
}

/// The person marks one of their own conditions met or not. Conditions
/// Tendly checks (a command, a file, a review) are not theirs to tick.
fn tick(conditions: &mut [Acceptance], index: usize, met: bool) -> Result<(), ApiError> {
    let condition = conditions
        .get_mut(index)
        .ok_or_else(|| ApiError::missing("Condition"))?;
    if condition.check != AcceptanceCheck::Person {
        return Err(ApiError::bad("Tendly checks that condition itself"));
    }
    condition.met = met;
    condition.met_at = met.then(Utc::now);
    Ok(())
}

async fn check_requirement(
    State(state): State<AppState>,
    Path((id, index)): Path<(RequirementId, usize)>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let _change = CHANGES.lock().await;
    let met = met_from(&body)?;
    let (mut requirement, _) = load(&state, id).await?;
    tick(&mut requirement.acceptance, index, met)?;
    save_requirement(&state, requirement).await?;
    settle(&state, id).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

async fn check_ticket(
    State(state): State<AppState>,
    Path((id, index)): Path<(TicketId, usize)>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let _change = CHANGES.lock().await;
    let met = met_from(&body)?;
    let mut ticket = ticket_record(&state, id).await?;
    tick(&mut ticket.acceptance, index, met)?;
    let requirement = ticket.requirement_id;
    let ticket = save_ticket(&state, ticket).await?;
    deliver_if_met(&state, ticket).await?;
    settle(&state, requirement).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

/// The person accepts what a ticket handed over: each of their conditions
/// on it is met, and it is delivered once every condition is.
async fn accept(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
) -> Result<Json<Value>, ApiError> {
    let _change = CHANGES.lock().await;
    let mut ticket = ticket_record(&state, id).await?;
    if ticket.stage != TicketStage::Review {
        return Err(ApiError::conflict(format!(
            "Ticket {} is not waiting for acceptance",
            ticket.key
        )));
    }
    let now = Utc::now();
    for condition in &mut ticket.acceptance {
        if condition.check == AcceptanceCheck::Person && !condition.met {
            condition.met = true;
            condition.met_at = Some(now);
        }
    }
    let requirement = ticket.requirement_id;
    let ticket = save_ticket(&state, ticket).await?;
    deliver_if_met(&state, ticket).await?;
    settle(&state, requirement).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

async fn deliver_if_met(state: &AppState, mut ticket: Ticket) -> Result<(), ApiError> {
    if ticket.stage == TicketStage::Review && ticket.acceptance.iter().all(|c| c.met) {
        ticket.stage = TicketStage::Delivered;
        save_ticket(state, ticket).await?;
    }
    Ok(())
}

async fn get_settings(State(state): State<AppState>) -> Json<Value> {
    Json(json!(crate::scheduler::settings(&state)))
}

async fn put_settings(
    State(state): State<AppState>,
    Json(settings): Json<crate::scheduler::Settings>,
) -> Result<Json<Value>, ApiError> {
    crate::scheduler::save_settings(&state, &settings)?;
    // Resuming, or a slot more, can start what waits now rather than at the next tick.
    crate::scheduler::wake();
    Ok(Json(json!(settings)))
}

/// Whether a ticket waits for the person, by the same rules as the screen's
/// "waiting for you" bar: a failed start, work to accept, or a worker that
/// asks, is stuck, waits for an approval or ended a turn without a report.
async fn needs_person(state: &AppState, ticket: &Ticket) -> Result<bool, ApiError> {
    match ticket.stage {
        TicketStage::Queued => return Ok(crate::scheduler::start_error(ticket.id).is_some()),
        TicketStage::Review => return Ok(true),
        TicketStage::Running => {}
        _ => return Ok(false),
    }
    let Some(session) = ticket.session_id else {
        return Ok(false);
    };
    if crate::agent_sessions::activity(state, session) == "waiting_for_approval" {
        return Ok(true);
    }
    let report = db(state, move |store| store.reports(session, 1))
        .await?
        .pop();
    if report.is_some_and(|report| {
        matches!(
            report.state,
            ReportState::Waiting | ReportState::Blocked | ReportState::Failed
        )
    }) {
        return Ok(true);
    }
    Ok(db(state, move |store| store.last_worker_turn(session))
        .await?
        .is_some_and(|turn| !turn.reported))
}

/// Every brain, with how much it has running and how much waits for the
/// person, for the sidebar's entry; and the sessions it owns, which the
/// workspace lists leave out.
async fn list_brains(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let ids = db(&state, |store| {
        store.sessions_with_role(tendly_domain::AgentRole::Brain)
    })
    .await?;
    let mut brains = Vec::new();
    for id in ids {
        let Some(session) = db(&state, move |store| store.get_session(id)).await? else {
            continue;
        };
        let requirements = db(&state, move |store| store.requirements_of(id)).await?;
        let (mut running, mut waiting) = (0, 0);
        let mut open = Vec::new();
        let mut workers = Vec::new();
        for requirement in requirements {
            let rid = requirement.id;
            let tickets = db(&state, move |store| store.tickets_of(rid)).await?;
            workers.extend(tickets.iter().filter_map(|ticket| ticket.session_id));
            let mut here = 0;
            match requirement.status {
                RequirementStatus::Draft => here += 1,
                RequirementStatus::Active => {
                    for ticket in &tickets {
                        if ticket.stage == TicketStage::Running {
                            running += 1;
                        }
                        if needs_person(&state, ticket).await? {
                            here += 1;
                        }
                    }
                }
                RequirementStatus::Done | RequirementStatus::Cancelled => continue,
            }
            waiting += here;
            open.push(json!({
                "id": requirement.id, "title": requirement.title, "status": requirement.status,
                "progress": progress(&requirement, &tickets), "waiting": here,
            }));
        }
        workers.sort();
        workers.dedup();
        brains.push(json!({
            "session": session, "running": running, "waiting": waiting,
            "requirements": open, "worker_session_ids": workers,
        }));
    }
    Ok(Json(json!({ "brains": brains })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrainInput {
    workspace_id: tendly_domain::WorkspaceId,
    #[serde(default = "default_brain")]
    provider: ProviderKind,
    endpoint_profile_id: Option<Uuid>,
    /** What the person calls it, when there are several. */
    #[serde(default)]
    title: Option<String>,
}
fn default_brain() -> ProviderKind {
    ProviderKind::ClaudeCode
}

/// A new brain: a structured session of a client that can coordinate,
/// kept, with the role given before it ever starts.
async fn create_brain(
    State(state): State<AppState>,
    Json(input): Json<BrainInput>,
) -> Result<(axum::http::StatusCode, Json<Value>), ApiError> {
    if !crate::adapters::adapter(input.provider).is_some_and(|client| client.can_coordinate()) {
        return Err(ApiError::bad(format!(
            "{} cannot be the brain. Use Claude Code or Codex.",
            input.provider.label()
        )));
    }
    let endpoint = match input.endpoint_profile_id {
        Some(id) => id,
        None => crate::agent_sessions::default_endpoint(&state, input.provider).await?,
    };
    let title = input
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("Super agent")
        .to_owned();
    let create: crate::CreateSession = serde_json::from_value(json!({
        "interaction_mode": "structured",
        "provider": input.provider,
        "title": title,
        "endpoint_profile_id": endpoint,
        "ephemeral": false,
    }))
    .map_err(|error| ApiError::bad(error.to_string()))?;
    let (_, Json(session)) =
        crate::create_session(State(state.clone()), Path(input.workspace_id), Json(create)).await?;
    let id = session.id;
    db(&state, move |store| {
        store.set_session_role(id, Some(tendly_domain::AgentRole::Brain))
    })
    .await?;
    Ok((axum::http::StatusCode::CREATED, Json(json!(session))))
}
