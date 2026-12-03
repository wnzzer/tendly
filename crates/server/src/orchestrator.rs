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
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path as FsPath, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tendly_domain::{
    Acceptance, AcceptanceCheck, AcceptanceStatus, Deliverable, Judge, ProviderKind, ReportState,
    Requirement, RequirementId, RequirementStatus, Session, SessionId, Ticket, TicketId,
    TicketStage,
};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

/// The most tickets one requirement holds: more is a plan to split.
const TICKETS_LIMIT: usize = 30;
const TITLE_LIMIT: usize = 200;
const PATH_LIMIT: usize = 500;
const COMMAND_LIMIT: usize = 2_000;
const GOAL_LIMIT: usize = 4_000;
const TASK_LIMIT: usize = 20_000;
const CONDITIONS_LIMIT: usize = 10;
/// Maximum bytes of stdout+stderr tail retained per acceptance check.
const CHECK_OUTPUT_TAIL: usize = 4_096;
/// The exit code a POSIX shell gives a command it could not find.
const COMMAND_NOT_FOUND: i32 = 127;
const COMMAND_NOT_FOUND_HINT: &str = "Exit code 127 means the shell could not find a command. \
That is usually the environment the check runs in (Tendly's shell and PATH), not the code: \
the verifier triages it, and Accept anyway stays open if the work is otherwise done.";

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
                "path": { "type": "string" },
                "workspace": { "type": "string", "description": "Requirement command/file checks: workspace name or id. May be omitted only when one workspace exists." }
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
            "depends_on": { "type": "array", "items": { "type": "string" }, "description": "Local ticket keys or ticket IDs from any requirement of this super agent that must be delivered first." },
            "workspace": { "type": "string", "description": "Workspace name or id from tendly_list workspaces. May be omitted when only one workspace exists." },
            "endpoint_id": { "type": "string", "description": "Required. Endpoint profile for its client: one tendly_list endpoints shows as usable, chosen by balance or quota. A ticket without one is refused." },
            "model": { "type": "string", "description": "A model from tendly_list endpoints; omit to use the endpoint configuration." },
            "effort": { "type": "string", "enum": crate::providers::EFFORT_LEVELS },
            "isolated": { "type": "boolean", "description": "A worktree and branch of its own. Default true for code." },
            "base": { "type": "string", "description": "Isolated ticket starting Git ref, such as origin/test, a local branch or a tag. Fetches before resolving. Omit to use the workspace's current branch." },
            "push_to": { "type": "array", "items": { "type": "string" }, "description": "Existing branch names on origin this isolated worker may update by fast-forward only. Default empty. Never use force, force-with-lease or delete." },
            "scope": { "type": "array", "items": { "type": "string" }, "description": "Paths it expects to change." },
            "acceptance": acceptance
        },
        "required": ["key", "title", "task", "provider", "endpoint_id"]
    });
    tool(
        "tendly_ticket",
        "Plan work as a requirement split into tickets, each run by one worker session. A plan is a draft until the person approves the start; then Tendly starts each ticket's worker when what it depends on is delivered and a slot is free. plan: a new requirement with its tickets. add: one more ticket. update: change a ticket not yet started. Choose model and effort from tendly_list endpoints. For simple or mechanical work, choose a faster, cheaper model and low effort; for design, troubleshooting or merges, choose a stronger model and high effort. restart: move a started ticket (running, or held up because its worker ran out of quota, failed or exited) to a new worker session on another provider or endpoint_id, in the same worktree and branch; the new worker is told to pick up where the last one stopped. cancel: a ticket, or a whole requirement; the worker of each is stopped (its turn interrupted, its pending approvals withdrawn) and its worktree, branch and uncommitted work are kept. list: your requirements, how far each is, and endpoints held after running out of quota. get: one requirement with its tickets. To cherry-pick to test: set base to origin/test and push_to to [test]. Tell the worker to run git cherry-pick <sha>, stop and report on conflicts, then git push origin HEAD:test on success.",
        json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["plan", "add", "update", "restart", "cancel", "list", "get"] },
                "title": { "type": "string", "description": "plan: the requirement's title." },
                "goal": { "type": "string", "description": "plan: what it is for and what done looks like." },
                "priority": { "type": "integer", "description": "plan: higher goes first. Default 0." },
                "acceptance": acceptance,
                "tickets": { "type": "array", "maxItems": TICKETS_LIMIT, "items": ticket, "description": "plan: the tickets." },
                "ticket": ticket,
                "requirement_id": { "type": "string", "description": "add, cancel, get." },
                "ticket_id": { "type": "string", "description": "update, restart, cancel." },
                "provider": { "type": "string", "enum": ProviderKind::AGENTS.map(|kind| kind.as_str()), "description": "restart: the client to go on with. Default: the ticket's." },
                "endpoint_id": { "type": "string", "description": "restart: the endpoint to go on with (tendly_list endpoints). Required when changing clients. With the same client, omission keeps the ticket's endpoint." },
                "model": { "type": "string", "description": "restart: a model from tendly_list endpoints; omit to use the endpoint configuration." },
                "effort": { "type": "string", "enum": crate::providers::EFFORT_LEVELS },
                "changes": { "type": "object", "description": "update: the ticket fields to change, as in a plan's tickets, except key. Specify workspace when there are multiple workspaces. Set model or effort to an empty string to use the endpoint setting, base to an empty string to clear it, and push_to to [] to revoke pushes." }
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
    Restart {
        ticket_id: TicketId,
        provider: Option<String>,
        endpoint_id: Option<Uuid>,
        model: Option<String>,
        effort: Option<String>,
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
    workspace: Option<String>,
    key: String,
    title: String,
    task: String,
    provider: String,
    deliverable: Option<Deliverable>,
    #[serde(default)]
    depends_on: Vec<String>,
    endpoint_id: Option<Uuid>,
    model: Option<String>,
    effort: Option<String>,
    isolated: Option<bool>,
    base: Option<String>,
    push_to: Option<Vec<String>>,
    #[serde(default)]
    scope: Vec<String>,
    acceptance: Option<Vec<Acceptance>>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Changes {
    workspace: Option<String>,
    title: Option<String>,
    task: Option<String>,
    provider: Option<String>,
    deliverable: Option<Deliverable>,
    depends_on: Option<Vec<String>>,
    endpoint_id: Option<Uuid>,
    model: Option<String>,
    effort: Option<String>,
    isolated: Option<bool>,
    base: Option<String>,
    push_to: Option<Vec<String>>,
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
                AcceptanceCheck::Command { run } => bounded("run", run, COMMAND_LIMIT)?,
                AcceptanceCheck::File { path } => bounded("path", path, PATH_LIMIT)?,
                AcceptanceCheck::Person | AcceptanceCheck::Review => {}
            }
            condition.met = false;
            condition.met_at = None;
            condition.status = AcceptanceStatus::Pending;
            condition.checked_at = None;
            condition.output = None;
            condition.manual = false;
            Ok(condition)
        })
        .collect()
}

fn provider(name: &str) -> Result<ProviderKind, ApiError> {
    ProviderKind::parse_agent(name)
        .ok_or_else(|| ApiError::bad(format!("provider must be {}", ProviderKind::agent_names())))
}

/// A ticket's endpoint: named, for its client, and usable now. There is no
/// default endpoint to fall back on (endpoint_usability.rs).
async fn check_endpoint(
    state: &AppState,
    endpoint: Option<Uuid>,
    provider: ProviderKind,
    key: &str,
) -> Result<tendly_domain::EndpointProfile, ApiError> {
    if endpoint.is_none() {
        return Err(ApiError::bad(format!(
            "Ticket {key} names no endpoint_id. Every ticket needs one: pick a usable {} endpoint from tendly_list endpoints.",
            provider.label()
        )));
    }
    crate::endpoint_usability::require(state, endpoint, provider).await
}

/// Resolve a registered workspace, accepting ids and unambiguous names.
pub(crate) async fn resolve_workspace(
    state: &AppState,
    selection: Option<&str>,
) -> Result<tendly_domain::WorkspaceId, ApiError> {
    let workspaces = db(state, |store| store.list_workspaces()).await?;
    if let Some(selection) = selection {
        if let Ok(id) = selection.parse::<Uuid>()
            && workspaces.iter().any(|w| w.id == id)
        {
            return Ok(id);
        }
        let mut named = workspaces.iter().filter(|w| w.name == selection);
        if let Some(workspace) = named.next()
            && named.next().is_none()
        {
            return Ok(workspace.id);
        }
    } else if let [workspace] = workspaces.as_slice() {
        return Ok(workspace.id);
    }
    let choices = workspaces
        .iter()
        .map(|w| format!("{} ({})", w.name, w.id))
        .collect::<Vec<_>>()
        .join(", ");
    Err(ApiError::bad(if choices.is_empty() {
        "Register a workspace before planning repository work.".to_owned()
    } else {
        format!("Specify an unambiguous workspace name or id. Available workspaces: {choices}")
    }))
}

/// Tickets outside the current requirement are addressed by id.
async fn other_tickets(
    state: &AppState,
    brain: SessionId,
    current: RequirementId,
) -> Result<Vec<Ticket>, ApiError> {
    db(state, move |store| {
        let mut tickets = Vec::new();
        for requirement in store.requirements_of(brain)? {
            if requirement.id != current {
                tickets.extend(store.tickets_of(requirement.id)?);
            }
        }
        Ok(tickets)
    })
    .await
}

fn ticket_base(input: Option<String>) -> Result<Option<String>, ApiError> {
    let base = input
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if base.as_ref().is_some_and(|value| {
        value.len() > 256 || value.starts_with('-') || value.chars().any(char::is_whitespace)
    }) {
        return Err(ApiError::bad("Invalid ticket base"));
    }
    Ok(base)
}

async fn validate_branches(
    state: &AppState,
    workspace: tendly_domain::WorkspaceId,
    isolated: bool,
    base: Option<&str>,
    push_to: &[String],
) -> Result<(), ApiError> {
    if !isolated && (base.is_some() || !push_to.is_empty()) {
        return Err(ApiError::bad("base and push_to require an isolated ticket"));
    }
    if push_to.len() > 32 {
        return Err(ApiError::bad("push_to may contain up to 32 branches"));
    }
    if !push_to.is_empty() {
        let repo = crate::root(state, workspace).await?;
        for branch in push_to {
            if branch.starts_with('-')
                || branch.starts_with("refs/")
                || branch.len() > 255
                || branch.chars().any(char::is_control)
            {
                return Err(ApiError::bad("push_to must contain short branch names"));
            }
            if crate::workspace_io::git_text(
                &repo,
                &["check-ref-format", &format!("refs/heads/{branch}")],
            )
            .await?
            .is_none()
            {
                return Err(ApiError::bad(format!("Invalid push_to branch: {branch}")));
            }
        }
    }
    Ok(())
}

/// A new ticket from what the plan says, its dependencies already resolved.
async fn new_ticket(
    state: &AppState,
    requirement: &Requirement,
    input: TicketInput,
    depends_on: Vec<TicketId>,
    created_by: &str,
) -> Result<Ticket, ApiError> {
    bounded("key", &input.key, 40)?;
    bounded("title", &input.title, TITLE_LIMIT)?;
    bounded("task", &input.task, TASK_LIMIT)?;
    let workspace = resolve_workspace(state, input.workspace.as_deref()).await?;
    let provider = provider(&input.provider)?;
    let profile = check_endpoint(state, input.endpoint_id, provider, input.key.trim()).await?;
    let model = crate::app::optional(input.model);
    let effort = crate::app::optional(input.effort);
    crate::ticket_models::validate(state, &profile, model.as_deref(), effort.as_deref()).await?;
    let deliverable = input.deliverable.unwrap_or(Deliverable::Code);
    let isolated = input.isolated.unwrap_or(deliverable == Deliverable::Code);
    let base = ticket_base(input.base)?;
    let push_to = input.push_to.unwrap_or_default();
    validate_branches(state, workspace, isolated, base.as_deref(), &push_to).await?;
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
        model,
        effort,
        workspace_id: workspace,
        isolated,
        base,
        push_to,
        scope: input.scope,
        depends_on,
        acceptance: conditions(input.acceptance, Acceptance::defaults(deliverable))?,
        session_id: None,
        created_by: created_by.to_owned(),
        stall: None,
        restarts: Vec::new(),
        created_at: now,
        updated_at: now,
    })
}

/// Ticket ids for the keys a ticket depends on.
fn resolve(
    keys: &[String],
    known: &HashMap<String, TicketId>,
    own: &str,
    own_id: TicketId,
    others: &[Ticket],
) -> Result<Vec<TicketId>, ApiError> {
    let mut ids = Vec::new();
    for key in keys {
        let id = known.get(key).copied().or_else(|| {
            let id = key.parse::<TicketId>().ok()?;
            (known.values().any(|known| *known == id) || others.iter().any(|t| t.id == id))
                .then_some(id)
        }).ok_or_else(|| {
            ApiError::bad(format!(
                "Ticket {own} depends on {key}. Use a local ticket key or an id belonging to this super agent."
            ))
        })?;
        if id == own_id {
            return Err(ApiError::bad(format!("Ticket {own} depends on itself")));
        }
        if !ids.contains(&id) {
            ids.push(id);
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

fn normalize_conditions(conditions: &mut [Acceptance], target: CheckTarget) {
    let running = is_check_running(target);
    for condition in conditions {
        // A review stays running while its verifier works on it; a command
        // or file whose runner is gone (a restart) did not finish.
        if condition.status == AcceptanceStatus::Running
            && !running
            && condition.check != AcceptanceCheck::Review
        {
            condition.status = if condition.met {
                AcceptanceStatus::Passed
            } else {
                AcceptanceStatus::Pending
            };
        } else {
            condition.status = condition.effective_status();
        }
    }
}

fn ticket_view(ticket: &Ticket, keys: &HashMap<TicketId, String>) -> Value {
    let mut ticket = ticket.clone();
    normalize_conditions(&mut ticket.acceptance, CheckTarget::Ticket(ticket.id));
    let mut view = serde_json::to_value(&ticket).unwrap_or_default();
    view["start_error"] = json!(crate::scheduler::start_error(ticket.id));
    // Why a queued ticket is held before launch.
    view["blocked"] = json!(
        (ticket.stage == TicketStage::Queued)
            .then(|| crate::scheduler::blocked(ticket.id))
            .flatten()
    );
    view["base_error"] = json!(
        (ticket.stage == TicketStage::Queued)
            .then(|| crate::scheduler::base_error(ticket.id))
            .flatten()
    );
    view["depends_on_keys"] = json!(
        ticket
            .depends_on
            .iter()
            .map(|id| keys.get(id).cloned().unwrap_or_else(|| id.to_string()))
            .collect::<Vec<_>>()
    );
    view
}

/// A requirement with its tickets and how far it is.
fn requirement_view(requirement: &Requirement, tickets: &[Ticket]) -> Value {
    let mut requirement = requirement.clone();
    normalize_conditions(
        &mut requirement.acceptance,
        CheckTarget::Requirement(requirement.id),
    );
    let keys: HashMap<TicketId, String> = tickets.iter().map(|t| (t.id, t.key.clone())).collect();
    json!({
        "requirement": requirement,
        "tickets": tickets.iter().map(|t| ticket_view(t, &keys)).collect::<Vec<_>>(),
        "progress": progress(&requirement, tickets),
    })
}

/// What the person's screen needs besides: each worker's latest report, the
/// latest one that handed its work over, whether its last turn ended without one, what it is doing now, and the
/// worktree it works in.
async fn person_view(
    state: &AppState,
    requirement: &Requirement,
    tickets: &[Ticket],
) -> Result<Value, ApiError> {
    let mut view = requirement_view(requirement, tickets);
    for (index, ticket) in tickets.iter().enumerate() {
        if ticket.stage == TicketStage::Queued
            && let Some(hold) = crate::scheduler::endpoint_held(ticket)
        {
            view["tickets"][index]["held_endpoint"] = json!(hold);
        }
        let Some(session) = ticket.session_id else {
            continue;
        };
        let report = db(state, move |store| store.reports(session, 1))
            .await?
            .pop();
        let delivery = db(state, move |store| {
            store.last_report_in_state(session, tendly_domain::ReportState::Ready)
        })
        .await?;
        let turn = db(state, move |store| store.last_worker_turn(session)).await?;
        let worker = db(state, move |store| store.get_session(session)).await?;
        let entry = &mut view["tickets"][index];
        entry["last_report"] = json!(report);
        entry["delivery_report"] = json!(delivery);
        entry["unreported"] = json!(turn.is_some_and(|turn| !turn.reported));
        entry["approvals"] = json!(ticket_permissions(state, ticket).await);
        if let Some(worker) = &worker {
            entry["permission_mode"] = json!(
                if crate::preferences::trusted_worktree(state, worker).await? {
                    "full_trust"
                } else {
                    worker
                        .endpoint_snapshot
                        .as_ref()
                        .map_or("native", |profile| profile.permission_mode.as_str())
                }
            );
        }
        if let Some(profile) = worker.as_ref().and_then(|s| s.endpoint_snapshot.as_ref()) {
            entry["effective_model"] = json!(crate::providers::resolve_model(profile));
            entry["effective_effort"] = json!(profile.effort);
            entry["effort_ignored"] =
                json!(ticket.effort.is_some() && ticket.effort != profile.effort);
