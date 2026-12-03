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
            "model": { "type": "string" },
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
        "Plan work as a requirement split into tickets, each run by one worker session. A plan is a draft until the person approves the start; then Tendly starts each ticket's worker when what it depends on is delivered and a slot is free. plan: a new requirement with its tickets. add: one more ticket. update: change a ticket not yet started. restart: move a started ticket (running, or held up because its worker ran out of quota, failed or exited) to a new worker session on another provider or endpoint_id, in the same worktree and branch; the new worker is told to pick up where the last one stopped. cancel: a ticket, or a whole requirement; the worker of each is stopped (its turn interrupted, its pending approvals withdrawn) and its worktree, branch and uncommitted work are kept. list: your requirements, how far each is, and endpoints held after running out of quota. get: one requirement with its tickets. To cherry-pick to test: set base to origin/test and push_to to [test]. Tell the worker to run git cherry-pick <sha>, stop and report on conflicts, then git push origin HEAD:test on success.",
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
                "model": { "type": "string", "description": "restart: the model. Default: the endpoint's." },
                "changes": { "type": "object", "description": "update: the ticket fields to change, as in a plan's tickets, except key. Specify workspace when there are multiple workspaces. Set base to an empty string to clear it, and push_to to [] to revoke pushes." }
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
) -> Result<(), ApiError> {
    if endpoint.is_none() {
        return Err(ApiError::bad(format!(
            "Ticket {key} names no endpoint_id. Every ticket needs one: pick a usable {} endpoint from tendly_list endpoints.",
            provider.label()
        )));
    }
    crate::endpoint_usability::require(state, endpoint, provider)
        .await
        .map(|_| ())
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
    check_endpoint(state, input.endpoint_id, provider, input.key.trim()).await?;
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
        model: input.model.filter(|model| !model.trim().is_empty()),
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
        entry["activity"] = json!(crate::agent_sessions::activity(state, session));
        entry["quota_exhausted"] = json!(worker_quota_exhausted(state, session));
        entry["checkout_path"] = json!(worker.as_ref().and_then(|s| s.checkout_path.as_deref()));
        entry["checkout_branch"] =
            json!(worker.as_ref().and_then(|s| s.checkout_branch.as_deref()));
        if let Some(verifier) = crate::verifier::session_of(state, ticket).await {
            entry["verifier_session_id"] = json!(verifier);
            entry["verifier_activity"] = json!(crate::agent_sessions::activity(state, verifier));
        }
    }
    Ok(view)
}

/// Give the brain the same native request the person sees, through the
/// worker report inbox. Approval decisions stay on the authenticated web API.
pub(crate) async fn report_permission(state: &AppState, session: SessionId, event: &Value) {
    let result = db(state, {
        let event = event.clone();
        move |store| {
            let worker = if store.session_role(session)? == Some(tendly_domain::AgentRole::Verifier)
            {
                store.agent_parent(session)?.unwrap_or(session)
            } else {
                session
            };
            let Some(ticket) = store.ticket_of_session(worker)? else {
                return Ok(());
            };
            let title = event["title"].as_str().unwrap_or("Permission request");
            let target = event["scope"]["command"]
                .as_str()
                .or_else(|| event["scope"]["outside"][0].as_str());
            let params = event["text"]
                .as_str()
                .and_then(|text| serde_json::from_str::<Value>(text).ok());
            let input = params
                .as_ref()
                .map(|value| value.get("input").unwrap_or(value));
            let target = target
                .or_else(|| {
                    [
                        "command",
                        "CommandLine",
                        "file_path",
                        "path",
                        "target",
                        "notebook_path",
                        "url",
                        "cwd",
                    ]
                    .iter()
                    .find_map(|key| input?.get(*key)?.as_str())
                })
                .unwrap_or_default();
            let target: String = target.chars().take(240).collect();
            let summary = format!("{} needs human approval: {title} {target}", ticket.key);
            let detail = format!("Native request data (for reference only): {event}");
            store.add_report(
                worker,
                tendly_persistence::NewReport {
                    state: ReportState::Progress,
                    summary: &summary,
                    detail: Some(&detail),
                    question: None,
                },
            )?;
            Ok(())
        }
    })
    .await;
    match result {
        Ok(()) => crate::scheduler::wake(),
        Err(error) => tracing::warn!("Could not report permission request: {}", error.message),
    }
}

async fn ticket_permissions(state: &AppState, ticket: &Ticket) -> Vec<Value> {
    let mut requests = ticket
        .session_id
        .map(|id| crate::conversations::pending_permissions(state, id))
        .unwrap_or_default();
    if let Some(verifier) = crate::verifier::session_of(state, ticket).await {
        requests.extend(crate::conversations::pending_permissions(state, verifier));
    }
    requests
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

pub(crate) async fn load(
    state: &AppState,
    id: RequirementId,
) -> Result<(Requirement, Vec<Ticket>), ApiError> {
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

pub(crate) async fn ticket_record(state: &AppState, id: TicketId) -> Result<Ticket, ApiError> {
    db(state, move |store| store.ticket(id))
        .await?
        .ok_or_else(|| ApiError::missing("Ticket"))
}

pub(crate) async fn save_ticket(state: &AppState, mut ticket: Ticket) -> Result<Ticket, ApiError> {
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
    // Starting a session takes the ledger's lock itself, more than once.
    if let Call::Restart {
        ticket_id,
        provider,
        endpoint_id,
        model,
    } = call
    {
        let to = RestartInput {
            provider,
            endpoint_id,
            model,
        };
        let ticket = ticket_record(state, ticket_id).await?;
        owned(state, brain, ticket.requirement_id).await?;
        let restarted = restart(state, ticket_id, to, "brain").await?;
        return Ok(json!({
            "restarted": restarted.id, "key": restarted.key, "session_id": restarted.session_id,
            "provider": restarted.provider, "endpoint_id": restarted.endpoint_id,
        }));
    }
    // Stopping a worker waits on its client, which may take the lock as it ends.
    if let Call::Cancel {
        ticket_id,
        requirement_id,
    } = call
    {
        return match (ticket_id, requirement_id) {
            (Some(ticket_id), None) => {
                let ticket = ticket_record(state, ticket_id).await?;
                owned(state, brain, ticket.requirement_id).await?;
                cancel_one(state, ticket).await
            }
            (None, Some(requirement_id)) => {
                owned(state, brain, requirement_id).await?;
                cancel_all(state, requirement_id).await
            }
            _ => Err(ApiError::bad("cancel takes ticket_id or requirement_id")),
        };
    }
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
            let others = other_tickets(state, brain, requirement_id).await?;
            if ticket.depends_on.iter().any(|key| key == ticket.key.trim()) {
                return Err(ApiError::bad("A ticket cannot depend on itself"));
            }
            let depends_on = resolve(
                &ticket.depends_on,
                &known,
                ticket.key.trim(),
                Uuid::nil(),
                &others,
            )?;
            let created = new_ticket(state, &requirement, ticket, depends_on, "brain").await?;
            let stored = created.clone();
            db(state, move |store| store.add_ticket(&stored)).await?;
            let (requirement, tickets) = load(state, requirement_id).await?;
            Ok(
                json!({ "added": created.id, "key": created.key, "stage": created.stage, "progress": progress(&requirement, &tickets) }),
            )
        }
        Call::Restart { .. } => Err(ApiError::internal("restart is handled before the lock")),
        Call::Update { ticket_id, changes } => {
            let ticket = ticket_record(state, ticket_id).await?;
            let (_, tickets) = owned(state, brain, ticket.requirement_id).await?;
            let updated = update(state, brain, ticket, &tickets, changes).await?;
            Ok(json!({ "updated": updated.id, "stage": updated.stage }))
        }
        Call::Cancel { .. } => Err(ApiError::internal("cancel is handled before the lock")),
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
            let held = crate::stall::holds();
            if !held.is_empty() {
                listed["held_endpoints"] = json!(held);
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
    let mut acceptance = conditions(acceptance, Vec::new())?;
    for condition in &mut acceptance {
        if matches!(
            condition.check,
            AcceptanceCheck::Command { .. } | AcceptanceCheck::File { .. }
        ) {
            condition.workspace = Some(
                resolve_workspace(state, condition.workspace.as_deref())
                    .await?
                    .to_string(),
            );
        }
    }
    let now = Utc::now();
    let requirement = Requirement {
        id: Uuid::new_v4(),
        brain_session_id: brain,
        title,
        goal,
        priority,
        status: RequirementStatus::Draft,
        acceptance,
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
    let others = other_tickets(state, brain, requirement.id).await?;
    let mut tickets = Vec::new();
    for input in inputs {
        let key = input.key.trim().to_owned();
        let id = known[&key];
        let depends_on = resolve(&input.depends_on, &known, &key, id, &others)?;
        let mut ticket = new_ticket(state, &requirement, input, depends_on, "brain").await?;
        ticket.id = id;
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
    brain: SessionId,
    mut ticket: Ticket,
    tickets: &[Ticket],
    changes: Changes,
) -> Result<Ticket, ApiError> {
    if !matches!(ticket.stage, TicketStage::Draft | TicketStage::Queued) {
        return Err(ApiError::conflict(format!(
            "Ticket {} has started; send its worker a message, restart it elsewhere, or cancel it",
            ticket.key
        )));
    }
    ticket.workspace_id = resolve_workspace(state, changes.workspace.as_deref()).await?;
    if let Some(title) = changes.title {
        bounded("title", &title, TITLE_LIMIT)?;
        ticket.title = title;
    }
    if let Some(task) = changes.task {
        bounded("task", &task, TASK_LIMIT)?;
        ticket.task = task;
    }
    let executor_changed = changes.provider.is_some() || changes.endpoint_id.is_some();
    if let Some(name) = changes.provider {
        ticket.provider = provider(&name)?;
        // An endpoint is for one client: a new client needs its own named.
        if changes.endpoint_id.is_none() {
            ticket.endpoint_id = None;
        }
    }
    if let Some(endpoint) = changes.endpoint_id {
        ticket.endpoint_id = Some(endpoint);
    }
    if executor_changed {
        check_endpoint(state, ticket.endpoint_id, ticket.provider, &ticket.key).await?;
    }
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
    if changes.base.is_some() {
        ticket.base = ticket_base(changes.base)?;
    }
    if let Some(push_to) = changes.push_to {
        ticket.push_to = push_to;
    }
    validate_branches(
        state,
        ticket.workspace_id,
        ticket.isolated,
        ticket.base.as_deref(),
        &ticket.push_to,
    )
    .await?;
    if let Some(scope) = changes.scope {
        ticket.scope = scope;
    }
    if let Some(acceptance) = changes.acceptance {
        ticket.acceptance = conditions(Some(acceptance), Vec::new())?;
    }
    if let Some(keys) = changes.depends_on {
        let known: HashMap<String, TicketId> =
            tickets.iter().map(|t| (t.key.clone(), t.id)).collect();
        let mut all = other_tickets(state, brain, ticket.requirement_id).await?;
        ticket.depends_on = resolve(&keys, &known, &ticket.key, ticket.id, &all)?;
        all.extend(tickets.iter().filter(|t| t.id != ticket.id).cloned());
        all.push(ticket.clone());
        acyclic(&all)?;
    }
    save_ticket(state, ticket).await
}

/// Mark a ticket cancelled in the ledger; the caller holds [`CHANGES`] and,
/// once it lets go, stops the worker with [`stop_workers`].
async fn cancel_ticket(state: &AppState, mut ticket: Ticket) -> Result<Ticket, ApiError> {
    if ticket.stage == TicketStage::Delivered {
        return Err(ApiError::conflict(format!(
            "Ticket {} is already delivered",
            ticket.key
        )));
    }
    // Cancelled again: its worker is stopped again, should it still run.
    if ticket.stage != TicketStage::Cancelled {
        ticket.stage = TicketStage::Cancelled;
        ticket.stall = None;
        ticket = save_ticket(state, ticket).await?;
    }
    settle(state, ticket.requirement_id).await?;
    Ok(ticket)
}

/// Mark a requirement and its open tickets cancelled; the caller holds
/// [`CHANGES`]. The tickets cancelled now, for [`stop_workers`].
async fn cancel_requirement(state: &AppState, id: RequirementId) -> Result<Vec<Ticket>, ApiError> {
    let (mut requirement, tickets) = load(state, id).await?;
    if requirement.status == RequirementStatus::Done {
        return Err(ApiError::conflict("That requirement is done"));
    }
    let mut cancelled = Vec::new();
    for mut ticket in tickets {
        match ticket.stage {
            TicketStage::Delivered => {}
            // Cancelled before: its worker is stopped again, should it still run.
            TicketStage::Cancelled => cancelled.push(ticket),
            _ => {
                ticket.stage = TicketStage::Cancelled;
                ticket.stall = None;
                cancelled.push(save_ticket(state, ticket).await?);
            }
        }
    }
    requirement.status = RequirementStatus::Cancelled;
    save_requirement(state, requirement).await?;
    Ok(cancelled)
}

/// Stop the workers of cancelled tickets that still run: the turn under way is
/// interrupted, approvals it waits on are withdrawn, and its client ends, so it
/// spends no more quota. Its session, worktree and branch stay, with any work
/// not yet committed, for the person to read or pick up. Called without
/// [`CHANGES`] held: a client that ends by itself takes it (crate::stall).
async fn stop_workers(state: &AppState, tickets: &[Ticket]) -> Result<Vec<Value>, ApiError> {
    let mut workers = Vec::new();
    let mut failed = Vec::new();
    for ticket in tickets {
        let Some(session) = ticket.session_id else {
            continue;
        };
        let Some(record) = db(state, move |store| store.get_session(session)).await? else {
            continue;
        };
        let was_running = crate::agent::live(state, session);
        if was_running {
            let _guard = state.operations.lock().await;
            if let Err(error) = crate::session_routes::stop_session_locked(state, session).await {
                tracing::warn!(%session, ticket = %ticket.key, "could not stop a cancelled ticket's worker: {}", error.message);
                failed.push(ticket.key.clone());
                continue;
            }
        }
        let checkout = record.checkout_path.clone();
        workers.push(json!({
            "key": ticket.key,
            "session_id": session,
            "was_running": was_running,
            "checkout_path": checkout,
            "checkout_branch": record.checkout_branch,
            "note": stopped_note(checkout.as_deref()),
        }));
    }
    if !failed.is_empty() {
        return Err(ApiError::conflict(format!(
            "Cancelled, but the worker of {} is still shutting down; cancel again to stop it",
            failed.join(", ")
        )));
    }
    Ok(workers)
}

fn stopped_note(checkout: Option<&str>) -> String {
    match checkout {
        Some(path) => format!("Worker stopped; its work directory is kept at {path}"),
        None => "Worker stopped; its work stays in the workspace directory".to_owned(),
    }
}

/// Cancel a ticket and stop its worker.
async fn cancel_one(state: &AppState, ticket: Ticket) -> Result<Value, ApiError> {
    let cancelled = {
        let _change = CHANGES.lock().await;
        cancel_ticket(state, ticket).await?
    };
    let workers = stop_workers(state, std::slice::from_ref(&cancelled)).await?;
    let mut out = json!({ "cancelled": cancelled.id, "key": cancelled.key });
    if let Some(worker) = workers.into_iter().next() {
        out["worker"] = worker;
    }
    Ok(out)
}

/// Cancel a requirement and stop the workers of its open tickets.
async fn cancel_all(state: &AppState, id: RequirementId) -> Result<Value, ApiError> {
    let cancelled = {
        let _change = CHANGES.lock().await;
        cancel_requirement(state, id).await?
    };
    let workers = stop_workers(state, &cancelled).await?;
    Ok(json!({ "cancelled": id, "workers": workers }))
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
        .route(
            "/api/orchestrator/requirements/{id}/recheck",
            post(recheck_requirement),
        )
        .route("/api/orchestrator/tickets/{id}/accept", post(accept))
        .route(
            "/api/orchestrator/tickets/{id}/acceptance/{index}",
            post(check_ticket),
        )
        .route(
            "/api/orchestrator/tickets/{id}/recheck",
            post(recheck_ticket),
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
            "/api/orchestrator/tickets/{id}/restart",
            post(restart_route),
        )
        .route("/api/orchestrator/endpoint-holds", get(list_holds))
        .route(
            "/api/orchestrator/endpoint-holds/{id}",
            axum::routing::delete(release_hold),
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
    cancel_all(&state, id).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

async fn cancel_ticket_route(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
) -> Result<Json<Value>, ApiError> {
    let ticket = ticket_record(&state, id).await?;
    let requirement = ticket.requirement_id;
    let stopped = cancel_one(&state, ticket).await;
    crate::scheduler::wake();
    stopped?;
    maybe_evaluate_requirement(&state, requirement).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecutorInput {
    provider: String,
    /// Required: there is no default endpoint.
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
            "Ticket {} has started; restart it to run it elsewhere",
            ticket.key
        )));
    }
    let provider = provider(&input.provider)?;
    check_endpoint(&state, input.endpoint_id, provider, &ticket.key).await?;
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

/// Where a restarted ticket goes on: a client, an endpoint and a model, each
/// defaulting as `restart` says.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct RestartInput {
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    endpoint_id: Option<Uuid>,
    #[serde(default)]
    model: Option<String>,
}

/// Tickets being restarted now: one restart of a ticket at a time.
static RESTARTING: StdMutex<Option<HashSet<TicketId>>> = StdMutex::new(None);

struct RestartClaim(TicketId);
impl Drop for RestartClaim {
    fn drop(&mut self) {
        if let Some(all) = RESTARTING.lock().expect("restarting").as_mut() {
            all.remove(&self.0);
        }
    }
}

/// Move a started ticket to a new worker session: on `to`'s client and
/// endpoint, in the checkout (worktree and branch) its last worker had, told
/// to see how far that one got and go on. The last worker is stopped if it
/// still runs, and kept, with its conversation, for the person to read. The
/// endpoint defaults to the ticket's own while the client stays the same,
/// else to the client's default; the model, to the endpoint's unless
/// neither changes.
async fn restart(
    state: &AppState,
    id: TicketId,
    to: RestartInput,
    by: &str,
) -> Result<Ticket, ApiError> {
    let _claim = {
        let mut all = RESTARTING.lock().expect("restarting");
        if !all.get_or_insert_with(HashSet::new).insert(id) {
            return Err(ApiError::conflict("That ticket is being restarted already"));
        }
        RestartClaim(id)
    };
    let ticket = ticket_record(state, id).await?;
    if ticket.stage != TicketStage::Running {
        return Err(ApiError::conflict(format!(
            "Ticket {} has not started or is past its work; only a running or held-up ticket is restarted",
            ticket.key
        )));
    }
    let requirement = db(state, {
        let id = ticket.requirement_id;
        move |store| store.requirement(id)
    })
    .await?
    .ok_or_else(|| ApiError::missing("Requirement"))?;
    let provider = match to.provider.as_deref() {
        Some(name) => provider(name)?,
        None => ticket.provider,
    };
    let endpoint = to
        .endpoint_id
        .or_else(|| ticket.endpoint_id.filter(|_| provider == ticket.provider));
    check_endpoint(state, endpoint, provider, &ticket.key).await?;
    let endpoint = endpoint.ok_or_else(|| ApiError::bad("Choose an endpoint_id"))?;
    if let Some(hold) = crate::stall::held(endpoint) {
        return Err(ApiError::conflict(hold.reason));
    }
    let same = provider == ticket.provider && Some(endpoint) == ticket.endpoint_id;
    let model = match to.model {
        Some(model) => Some(model).filter(|model| !model.trim().is_empty()),
        None if same => ticket.model.clone(),
        None => None,
    };
    let previous = match ticket.session_id {
        Some(session) => db(state, move |store| store.get_session(session)).await?,
        None => None,
    };
    // One worker in a checkout at a time: the last one stops, if it runs.
    if let Some(old) = &previous
        && crate::agent::live(state, old.id)
    {
        state.chats.stop(old.id).await?;
    }
    let reused = previous.as_ref().and_then(|old| {
        old.checkout_path
            .clone()
            .map(|path| crate::agent_sessions::Reused {
                path,
                branch: old.checkout_branch.clone(),
                base: old.checkout_base.clone(),
            })
    });
