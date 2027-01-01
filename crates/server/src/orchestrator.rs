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
    Acceptance, AcceptanceCheck, AcceptanceStatus, AgentReport, AgentRole, Deliverable,
    ForcePolicy, ForcedAcceptance, Judge, ProviderKind, Ref, RefKind, ReportState, Requirement,
    RequirementId, RequirementStatus, Risk, RiskSource, RiskTier, Session, SessionId, Settler,
    Ticket, TicketId, TicketStage,
};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

mod listing;
mod settling;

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
            "deliverable": { "type": "string", "enum": ["code", "file", "conclusion", "external", "release"], "description": "What it hands over. Use release for a release or production operation. Default code." },
            "depends_on": { "type": "array", "items": { "type": "string" }, "description": "Local ticket keys or ticket IDs from any requirement of this super agent that must be delivered first." },
            "workspace": { "type": "string", "description": "Workspace name or id from tendly_list workspaces. May be omitted when only one workspace exists." },
            "endpoint_id": { "type": "string", "description": "Required. Endpoint profile for its client: one tendly_list endpoints shows as usable, chosen by balance or quota. If busy, below reserve, or temporarily unavailable, dispatch tries compatible backups. The default reserve is 20%. A ticket without an endpoint is refused." },
            "machine": { "type": "string", "description": "Run the worker on this paired machine, by name or id from tendly_machines. Omit to run it here. endpoint_id is then one of that machine's (tendly_list endpoints with machine). Only R0/R1; not with push_to, integration, an external or release deliverable, fallback_endpoints or providers. Checks and review still run here; files left on that machine's disk cannot be read here." },
            "fallback_endpoints": { "type": "array", "maxItems": 32, "uniqueItems": true, "items": { "type": "string", "format": "uuid" }, "description": "Ordered backup endpoint IDs. Omit to infer; [] pins the ticket to its primary endpoint." },
            "providers": { "type": "array", "uniqueItems": true, "items": { "type": "string", "enum": ProviderKind::AGENTS.map(|kind| kind.as_str()) }, "description": "Allowed clients including the primary; also filters explicit fallback endpoints." },
            "model": { "type": "string", "description": "A model from tendly_list endpoints; omit to use the endpoint configuration." },
            "effort": { "type": "string", "enum": crate::providers::EFFORT_LEVELS },
            "codex_fast": { "type": "boolean", "description": "Request Codex Fast for this ticket only when the person asks. Uses more allowance. False selects Standard. Not with machine." },
            "isolated": { "type": "boolean", "description": "A worktree and branch of its own. Default true for code." },
            "base": { "type": "string", "description": "Isolated ticket starting Git ref, such as origin/test, a local branch or a tag. Fetches before resolving. Omit to use the workspace's current branch." },
            "push_to": { "type": "array", "items": { "type": "string" }, "description": "What this isolated worker may push to origin. A short branch name (an existing branch, fast-forward only), or refs/tags/<name> to create that one new tag (it must not exist on origin yet; a tag is never moved or deleted; no wildcards). A tag push is publishing, so it makes the ticket R3. Default empty. Never use force, force-with-lease or delete." },
            "scope": { "type": "array", "items": { "type": "string" }, "description": "Paths it expects to change." },
            "review": { "type": "boolean", "description": "Code tickets get a cross-review condition by default unless disabled in Preferences. Set false to omit cross-review on this ticket (not allowed from R2 up or on integration tickets)." },
            "integration": { "type": "boolean", "description": "Mark a code ticket as an integration ticket: R0/R1 code tickets in its depends_on (with review omitted) skip separate cross-review and are reviewed together in this ticket's baseline-to-HEAD diff. R2/R3 tickets still keep their own cross-review." },
            "risk": { "type": "string", "enum": ["R0", "R1", "R2", "R3"], "description": "Risk tier. R0 read-only conclusion; R1 ordinary code; R2 sensitive code (public interfaces or protocols, database migrations, permissions/approvals/security, persisted formats, several repositories); R3 release or production. Default: R0 for a conclusion with no push_to, else R1. Tendly only raises it: push_to main/master/release* or a release deliverable makes R3, an external deliverable at least R2, and a ready worker whose change touches a sensitive path in the workspace brief makes R2. You cannot lower a tier; only the person can. R0/R1 deliver automatically once every command/file/review condition passes (add a person condition yourself when the person must look, e.g. a UI screenshot); R2/R3 wait for the person and keep a cross-review on another client." },
            "risk_reason": { "type": "string", "description": "One line on why this tier." },
            "acceptance": acceptance
        },
        "required": ["key", "title", "task", "provider", "endpoint_id"]
    });
    tool(
        "tendly_ticket",
        "Plan work as a requirement split into tickets, each run by one worker session. A plan is a draft until the person approves the start; then Tendly starts each ticket's worker when what it depends on is delivered and a slot is free. plan: a new requirement with its tickets. add: one more ticket. update: change a ticket not yet started. Choose model and effort from tendly_list endpoints. For simple or mechanical work, choose a faster, cheaper model and low effort; for design, troubleshooting or merges, choose a stronger model and high effort. restart: move a started ticket (running, or held up because its worker ran out of quota, failed or exited) to a new worker session on another provider or endpoint_id, in the same worktree and branch; the new worker is told to pick up where the last one stopped. A ticket with a machine needs machine named (that one, another, or an empty string for this machine): it is sent out as a new run that goes on from the commits that are here. continue: go on with a ticket whose worker on another machine was interrupted, or may not have got a message; only when the person decided that. adopt_report: a ticket whose worker finished without ever calling tendly_report (held up as unreported) has its last reply taken as its ready report, so review and delivery go on; read that reply first with get. cancel: a ticket, or a whole requirement; the worker of each is stopped (its turn interrupted, its pending approvals withdrawn) and its worktree, branch and uncommitted work are kept. list: summaries of open requirements and their tickets, plus counts of done requirements and cancelled tickets. Set include_done to see done requirements. get: bounded summaries by requirement_id or ticket_id. Use ticket_id and fields to read full task, acceptance_output, report, acceptance or details. Follow next arguments for more rows. Code tickets automatically get cross-review unless disabled in Preferences or with review: false on the ticket. Another client is preferred, with a different endpoint on the same client as a fallback. Unavailable reviews stay pending and Tendly retries them. settle: mark a finished ticket done when its conditions cannot all be met (a stuck or failing review): a ticket waiting for acceptance is delivered, and any review still open is ended. end_review: stop a delivered ticket's review that is still running or retrying after delivery; no more rounds or failure notices. Both act at once at R0/R1; at R2/R3 the person must confirm in the Tendly window, so give a reason. To cherry-pick to test: set base to origin/test and push_to to [test]. Tell the worker to run git cherry-pick <sha>, stop and report on conflicts, then git push origin HEAD:test on success.",
        json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["plan", "add", "update", "restart", "continue", "adopt_report", "cancel", "list", "get", "object", "accept", "settle", "end_review"] },
                "title": { "type": "string", "description": "plan: the requirement's title." },
                "goal": { "type": "string", "description": "plan: what it is for and what done looks like." },
                "priority": { "type": "integer", "description": "plan: higher goes first. Default 0." },
                "acceptance": acceptance,
                "tickets": { "type": "array", "maxItems": TICKETS_LIMIT, "items": ticket, "description": "plan: the tickets." },
                "ticket": ticket,
                "requirement_id": { "type": "string", "description": "add, cancel, get." },
                "ticket_id": { "type": "string", "description": "update, restart, continue, adopt_report, cancel, get, accept, settle, end_review." },
                "ticket_ids": { "type": "array", "maxItems": TICKETS_LIMIT, "uniqueItems": true, "items": { "type": "string" }, "description": "end_review: several delivered tickets at once." },
                "reason": { "type": "string", "description": "settle: one line on why it counts as done; shown to the person, who must confirm an R2/R3 ticket." },
                "report_id": { "type": "integer", "description": "accept: the ready report ID from get with fields: [delivery_report]. All acceptance conditions must already be met." },
                "ref": { "description": "object: stable reference as kind:id or {kind,id}." },
                "detail": { "type": "boolean", "description": "object: include the latest associated event." },
                "events": { "type": "integer", "minimum": 1, "maximum": 50, "description": "object: include up to this many recent envelopes for the exact target." },
                "include_done": { "type": "boolean", "description": "list: include done requirements." },
                "offset": { "type": "integer", "minimum": 0, "description": "list or requirement get: use the offset from next." },
                "fields": { "type": "array", "items": { "type": "string", "enum": ["task", "acceptance_output", "report", "delivery_report", "acceptance", "details"] }, "description": "get: full selected fields for one ticket. delivery_report is the current ready report during review and the pinned report after delivery. With only requirement_id, use acceptance, acceptance_output or details for the requirement itself." },
                "provider": { "type": "string", "enum": ProviderKind::AGENTS.map(|kind| kind.as_str()), "description": "restart: the client to go on with. Default: the ticket's." },
                "endpoint_id": { "type": "string", "description": "restart: the endpoint to go on with (tendly_list endpoints). Required when changing clients. With the same client, omission keeps the ticket's endpoint." },
                "machine": { "type": "string", "description": "restart: where to go on, by name or id from tendly_machines, or an empty string for this machine. Required for a ticket that has a machine. A new machine needs an endpoint_id of its own." },
                "message": { "type": "string", "description": "continue: what the worker is told. Omit to have it look at how far it got and go on." },
                "resend": { "type": "string", "description": "continue: the id of a message that may not have arrived (remote.messages.uncertain), to send it once more as a new one instead of message." },
                "model": { "type": "string", "description": "restart: a model from tendly_list endpoints; omit to use the endpoint configuration." },
                "effort": { "type": "string", "enum": crate::providers::EFFORT_LEVELS },
            "codex_fast": { "type": "boolean", "description": "Request Codex Fast for this ticket only when the person asks. Uses more allowance. False selects Standard. Not with machine." },
                "changes": { "type": "object", "description": "update: the ticket fields to change, as in a plan's tickets, except key. Specify workspace when there are multiple workspaces. Set fallback_endpoints to null to restore inference or providers to [] to remove the client restriction. Set model or effort to an empty string to use the endpoint setting, base to an empty string to clear it, push_to to [] to revoke pushes, and machine to an empty string to run it here again. A new machine needs a new endpoint_id." }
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
        codex_fast: Option<bool>,
        machine: Option<String>,
    },
    Continue {
        ticket_id: TicketId,
        message: Option<String>,
        resend: Option<Uuid>,
    },
    AdoptReport {
        ticket_id: TicketId,
    },
    Cancel {
        ticket_id: Option<TicketId>,
        requirement_id: Option<RequirementId>,
    },
    List {
        #[serde(default)]
        include_done: bool,
        #[serde(default)]
        offset: usize,
    },
    Object {
        #[serde(rename = "ref")]
        reference: Ref,
        #[serde(default)]
        detail: bool,
        #[serde(default)]
        events: usize,
    },
    Get {
        requirement_id: Option<RequirementId>,
        ticket_id: Option<TicketId>,
        #[serde(default)]
        fields: Vec<DetailField>,
        #[serde(default)]
        offset: usize,
    },
    Accept {
        ticket_id: TicketId,
        report_id: i64,
    },
    Settle {
        ticket_id: TicketId,
        reason: Option<String>,
    },
    EndReview {
        ticket_id: Option<TicketId>,
        ticket_ids: Option<Vec<TicketId>>,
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
    machine: Option<String>,
    fallback_endpoints: Option<Vec<Uuid>>,
    providers: Option<Vec<ProviderKind>>,
    model: Option<String>,
    effort: Option<String>,
    codex_fast: Option<bool>,
    isolated: Option<bool>,
    base: Option<String>,
    push_to: Option<Vec<String>>,
    #[serde(default)]
    scope: Vec<String>,
    acceptance: Option<Vec<Acceptance>>,
    review: Option<bool>,
    #[serde(default)]
    integration: Option<bool>,
    risk: Option<RiskTier>,
    risk_reason: Option<String>,
}

#[derive(Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Changes {
    workspace: Option<String>,
    title: Option<String>,
    task: Option<String>,
    provider: Option<String>,
    deliverable: Option<Deliverable>,
    depends_on: Option<Vec<String>>,
    endpoint_id: Option<Uuid>,
    /// Empty: this machine.
    machine: Option<String>,
    #[serde(default, deserialize_with = "fallback_update")]
    fallback_endpoints: Option<Option<Vec<Uuid>>>,
    providers: Option<Vec<ProviderKind>>,
    model: Option<String>,
    effort: Option<String>,
    codex_fast: Option<bool>,
    isolated: Option<bool>,
    base: Option<String>,
    push_to: Option<Vec<String>>,
    scope: Option<Vec<String>>,
    acceptance: Option<Vec<Acceptance>>,
    review: Option<bool>,
    integration: Option<bool>,
    risk: Option<RiskTier>,
    risk_reason: Option<String>,
}

fn fallback_update<'de, D>(input: D) -> Result<Option<Option<Vec<Uuid>>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<Vec<Uuid>>::deserialize(input).map(Some)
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
            condition.judged_by = None;
            condition.run_as = None;
            condition.verifier = None;
            condition.reruns = 0;
            condition.review_retry = None;
            // Only Tendly's own default is implicit: a person check the plan
            // names is the person's to confirm.
            condition.implicit = false;
            condition.id = Uuid::new_v4();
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
    model: Option<&str>,
) -> Result<tendly_domain::EndpointProfile, ApiError> {
    if endpoint.is_none() {
        return Err(ApiError::bad(format!(
            "Ticket {key} names no endpoint_id. Every ticket needs one: pick a usable {} endpoint from tendly_list endpoints.",
            provider.label()
        )));
    }
    crate::endpoint_usability::require(state, endpoint, provider, model).await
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
            if let Some(tag) = tendly_domain::push_tag(branch) {
                // A new tag, spelled in full so it cannot pass for a branch.
                if tag.is_empty()
                    || tag.starts_with('-')
                    || branch.len() > 255
                    || branch.chars().any(|c| c.is_control() || c.is_whitespace())
                    || branch.contains(['*', '?', '['])
                {
                    return Err(ApiError::bad(format!(
                        "Invalid push_to tag: {branch}. Name one exact tag, like refs/tags/v1.2.3; wildcards are not allowed"
                    )));
                }
                if crate::workspace_io::git_text(&repo, &["check-ref-format", branch])
                    .await?
                    .is_none()
                {
                    return Err(ApiError::bad(format!("Invalid push_to tag: {branch}")));
                }
                continue;
            }
            if branch.starts_with('-')
                || branch.starts_with("refs/")
                || branch.len() > 255
                || branch.chars().any(char::is_control)
            {
                return Err(ApiError::bad(
                    "push_to must contain short branch names, or refs/tags/<name> to create one new tag",
                ));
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

/// Add or drop the cross-review condition. From R2 up (or on an integration
/// Compute whether a ticket's tier & deliverable require mandatory code cross-review.
fn code_review_required(
    deliverable: Deliverable,
    tier: RiskTier,
    integration: bool,
    has_code_changes: bool,
) -> bool {
    tier.requires_review() && (deliverable == Deliverable::Code || integration || has_code_changes)
}

async fn ticket_has_code_changes(state: &AppState, ticket: &Ticket) -> bool {
    if ticket.deliverable == Deliverable::Code || ticket.integration {
        return true;
    }
    if ticket.deliverable == Deliverable::Release || ticket.session_id.is_none() {
        return false;
    }
    crate::verifier::changed_paths(state, ticket)
        .await
        .is_ok_and(|paths| !paths.is_empty())
}

/// Apply the ticket's review gate, the default cross-review preference and
/// integration deferral. Above R1 (and on an integration ticket) a code ticket
/// with changes keeps its review whatever the plan or the preference says;
/// low-risk constituents of an integration ticket skip standalone cross-review
/// unless `review: true` was explicitly asked. Non-code deliverables
/// (`external`, `conclusion`, `release`, `file`) without committed code changes
/// do not auto-attach cross-review even at R2/R3.
#[allow(clippy::too_many_arguments)]
async fn configure_review(
    state: &AppState,
    acceptance: &mut Vec<Acceptance>,
    deliverable: Deliverable,
    review: Option<bool>,
    tier: RiskTier,
    integration: bool,
    defer_to_integration: bool,
    has_code_changes: bool,
) -> Result<(), ApiError> {
    let high_risk = tier.requires_review();
    let review_required = code_review_required(deliverable, tier, integration, has_code_changes);
    if high_risk || !auto_delivery(state).await {
        ensure_person_condition(acceptance, deliverable);
    }
    if integration && deliverable != Deliverable::Code {
        return Err(ApiError::bad(
            "Only a code ticket can be an integration ticket",
        ));
    }
    if review == Some(false) {
        if review_required || integration {
            return Err(ApiError::bad(if integration {
                "An integration ticket must keep its cross-review"
            } else {
                "An R2/R3 code ticket keeps its cross-review; review: false is only for R0/R1 or non-code tickets without code changes"
            }));
        }
        acceptance.retain(|condition| condition.check != AcceptanceCheck::Review);
    } else if defer_to_integration && !high_risk && !integration && review != Some(true) {
        acceptance.retain(|condition| {
            condition.check != AcceptanceCheck::Review
                || condition.manual
                || condition.met
                || condition.status != AcceptanceStatus::Pending
                || condition.review_retry.is_some()
        });
    } else if (review_required
        || integration
        || deliverable == Deliverable::Code
        || review == Some(true))
        && !acceptance
            .iter()
            .any(|condition| condition.check == AcceptanceCheck::Review)
        && (review == Some(true)
            || review_required
            || integration
            || (deliverable == Deliverable::Code
                && tier != RiskTier::R0
                && crate::preferences::load(state).await?.cross_review != Some(false)))
    {
        acceptance.push(review_condition());
    }
    Ok(())
}

fn can_defer_review(ticket: &Ticket) -> bool {
    !ticket.integration
        && ticket.deliverable == Deliverable::Code
        && !ticket.tier().requires_review()
        && ticket.review != Some(true)
}

async fn sync_deferred_constituents(
    state: &AppState,
    integration: &Ticket,
) -> Result<(), ApiError> {
    if !integration.integration || integration.stage == TicketStage::Cancelled {
        return Ok(());
    }
    for &dep_id in &integration.depends_on {
        let Some(mut dep) = db(state, move |store| store.ticket(dep_id)).await? else {
            continue;
        };
        if !can_defer_review(&dep)
            || !matches!(
                dep.stage,
                TicketStage::Draft
                    | TicketStage::Queued
                    | TicketStage::Running
                    | TicketStage::Review
            )
        {
            continue;
        }
        let before = dep.acceptance.len();
        dep.acceptance.retain(|condition| {
            condition.check != AcceptanceCheck::Review
                || condition.manual
                || condition.met
                || condition.status != AcceptanceStatus::Pending
                || condition.review_retry.is_some()
        });
        if dep.acceptance.len() != before {
            save_ticket(state, dep).await?;
        }
    }
    Ok(())
}

async fn restore_constituent_reviews(
    state: &AppState,
    brain: SessionId,
    dep_ids: &[TicketId],
) -> Result<Vec<TicketId>, ApiError> {
    let targets = db(state, move |store| store.integration_review_targets(brain)).await?;
    let mut needs_review_dispatch = Vec::new();
    for &dep_id in dep_ids {
        if targets.contains_key(&dep_id) {
            continue;
        }
        let Some(mut dep) = db(state, move |store| store.ticket(dep_id)).await? else {
            continue;
        };
        if dep.integration
            || dep.deliverable != Deliverable::Code
            || !matches!(
                dep.stage,
                TicketStage::Draft
                    | TicketStage::Queued
                    | TicketStage::Running
                    | TicketStage::Review
            )
            || dep
                .acceptance
                .iter()
                .any(|c| c.check == AcceptanceCheck::Review)
        {
            continue;
        }
        let before = dep.acceptance.len();
        let tier = dep.tier();
        configure_review(
            state,
            &mut dep.acceptance,
            dep.deliverable,
            dep.review,
            tier,
            false,
            false,
            dep.deliverable == Deliverable::Code,
        )
        .await?;
        if dep.acceptance.len() != before {
            let stage = dep.stage;
            save_ticket(state, dep).await?;
            if stage == TicketStage::Review {
                needs_review_dispatch.push(dep_id);
            }
        }
    }
    Ok(needs_review_dispatch)
}

fn ensure_person_condition(acceptance: &mut Vec<Acceptance>, deliverable: Deliverable) -> bool {
    if acceptance
        .iter()
        .any(|condition| condition.check == AcceptanceCheck::Person)
    {
        return false;
    }
    acceptance.extend(Acceptance::defaults(deliverable));
    true
}

fn review_condition() -> Acceptance {
    Acceptance {
        id: Uuid::new_v4(),
        check: AcceptanceCheck::Review,
        ..Acceptance::person("Cross-review")
    }
}

/// A higher gate needs a new review and a fresh human decision, even if
/// the ticket already had lower-tier acceptance evidence.
fn reset_review_gate(acceptance: &mut [Acceptance]) {
    for condition in acceptance {
        match condition.check {
            AcceptanceCheck::Review | AcceptanceCheck::Person => {
                let mut pending = Acceptance::person(&condition.label);
                pending.check = condition.check.clone();
                pending.implicit = condition.implicit;
                *condition = pending;
            }
            _ => {}
        }
    }
}

/// A handed-over ticket goes back to its worker for changes: nothing decided
/// about the version it handed over counts for the next one. A check the
/// person overrode by hand stays theirs, as it does in a recheck. Past review
/// rounds stay, so the next one reads only what changed since; so does the
/// count of automatic repairs.
fn reopen_for_rework(ticket: &mut Ticket) {
    for condition in &mut ticket.acceptance {
        if condition.manual && condition.check != AcceptanceCheck::Review {
            continue;
        }
        condition.met = false;
        condition.met_at = None;
        condition.status = AcceptanceStatus::Pending;
        condition.checked_at = None;
        condition.output = None;
        condition.manual = false;
        condition.judged_by = None;
        condition.verifier = None;
        condition.reruns = 0;
        condition.review_retry =
            condition
                .review_retry
                .take()
                .map(|retry| tendly_domain::ReviewRetry {
                    rounds: retry.rounds,
                    reviewed_head: retry.reviewed_head,
                    repair_attempts: retry.repair_attempts,
                    ..Default::default()
                });
    }
    // An override of a condition that is open again is no longer one.
    if let Some(forced) = &mut ticket.forced {
        forced.unmet.retain(|label| {
            ticket
                .acceptance
                .iter()
                .any(|condition| condition.manual && condition.label == *label)
        });
        if forced.unmet.is_empty() {
            ticket.forced = None;
        }
    }
    ticket.routing.work_phase = None;
}

/// A reason as given, trimmed, `None` when empty.
fn risk_reason(reason: Option<String>) -> Result<Option<String>, ApiError> {
    let reason = reason
        .map(|reason| reason.trim().to_owned())
        .filter(|reason| !reason.is_empty());
    if reason
        .as_ref()
        .is_some_and(|reason| reason.chars().count() > tendly_domain::RISK_REASON_LIMIT)
    {
        return Err(ApiError::bad(format!(
            "risk_reason is longer than {} characters",
            tendly_domain::RISK_REASON_LIMIT
        )));
    }
    Ok(reason)
}

/// A new ticket from what the plan says, its dependencies already resolved.
async fn validate_routing(state: &AppState, ticket: &Ticket) -> Result<(), ApiError> {
    let allowed = |client| {
        ProviderKind::AGENTS.contains(&client)
            && ticket
                .routing
                .providers
                .as_ref()
                .is_none_or(|clients| clients.contains(&client))
    };
    if !allowed(ticket.provider)
        || ticket.routing.providers.as_ref().is_some_and(|clients| {
            clients
                .iter()
                .any(|client| !ProviderKind::AGENTS.contains(client))
                || clients.iter().collect::<HashSet<_>>().len() != clients.len()
        })
    {
        return Err(ApiError::bad(
            "providers must contain the primary client and list each allowed agent client at most once",
        ));
    }
    if let Some(ids) = ticket
        .routing
        .fallback_endpoints
        .as_ref()
        .filter(|ids| !ids.is_empty())
    {
        if ids.len() > 32 || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            return Err(ApiError::bad(
                "fallback_endpoints accepts up to 32 distinct endpoints",
            ));
        }
        let profiles = db(state, |store| store.list_endpoint_profiles()).await?;
        for id in ids {
            if !profiles
                .iter()
                .any(|profile| profile.id == *id && allowed(profile.provider))
            {
                return Err(ApiError::bad(format!(
                    "Unknown or disallowed fallback endpoint {id}"
                )));
            }
        }
    }
    Ok(())
}

/// How often [`lock_unmoved`] reads again when the ticket moved meanwhile.
const UNMOVED_TRIES: usize = 5;

/// Take [`CHANGES`] with what `read` found out about a ticket. `read` may ask
/// git or an endpoint, which can take minutes, so it runs before the lock:
/// everyone's changes wait for that. What it found holds only for the ticket
/// it was given, so it runs again if the ticket is another by then.
async fn lock_unmoved<T, F, Fut>(
    state: &AppState,
    id: TicketId,
    read: F,
) -> Result<(tokio::sync::MutexGuard<'static, ()>, Ticket, T), ApiError>
where
    F: Fn(Ticket) -> Fut,
    Fut: Future<Output = Result<T, ApiError>>,
{
    let mut seen = ticket_record(state, id).await?;
    for _ in 0..UNMOVED_TRIES {
        let found = read(seen.clone()).await?;
        let change = CHANGES.lock().await;
        let now = ticket_record(state, id).await?;
        if now == seen {
            return Ok((change, now, found));
        }
        seen = now;
    }
    Err(ApiError::conflict(format!(
        "Ticket {} kept changing meanwhile; nothing was saved. Try again",
        seen.key
    )))
}

/// A plan with an explicit backup policy can be saved through an outage.
async fn planned_endpoint(
    state: &AppState,
    id: Option<Uuid>,
    provider: ProviderKind,
    key: &str,
    model: Option<&str>,
    has_policy: bool,
) -> Result<tendly_domain::EndpointProfile, ApiError> {
    if has_policy
        && let Some(id) = id
        && let Some(profile) = db(state, move |store| store.get_endpoint_profile(id)).await?
        && profile.provider == provider
    {
        return Ok(profile);
    }
    check_endpoint(state, id, provider, key, model).await
}

/// Why a ticket may not run on the other machine it names, going by the
/// ticket alone. Planning refuses it and the scheduler never sends it: a tier
/// can rise after the plan.
pub(crate) fn machine_refusal(ticket: &Ticket) -> Option<String> {
    ticket.machine?;
    let why = if !ticket.push_to.is_empty() {
        "cannot push: set push_to to []".to_owned()
    } else if matches!(
        ticket.deliverable,
        Deliverable::External | Deliverable::Release
    ) {
        "must hand over code, a file or a conclusion, not something external or a release"
            .to_owned()
    } else if ticket.integration {
        "cannot be an integration ticket".to_owned()
    } else if ticket.routing.fallback_endpoints.is_some() || ticket.routing.providers.is_some() {
        "takes no fallback_endpoints or providers: leave them out (update: fallback_endpoints null, providers [])".to_owned()
    } else if ticket.deliverable == Deliverable::Code && !ticket.isolated {
        "needs a worktree and branch of its own to hand over code: set isolated to true".to_owned()
    } else if ticket.tier() >= RiskTier::R2 {
        format!(
            "must be R0 or R1, and this one is {}",
            ticket.tier().as_str()
        )
    } else {
        return None;
    };
    Some(format!(
        "Ticket {} names a machine. A ticket on another machine {why}; or leave machine out (update: an empty string) to run it here.",
        ticket.key
    ))
}

/// Refuse a change that breaks the rules of [`machine_refusal`]. One that only
/// leaves a ticket as undispatchable as it was goes through.
fn machine_change(before: &Ticket, ticket: &Ticket) -> Result<(), ApiError> {
    match machine_refusal(ticket) {
        Some(why)
            if before.machine != ticket.machine
                || machine_refusal(before).as_ref() != Some(&why) =>
        {
            Err(ApiError::bad(why))
        }
        _ => Ok(()),
    }
}

/// The machines asked about while planning, each once.
type Hosts = HashMap<Uuid, crate::peers::TicketHost>;

/// Check a ticket's executor with the machine it names. `Some` says what could
/// not be checked because the machine did not answer.
async fn check_machine(
    state: &AppState,
    ticket: &Ticket,
    hosts: &mut Hosts,
) -> Result<Option<String>, ApiError> {
    let Some(id) = ticket.machine else {
        return Ok(None);
    };
    if let std::collections::hash_map::Entry::Vacant(entry) = hosts.entry(id) {
        // On the heap: asked from deep within a call of the super agent's.
        entry.insert(Box::pin(crate::peers::ticket_host(state, id)).await?);
    }
    hosts[&id].check(ticket)
}

/// The speed of a ticket that names a machine: always Standard, since a run
/// there is not told of Fast. Asking for Fast is refused; one it had is dropped.
fn fast_there(asked: Option<bool>) -> Result<bool, ApiError> {
    if asked == Some(true) {
        return Err(ApiError::bad(
            "Tickets on a paired machine do not support Fast yet. Choose Standard.",
        ));
    }
    Ok(false)
}

/// What to say of a ticket that lost its Fast without anyone choosing Standard.
fn fast_note(before: &Ticket, after: &Ticket, asked: Option<bool>) -> Option<&'static str> {
    if asked.is_some() || !before.codex_fast || after.codex_fast {
        return None;
    }
    if after.machine.is_some() {
        return Some(
            "Fast was turned off: tickets on a paired machine do not support Fast yet. The ticket now uses Standard.",
        );
    }
    let same = (before.provider, before.endpoint_id, before.machine)
        == (after.provider, after.endpoint_id, after.machine);
    Some(if same {
        "Fast was turned off: it would not be sent for this model, which has no Fast on this endpoint or is unknown to Codex. The ticket now uses Standard."
    } else {
        "Fast was turned off: it does not carry over to another endpoint. The ticket now uses Standard; set codex_fast to true to choose it there."
    })
}

/// A ticket as asked for, checked against its endpoint and repository, which
/// may take a while: call it without [`CHANGES`]. [`place_ticket`] then puts it
/// in a requirement. With it, what could not be checked on another machine.
async fn new_ticket(
    state: &AppState,
    input: TicketInput,
    created_by: &str,
    hosts: &mut Hosts,
) -> Result<(Ticket, Option<String>), ApiError> {
    bounded("key", &input.key, 40)?;
    bounded("title", &input.title, TITLE_LIMIT)?;
    bounded("task", &input.task, TASK_LIMIT)?;
    let workspace = resolve_workspace(state, input.workspace.as_deref()).await?;
    let provider = provider(&input.provider)?;
    let model = crate::app::optional(input.model);
    let effort = crate::app::optional(input.effort);
    let machine = crate::app::optional(input.machine)
        .map(|named| crate::peers::ticket_machine(state, &named))
        .transpose()?;
    // Another machine's endpoint is looked up there, below.
    let codex_fast = if machine.is_some() {
        fast_there(input.codex_fast)?
    } else {
        let profile = planned_endpoint(
            state,
            input.endpoint_id,
            provider,
            input.key.trim(),
            model.as_deref(),
            input.providers.is_some()
                || input
                    .fallback_endpoints
                    .as_ref()
                    .is_some_and(|ids| !ids.is_empty()),
        )
        .await?;
        crate::ticket_models::validate(state, &profile, model.as_deref(), effort.as_deref())
            .await?;
        crate::ticket_models::speed(state, &profile, model.as_deref(), input.codex_fast, false)
            .await?
    };
    let deliverable = input.deliverable.unwrap_or(Deliverable::Code);
    let integration = input.integration.unwrap_or(false);
    if integration && deliverable != Deliverable::Code {
        return Err(ApiError::bad(
            "Only a code ticket can be an integration ticket",
        ));
    }
    let isolated = input.isolated.unwrap_or(deliverable == Deliverable::Code);
    let base = ticket_base(input.base)?;
    let push_to = input.push_to.unwrap_or_default();
    validate_branches(state, workspace, isolated, base.as_deref(), &push_to).await?;
    let acceptance = conditions(input.acceptance, Acceptance::defaults(deliverable))?;
    let now = Utc::now();
    let risk = Risk::assign(
        input.risk,
        risk_reason(input.risk_reason)?,
        deliverable,
        &push_to,
        now,
    );
    let ticket = Ticket {
        kind: None,
        follow_up_to: None,
        id: Uuid::new_v4(),
        requirement_id: Uuid::nil(),
        key: input.key.trim().to_owned(),
        title: input.title,
        task: input.task,
        deliverable,
        stage: TicketStage::Draft,
        provider,
        endpoint_id: input.endpoint_id,
        machine,
        routing: tendly_domain::TicketRouting {
            fallback_endpoints: input.fallback_endpoints,
            providers: input.providers,
            ..Default::default()
        },
        model,
        effort,
        codex_fast,
        workspace_id: workspace,
        isolated,
        base,
        push_to,
        review_base: None,
        review: input.review,
        integration,
        scope: input.scope,
        depends_on: Vec::new(),
        acceptance,
        session_id: None,
        created_by: created_by.to_owned(),
        stall: None,
        restarts: Vec::new(),
        risk_record: Some(risk),
        forced: None,
        stall_recoveries: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    if let Some(why) = machine_refusal(&ticket) {
        return Err(ApiError::bad(why));
    }
    validate_routing(state, &ticket).await?;
    let unchecked = check_machine(state, &ticket, hosts).await?;
    Ok((ticket, unchecked))
}

/// Put a new ticket in its requirement, with what depends on the ledger. The
/// caller holds [`CHANGES`].
async fn place_ticket(
    state: &AppState,
    requirement: &Requirement,
    ticket: &mut Ticket,
    depends_on: Vec<TicketId>,
    defer_to_integration: bool,
) -> Result<(), ApiError> {
    ticket.requirement_id = requirement.id;
    ticket.depends_on = depends_on;
    if requirement.status == RequirementStatus::Active {
        ticket.stage = TicketStage::Queued;
    }
    let tier = ticket.tier();
    configure_review(
        state,
        &mut ticket.acceptance,
        ticket.deliverable,
        ticket.review,
        tier,
        ticket.integration,
        defer_to_integration,
        ticket.deliverable == Deliverable::Code || ticket.integration,
    )
    .await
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
    // Ordered: the page tells an unchanged view by its JSON text.
    let mut stages: BTreeMap<&'static str, usize> = BTreeMap::new();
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
    let live_budget = match target {
        CheckTarget::Ticket(id) => crate::verifier::live_budget(id),
        CheckTarget::Requirement(_) => None,
    };
    for condition in conditions {
        // Dispatch bookkeeping stays internal; review rounds, repair progress,
        // the round's reviewer and the last failure are what the person and
        // the brain read.
        condition.review_retry = condition.review_retry.take().and_then(|retry| {
            let budget = if condition.check == AcceptanceCheck::Review
                && condition.status == AcceptanceStatus::Running
            {
                live_budget.clone().or(retry.budget)
            } else {
                retry.budget
            };
            let public = tendly_domain::ReviewRetry {
                requested: retry.requested,
                rounds: retry.rounds,
                reviewed_head: retry.reviewed_head,
                post_delivery: retry.post_delivery,
                delivery_head: retry.delivery_head,
                repair_attempts: retry.repair_attempts,
                repair_stopped: retry.repair_stopped,
                // Which reviewer session to open, and how the last try failed.
                round: retry.round,
                last_failure: retry.last_failure,
                ended: retry.ended,
                budget,
                ..Default::default()
            };
            (public != tendly_domain::ReviewRetry::default()).then_some(public)
        });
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

fn review_deferred_target<'a>(
    ticket: &Ticket,
    targets: &'a HashMap<TicketId, tendly_domain::IntegrationTarget>,
) -> Option<&'a tendly_domain::IntegrationTarget> {
    if ticket.integration
        || ticket.deliverable != Deliverable::Code
        || ticket.tier().requires_review()
        || ticket.review == Some(true)
        || ticket
            .acceptance
            .iter()
            .any(|c| c.check == AcceptanceCheck::Review)
    {
        return None;
    }
    targets.get(&ticket.id)
}

fn ticket_view(
    state: &AppState,
    ticket: &Ticket,
    keys: &HashMap<TicketId, String>,
    targets: &HashMap<TicketId, tendly_domain::IntegrationTarget>,
) -> Value {
    let settle = settling::settle_view(ticket);
    let mut ticket = ticket.clone();
    normalize_conditions(&mut ticket.acceptance, CheckTarget::Ticket(ticket.id));
    let mut view = serde_json::to_value(&ticket).unwrap_or_default();
    // What "Settle" would do now: deliver it, or end its open review.
    view["settle"] = settle;
    if let Some(target) = review_deferred_target(&ticket, targets) {
        view["review_deferred_to"] = json!(target);
    }
    // A ticket from before tiers reads with the tier it is treated as.
    view["risk"] = json!(ticket.risk());
    view["force_policy"] = json!(ticket.tier().force());
    if let Some(machine) = ticket.machine {
        // Null once it is no longer paired.
        view["machine_name"] = json!(state.peers.name_of(machine));
        // One saved before Fast was refused there was started as Standard.
        view["codex_fast"] = json!(false);
    }
    view["ref"] = json!(Ref::uuid(RefKind::Ticket, ticket.id));
    view["parent_ref"] = json!(Ref::uuid(RefKind::Requirement, ticket.requirement_id));
    view["session_ref"] = json!(ticket.session_id.map(|id| Ref::uuid(RefKind::Session, id)));
    view["start_error"] = json!(crate::scheduler::start_error(ticket.id));
    // Why a queued ticket is held before launch.
    view["blocked"] = json!(
        (ticket.stage == TicketStage::Queued
            || ticket
                .stall
                .as_ref()
                .is_some_and(|stall| stall.pending_failover))
        .then(|| crate::scheduler::ticket_blocked(state, &ticket))
        .flatten()
    );
    // Queued only for a resource (a free slot, quota to come back), or in
    // review with the review or repair waiting for a slot: a queue state, not
    // a failure. Never part of `blocked`, `start_error` or the
    // person's list.
    view["waiting_for"] = json!(
        (ticket.stage == TicketStage::Queued || ticket.stall.is_some())
            .then(|| crate::scheduler::waiting_for(ticket.id))
            .flatten()
            .or_else(|| crate::slots::waiting(&ticket))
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

/// A requirement's tier is its highest live ticket's, with where that came
/// from; `null` before it has tickets.
fn requirement_risk(tickets: &[Ticket]) -> Value {
    let Some(top) = tickets
        .iter()
        .filter(|t| live(t))
        .max_by_key(|t| (t.tier(), std::cmp::Reverse(t.created_at)))
    else {
        return Value::Null;
    };
    let risk = top.risk();
    json!({
        "tier": risk.tier,
        "source": risk.source,
        "reason": risk.reason,
        "paths": risk.paths,
        "ticket_id": top.id,
        "key": top.key,
        "counts": RiskTier::ALL
            .iter()
            .map(|tier| (tier.as_str(), tickets.iter().filter(|t| live(t) && t.tier() == *tier).count()))
            .filter(|(_, count)| *count > 0)
            .collect::<BTreeMap<_, _>>(),
    })
}

/// A requirement with its tickets and how far it is.
fn requirement_view(
    state: &AppState,
    requirement: &Requirement,
    tickets: &[Ticket],
    targets: &HashMap<TicketId, tendly_domain::IntegrationTarget>,
) -> Value {
    let mut requirement = requirement.clone();
    normalize_conditions(
        &mut requirement.acceptance,
        CheckTarget::Requirement(requirement.id),
    );
    let keys: HashMap<TicketId, String> = tickets.iter().map(|t| (t.id, t.key.clone())).collect();
    let mut header = json!(requirement);
    header["ref"] = json!(Ref::uuid(RefKind::Requirement, requirement.id));
    header["risk"] = requirement_risk(tickets);
    header["overrides"] = json!(
        tickets
            .iter()
            .filter_map(|t| t.forced.as_ref().map(|forced| (t, forced)))
            .filter(|(t, _)| t.stage == TicketStage::Delivered)
            .map(|(t, forced)| json!({
                "ticket_id": t.id, "key": t.key, "tier": forced.tier,
                "reason": forced.reason, "emergency": forced.emergency,
                "settled_by": forced.settled_by,
                "unmet": forced.unmet, "at": forced.at,
            }))
            .collect::<Vec<_>>()
    );
    // Overriding an R2 or R3 ticket's unmet conditions leaves the
    // requirement partly accepted, whatever its status says.
    header["partially_accepted"] = json!(tickets.iter().any(|t| {
        t.stage == TicketStage::Delivered
            && t.forced
                .as_ref()
                .is_some_and(|forced| forced.tier >= RiskTier::R2)
    }));
    json!({
        "requirement": header,
        "tickets": tickets.iter().map(|t| ticket_view(state, t, &keys, targets)).collect::<Vec<_>>(),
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
    let shared = SharedReads::load(state, requirement.brain_session_id).await?;
    person_view_with(state, requirement, tickets, &shared).await
}

/// What every requirement view of a brain is built from. It is the same for
/// all of them and counts every working session, so a list reads it once.
struct SharedReads {
    targets: HashMap<TicketId, tendly_domain::IntegrationTarget>,
    pool: crate::endpoint_routing::Pool,
    preferred: HashMap<ProviderKind, Uuid>,
}

impl SharedReads {
    async fn load(state: &AppState, brain: SessionId) -> Result<Self, ApiError> {
        Ok(Self {
            targets: db(state, move |store| store.integration_review_targets(brain)).await?,
            pool: crate::endpoint_routing::Pool::load(state).await?,
            preferred: crate::endpoint_routing::preferred(state).await?,
        })
    }
}

async fn person_view_with(
    state: &AppState,
    requirement: &Requirement,
    tickets: &[Ticket],
    shared: &SharedReads,
) -> Result<Value, ApiError> {
    let SharedReads {
        targets,
        pool,
        preferred,
    } = shared;
    let mut view = requirement_view(state, requirement, tickets, targets);
    let settings = crate::scheduler::settings(state);
    for (index, ticket) in tickets.iter().enumerate() {
        if ticket.stage == TicketStage::Queued
            && let Some(hold) = crate::scheduler::endpoint_held(ticket)
        {
            view["tickets"][index]["held_endpoint"] = json!(hold);
        }
        view["tickets"][index]["fallback_options"] = json!(
            crate::endpoint_routing::candidates(ticket, pool, preferred)
                .into_iter()
                .filter(|id| Some(*id) != ticket.endpoint_id)
                .map(|id| {
                    let name = pool
                        .profiles
                        .iter()
                        .find(|profile| profile.id == id)
                        .map(|profile| profile.name.as_str());
                    json!({"id": id, "name": name})
                })
                .collect::<Vec<_>>()
        );
        let reserve = crate::quota_reserve::for_ticket(state, ticket, &settings, false).await?;
        view["tickets"][index]["quota_reserve"] = json!(reserve);
        let ticket_id = ticket.id;
        view["tickets"][index]["progress_note"] =
            db(state, move |store| store.progress_note(ticket_id))
                .await?
                .as_ref()
                .map_or(Value::Null, crate::progress_notes::view);
        let remote = crate::remote_dispatch::view(state, ticket).await?;
        view["tickets"][index]["remote"] = json!(remote);
        let earlier = crate::remote_dispatch::earlier_runs(state, ticket).await?;
        if !earlier.is_empty() {
            view["tickets"][index]["remote_earlier"] = json!(earlier);
        }
        let Some(session) = ticket.session_id else {
            continue;
        };
        let report = shown_report(state, ticket, session).await?;
        let delivery = ticket_handoff_report(state, ticket).await?;
        let turn = db(state, move |store| store.last_worker_turn(session)).await?;
        let worker = db(state, move |store| store.get_session(session)).await?;
        let entry = &mut view["tickets"][index];
        let observation = crate::worker_watchdog::observation(state, session).await;
        entry["last_progress_at"] = json!(
            observation
                .last_progress
                .or_else(|| worker.as_ref().map(|worker| worker.created_at))
                .into_iter()
                .chain(report.as_ref().map(|report| report.created_at))
                .max()
        );
        entry["watchdog_warning"] = json!(observation.warning);
        entry["last_report"] = json!(report);
        if let Some(report) = report.as_ref().filter(|report| report.question.is_some())
            && let Some(ask) = crate::report_asks::view(state, report.id).await?
        {
            entry["last_report"]["ask"] = json!(ask);
        }
        if ticket.stage == TicketStage::Review {
            let id = ticket.id;
            let ready = delivery.as_ref().map(|report| report.id);
            entry["review_report_confirmed"] =
                json!(db(state, move |store| store.review_report_confirmed(id, ready)).await?);
        }
        entry["delivery_report"] = json!(delivery);
        entry["unreported"] = json!(turn.is_some_and(|turn| !turn.reported));
        entry["approvals"] = json!(ticket_permissions(state, ticket).await);
        if let Some(worker) = &worker {
            entry["permission_mode"] = json!(
                match crate::preferences::worker_policy(state, worker).await? {
                    Some(crate::preferences::WorkerPolicy::Trusted) => "full_trust",
                    _ => worker
                        .endpoint_snapshot
                        .as_ref()
                        .map_or("native", |profile| profile.permission_mode.as_str()),
                }
            );
        }
        if let Some(profile) = worker.as_ref().and_then(|s| s.endpoint_snapshot.as_ref()) {
            entry["effective_model"] = json!(crate::providers::resolve_model(profile));
            entry["effective_effort"] = json!(profile.effort);
            entry["effort_ignored"] =
                json!(ticket.effort.is_some() && ticket.effort != profile.effort);
        }
        entry["activity"] = match &remote {
            Some(remote) => remote["activity"].clone(),
            None => json!(crate::agent_sessions::activity(state, session)),
        };
        // Put to sleep by Tendly once idle (crate::idle_stop): the row says so.
        entry["worker_stop_reason"] = json!(worker.as_ref().and_then(|s| s.stop_reason.as_deref()));
        entry["run"] = crate::ticket_run::run_view(state, session).await;
        entry["quota_exhausted"] = json!(worker_quota_exhausted(state, session));
        entry["checkout_path"] = json!(worker.as_ref().and_then(|s| s.checkout_path.as_deref()));
        entry["checkout_branch"] =
            json!(worker.as_ref().and_then(|s| s.checkout_branch.as_deref()));
        let reviewer = crate::verifier::session_of(state, ticket, AgentRole::Reviewer).await;
        let last_reviewer = reviewer.or_else(|| {
            ticket
                .acceptance
                .iter()
                .filter(|condition| condition.check == AcceptanceCheck::Review)
                .filter_map(|condition| condition.verifier.as_ref())
                .max_by_key(|note| note.at)
                .map(|note| note.session_id)
        });
        if let Some(reviewer) = last_reviewer
            && let Some(session) = db(state, move |store| store.get_session(reviewer)).await?
        {
            let profile = session.endpoint_snapshot.as_ref();
            let model = match profile.and_then(crate::providers::resolve_model) {
                Some(model) => Some(model),
                None => {
                    db(state, move |store| {
                        Ok(store
                            .conversation_page(reviewer, None, 1)?
                            .events
                            .iter()
                            .rev()
                            .filter(|event| event["type"] == "settings")
                            .find_map(|event| event["model"].as_str().map(str::to_owned)))
                    })
                    .await?
                }
            };
            entry["reviewer"] = json!({
                "session_id": reviewer,
                "provider": session.provider,
                "endpoint": profile.map(|profile| &profile.name),
                "model": model,
            });
        }
        let verifier = crate::verifier::session_of(state, ticket, AgentRole::Verifier)
            .await
            .or(reviewer);
        if let Some(verifier) = verifier {
            entry["verifier_session_id"] = json!(verifier);
            entry["verifier_activity"] = json!(crate::agent_sessions::activity(state, verifier));
            entry["verifier_stop_reason"] = json!(
                db(state, move |store| store.get_session(verifier))
                    .await?
                    .and_then(|s| s.stop_reason)
            );
        }
    }
    Ok(view)
}

/// Tickets' sessions as the sidebar marks them: each worker, and the reviewer
/// and verifier sessions it has had, each with the ticket key and its role.
/// The worker of a ticket on another machine only stands in for the one there:
/// its mark names the machine and the ticket, which is what opening it opens.
/// One store call for all of them (a brain can have thousands).
async fn ticket_session_marks(
    state: &AppState,
    tickets: &[Ticket],
) -> Result<Vec<Value>, ApiError> {
    let workers: Vec<(SessionId, String, Value)> = tickets
        .iter()
        .filter_map(|ticket| {
            let id = ticket.session_id?;
            let mut mark = json!({ "session_id": id, "ticket_key": ticket.key, "role": "worker" });
            if let Some(machine) = ticket.machine {
                mark["ticket_id"] = json!(ticket.id);
                mark["requirement_id"] = json!(ticket.requirement_id);
                mark["machine"] = json!(machine);
                mark["machine_name"] = json!(state.peers.name_of(machine));
            }
            Some((id, ticket.key.clone(), mark))
        })
        .collect();
    if workers.is_empty() {
        return Ok(Vec::new());
    }
    db(state, move |store| {
        let mut marks = Vec::new();
        for (worker, key, mark) in workers {
            marks.push(mark);
            for child in store.agent_children(worker)? {
                if let Some(role) = store.session_role(child)?
                    && matches!(
                        role,
                        tendly_domain::AgentRole::Reviewer | tendly_domain::AgentRole::Verifier
                    )
                {
                    marks.push(
                        json!({ "session_id": child, "ticket_key": key, "role": role.as_str() }),
                    );
                }
            }
        }
        Ok(marks)
    })
    .await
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
            let detail = format!("{}{event}", tendly_persistence::APPROVAL_DETAIL_PREFIX);
            let reference = serde_json::from_value::<Ref>(event["ref"].clone()).ok();
            store.add_report_caused_by(
                worker,
                tendly_persistence::NewReport {
                    state: ReportState::Progress,
                    summary: &summary,
                    detail: Some(&detail),
                    question: None,
                },
                reference.as_ref(),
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
    if let Some(verifier) = crate::verifier::session_of(state, ticket, AgentRole::Verifier).await {
        requests.extend(crate::conversations::pending_permissions(state, verifier));
    }
    requests
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum DetailField {
    Task,
    AcceptanceOutput,
    Report,
    DeliveryReport,
    Acceptance,
    Details,
}

pub(crate) const QUERY_BUDGET: usize = 12_000;
const PREVIEW_CHARS: usize = 200;

fn preview(text: &str) -> &str {
    &text[..text
        .char_indices()
        .nth(PREVIEW_CHARS)
        .map_or(text.len(), |(index, _)| index)]
}

fn serialized_size(value: &Value) -> usize {
    // Match the JSON text shown to the MCP client, including escaping and indentation.
    serde_json::to_string_pretty(value)
        .expect("JSON value serializes")
        .len()
}

fn push_query_row(view: &mut Value, name: &str, row: Value, next: Value) -> bool {
    view[name].as_array_mut().expect("query rows").push(row);
    if serialized_size(view) <= QUERY_BUDGET - 400 {
        return true;
    }
    view[name].as_array_mut().expect("query rows").pop();
    view["truncated"] = json!(true);
    view["next"] = next;
    false
}

fn acceptance_preview(conditions: &[Acceptance]) -> Value {
    json!(
        conditions
            .iter()
            .map(|condition| {
                let mut entry = json!({
                    "label": preview(&condition.label),
                    "status": condition.status,
                    "met": condition.met,
                });
                if let Some(output) = &condition.output {
                    entry["output"] = json!(preview(output));
                    entry["output_chars"] = json!(output.chars().count());
                }
                if let Some(note) = &condition.verifier {
                    entry["verifier"] = json!({
                        "session_id": note.session_id,
                        "verdict": note.verdict,
                        "summary": preview(&note.summary),
                    });
                }
                entry
            })
            .collect::<Vec<_>>()
    )
}

fn acceptance_outcomes(conditions: &[Acceptance]) -> Value {
    json!(
        conditions
            .iter()
            .enumerate()
            .map(|(index, condition)| json!({
                "index": index,
                "status": condition.status,
                "verdict": condition.verifier.as_ref().map(|note| note.verdict),
            }))
            .collect::<Vec<_>>()
    )
}

fn ticket_summary(
    state: &AppState,
    ticket: &Ticket,
    report: Option<&AgentReport>,
    targets: &HashMap<TicketId, tendly_domain::IntegrationTarget>,
) -> Value {
    let mut row = json!({
        "id": ticket.id, "ref": Ref::uuid(RefKind::Ticket, ticket.id), "requirement_id": ticket.requirement_id,
        "key": ticket.key, "title": preview(&ticket.title), "stage": ticket.stage,
        "provider": ticket.provider, "endpoint_id": ticket.endpoint_id,
        "model": ticket.model, "codex_fast": ticket.codex_fast && ticket.machine.is_none(), "session_id": ticket.session_id,
        "review": ticket.review, "risk": ticket.tier(),
    });
    if let Some(machine) = ticket.machine {
        row["machine"] = json!(machine);
        row["machine_name"] = json!(state.peers.name_of(machine));
        if ticket.stage == TicketStage::Queued {
            row["blocked"] = json!(crate::scheduler::ticket_blocked(state, ticket));
        }
    }
    if ticket.integration {
        row["integration"] = json!(true);
    }
    if let Some(target) = review_deferred_target(ticket, targets) {
        row["review_deferred_to"] = json!(target);
    }
    if let Some(endpoints) = &ticket.routing.fallback_endpoints {
        row["fallback_endpoints"] = json!(endpoints);
    }
    if let Some(providers) = &ticket.routing.providers {
        row["providers"] = json!(providers);
    }
    if let Some(restart) = ticket.restarts.last() {
        row["previous_session_id"] = json!(restart.from_session_id);
    }
    if let Some(report) = report {
        row["last_report"] = json!({
            "id": report.id, "ref": Ref::report(report.id), "session_id": report.session_id,
            "superseded": Some(report.session_id) != ticket.session_id, "state": report.state,
            "summary": preview(report.summary.lines().next().unwrap_or_default()),
        });
    }
    row
}

/// `codex_fast_unsent` on a ticket whose worker's last turn was Standard
/// though Fast is chosen for it, for the coordinator that sees no chat.
async fn note_fast_unsent(
    state: &AppState,
    ticket: &Ticket,
    row: &mut Value,
) -> Result<(), ApiError> {
    if let Some(session) = ticket.session_id.filter(|_| ticket.codex_fast)
        && let Some(unsent) = crate::conversations::fast_unsent(state, session).await?
    {
        row["codex_fast_unsent"] = unsent;
    }
    Ok(())
}

async fn latest_ticket_report(
    state: &AppState,
    ticket: &Ticket,
) -> Result<Option<AgentReport>, ApiError> {
    let sessions = ticket
        .session_id
        .into_iter()
        .chain(
            ticket
                .restarts
                .iter()
                .rev()
                .filter_map(|restart| restart.from_session_id),
        )
        .collect::<Vec<_>>();
    if sessions.is_empty() {
        return Ok(None);
    }
    db(state, move |store| {
        for session in sessions {
            if let Some(report) = store.reports(session, 1)?.pop() {
                return Ok(Some(report));
            }
        }
        Ok(None)
    })
    .await
}

async fn brain_list(
    state: &AppState,
    brain: SessionId,
    include_done: bool,
    offset: usize,
) -> Result<Value, ApiError> {
    let requirements = db(state, move |store| store.requirements_of(brain)).await?;
    let targets = db(state, move |store| store.integration_review_targets(brain)).await?;
    let mut view = json!({
        "requirements": [],
        "done_count": requirements.iter().filter(|r| r.status == RequirementStatus::Done).count(),
        "cancelled_count": requirements.iter().filter(|r| r.status == RequirementStatus::Cancelled).count(),
    });
    if crate::scheduler::settings(state).paused {
        view["dispatch"] =
            json!("paused by the person: queued tickets do not start until they resume it");
    }
    let held = crate::stall::holds();
    if !held.is_empty() {
        view["held_endpoints"] = json!(held);
        if serialized_size(&view) > 1_500 {
            view.as_object_mut()
                .expect("list view")
                .remove("held_endpoints");
            view["held_endpoint_count"] = json!(held.len());
            view["held_endpoints_hint"] = json!("Use tendly_list with what: endpoints.");
        }
    }
    for (index, requirement) in requirements
        .iter()
        .filter(|r| {
            r.status != RequirementStatus::Cancelled
                && (include_done || r.status != RequirementStatus::Done)
        })
        .enumerate()
        .skip(offset)
    {
        let id = requirement.id;
        let tickets = db(state, move |store| store.tickets_of(id)).await?;
        let mut progress = progress(requirement, &tickets);
        let summary = progress.as_object_mut().expect("requirement progress");
        summary.remove("critical_path");
        summary.remove("off_path");
        let mut row = json!({
            "id": id, "ref": Ref::uuid(RefKind::Requirement, id), "brain_session_id": brain, "title": requirement.title,
            "status": requirement.status, "priority": requirement.priority,
            "progress": progress, "tickets": [],
            "cancelled_count": tickets.iter().filter(|ticket| !live(ticket)).count(),
        });
        for ticket in tickets.iter().filter(|ticket| live(ticket)) {
            let report = latest_ticket_report(state, ticket).await?;
            let next = json!({ "action": "get", "requirement_id": id, "offset": row["tickets"].as_array().unwrap().len() });
            let mut summary = ticket_summary(state, ticket, report.as_ref(), &targets);
            note_fast_unsent(state, ticket, &mut summary).await?;
            if let Some(remote) = crate::remote_dispatch::brief(state, ticket).await? {
                summary["remote"] = remote;
            }
            row["tickets"].as_array_mut().unwrap().push(summary);
            if serialized_size(&row) > 7_500 {
                row["tickets"].as_array_mut().unwrap().pop();
                row["truncated"] = json!(true);
                row["next"] = next;
                break;
            }
        }
        let next = json!({ "action": "list", "include_done": include_done, "offset": index });
        if !push_query_row(&mut view, "requirements", row, next) {
            break;
        }
    }
    Ok(view)
}

async fn brain_ticket_summary(
    state: &AppState,
    ticket: &Ticket,
    keys: &HashMap<TicketId, String>,
    targets: &HashMap<TicketId, tendly_domain::IntegrationTarget>,
) -> Result<Value, ApiError> {
    let report = latest_ticket_report(state, ticket).await?;
    let mut row = ticket_view(state, ticket, keys, targets);
    let risk = ticket.risk();
    row["risk"] = json!({
        "tier": risk.tier,
        "source": risk.source,
    });
    row["task"] = json!(preview(&ticket.task));
    row["task_chars"] = json!(ticket.task.chars().count());
    let mut conditions = ticket.acceptance.clone();
    normalize_conditions(&mut conditions, CheckTarget::Ticket(ticket.id));
    row["acceptance"] = acceptance_preview(&conditions);
    row["last_report"] =
        ticket_summary(state, ticket, report.as_ref(), targets)["last_report"].clone();
    if let Some(session) = ticket.session_id
        && let Some(worker) = db(state, move |store| store.get_session(session)).await?
    {
        row["checkout_path"] = json!(worker.checkout_path);
        row["checkout_branch"] = json!(worker.checkout_branch);
    }
    row["quota_reserve"] = json!(
        crate::quota_reserve::for_ticket(state, ticket, &crate::scheduler::settings(state), false)
            .await?
    );
    let observation = match ticket.session_id {
        Some(id) => crate::worker_watchdog::observation(state, id).await,
        None => crate::worker_watchdog::Observation::default(),
    };
    row["last_progress_at"] = json!(observation.last_progress);
    row["watchdog_warning"] = json!(observation.warning.as_deref().map(preview));
    if serialized_size(&row) > 6_000 {
        row = ticket_summary(state, ticket, report.as_ref(), targets);
        row["task"] = json!(preview(&ticket.task));
        row["task_chars"] = json!(ticket.task.chars().count());
        row["acceptance"] = acceptance_outcomes(&conditions);
        row["last_progress_at"] = json!(observation.last_progress);
        row["watchdog_warning"] = json!(observation.warning.as_deref().map(preview));
        row["truncated"] = json!(true);
        row["details"] = json!({ "action": "get", "ticket_id": ticket.id, "fields": ["details"] });
    }
    note_fast_unsent(state, ticket, &mut row).await?;
    if let Some(remote) = crate::remote_dispatch::brief(state, ticket).await? {
        row["remote"] = remote;
    }
    Ok(row)
}

async fn brain_get(
    state: &AppState,
    brain: SessionId,
    requirement_id: Option<RequirementId>,
    ticket_id: Option<TicketId>,
    fields: Vec<DetailField>,
    offset: usize,
) -> Result<Value, ApiError> {
    let id = match (requirement_id, ticket_id) {
        (Some(id), _) => id,
        (None, Some(ticket)) => ticket_record(state, ticket).await?.requirement_id,
        (None, None) => return Err(ApiError::bad("get takes requirement_id or ticket_id")),
    };
    let (mut requirement, tickets) = owned(state, brain, id).await?;
    let targets = db(state, move |store| store.integration_review_targets(brain)).await?;
    let selected = ticket_id
        .map(|id| {
            tickets
                .iter()
                .find(|ticket| ticket.id == id)
                .ok_or_else(|| ApiError::missing("Ticket"))
        })
        .transpose()?;
    normalize_conditions(&mut requirement.acceptance, CheckTarget::Requirement(id));
    let keys = tickets
        .iter()
        .map(|ticket| (ticket.id, ticket.key.clone()))
        .collect();

    if !fields.is_empty() {
        let mut ticket_conditions = selected.map(|ticket| ticket.acceptance.clone());
        if let (Some(ticket), Some(conditions)) = (selected, &mut ticket_conditions) {
            normalize_conditions(conditions, CheckTarget::Ticket(ticket.id));
        }
        let conditions = ticket_conditions
            .as_deref()
            .unwrap_or(&requirement.acceptance);
        let mut view = json!({
            "requirement_id": id,
            "brain_session_id": brain,
        });
        if let Some(ticket) = selected {
            view["ticket_id"] = json!(ticket.id);
            view["session_id"] = json!(ticket.session_id);
        }
        for field in fields {
            match field {
                DetailField::Task => {
                    let ticket =
                        selected.ok_or_else(|| ApiError::bad("task requires ticket_id"))?;
                    view["task"] = json!(ticket.task);
                }
                DetailField::Report => {
                    let ticket =
                        selected.ok_or_else(|| ApiError::bad("report requires ticket_id"))?;
                    view["report"] = json!(latest_ticket_report(state, ticket).await?);
                }
                DetailField::DeliveryReport => {
                    let ticket = selected
                        .ok_or_else(|| ApiError::bad("delivery_report requires ticket_id"))?;
                    view["delivery_report"] = json!(ticket_handoff_report(state, ticket).await?);
                }
                DetailField::Acceptance => view["acceptance"] = json!(conditions),
                DetailField::AcceptanceOutput => {
                    view["acceptance_output"] = json!(
                        conditions
                            .iter()
                            .map(|condition| json!({
                                "label": condition.label, "output": condition.output,
                            }))
                            .collect::<Vec<_>>()
                    );
                }
                DetailField::Details => {
                    if let Some(ticket) = selected {
                        view["ticket"] = ticket_view(state, ticket, &keys, &targets);
                        note_fast_unsent(state, ticket, &mut view["ticket"]).await?;
                        if let Some(remote) = crate::remote_dispatch::details(state, ticket).await?
                        {
                            view["ticket"]["remote"] = remote;
                        }
                    } else {
                        view["requirement"] = json!(requirement);
                    }
                }
            }
        }
        return Ok(view);
    }

    let mut header = json!(requirement);
    header["ref"] = json!(Ref::uuid(RefKind::Requirement, id));
    header["goal"] = json!(preview(&requirement.goal));
    header["goal_chars"] = json!(requirement.goal.chars().count());
    header["acceptance"] = acceptance_preview(&requirement.acceptance);
    let mut view = json!({
        "requirement": header,
        "tickets": [],
        "progress": progress(&requirement, &tickets),
        "cancelled_count": tickets.iter().filter(|ticket| !live(ticket)).count(),
        "full_text": "Call tendly_ticket with action: get, ticket_id and fields: [task, acceptance_output, report] (select only what you need). For requirement-level text use requirement_id and fields: [details] or [acceptance_output].",
    });
    if serialized_size(&view) > 3_500 {
        view["requirement"]["acceptance"] = acceptance_outcomes(&requirement.acceptance);
        view["requirement"]["acceptance_details"] = json!({
            "action": "get", "requirement_id": id, "fields": ["acceptance"],
        });
        if serialized_size(&view) > 3_500 {
            view["progress"]
                .as_object_mut()
                .unwrap()
                .remove("critical_path");
            view["progress"].as_object_mut().unwrap().remove("off_path");
        }
    }
    let visible = tickets
        .iter()
        .filter(|ticket| selected.map_or(live(ticket), |one| one.id == ticket.id));
    for (index, ticket) in visible.enumerate().skip(offset) {
        let row = brain_ticket_summary(state, ticket, &keys, &targets).await?;
        let next = json!({ "action": "get", "requirement_id": id, "offset": index });
        if !push_query_row(&mut view, "tickets", row, next) {
            break;
        }
    }
    Ok(view)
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

async fn ticket_handoff_report(
    state: &AppState,
    ticket: &Ticket,
) -> Result<Option<AgentReport>, ApiError> {
    let (id, stage, session) = (ticket.id, ticket.stage, ticket.session_id);
    db(state, move |store| {
        if stage == TicketStage::Delivered {
            store.delivery_report(id)
        } else if let Some(session) = session {
            store.last_report_in_state(session, tendly_domain::ReportState::Ready)
        } else {
            Ok(None)
        }
    })
    .await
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
        let requirement = save_requirement(state, requirement).await?;
        crate::scheduler::notify_brain(
            state,
            requirement.brain_session_id,
            Ref::uuid(RefKind::Requirement, id),
            format!(
                "\n- Requirement \"{}\" ({}): all tickets delivered and acceptance complete.",
                requirement.title, requirement.id
            ),
        );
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
        effort,
        codex_fast,
        machine,
    } = call
    {
        let mut to = RestartInput {
            provider,
            endpoint_id,
            model,
            effort,
            codex_fast,
            session_id: None,
            machine,
        };
        let ticket = ticket_record(state, ticket_id).await?;
        owned(state, brain, ticket.requirement_id).await?;
        // A restart starts a new worker: the person's to do while paused.
        if crate::scheduler::dispatch_paused(state) {
            return Err(ApiError::conflict(format!(
                "{}; the ticket was not restarted. Restart it after dispatch resumes, or ask the person to.",
                crate::scheduler::PAUSED_START
            )));
        }
        let unchecked = check_elsewhere(state, &ticket, &mut to).await?;
        let (restarted, fast_note) =
            restart(state, ticket_id, to, "brain", RestartMode::Manual).await?;
        let mut answer = json!({
            "restarted": restarted.id, "key": restarted.key, "session_id": restarted.session_id,
            "requirement_id": restarted.requirement_id, "previous_session_id": ticket.session_id,
            "provider": restarted.provider, "endpoint_id": restarted.endpoint_id,
            "model": restarted.model, "effort": restarted.effort, "codex_fast": restarted.codex_fast, "stage": restarted.stage,
            "warning": crate::quota_reserve::ticket_warning(state, &restarted).await,
        });
        if let Some(note) = fast_note {
            answer["codex_fast_note"] = json!(note);
        }
        if let Some(note) =
            crate::remote_dispatch::restarted_note(state, &ticket, &restarted).await?
        {
            answer["machine"] = json!(restarted.machine);
            answer["note"] = json!(note);
            if unchecked.is_some() {
                answer["warning"] = json!(unchecked);
            }
        }
        return Ok(answer);
    }
    if let Call::Continue {
        ticket_id,
        message,
        resend,
    } = call
    {
        let ticket = ticket_record(state, ticket_id).await?;
        owned(state, brain, ticket.requirement_id).await?;
        if crate::scheduler::dispatch_paused(state) {
            return Err(ApiError::conflict(format!(
                "{}; the ticket does not go on. Continue it after dispatch resumes, or ask the person to.",
                crate::scheduler::PAUSED_START
            )));
        }
        let how = crate::remote_dispatch::GoOn::new(message, resend);
        return crate::remote_dispatch::go_on(state, &ticket, how).await;
    }
    if let Call::AdoptReport { ticket_id } = call {
        let ticket = ticket_record(state, ticket_id).await?;
        owned(state, brain, ticket.requirement_id).await?;
        return crate::stall::adopt_unreported(state, ticket_id, "the brain").await;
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
    if let Call::Accept {
        ticket_id,
        report_id,
    } = call
    {
        let requirement = {
            let _change = CHANGES.lock().await;
            let ticket = ticket_record(state, ticket_id).await?;
            owned(state, brain, ticket.requirement_id).await?;
            ensure_review(&ticket)?;
            if !ticket_conditions_met(&ticket) {
                return Err(ApiError::conflict(
                    "All ticket acceptance conditions must be met",
                ));
            }
            let requirement = ticket.requirement_id;
            confirm_ticket_report(state, ticket, Some(report_id)).await?;
            settle(state, requirement).await?;
            requirement
        };
        maybe_evaluate_requirement(state, requirement).await?;
        return Ok(json!({ "accepted": ticket_id, "report_id": report_id, "stage": "delivered" }));
    }
    match call {
        Call::Settle { ticket_id, reason } => {
            return settling::brain_settle(state, brain, ticket_id, reason).await;
        }
        Call::EndReview {
            ticket_id,
            ticket_ids,
        } => {
            let ids: Vec<TicketId> = ticket_id
                .into_iter()
                .chain(ticket_ids.unwrap_or_default())
                .collect();
            return settling::brain_end_review(state, brain, ids).await;
        }
        // These ask the endpoint for its models and git about branches, and
        // take the lock once they know.
        Call::Plan {
            title,
            goal,
            priority,
            acceptance,
            tickets,
        } => return plan(state, brain, title, goal, priority, acceptance, tickets).await,
        Call::Add {
            requirement_id,
            ticket,
        } => return add(state, brain, requirement_id, ticket).await,
        Call::Update { ticket_id, changes } => {
            let ticket = ticket_record(state, ticket_id).await?;
            owned(state, brain, ticket.requirement_id).await?;
            let asked = changes.codex_fast;
            let (updated, unchecked) = update(state, brain, ticket_id, changes).await?;
            let warning = match unchecked {
                Some(unchecked) => Some(unchecked),
                None => crate::quota_reserve::ticket_warning(state, &updated).await,
            };
            let mut answer =
                json!({ "updated": updated.id, "stage": updated.stage, "warning": warning });
            if let Some(note) = fast_note(&ticket, &updated, asked) {
                answer["codex_fast"] = json!(updated.codex_fast);
                answer["codex_fast_note"] = json!(note);
            }
            return Ok(answer);
        }
        _ => {}
    }
    let _change = CHANGES.lock().await;
    match call {
        Call::Plan { .. } | Call::Add { .. } | Call::Update { .. } => {
            Err(ApiError::internal("planning is handled before the lock"))
        }
        Call::Restart { .. } => Err(ApiError::internal("restart is handled before the lock")),
        Call::Continue { .. } => Err(ApiError::internal("continue is handled before the lock")),
        Call::AdoptReport { .. } => Err(ApiError::internal(
            "adopt_report is handled before the lock",
        )),
        Call::Cancel { .. } => Err(ApiError::internal("cancel is handled before the lock")),
        Call::Accept { .. } => Err(ApiError::internal("accept is handled before the lock")),
        Call::Settle { .. } | Call::EndReview { .. } => {
            Err(ApiError::internal("settle is handled before the lock"))
        }
        Call::List {
            include_done,
            offset,
        } => brain_list(state, brain, include_done, offset).await,
        Call::Object {
            reference,
            detail,
            events,
        } => object_view(state, brain, reference, detail, events).await,
        Call::Get {
            requirement_id,
            ticket_id,
            fields,
            offset,
        } => brain_get(state, brain, requirement_id, ticket_id, fields, offset).await,
    }
}

/// Whether a ticket called `key` may join this requirement.
fn may_add(requirement: &Requirement, existing: &[Ticket], key: &str) -> Result<(), ApiError> {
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
    if existing.iter().any(|t| t.key == key.trim()) {
        return Err(ApiError::bad(format!(
            "The requirement already has a ticket {key}"
        )));
    }
    Ok(())
}

async fn add(
    state: &AppState,
    brain: SessionId,
    requirement_id: RequirementId,
    input: TicketInput,
) -> Result<Value, ApiError> {
    let (requirement, existing) = owned(state, brain, requirement_id).await?;
    may_add(&requirement, &existing, &input.key)?;
    if input.depends_on.iter().any(|key| key == input.key.trim()) {
        return Err(ApiError::bad("A ticket cannot depend on itself"));
    }
    let keys = input.depends_on.clone();
    let (mut created, unchecked) = new_ticket(state, input, "brain", &mut Hosts::new()).await?;
    let _change = CHANGES.lock().await;
    let (requirement, existing) = owned(state, brain, requirement_id).await?;
    may_add(&requirement, &existing, &created.key)?;
    let known: HashMap<String, TicketId> = existing.iter().map(|t| (t.key.clone(), t.id)).collect();
    let others = other_tickets(state, brain, requirement_id).await?;
    let depends_on = resolve(&keys, &known, &created.key, Uuid::nil(), &others)?;
    place_ticket(state, &requirement, &mut created, depends_on, false).await?;
    let stored = created.clone();
    db(state, move |store| store.add_ticket(&stored)).await?;
    sync_deferred_constituents(state, &created).await?;
    let (requirement, tickets) = load(state, requirement_id).await?;
    let warning = match unchecked {
        Some(unchecked) => Some(unchecked),
        None => crate::quota_reserve::ticket_warning(state, &created).await,
    };
    Ok(
        json!({ "added": created.id, "key": created.key, "stage": created.stage, "warning": warning, "progress": progress(&requirement, &tickets) }),
    )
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
    let mut drafted = Vec::with_capacity(inputs.len());
    let mut hosts = Hosts::new();
    let mut unchecked = Vec::new();
    for input in inputs {
        let keys = input.depends_on.clone();
        let (ticket, note) = new_ticket(state, input, "brain", &mut hosts).await?;
        if let Some(message) = note {
            unchecked.push(json!({"key": ticket.key, "message": message}));
        }
        drafted.push((keys, ticket));
    }
    let _change = CHANGES.lock().await;
    let others = other_tickets(state, brain, requirement.id).await?;
    let existing_targets = db(state, move |store| store.integration_review_targets(brain)).await?;
    let mut resolved = Vec::with_capacity(drafted.len());
    let mut covered_in_plan = HashSet::new();
    for (keys, mut ticket) in drafted {
        ticket.id = known[&ticket.key];
        let depends_on = resolve(&keys, &known, &ticket.key, ticket.id, &others)?;
        if ticket.integration {
            covered_in_plan.extend(depends_on.iter().copied());
        }
        resolved.push((depends_on, ticket));
    }
    let mut tickets = Vec::new();
    for (depends_on, mut ticket) in resolved {
        let defer =
            covered_in_plan.contains(&ticket.id) || existing_targets.contains_key(&ticket.id);
        place_ticket(state, &requirement, &mut ticket, depends_on, defer).await?;
        tickets.push(ticket);
    }
    acyclic(&tickets)?;
    let mut warnings = Vec::new();
    for ticket in &tickets {
        if let Some(warning) = crate::quota_reserve::ticket_warning(state, ticket).await {
            warnings.push(json!({"key": ticket.key, "message": warning}));
        }
    }
    let (stored, stored_tickets) = (requirement.clone(), tickets.clone());
    db(state, move |store| {
        store.create_plan(&stored, &stored_tickets)
    })
    .await?;
    for ticket in &tickets {
        if ticket.integration {
            sync_deferred_constituents(state, ticket).await?;
        }
    }
    let mut warnings = unchecked;
    for ticket in &tickets {
        if let Some(message) = crate::quota_reserve::ticket_warning(state, ticket).await {
            warnings.push(json!({"key": ticket.key, "message": message}));
        }
    }
    Ok(json!({
        "requirement_id": requirement.id,
        "status": requirement.status,
        "warnings": warnings,
        "tickets": tickets.iter().map(|t| json!({ "key": t.key, "id": t.id })).collect::<Vec<_>>(),
        "next": "A draft: the person approves the start in Tendly. Tell them briefly what you planned; the plan itself is shown to them.",
    }))
}

/// A ticket with a brain's changes to what it is, checked against its endpoint
/// and repository; the rest of [`update`] is about the ledger around it.
struct Revised {
    ticket: Ticket,
    deliverable_changed: bool,
    push_targets_changed: bool,
    acceptance_changed: bool,
    has_code_changes: bool,
    /// What could not be checked on the machine it names.
    unchecked: Option<String>,
}

/// May take a while: call it without [`CHANGES`].
async fn revise(
    state: &AppState,
    mut ticket: Ticket,
    changes: Changes,
) -> Result<Revised, ApiError> {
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
    let before = ticket.clone();
    let previous_executor = (ticket.provider, ticket.endpoint_id);
    // Named again, even as it was: that machine may answer now.
    let executor_named =
        changes.machine.is_some() || changes.provider.is_some() || changes.endpoint_id.is_some();
    if let Some(named) = changes.machine {
        ticket.machine = crate::app::optional(Some(named))
            .map(|named| crate::peers::ticket_machine(state, &named))
            .transpose()?;
    }
    let moved = ticket.machine != before.machine;
    if moved {
        // Queued again after a worker had it: its worktree is where it was.
        if ticket.session_id.is_some() || !ticket.restarts.is_empty() {
            return Err(ApiError::conflict(format!(
                "Ticket {} has started, so an update cannot change its machine; restart it with the machine it is to go on on",
                ticket.key
            )));
        }
        // An endpoint is one machine's: a new machine needs its own named.
        if changes.endpoint_id.is_none() {
            ticket.endpoint_id = None;
        }
    }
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
    let routing_changed = changes.fallback_endpoints.is_some() || changes.providers.is_some();
    if let Some(endpoints) = changes.fallback_endpoints {
        ticket.routing.fallback_endpoints = endpoints;
    }
    if let Some(providers) = changes.providers {
        ticket.routing.providers = (!providers.is_empty()).then_some(providers);
    }
    let executor_changed = moved || previous_executor != (ticket.provider, ticket.endpoint_id);
    if ticket.machine.is_none() && (routing_changed || executor_changed) {
        validate_routing(state, &ticket).await?;
    }
    let executor_asked = executor_changed
        || changes.model.is_some()
        || changes.effort.is_some()
        || changes.codex_fast.is_some();
    if executor_asked {
        if executor_changed || changes.model.is_some() {
            ticket.model = crate::app::optional(changes.model);
        }
        if executor_changed || changes.effort.is_some() {
            ticket.effort = crate::app::optional(changes.effort);
        }
    }
    if ticket.machine.is_some() {
        // Its endpoint is looked up there, below, once the rest is known.
        ticket.codex_fast = fast_there(changes.codex_fast)?;
    } else if executor_asked {
        let profile = planned_endpoint(
            state,
            ticket.endpoint_id,
            ticket.provider,
            &ticket.key,
            ticket.model.as_deref(),
            ticket.routing.providers.is_some()
                || ticket
                    .routing
                    .fallback_endpoints
                    .as_ref()
                    .is_some_and(|ids| !ids.is_empty()),
        )
        .await?;
        crate::ticket_models::validate(
            state,
            &profile,
            ticket.model.as_deref(),
            ticket.effort.as_deref(),
        )
        .await?;
        ticket.codex_fast = crate::ticket_models::speed(
            state,
            &profile,
            ticket.model.as_deref(),
            changes.codex_fast,
            !executor_changed && ticket.codex_fast,
        )
        .await?;
    }
    let deliverable_changed = changes
        .deliverable
        .is_some_and(|value| value != ticket.deliverable);
    if let Some(deliverable) = changes.deliverable {
        if changes.acceptance.is_none() && deliverable != ticket.deliverable {
            ticket.acceptance = Acceptance::defaults(deliverable);
        }
        ticket.deliverable = deliverable;
    }
    if let Some(isolated) = changes.isolated {
        ticket.isolated = isolated;
    }
    if changes.base.is_some() {
        ticket.base = ticket_base(changes.base)?;
    }
    let push_targets_changed = changes
        .push_to
        .as_ref()
        .is_some_and(|targets| *targets != ticket.push_to);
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
    let acceptance_changed = changes.acceptance.is_some();
    if let Some(acceptance) = changes.acceptance {
        let mut revised = conditions(Some(acceptance), Vec::new())?;
        let mut prior = std::mem::take(&mut ticket.acceptance);
        for condition in &mut revised {
            if let Some(index) = prior.iter().position(|previous| {
                previous.label == condition.label
                    && previous.check == condition.check
                    && previous.workspace == condition.workspace
            }) {
                condition.id = prior.swap_remove(index).id;
            }
        }
        ticket.acceptance = revised;
    }
    if changes.review.is_some() {
        ticket.review = changes.review;
    }
    if let Some(integration) = changes.integration {
        ticket.integration = integration;
    }
    if ticket.integration && ticket.deliverable != Deliverable::Code {
        return Err(ApiError::bad(
            "Only a code ticket can be an integration ticket",
        ));
    }
    machine_change(&before, &ticket)?;
    let unchecked = if executor_asked || executor_named {
        check_machine(state, &ticket, &mut Hosts::new()).await?
    } else {
        None
    };
    let has_code_changes = ticket_has_code_changes(state, &ticket).await;
    Ok(Revised {
        unchecked,
        ticket,
        deliverable_changed,
        push_targets_changed,
        acceptance_changed,
        has_code_changes,
    })
}

async fn update(
    state: &AppState,
    brain: SessionId,
    id: TicketId,
    changes: Changes,
) -> Result<(Ticket, Option<String>), ApiError> {
    let (_change, before, revised) =
        lock_unmoved(state, id, |ticket| revise(state, ticket, changes.clone())).await?;
    let Revised {
        mut ticket,
        deliverable_changed,
        push_targets_changed,
        acceptance_changed,
        has_code_changes,
        unchecked,
    } = revised;
    let (_, tickets) = owned(state, brain, ticket.requirement_id).await?;
    let was_integration = before.integration;
    let integration_changed = ticket.integration != was_integration;
    let previous_depends = before.depends_on.clone();
    // The brain may raise the tier, never lower it; the rules raise it on a
    // new deliverable or push target.
    let mut risk = ticket.risk();
    let tier_before = risk.tier;
    let now = Utc::now();
    let reason = risk_reason(changes.risk_reason)?;
    if let Some(named) = changes.risk {
        if named < risk.tier {
            return Err(ApiError::bad(format!(
                "Ticket {} is {}; only the person can lower a tier",
                ticket.key,
                risk.tier.as_str()
            )));
        }
        if named > risk.tier {
            risk.raise(
                named,
                RiskSource::Brain,
                reason.unwrap_or_else(|| "raised by the brain".to_owned()),
                Vec::new(),
                now,
            );
        }
    }
    if deliverable_changed || push_targets_changed || ticket.risk_record.is_none() {
        risk.apply_rules(ticket.deliverable, &ticket.push_to, now);
    }
    let tier_changed = risk.tier != tier_before || ticket.risk_record.is_none();
    ticket.risk_record = Some(risk);
    machine_change(&before, &ticket)?;
    if changes.review.is_some()
        || deliverable_changed
        || acceptance_changed
        || tier_changed
        || integration_changed
    {
        let tier = ticket.tier();
        if code_review_required(
            ticket.deliverable,
            tier,
            ticket.integration,
            has_code_changes,
        ) && changes.review.is_none()
            && ticket.review == Some(false)
        {
            ticket.review = None;
        }
        let targets = db(state, move |store| store.integration_review_targets(brain)).await?;
        let defer = targets.contains_key(&ticket.id);
        configure_review(
            state,
            &mut ticket.acceptance,
            ticket.deliverable,
            ticket.review,
            tier,
            ticket.integration,
            defer,
            has_code_changes,
        )
        .await?;
    }
    let deps_changed = changes.depends_on.is_some();
    if let Some(keys) = changes.depends_on {
        let known: HashMap<String, TicketId> =
            tickets.iter().map(|t| (t.key.clone(), t.id)).collect();
        let mut all = other_tickets(state, brain, ticket.requirement_id).await?;
        ticket.depends_on = resolve(&keys, &known, &ticket.key, ticket.id, &all)?;
        all.extend(tickets.iter().filter(|t| t.id != ticket.id).cloned());
        all.push(ticket.clone());
        acyclic(&all)?;
    }
    let saved = save_ticket(state, ticket).await?;
    if saved.machine != before.machine {
        crate::remote_dispatch::machine_changed(saved.id);
    }
    if saved.integration && (integration_changed || deps_changed) {
        sync_deferred_constituents(state, &saved).await?;
    }
    if was_integration && (integration_changed || deps_changed) {
        let removed: Vec<TicketId> = if !saved.integration {
            previous_depends
        } else {
            previous_depends
                .into_iter()
                .filter(|id| !saved.depends_on.contains(id))
                .collect()
        };
        if !removed.is_empty() {
            let _ = restore_constituent_reviews(state, brain, &removed).await?;
        }
    }
    Ok((saved, unchecked))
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
        crate::verifier::clear_budget_for_ticket(ticket.id);
        let was_integration = ticket.integration;
        let deps = ticket.depends_on.clone();
        ticket.stage = TicketStage::Cancelled;
        ticket.stall = None;
        ticket = save_ticket(state, ticket).await?;
        if was_integration && !deps.is_empty() {
            let (req, _) = load(state, ticket.requirement_id).await?;
            let to_review = restore_constituent_reviews(state, req.brain_session_id, &deps).await?;
            for dep_id in to_review {
                // Dispatched after lock release below? Wait: verifier::review waits on CHANGES.
                // So cancel_one / cancel_requirement handles review dispatch outside CHANGES!
                let _ = dep_id;
            }
        }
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
                crate::verifier::clear_budget_for_ticket(ticket.id);
                ticket.stage = TicketStage::Cancelled;
                ticket.stall = None;
                cancelled.push(save_ticket(state, ticket).await?);
            }
        }
    }
    requirement.status = RequirementStatus::Cancelled;
    let brain = requirement.brain_session_id;
    save_requirement(state, requirement).await?;
    for ticket in &cancelled {
        if ticket.integration && !ticket.depends_on.is_empty() {
            let _ = restore_constituent_reviews(state, brain, &ticket.depends_on).await?;
        }
    }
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
        let there = crate::remote_dispatch::stopped_there(state, session).await?;
        let was_running = was_running || there.as_ref().is_some_and(|(working, _)| *working);
        workers.push(json!({
            "key": ticket.key,
            "session_id": session,
            "was_running": was_running,
            "checkout_path": checkout,
            "checkout_branch": record.checkout_branch,
            "note": there.map_or_else(|| stopped_note(checkout.as_deref()), |(_, note)| note),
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

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ArchiveTickets {
    Continue,
    Cancel,
}

pub(crate) async fn is_brain(state: &AppState, id: SessionId) -> Result<bool, ApiError> {
    Ok(db(state, move |store| store.session_role(id)).await?
        == Some(tendly_domain::AgentRole::Brain))
}

async fn brain_tickets(state: &AppState, id: SessionId) -> Result<Vec<Ticket>, ApiError> {
    db(state, move |store| {
        let mut tickets = Vec::new();
        for requirement in store.requirements_of(id)? {
            tickets.extend(store.tickets_of(requirement.id)?);
        }
        Ok(tickets)
    })
    .await
}

fn active_ticket(ticket: &Ticket) -> bool {
    matches!(ticket.stage, TicketStage::Running | TicketStage::Queued)
}

async fn brain_impact(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
) -> Result<Json<Value>, ApiError> {
    if !is_brain(&state, id).await? {
        return Err(ApiError::missing("Super agent"));
    }
    let tickets = brain_tickets(&state, id).await?;
    let active = tickets
        .iter()
        .filter(|ticket| active_ticket(ticket))
        .count();
    let paths = db(&state, move |store| {
        let mut ids: HashSet<_> = store.agent_children(id)?.into_iter().collect();
        ids.insert(id);
        for ticket in tickets {
            ids.extend(ticket.session_id);
            ids.extend(
                ticket
                    .restarts
                    .into_iter()
                    .filter_map(|restart| restart.from_session_id),
            );
        }
        let mut paths = std::collections::BTreeSet::new();
        for session in ids {
            if let Some(path) = store
                .get_session(session)?
                .and_then(|session| session.checkout_path)
            {
                paths.insert(path);
            }
        }
        Ok(paths)
    })
    .await?;
    Ok(Json(
        json!({ "active_tickets": active, "worktree_paths": paths.len() }),
    ))
}

pub(crate) async fn archive_brain(
    state: &AppState,
    id: SessionId,
    archived: bool,
    action: Option<ArchiveTickets>,
) -> Result<tendly_domain::Session, ApiError> {
    // Serialize with dispatch and inbox delivery, so a queued ticket cannot
    // start halfway through cancellation or receive a wake after archiving.
    let _pass = crate::scheduler::PASS.lock().await;
    if archived {
        let cancelled = {
            let _change = CHANGES.lock().await;
            let tickets = brain_tickets(state, id).await?;
            if action.is_none() && tickets.iter().any(active_ticket) {
                return Err(ApiError::conflict(
                    "Choose how to handle running and queued tickets",
                ));
            }
            let mut cancelled = Vec::new();
            if matches!(action, Some(ArchiveTickets::Cancel)) {
                for ticket in tickets {
                    if active_ticket(&ticket) {
                        cancelled.push(cancel_ticket(state, ticket).await?);
                    } else if ticket.stage == TicketStage::Cancelled {
                        cancelled.push(ticket);
                    }
                }
            }
            cancelled
        };
        stop_workers(state, &cancelled).await?;
    }
    let session = db(state, move |store| store.set_session_archived(id, archived))
        .await?
        .ok_or_else(|| ApiError::missing("Session"))?;
    crate::scheduler::wake();
    Ok(session)
}

pub(crate) async fn delete_brain(state: &AppState, id: SessionId) -> Result<(), ApiError> {
    let _pass = crate::scheduler::PASS.lock().await;
    db(state, move |store| store.set_session_archived(id, true))
        .await?
        .ok_or_else(|| ApiError::missing("Session"))?;
    {
        let _operations = state.operations.lock().await;
        crate::session_routes::stop_session_locked(state, id).await?;
    }
    let tickets = {
        let _change = CHANGES.lock().await;
        let mut tickets = brain_tickets(state, id).await?;
        for ticket in &mut tickets {
            if active_ticket(ticket) {
                *ticket = cancel_ticket(state, ticket.clone()).await?;
            }
        }
        tickets
    };
    let previous: Vec<_> = tickets
        .iter()
        .flat_map(|ticket| {
            ticket.restarts.iter().filter_map(move |restart| {
                let session = restart.from_session_id?;
                let mut previous = ticket.clone();
                previous.session_id = Some(session);
                Some(previous)
            })
        })
        .collect();
    stop_workers(state, &tickets).await?;
    stop_workers(state, &previous).await?;
    let _operations = state.operations.lock().await;
    // A browser may have opened the conversation while workers were stopping.
    crate::session_routes::stop_session_locked(state, id).await?;
    if !db(state, move |store| store.delete_session(id)).await? {
        return Err(ApiError::missing("Session"));
    }
    crate::session_routes::forget_session(state, id);
    Ok(())
}

fn stopped_note(checkout: Option<&str>) -> String {
    match checkout {
        Some(path) => format!("Worker stopped; its work directory is kept at {path}"),
        None => "Worker stopped; its work stays in the workspace directory".to_owned(),
    }
}

/// Cancel a ticket and stop its worker.
async fn cancel_one(state: &AppState, ticket: Ticket) -> Result<Value, ApiError> {
    let was_integration = ticket.integration;
    let deps = ticket.depends_on.clone();
    let cancelled = {
        let _change = CHANGES.lock().await;
        cancel_ticket(state, ticket).await?
    };
    if was_integration {
        for dep_id in deps {
            if let Some(dep) = db(state, move |store| store.ticket(dep_id)).await?
                && dep.stage == TicketStage::Review
                && dep
                    .acceptance
                    .iter()
                    .any(|c| c.check == AcceptanceCheck::Review && !c.met)
            {
                crate::verifier::review(state, dep_id).await;
            }
        }
    }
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
    for ticket in &cancelled {
        if ticket.integration {
            for &dep_id in &ticket.depends_on {
                if let Some(dep) = db(state, move |store| store.ticket(dep_id)).await?
                    && dep.stage == TicketStage::Review
                    && dep
                        .acceptance
                        .iter()
                        .any(|c| c.check == AcceptanceCheck::Review && !c.met)
                {
                    crate::verifier::review(state, dep_id).await;
                }
            }
        }
    }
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
            "/api/orchestrator/tickets/{id}/settle",
            post(settling::settle_route),
        )
        .route(
            "/api/orchestrator/tickets/end-review",
            post(settling::end_review_route),
        )
        .route(
            "/api/orchestrator/tickets/{id}/risk",
            axum::routing::put(set_risk),
        )
        .route(
            "/api/orchestrator/requirements/{id}/emergency-release",
            post(emergency_release),
        )
        .route(
            "/api/orchestrator/tickets/{id}/acceptance/{index}",
            post(check_ticket),
        )
        .route(
            "/api/orchestrator/tickets/{id}/recheck",
            post(recheck_ticket),
        )
        .route(
            "/api/orchestrator/tickets/{id}/review/switch-endpoint",
            post(switch_review_endpoint),
        )
        .route(
            "/api/orchestrator/tickets/{id}/cancel",
            post(cancel_ticket_route),
        )
        .route("/api/orchestrator/tickets/{id}/retry", post(retry_route))
        .route(
            "/api/orchestrator/tickets/{id}/adopt-report",
            post(adopt_report_route),
        )
        .route(
            "/api/orchestrator/tickets/{id}/executor",
            axum::routing::put(set_executor),
        )
        .route(
            "/api/orchestrator/tickets/{id}/restart",
            post(restart_route),
        )
        .route(
            "/api/orchestrator/tickets/{id}/continue",
            post(continue_route),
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
        .route("/api/orchestrator/brains/{id}/impact", get(brain_impact))
        .route(
            "/api/orchestrator/brains/{id}/objects/{reference}",
            get(get_object),
        )
        .route(
            "/api/orchestrator/brains/{id}/recent-refs",
            get(recent_refs),
        )
        .route(
            "/api/orchestrator/brains/{id}/messages/{message}/withdraw",
            post(withdraw_message),
        )
        .route(
            "/api/orchestrator/settings",
            get(get_settings).put(put_settings),
        )
}

#[derive(Deserialize)]
struct ObjectQuery {
    #[serde(default)]
    detail: bool,
    #[serde(default)]
    events: usize,
}

async fn get_object(
    State(state): State<AppState>,
    Path((brain, reference)): Path<(SessionId, String)>,
    Query(query): Query<ObjectQuery>,
) -> Result<Json<Value>, ApiError> {
    let reference = reference.parse::<Ref>().map_err(ApiError::bad)?;
    Ok(Json(
        object_view(&state, brain, reference, query.detail, query.events).await?,
    ))
}

/// The composer's "recently mentioned" candidates (docs/super-agent.md, 聊天框候选):
/// the last three requirements or tickets the person sent a message to from
/// this brain, with their current name and state. Read-only; no model.
async fn recent_refs(
    State(state): State<AppState>,
    Path(brain): Path<SessionId>,
) -> Result<Json<Value>, ApiError> {
    let refs = db(&state, move |store| {
        let mut out = Vec::new();
        for (reference, at) in store.recent_person_targets(brain, 3)? {
            if let Some(object) = store.object(&reference)? {
                out.push(json!({ "ref": reference, "at": at, "name": object.name, "state": object.state }));
            }
        }
        Ok(out)
    })
    .await?;
    Ok(Json(json!({ "refs": refs })))
}

/// Takes back a message the person sent from this brain's composer while
/// Tendly still holds it (queued or parked; docs/super-agent.md, 投递提示规则).
/// One already handed to a worker stays delivered: `withdrawn` is false and
/// `delivery` says where it ended.
async fn withdraw_message(
    State(state): State<AppState>,
    Path((brain, message)): Path<(SessionId, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    let reference = Ref::uuid(RefKind::Message, message);
    // Held messages are delivered under this lock, so none goes out mid-withdrawal.
    let _guard = state.operations.lock().await;
    let delivery = db(&state, move |store| {
        if !store.object_owned_by(&reference, brain)? {
            return Ok(None);
        }
        store.withdraw_message(&reference)
    })
    .await?
    .ok_or_else(|| ApiError::missing("Message"))?;
    Ok(Json(json!({
        "message_id": message,
        "withdrawn": delivery == "withdrawn",
        "delivery": delivery,
    })))
}

async fn object_view(
    state: &AppState,
    brain: SessionId,
    reference: Ref,
    detail: bool,
    events: usize,
) -> Result<Value, ApiError> {
    let view = db(state, move |store| {
        if !store.object_owned_by(&reference, brain)? {
            return Ok(None);
        }
        let Some(object) = store.object(&reference)? else {
            return Ok(None);
        };
        let mut result = json!({"object": object});
        if detail {
            result["event"] = json!(store.object_event(&reference)?);
            if reference.kind == RefKind::Message {
                result["message"] = json!(store.message_status(&reference)?);
            } else if reference.kind == RefKind::Report
                && let Ok(id) = reference.id.parse::<i64>()
            {
                result["report"] = json!(store.report(id)?);
            }
        }
        if events != 0 {
            let mut envelopes = store.object_events(&reference, events)?;
            // Request larger payloads by their exact event reference.
            for event in &mut envelopes {
                event.payload = Value::Null;
            }
            result["events"] = json!(envelopes);
        }
        Ok(Some(result))
    })
    .await?
    .ok_or_else(|| ApiError::missing("Object"))?;
    Ok(view)
}

#[derive(Deserialize)]
struct ListQuery {
    brain_session_id: SessionId,
    /// The panel's list: no long text, finished requirements without their
    /// per-ticket lookups (see `listing`).
    #[serde(default)]
    brief: bool,
}

async fn list_requirements(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let brain = query.brain_session_id;
    if query.brief {
        let views = listing::brief_list(&state, brain).await?;
        return Ok(Json(json!({ "requirements": views })));
    }
    let requirements = db(&state, move |store| store.requirements_of(brain)).await?;
    let shared = SharedReads::load(&state, brain).await?;
    let mut views = Vec::new();
    for requirement in requirements {
        let id = requirement.id;
        let tickets = db(&state, move |store| store.tickets_of(id)).await?;
        views.push(person_view_with(&state, &requirement, &tickets, &shared).await?);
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

/// Try a queued ticket's start again now, without waiting out the backoff.
async fn retry_route(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
) -> Result<Json<Value>, ApiError> {
    let ticket = ticket_record(&state, id).await?;
    if ticket.stage != TicketStage::Queued {
        return Err(ApiError::conflict(format!(
            "Ticket {} is not waiting to start",
            ticket.key
        )));
    }
    crate::scheduler::retry_now(id);
    let (requirement, tickets) = load(&state, ticket.requirement_id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecutorInput {
    provider: String,
    /// Required: there is no default endpoint.
    #[serde(default)]
    endpoint_id: Option<Uuid>,
    model: Option<String>,
    effort: Option<String>,
    codex_fast: Option<bool>,
}

/// Change the endpoint or its model and depth overrides before dispatch.
async fn set_executor(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
    Json(input): Json<ExecutorInput>,
) -> Result<Json<Value>, ApiError> {
    let (_change, before, (ticket, unchecked)) = lock_unmoved(&state, id, |ticket| {
        with_executor(&state, ticket, input.clone())
    })
    .await?;
    let fast_note = fast_note(&before, &ticket, input.codex_fast);
    let requirement = ticket.requirement_id;
    db(&state, move |store| store.update_ticket(&ticket)).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement).await?;
    let mut view = person_view(&state, &requirement, &tickets).await?;
    if let Some(unchecked) = unchecked {
        view["warning"] = json!(unchecked);
    }
    if let Some(note) = fast_note {
        view["codex_fast_note"] = json!(note);
    }
    Ok(Json(view))
}

/// The ticket with this executor, checked against the endpoint. May wait for
/// its model list: call it without [`CHANGES`].
async fn with_executor(
    state: &AppState,
    mut ticket: Ticket,
    input: ExecutorInput,
) -> Result<(Ticket, Option<String>), ApiError> {
    if !matches!(ticket.stage, TicketStage::Draft | TicketStage::Queued) {
        return Err(ApiError::conflict(format!(
            "Ticket {} has started; restart it to run it elsewhere",
            ticket.key
        )));
    }
    let provider = provider(&input.provider)?;
    let changed = (ticket.provider, ticket.endpoint_id) != (provider, input.endpoint_id);
    if changed || input.model.is_some() {
        ticket.model = crate::app::optional(input.model);
    }
    if changed || input.effort.is_some() {
        ticket.effort = crate::app::optional(input.effort);
    }
    if ticket.machine.is_some() {
        ticket.codex_fast = fast_there(input.codex_fast)?;
        ticket.provider = provider;
        ticket.endpoint_id = input.endpoint_id;
        ticket.updated_at = chrono::Utc::now();
        let unchecked = check_machine(state, &ticket, &mut Hosts::new()).await?;
        return Ok((ticket, unchecked));
    }
    let profile = check_endpoint(
        state,
        input.endpoint_id,
        provider,
        &ticket.key,
        ticket.model.as_deref(),
    )
    .await?;
    crate::ticket_models::validate(
        state,
        &profile,
        ticket.model.as_deref(),
        ticket.effort.as_deref(),
    )
    .await?;
    ticket.codex_fast = crate::ticket_models::speed(
        state,
        &profile,
        ticket.model.as_deref(),
        input.codex_fast,
        !changed && ticket.codex_fast,
    )
    .await?;
    ticket.provider = provider;
    ticket.endpoint_id = input.endpoint_id;
    ticket.updated_at = chrono::Utc::now();
    Ok((ticket, None))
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
    effort: Option<String>,
    codex_fast: Option<bool>,
    /// The worker the person saw stopped. When the ticket has another one by
    /// now, an earlier click already did this and nothing more is started.
    #[serde(default)]
    session_id: Option<SessionId>,
    /// The machine to go on on, by name or id; empty for this one. A ticket
    /// that has a machine is only restarted with it named.
    #[serde(default)]
    machine: Option<String>,
}

impl RestartInput {
    /// The machine named, if one is.
    fn target(&self, state: &AppState) -> Result<Option<Uuid>, ApiError> {
        crate::app::optional(self.machine.clone())
            .map(|named| crate::peers::ticket_machine(state, &named))
            .transpose()
    }
}

/// The ticket as it is to go on on the machine a restart names, by the same
/// rules as one planned for it. Not whether that machine takes it.
fn moved_to(ticket: &Ticket, to: &RestartInput, machine: Uuid) -> Result<Ticket, ApiError> {
    let mut next = ticket.clone();
    next.machine = Some(machine);
    if let Some(name) = to.provider.as_deref() {
        next.provider = provider(name)?;
    }
    let same = next.machine == ticket.machine && next.provider == ticket.provider;
    next.endpoint_id = to.endpoint_id.or(ticket.endpoint_id.filter(|_| same));
    if next.endpoint_id.is_none() {
        return Err(ApiError::bad(
            "Name an endpoint_id of the machine the ticket goes on on: an endpoint belongs to one machine and one client",
        ));
    }
    next.model = crate::app::optional(to.model.clone());
    next.effort = crate::app::optional(to.effort.clone());
    next.codex_fast = fast_there(to.codex_fast)?;
    if let Some(why) = machine_refusal(&next) {
        return Err(ApiError::bad(why));
    }
    Ok(next)
}

/// Check a restart on another machine with that machine, as planning does.
/// That may take a while, so it is done before [`restart`], which holds the
/// scheduler up. `Some` says what could not be checked.
async fn check_elsewhere(
    state: &AppState,
    ticket: &Ticket,
    to: &mut RestartInput,
) -> Result<Option<String>, ApiError> {
    let Some(machine) = to.target(state)? else {
        return Ok(None);
    };
    to.machine = Some(machine.to_string());
    let next = moved_to(ticket, to, machine)?;
    check_machine(state, &next, &mut Hosts::new()).await
}

/// Tickets being restarted now: one restart of a ticket at a time.
static RESTARTING: StdMutex<Option<HashSet<TicketId>>> = StdMutex::new(None);

pub(crate) fn restarting(id: TicketId) -> bool {
    RESTARTING
        .lock()
        .expect("restarting")
        .as_ref()
        .is_some_and(|all| all.contains(&id))
}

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
/// and the model and effort use the destination configuration when omitted.
pub(crate) async fn resume_restart(
    state: &AppState,
    ticket: &Ticket,
) -> Result<SessionId, ApiError> {
    let (restarted, _) = restart(
        state,
        ticket.id,
        RestartInput {
            provider: None,
            endpoint_id: ticket.endpoint_id,
            model: ticket.model.clone(),
            effort: ticket.effort.clone(),
            codex_fast: None,
            session_id: None,
            machine: None,
        },
        "scheduler",
        RestartMode::Queued,
    )
    .await?;
    restarted
        .session_id
        .ok_or_else(|| ApiError::internal("Restart has no worker"))
}

/// The speed a restart gives a ticket, worked out before the lock from the
/// ticket as it was then. The worker it replaces can be given another in the
/// meantime, and that was answered as saved.
#[derive(Clone, Copy)]
struct RestartFast {
    /// What the restart itself asks for.
    asked: Option<bool>,
    was: bool,
    /// Whether Fast may go along: asked for, or kept on the same endpoint.
    carries: bool,
}

impl RestartFast {
    /// The speed to save, where the ticket has `current` under the lock. One
    /// saved meanwhile stands, except that Fast never overrides a Standard
    /// this restart asks for.
    fn now(self, current: bool) -> bool {
        match self.asked {
            Some(asked) if current == self.was || !asked => asked,
            _ => current && self.carries,
        }
    }
}

enum RestartMode<'a> {
    Manual,
    Queued,
    Check {
        reason: String,
    },
    Automatic {
        expected: &'a Ticket,
        reason: String,
    },
}

/// Restart a worker automatically when a waiting question's read-only check
/// succeeded after the previous worker stopped or exited.
pub(crate) async fn check_restart(
    state: &AppState,
    ticket: &Ticket,
    check_run: &str,
) -> Result<Ticket, ApiError> {
    let _pass = crate::scheduler::PASS.lock().await;
    if crate::scheduler::dispatch_paused(state) {
        return Err(ApiError::conflict(crate::scheduler::PAUSED_START));
    }
    let current = ticket_record(state, ticket.id).await?;
    if current.stage != TicketStage::Running || current.session_id != ticket.session_id {
        return Ok(current);
    }
    if current
        .session_id
        .is_some_and(|session| crate::agent::live(state, session))
    {
        return Ok(current);
    }
    let same_endpoint = if let Some(endpoint_id) = current.endpoint_id {
        crate::stall::held(endpoint_id).is_none()
            && crate::endpoint_usability::require(
                state,
                Some(endpoint_id),
                current.provider,
                current.model.as_deref(),
            )
            .await
            .is_ok()
    } else {
        false
    };
    let to = if same_endpoint {
        RestartInput {
            provider: None,
            endpoint_id: current.endpoint_id,
            model: current.model.clone(),
            effort: current.effort.clone(),
            codex_fast: None,
            session_id: None,
            machine: None,
        }
    } else {
        let limits = crate::scheduler::settings(state);
        let Some(profile) =
            crate::scheduler::next_worker_endpoint(state, &current, &limits, current.endpoint_id)
                .await?
        else {
            return Err(ApiError::conflict(
                "No eligible endpoint is available to restart the worker after its automatic check succeeded",
            ));
        };
        RestartInput {
            provider: Some(profile.provider.as_str().to_owned()),
            endpoint_id: Some(profile.id),
            model: None,
            effort: None,
            codex_fast: None,
            session_id: None,
            machine: None,
        }
    };
    restart(
        state,
        current.id,
        to,
        "scheduler",
        RestartMode::Check {
            reason: format!("Automatic check `{check_run}` succeeded while the worker was gone"),
        },
    )
    .await
    .map(|(ticket, _)| ticket)
}

pub(crate) async fn automatic_restart(
    state: &AppState,
    ticket: &Ticket,
    profile: &tendly_domain::EndpointProfile,
    reason: String,
) -> Result<Ticket, ApiError> {
    restart(
        state,
        ticket.id,
        RestartInput {
            provider: Some(profile.provider.as_str().into()),
            endpoint_id: Some(profile.id),
            model: None,
            effort: None,
            codex_fast: None,
            session_id: None,
            machine: None,
        },
        "automatic",
        RestartMode::Automatic {
            expected: ticket,
            reason,
        },
    )
    .await
    .map(|(ticket, _)| ticket)
}

/// What a worker is told of the work it takes over when the person sent it
/// back. Their own message reaches it as its next turn.
pub(crate) fn rework_brief(ticket: &Ticket, message_waits: bool) -> String {
    let mut text = " The person sent the work back for changes, so that ready report, its review and its confirmations no longer count: report ready again when the changes are made and committed, and the checks and the review run again.".to_owned();
    let blockers: Vec<&str> = ticket
        .acceptance
        .iter()
        .filter_map(|condition| condition.review_retry.as_ref()?.rounds.last())
        .filter(|round| round.verdict == tendly_domain::Verdict::Blocking)
        .flat_map(|round| round.issues.iter().map(String::as_str))
        .collect();
    if !blockers.is_empty() {
        text.push_str(&format!(
            "\nThe last review found these blocking items:\n- {}",
            blockers.join("\n- ")
        ));
    }
    if message_waits {
        text.push_str("\nThe person's message saying what to change is your next message. In this turn only look at where the work stands: change nothing, do not report ready, report progress and end the turn.");
    }
    text
}

/// Whether a worker reported its ticket ready, and whether a message of the
/// person's waits for whoever has the ticket next.
pub(crate) async fn handed_over(
    state: &AppState,
    ticket: TicketId,
    session: SessionId,
) -> Result<(bool, bool), ApiError> {
    db(state, move |store| {
        let ready = store.last_report_in_state(session, tendly_domain::ReportState::Ready)?;
        let target = Ref::uuid(RefKind::Ticket, ticket);
        let waits = store
            .pending_messages(Some(&target), 4096)?
            .iter()
            .any(|message| message.refs.source_ref == Ref::person());
        Ok((ready.is_some(), waits))
    })
    .await
}

/// With the ticket, what is to be said if it lost its Fast by this.
async fn restart(
    state: &AppState,
    id: TicketId,
    to: RestartInput,
    by: &str,
    mode: RestartMode<'_>,
) -> Result<(Ticket, Option<&'static str>), ApiError> {
    let dispatching = !matches!(mode, RestartMode::Manual);
    // The scheduler already holds PASS while resuming a queued worker.
    let _pass = if dispatching {
        None
    } else {
        Some(crate::scheduler::PASS.lock().await)
    };
    let _claim = {
        let mut all = RESTARTING.lock().expect("restarting");
        if !all.get_or_insert_with(HashSet::new).insert(id) {
            return Err(ApiError::conflict("That ticket is being restarted already"));
        }
        RestartClaim(id)
    };
    // A review being dispatched must not start on work that is sent back.
    let review_dispatch = if by == "person" {
        Some(crate::verifier::ReviewDispatch::wait(id).await)
    } else {
        None
    };
    let mut ticket = ticket_record(state, id).await?;
    if ticket.machine.is_some() && to.machine.is_none() {
        return Err(ApiError::conflict(crate::remote_dispatch::NO_RESTART));
    }
    // The other machine is told to stop its worker once the ticket is saved:
    // nothing here waits for it, and what it still reports does not count.
    let target = to.target(state)?;
    let elsewhere = ticket.machine.is_some() || target.is_some();
    // The person sends handed-over work back to a worker that has stopped;
    // one that still runs takes their message as it is.
    let rework = ticket.stage == TicketStage::Review;
    // Fixed sentences: the page translates them.
    match ticket.stage {
        TicketStage::Running => {}
        TicketStage::Review if by != "person" => {
            return Err(ApiError::conflict(
                "The ticket is waiting for acceptance; only the person sends it back to a stopped worker.",
            ));
        }
        TicketStage::Review
            if to
                .session_id
                .is_none_or(|seen| Some(seen) == ticket.session_id)
                && ticket
                    .session_id
                    .is_some_and(|session| crate::agent::live(state, session)) =>
        {
            return Err(ApiError::conflict(
                "The ticket's worker is still running; send it a message instead of restarting it.",
            ));
        }
        TicketStage::Review
            if ticket.machine.is_some()
                && crate::remote_dispatch::at_work(state, &ticket).await? =>
        {
            return Err(ApiError::conflict(
                "The ticket's worker is still running; send it a message instead of restarting it.",
            ));
        }
        TicketStage::Review => {}
        // Restarted before, and still to be sent out: somewhere else, then.
        TicketStage::Queued
            if elsewhere && (ticket.session_id.is_some() || !ticket.restarts.is_empty()) => {}
        TicketStage::Draft | TicketStage::Queued => {
            return Err(ApiError::conflict(
                "The ticket is not started yet or is queued; there is no worker to restart.",
            ));
        }
        TicketStage::Delivered | TicketStage::Cancelled => {
            return Err(ApiError::conflict(
                "The ticket is already delivered or cancelled; its worker is not restarted.",
            ));
        }
    }
    if to
        .session_id
        .is_some_and(|seen| Some(seen) != ticket.session_id)
    {
        return Ok((ticket, None));
    }
    if let Some(machine) = target {
        return restart_elsewhere(state, ticket, to, machine, rework, review_dispatch).await;
    }
    let returns = ticket.machine.is_some();
    if returns {
        // Its endpoint is the other machine's.
        if to.endpoint_id.is_none() {
            return Err(ApiError::bad(
                "Name an endpoint_id of this machine for the ticket to go on here",
            ));
        }
        ticket.machine = None;
    }
    let (automatic, check_reason) = match mode {
        RestartMode::Automatic { expected, reason } => {
            if &ticket != expected || crate::scheduler::dispatch_paused(state) {
                return Err(ApiError::conflict(
                    "The ticket changed before automatic restart",
                ));
            }
            let Some(session) = ticket.session_id else {
                return Err(ApiError::conflict("The ticket has no worker to replace"));
            };
            if !matches!(
                crate::agent_sessions::activity(state, session),
                "idle" | "stopped"
            ) {
                return Err(ApiError::conflict("The current worker is active"));
            }
            (Some(reason), None)
        }
        RestartMode::Check { reason } => (None, Some(reason)),
        _ => (None, None),
    };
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
    let model = crate::app::optional(to.model);
    let profile = check_endpoint(state, endpoint, provider, &ticket.key, model.as_deref()).await?;
    let endpoint = profile.id;
    let hold = crate::stall::held(endpoint);
    let reserve = if dispatching {
        None
    } else {
        Some(
            crate::quota_reserve::assess(state, &profile, &crate::scheduler::settings(state), true)
                .await?,
        )
    };
    let mut queue = reserve
        .as_ref()
        .is_some_and(|reserve| reserve.below_reserve)
        // One that waits to be sent out has no slot here.
        || ticket.stage == TicketStage::Queued;
    if let Some(hold) = hold
        && !queue
    {
        return Err(ApiError::conflict(hold.reason));
    }
    let effort = crate::app::optional(to.effort);
    crate::ticket_models::validate(state, &profile, model.as_deref(), effort.as_deref()).await?;
    let codex_fast = RestartFast {
        asked: to.codex_fast,
        was: ticket.codex_fast,
        carries: crate::ticket_models::speed(
            state,
            &profile,
            model.as_deref(),
            to.codex_fast.filter(|fast| *fast),
            ticket.endpoint_id == Some(endpoint),
        )
        .await?,
    };
    let launch_effort =
        crate::ticket_models::launch_effort(state, &profile, model.as_deref(), effort.clone())
            .await;
    let previous = match ticket.session_id {
        Some(session) => db(state, move |store| store.get_session(session)).await?,
        None => None,
    };
    if automatic.is_some()
        && (crate::scheduler::dispatch_paused(state)
            || ticket_record(state, id).await? != ticket
            || previous.as_ref().is_none_or(|worker| {
                !matches!(
                    crate::agent_sessions::activity(state, worker.id),
                    "idle" | "stopped"
                )
            }))
    {
        return Err(ApiError::conflict(
            "The ticket changed before automatic restart",
        ));
    }
    // A ticket in review with no worker holds no slot. Like a repair it takes
    // any free one, held until the ticket itself counts, or it queues. Nor does
    // one that worked on another machine: it moves here as any other does.
    let reservation = if (rework || returns) && !queue {
        let _admission = state.slots.admission().await;
        let mut pool = crate::endpoint_routing::Pool::load(state).await?;
        // Its worker there stops: it does not count twice for its requirement.
        pool.elsewhere.retain(|holder| holder.id != ticket.id);
        let limits = crate::scheduler::settings(state);
        let start = if rework {
            crate::endpoint_routing::Start::Review
        } else {
            crate::endpoint_routing::Start::New
        };
        if pool.room(&limits, ticket.requirement_id, start).is_ok()
            && pool.capacity(&profile, &limits, None, start).is_ok()
        {
            Some(state.slots.reserve(crate::slots::Holder::new(
                &ticket,
                crate::slots::Work::Worker,
                Some(endpoint),
            )))
        } else {
            queue = true;
            None
        }
    } else {
        None
    };
    // It reviews what is about to change, and its verdict no longer counts.
    let reviewer = if rework {
        crate::verifier::session_of(state, &ticket, AgentRole::Reviewer).await
    } else {
        None
    };
    // One worker in a checkout at a time: the last one stops, if it runs.
    if let Some(old) = &previous
        && crate::agent::live(state, old.id)
    {
        state.chats.stop(old.id).await?;
    }
    if queue {
        let _change = CHANGES.lock().await;
        let mut current = ticket_record(state, id).await?;
        if current.stage != ticket.stage || current.session_id != ticket.session_id {
            return Err(ApiError::conflict("The ticket changed while restarting"));
        }
        let before = current.clone();
        if rework {
            reopen_for_rework(&mut current);
        }
        if current.stage == TicketStage::Queued && current.session_id.is_none() {
            current.session_id = current.restarts.last().map(|restart| restart.to_session_id);
        }
        current.stage = TicketStage::Queued;
        current.machine = None;
        current.provider = provider;
        current.endpoint_id = Some(endpoint);
        current.model = model;
        current.effort = effort;
        current.codex_fast = codex_fast.now(before.codex_fast);
        current.stall = None;
        let queued = save_ticket(state, current).await?;
        drop(_change);
        drop(review_dispatch);
        settling::stop_reviewer_session(state, &ticket, reviewer).await;
        crate::scheduler::wake();
        let note = fast_note(&before, &queued, codex_fast.asked);
        return Ok((queued, note));
    }
    let reused = previous.as_ref().and_then(|old| {
        old.checkout_path
            .clone()
            .filter(|path| std::path::Path::new(path).is_dir())
            .map(|path| crate::agent_sessions::Reused {
                path,
                branch: old.checkout_branch.clone(),
                base: old.checkout_base.clone(),
            })
    });
    let mut next = ticket.clone();
    next.provider = provider;
    next.endpoint_id = Some(endpoint);
    next.model = model.clone();
    next.effort = effort.clone();
    let reason = automatic
        .or(check_reason)
        .or_else(|| ticket.stall.as_ref().map(|stall| stall.reason.clone()));
    // A started isolated ticket whose last worker has no checkout to hand on
    // (its session was removed, or its worktree was): the new worker starts in
    // a fresh worktree, so the earlier uncommitted changes are not there.
    let checkout_lost = reused.is_none() && ticket.isolated;
    // Only a ticket sent back has a worker that reported ready; one that was
    // queued on the way still tells by it.
    let (handed_over, message_waits) = match ticket.session_id {
        Some(session) => handed_over(state, id, session).await?,
        None => (false, false),
    };
    let sent_back = if handed_over {
        rework_brief(&ticket, message_waits)
    } else {
        String::new()
    };
    let there = match ticket.session_id {
        Some(session) => crate::remote_dispatch::run_of(state, session)
            .await?
            .map(|row| crate::remote_dispatch::ran_there(&row))
            .unwrap_or_default(),
        None => String::new(),
    };
    let continuation = format!(
        "\n\nYou take over this ticket from an earlier worker that {}{}. {} Begin with git status, git log and git diff to see how far it got, then go on from there rather than starting over.{there}{sent_back}",
        if handed_over {
            "handed it over as ready and has stopped since"
        } else {
            "stopped before it was done"
        },
        reason
            .as_deref()
            .map(|reason| format!(" ({reason})"))
            .unwrap_or_default(),
        match (
            &reused,
            previous.as_ref().and_then(|old| old.checkout_path.as_ref())
        ) {
            (Some(reused), _) => format!(
                "Its work is in this checkout, {}{}.",
                reused.path,
                reused
                    .branch
                    .as_deref()
                    .map(|branch| format!(" on branch {branch}"))
                    .unwrap_or_default()
            ),
            _ if checkout_lost => "Its worktree is no longer available to Tendly, so this is a new worktree and its uncommitted changes are NOT here; its commits may still be on its branch (git branch --list 'tendly/*'). Use the progress note below.".to_owned(),
            _ => "Its work, if any, is in this directory.".to_owned(),
        }
    );
    let mut context = crate::scheduler::task_context(state, &requirement, &next).await?;
    let directory = match &reused {
        Some(reused) => Some(std::path::PathBuf::from(&reused.path)),
        None if ticket.isolated => None,
        None => crate::root(state, ticket.workspace_id).await.ok(),
    };
    context.handoff = Some(crate::progress_notes::load_handoff(state, id, directory).await);
    let prompt = crate::scheduler::task_message(&requirement, &next, &context, &continuation);
    let start = crate::agent_sessions::Start {
        provider,
        prompt,
        title: format!("{} · {}", ticket.key, ticket.title),
        isolated: reused.is_none() && ticket.isolated,
        branch: None,
        keep: true,
        endpoint_id: Some(endpoint.to_string()),
        model: model.clone(),
        effort: Some(launch_effort.unwrap_or_default()),
        ticket_git: if reused.is_none() {
            crate::ticket_git::prepare(state, &ticket).await?
        } else {
            None
        },
        checkout: reused,
    };
    let (brain_id, by) = (requirement.brain_session_id, by.to_owned());
    let from = (
        ticket.session_id,
        previous
            .as_ref()
            .map_or(ticket.provider, |session| session.provider),
        previous
            .as_ref()
            .and_then(|session| session.endpoint_profile_id)
            .or(ticket.endpoint_id),
    );
    let note = std::sync::OnceLock::new();
    let noted = &note;
    let started = crate::agent_sessions::start_in(
        state,
        ticket.workspace_id,
        start,
        None,
        None,
        |session| async move {
            db(state, move |store| {
                store.set_session_role(session, Some(tendly_domain::AgentRole::Worker))?;
                store.set_agent_parent(session, brain_id)
            })
            .await?;
            let _change = CHANGES.lock().await;
            let mut current = ticket_record(state, id).await?;
            if current.stage != ticket.stage
                || current.session_id != from.0
                || (by == "automatic" && current != ticket)
            {
                db(state, move |store| store.delete_session(session)).await?;
                return Err(ApiError::conflict("The ticket changed while restarting"));
            }
            let before = current.clone();
            current.restarts.push(tendly_domain::Restart {
                from_session_id: from.0,
                from_provider: from.1,
                from_endpoint_id: from.2,
                to_session_id: session,
                to_provider: provider,
                to_endpoint_id: Some(endpoint),
                by,
                reason,
                at: Utc::now(),
            });
            if rework {
                reopen_for_rework(&mut current);
                current.stage = TicketStage::Running;
            }
            current.session_id = Some(session);
            current.machine = None;
            current.provider = provider;
            current.endpoint_id = Some(endpoint);
            current.model = model;
            current.effort = effort;
            current.codex_fast = codex_fast.now(before.codex_fast);
            current.stall = None;
            let saved = save_ticket(state, current).await?;
            let _ = noted.set(fast_note(&before, &saved, codex_fast.asked));
            drop(_change);
            drop(review_dispatch);
            drop(reservation);
            settling::stop_reviewer_session(state, &ticket, reviewer).await;
            Ok(())
        },
    )
    .await;
    crate::scheduler::wake();
    started?;
    Ok((ticket_record(state, id).await?, note.into_inner().flatten()))
}

/// Put a ticket in the queue for another machine, or for the one it was on as
/// a new run. As with one that waits to be restarted here, it keeps the session
/// it goes on from until its new worker is there; `remote_dispatch` then does
/// the rest. Nothing is asked of any machine: the caller holds the scheduler up.
async fn restart_elsewhere(
    state: &AppState,
    ticket: Ticket,
    to: RestartInput,
    machine: Uuid,
    rework: bool,
    review_dispatch: Option<crate::verifier::ReviewDispatch>,
) -> Result<(Ticket, Option<&'static str>), ApiError> {
    moved_to(&ticket, &to, machine)?;
    let reviewer = if rework {
        crate::verifier::session_of(state, &ticket, AgentRole::Reviewer).await
    } else {
        None
    };
    // One worker at a time: the last one stops, if it runs here.
    if let Some(old) = ticket.session_id
        && crate::agent::live(state, old)
    {
        state.chats.stop(old).await?;
    }
    let (queued, note) = {
        let _change = CHANGES.lock().await;
        let current = ticket_record(state, ticket.id).await?;
        if current.stage != ticket.stage || current.session_id != ticket.session_id {
            return Err(ApiError::conflict("The ticket changed while restarting"));
        }
        let mut next = moved_to(&current, &to, machine)?;
        if rework {
            reopen_for_rework(&mut next);
        }
        next.stage = TicketStage::Queued;
        next.stall = None;
        let queued = save_ticket(state, next).await?;
        let note = fast_note(&current, &queued, to.codex_fast);
        (queued, note)
    };
    drop(review_dispatch);
    settling::stop_reviewer_session(state, &ticket, reviewer).await;
    // It is tried at once, whatever it waited for before.
    crate::scheduler::started(ticket.id);
    crate::remote_dispatch::open_gates();
    crate::scheduler::wake();
    Ok((queued, note))
}

/// The person moves a started ticket to another client, endpoint or machine.
async fn restart_route(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    // No body, or `null`: every default.
    let mut to: RestartInput = if body.iter().all(u8::is_ascii_whitespace) {
        RestartInput::default()
    } else {
        serde_json::from_slice::<Option<RestartInput>>(&body)
            .map_err(|error| ApiError::bad(error.to_string()))?
            .unwrap_or_default()
    };
    let was = ticket_record(&state, id).await?;
    let unchecked = check_elsewhere(&state, &was, &mut to).await?;
    let (ticket, fast_note) = restart(&state, id, to, "person", RestartMode::Manual).await?;
    let (requirement, tickets) = load(&state, ticket.requirement_id).await?;
    let mut view = person_view(&state, &requirement, &tickets).await?;
    if let Some(note) = crate::remote_dispatch::restarted_note(&state, &was, &ticket).await? {
        view["restart"] = json!({ "note": note, "warning": unchecked });
    }
    if let Some(note) = fast_note {
        view["codex_fast_note"] = json!(note);
    }
    Ok(Json(view))
}

/// The person goes on with a ticket whose worker on another machine was
/// interrupted, or may not have got a message.
async fn continue_route(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let how = if body.iter().all(u8::is_ascii_whitespace) {
        crate::remote_dispatch::GoOn::default()
    } else {
        serde_json::from_slice::<Option<crate::remote_dispatch::GoOn>>(&body)
            .map_err(|error| ApiError::bad(error.to_string()))?
            .unwrap_or_default()
    };
    let ticket = ticket_record(&state, id).await?;
    let continued = crate::remote_dispatch::go_on(&state, &ticket, how).await?;
    let (requirement, tickets) = load(&state, ticket.requirement_id).await?;
    let mut view = person_view(&state, &requirement, &tickets).await?;
    view["continued"] = continued;
    Ok(Json(view))
}

/// The person adopts the last reply of a worker that never reported as its
/// delivery report.
async fn adopt_report_route(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
) -> Result<Json<Value>, ApiError> {
    crate::stall::adopt_unreported(&state, id, "the person").await?;
    let ticket = ticket_record(&state, id).await?;
    let (requirement, tickets) = load(&state, ticket.requirement_id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

/// Endpoints that get no new tickets now, and until when.
async fn list_holds() -> Json<Value> {
    Json(json!({ "holds": crate::stall::holds() }))
}

/// The person says an endpoint works again.
async fn release_hold(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let cleared = db(&state, move |store| store.clear_endpoint_outcomes(id)).await?;
    let released = crate::stall::release(id) || cleared;
    if released {
        crate::scheduler::wake();
    }
    Ok(Json(json!({"released": released})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckInput {
    met: bool,
    report_id: Option<i64>,
    /// Why the person marks an automated condition met by hand: required
    /// from R2 up.
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct AcceptInput {
    /// Override any unmet automated/review conditions as manually passed by the person.
    #[serde(default)]
    force: bool,
    report_id: Option<i64>,
    /// Why the person overrides unmet conditions: required from R2 up.
    #[serde(default)]
    reason: Option<String>,
}

/// `{"met": false}` takes a tick back; no body, or `null`, sets it.
fn check_from(body: &[u8]) -> Result<CheckInput, ApiError> {
    let default = || CheckInput {
        met: true,
        report_id: None,
        reason: None,
    };
    match serde_json::from_slice::<Option<CheckInput>>(body) {
        _ if body.iter().all(u8::is_ascii_whitespace) => Ok(default()),
        Ok(input) => Ok(input.unwrap_or_else(default)),
        Err(error) => Err(ApiError::bad(error.to_string())),
    }
}

/// `{"force": true}` overrides remaining unmet conditions; empty or `null` is normal accept.
fn accept_from(body: &[u8]) -> Result<AcceptInput, ApiError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(AcceptInput::default());
    }
    match serde_json::from_slice::<Option<AcceptInput>>(body) {
        Ok(input) => Ok(input.unwrap_or_default()),
        Err(error) => Err(ApiError::bad(error.to_string())),
    }
}

/// The person marks any condition met or not. Marking a command/file/review
/// condition met records `manual = true` so overrides are visible and not
/// overwritten by an in-flight automated check.
fn tick(conditions: &mut [Acceptance], index: usize, met: bool) -> Result<(), ApiError> {
    let condition = conditions
        .get_mut(index)
        .ok_or_else(|| ApiError::missing("Condition"))?;
    let now = Utc::now();
    condition.met = met;
    condition.met_at = met.then_some(now);
    condition.status = if met {
        AcceptanceStatus::Passed
    } else {
        AcceptanceStatus::Pending
    };
    condition.manual = met && condition.check != AcceptanceCheck::Person;
    condition.judged_by = met.then_some(Judge::Person);
    if met {
        condition.checked_at = Some(now);
    }
    Ok(())
}

async fn check_requirement(
    State(state): State<AppState>,
    Path((id, index)): Path<(RequirementId, usize)>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    {
        let _change = CHANGES.lock().await;
        let met = check_from(&body)?.met;
        let (mut requirement, _) = load(&state, id).await?;
        tick(&mut requirement.acceptance, index, met)?;
        save_requirement(&state, requirement).await?;
        settle(&state, id).await?;
    }
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

async fn check_ticket(
    State(state): State<AppState>,
    Path((id, index)): Path<(TicketId, usize)>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let (requirement, delivered) = {
        let _change = CHANGES.lock().await;
        let input = check_from(&body)?;
        let mut ticket = ticket_record(&state, id).await?;
        // Marking an unmet automated condition met by hand is an override,
        // gated by the tier like "accept anyway".
        if input.met
            && let Some(condition) = ticket.acceptance.get(index)
            && condition.check != AcceptanceCheck::Person
            && (!condition.met || condition.status == AcceptanceStatus::Skipped)
        {
            let tier = ticket.tier();
            let reason = risk_reason(input.reason)?;
            force_gate(tier, reason.as_deref(), false)?;
            if tier.force() != ForcePolicy::Allowed || reason.is_some() {
                let mut unmet = ticket
                    .forced
                    .take()
                    .map(|forced| forced.unmet)
                    .unwrap_or_default();
                if !unmet.contains(&condition.label) {
                    unmet.push(condition.label.clone());
                }
                ticket.forced = Some(ForcedAcceptance {
                    tier,
                    reason,
                    emergency: false,
                    unmet,
                    settled_by: None,
                    at: Utc::now(),
                });
            }
        }
        tick(&mut ticket.acceptance, index, input.met)?;
        let requirement = ticket.requirement_id;
        let delivered = if input.met && ticket.stage == TicketStage::Review {
            confirm_ticket_report(&state, ticket, input.report_id).await?
        } else {
            save_ticket(&state, ticket).await?;
            false
        };
        if delivered {
            settle(&state, requirement).await?;
        }
        (requirement, delivered)
    };
    if delivered {
        maybe_evaluate_requirement(&state, requirement).await?;
    }
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

/// The person accepts what a ticket handed over: each of their conditions
/// on it is met, any unmet automated checks are re-evaluated (or overridden
/// when `force: true`, as the ticket's tier allows), and it is delivered once
/// every condition is met.
async fn accept(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    let input = accept_from(&body)?;
    let requirement = accept_ticket(&state, id, input, Override::Accept).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

/// What overriding unmet conditions takes at a tier: nothing at R0/R1, a
/// reason at R2, and at R3 the requirement page's emergency release.
fn force_gate(tier: RiskTier, reason: Option<&str>, emergency: bool) -> Result<(), ApiError> {
    match tier.force() {
        ForcePolicy::Allowed => Ok(()),
        ForcePolicy::NeedsReason if reason.is_none() => Err(ApiError::bad(format!(
            "Accepting an {} ticket with unmet conditions needs a reason",
            tier.as_str()
        ))),
        ForcePolicy::NeedsReason => Ok(()),
        ForcePolicy::EmergencyOnly if !emergency => Err(ApiError::conflict(format!(
            "An {} ticket with unmet conditions is released only from its requirement page (emergency release, with a reason)",
            tier.as_str()
        ))),
        ForcePolicy::EmergencyOnly if reason.is_none() => {
            Err(ApiError::bad("An emergency release needs a reason"))
        }
        ForcePolicy::EmergencyOnly => Ok(()),
    }
}

fn unmet_automated(ticket: &Ticket) -> Vec<String> {
    ticket
        .acceptance
        .iter()
        .filter(|c| {
            (!c.met || c.status == AcceptanceStatus::Skipped) && c.check != AcceptanceCheck::Person
        })
        .map(|c| c.label.clone())
        .collect()
}

/// How "accept" may go past unmet conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Override {
    /// "Accept anyway", as the tier allows.
    Accept,
    /// The requirement page's emergency release of an R3 ticket.
    Emergency,
    /// Settled as done (settle.rs): delivered, and any open review ended.
    /// The caller has checked the reason and confirmation the tier needs.
    Settle(Settler),
}

/// Accept one ticket for the person; the requirement it belongs to.
async fn accept_ticket(
    state: &AppState,
    id: TicketId,
    input: AcceptInput,
    mode: Override,
) -> Result<RequirementId, ApiError> {
    let reason = risk_reason(input.reason)?;
    let emergency = mode == Override::Emergency;
    let settled_by = match mode {
        Override::Settle(by) => Some(by),
        _ => None,
    };
    // A dispatch saving a new round must not cross the settle that ends it.
    let dispatch = match settled_by {
        Some(_) => Some(crate::verifier::ReviewDispatch::wait(id).await),
        None => None,
    };
    let (requirement, needs_eval, delivered, needs_legacy_review) = {
        let (_change, mut ticket, head) = if input.force && settled_by.is_none() {
            lock_unmoved(state, id, |ticket| async move {
                Ok(crate::verifier::head_to_deliver(state, &ticket).await)
            })
            .await?
        } else {
            let change = CHANGES.lock().await;
            (change, ticket_record(state, id).await?, None)
        };
        ensure_review(&ticket)?;
        let tier = ticket.tier();
        let needs_legacy_review = tier.requires_review()
            && (ticket.deliverable == Deliverable::Code || ticket.integration)
            && ticket.risk_record.is_none()
            && !ticket
                .acceptance
                .iter()
                .any(|c| c.check == AcceptanceCheck::Review);
        if needs_legacy_review {
            configure_review(
                state,
                &mut ticket.acceptance,
                ticket.deliverable,
                None,
                tier,
                ticket.integration,
                false,
                true,
            )
            .await?;
        }
        let now = Utc::now();
        if let Some(by) = settled_by {
            settling::gate(tier, reason.as_deref())?;
            let unmet = unmet_automated(&ticket);
            if !unmet.is_empty() || tier.settle_needs_confirmation() || reason.is_some() {
                ticket.forced = Some(ForcedAcceptance {
                    tier,
                    reason: reason.clone(),
                    emergency: false,
                    unmet,
                    settled_by: Some(by),
                    at: now,
                });
            }
            settling::complete_gate(&mut ticket);
            crate::verifier::end_reviews(&mut ticket, by, now);
        } else if input.force {
            force_gate(tier, reason.as_deref(), emergency)?;
            let unmet = unmet_automated(&ticket);
            if !unmet.is_empty() || emergency {
                ticket.forced = Some(ForcedAcceptance {
                    tier,
                    reason: reason.clone(),
                    emergency,
                    unmet,
                    settled_by: None,
                    at: now,
                });
            }
            crate::verifier::preserve_after_delivery(&mut ticket, head.as_deref());
        }
        for condition in &mut ticket.acceptance {
            if (!condition.met || condition.status == AcceptanceStatus::Skipped)
                && (input.force || condition.check == AcceptanceCheck::Person)
            {
                condition.met = true;
                condition.met_at = Some(now);
                if !condition
                    .review_retry
                    .as_ref()
                    .is_some_and(|retry| retry.post_delivery)
                {
                    condition.status = AcceptanceStatus::Passed;
                    condition.checked_at = Some(now);
                }
                condition.judged_by = Some(Judge::Person);
                if condition.check != AcceptanceCheck::Person {
                    condition.manual = true;
                }
            }
        }
        let requirement = ticket.requirement_id;
        let needs_eval = !input.force
            && ticket.acceptance.iter().any(|c| {
                !c.met
                    && matches!(
                        c.check,
                        AcceptanceCheck::File { .. } | AcceptanceCheck::Command { .. }
                    )
            });
        let delivered = confirm_ticket_report(state, ticket, input.report_id).await?;
        if delivered {
            if let Some(by) = settled_by {
                settling::requirement_conditions(state, requirement, by).await?;
            }
            settle(state, requirement).await?;
        }
        (requirement, needs_eval, delivered, needs_legacy_review)
    };
    drop(dispatch);
    if settled_by.is_some() {
        settling::stop_reviewer(state, id).await;
    }
    if needs_eval {
        evaluate_ticket(state, id, false).await?;
    }
    if delivered {
        maybe_evaluate_requirement(state, requirement).await?;
    } else if needs_legacy_review && !input.force {
        crate::verifier::review(state, id).await;
    }
    Ok(requirement)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmergencyInput {
    reason: String,
    /// The second confirmation: the person read what they are releasing.
    #[serde(default)]
    confirmed: bool,
    /// The R3 tickets to release; all waiting ones when absent.
    #[serde(default)]
    ticket_ids: Option<Vec<TicketId>>,
}

/// The only way past an R3 ticket's unmet conditions: from its requirement
/// page, with a reason and a second confirmation. Each released ticket keeps
/// the reason and the conditions it skipped.
async fn emergency_release(
    State(state): State<AppState>,
    Path(id): Path<RequirementId>,
    Json(input): Json<EmergencyInput>,
) -> Result<Json<Value>, ApiError> {
    if !input.confirmed {
        return Err(ApiError::bad(
            "Confirm the emergency release (confirmed: true)",
        ));
    }
    let reason = risk_reason(Some(input.reason))?
        .ok_or_else(|| ApiError::bad("An emergency release needs a reason"))?;
    let (requirement, tickets) = load(&state, id).await?;
    if requirement.status != RequirementStatus::Active {
        return Err(ApiError::conflict(
            "Only an active requirement has tickets to release",
        ));
    }
    let waiting: Vec<&Ticket> = tickets
        .iter()
        .filter(|t| t.stage == TicketStage::Review && t.tier() == RiskTier::R3)
        .collect();
    let chosen: Vec<&Ticket> = match &input.ticket_ids {
        Some(ids) => {
            if let Some(missing) = ids.iter().find(|id| !waiting.iter().any(|t| t.id == **id)) {
                return Err(ApiError::conflict(format!(
                    "Ticket {missing} is not an R3 ticket waiting for acceptance in this requirement"
                )));
            }
            waiting
                .into_iter()
                .filter(|t| ids.contains(&t.id))
                .collect()
        }
        None => waiting,
    };
    if chosen.is_empty() {
        return Err(ApiError::conflict(
            "No R3 ticket of this requirement waits for acceptance",
        ));
    }
    let mut released = Vec::new();
    for ticket in chosen {
        let report = ticket_handoff_report(&state, ticket)
            .await?
            .map(|report| report.id);
        accept_ticket(
            &state,
            ticket.id,
            AcceptInput {
                force: true,
                report_id: report,
                reason: Some(reason.clone()),
            },
            Override::Emergency,
        )
        .await?;
        released.push(ticket.key.clone());
    }
    crate::scheduler::notify_brain(
        &state,
        requirement.brain_session_id,
        Ref::uuid(RefKind::Requirement, id),
        format!(
            "\n- Requirement \"{}\": the person released R3 ticket(s) {} in an emergency, with conditions unmet. Reason: {reason}",
            requirement.title,
            released.join(", ")
        ),
    );
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RiskInput {
    risk: RiskTier,
    #[serde(default)]
    reason: Option<String>,
}

/// The person sets a ticket's tier, from the plan, the ticket or the
/// requirement page. Lowering needs a reason; every change is recorded.
async fn set_risk(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
    Json(input): Json<RiskInput>,
) -> Result<Json<Value>, ApiError> {
    let (requirement, stage) = {
        let (_change, mut ticket, has_code_changes) = lock_unmoved(&state, id, |ticket| {
            let state = &state;
            async move { Ok(ticket_has_code_changes(state, &ticket).await) }
        })
        .await?;
        if matches!(
            ticket.stage,
            TicketStage::Delivered | TicketStage::Cancelled
        ) {
            return Err(ApiError::conflict(format!(
                "Ticket {} is closed; its tier no longer gates anything",
                ticket.key
            )));
        }
        let mut risk = ticket.risk();
        let changed = risk
            .set_by_person(input.risk, input.reason, Utc::now())
            .map_err(ApiError::bad)?;
        if changed || ticket.risk_record.is_none() {
            let req_now = code_review_required(
                ticket.deliverable,
                input.risk,
                ticket.integration,
                has_code_changes,
            );
            let req_before = code_review_required(
                ticket.deliverable,
                ticket.tier(),
                ticket.integration,
                has_code_changes,
            );
            if req_now && !req_before {
                reset_review_gate(&mut ticket.acceptance);
            }
            ticket.risk_record = Some(risk);
            if req_now && ticket.review == Some(false) {
                ticket.review = None;
            }
            let req_id = ticket.requirement_id;
            let targets = db(&state, move |store| {
                let Some(req) = store.requirement(req_id)? else {
                    return Ok(HashMap::new());
                };
                store.integration_review_targets(req.brain_session_id)
            })
            .await?;
            let defer = targets.contains_key(&ticket.id);
            configure_review(
                &state,
                &mut ticket.acceptance,
                ticket.deliverable,
                ticket.review,
                input.risk,
                ticket.integration,
                defer,
                has_code_changes,
            )
            .await?;
            ticket = save_ticket(&state, ticket).await?;
        }
        (ticket.requirement_id, ticket.stage)
    };
    if stage == TicketStage::Review {
        // A lower tier may now deliver itself; a higher one may need a review.
        evaluate_ticket(&state, id, false).await?;
        crate::verifier::review(&state, id).await;
    }
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

async fn recheck_ticket(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
) -> Result<Json<Value>, ApiError> {
    let requirement_id = {
        let _change = CHANGES.lock().await;
        let ticket = ticket_record(&state, id).await?;
        let (requirement, _) = load(&state, ticket.requirement_id).await?;
        if requirement.status != RequirementStatus::Active {
            return Err(ApiError::conflict(
                "Only an active requirement can run acceptance checks",
            ));
        }
        if matches!(
            ticket.stage,
            TicketStage::Draft | TicketStage::Delivered | TicketStage::Cancelled
        ) {
            return Err(ApiError::conflict(format!(
                "Ticket {} cannot be rechecked in stage {:?}",
                ticket.key, ticket.stage
            )));
        }
        ticket.requirement_id
    };
    evaluate_ticket(&state, id, true).await?;
    crate::verifier::recheck_review(&state, id).await;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement_id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

/// A review failed on one endpoint: leave that one out and send it to another now.
async fn switch_review_endpoint(
    State(state): State<AppState>,
    Path(id): Path<TicketId>,
) -> Result<Json<Value>, ApiError> {
    let requirement_id = {
        let _change = CHANGES.lock().await;
        let ticket = ticket_record(&state, id).await?;
        let (requirement, _) = load(&state, ticket.requirement_id).await?;
        if requirement.status != RequirementStatus::Active {
            return Err(ApiError::conflict(
                "Only an active requirement can run acceptance checks",
            ));
        }
        ticket.requirement_id
    };
    crate::verifier::switch_review_endpoint(&state, id).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, requirement_id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

async fn recheck_requirement(
    State(state): State<AppState>,
    Path(id): Path<RequirementId>,
) -> Result<Json<Value>, ApiError> {
    {
        let _change = CHANGES.lock().await;
        let (requirement, _) = load(&state, id).await?;
        if requirement.status != RequirementStatus::Active {
            return Err(ApiError::conflict(
                "Only an active requirement can run acceptance checks",
            ));
        }
    }
    evaluate_requirement(&state, id, true).await?;
    crate::scheduler::wake();
    let (requirement, tickets) = load(&state, id).await?;
    Ok(Json(person_view(&state, &requirement, &tickets).await?))
}

/// A condition was met outside a check run (the verifier's review): deliver
/// the ticket if that was the last, and what follows from it.
pub(crate) async fn condition_met(state: &AppState, ticket: Ticket) -> Result<(), ApiError> {
    let requirement = ticket.requirement_id;
    let delivered = {
        let _change = CHANGES.lock().await;
        let current = ticket_record(state, ticket.id).await?;
        let delivered = deliver_if_met(state, current).await?;
        if delivered {
            settle(state, requirement).await?;
        }
        delivered
    };
    if delivered {
        maybe_evaluate_requirement(state, requirement).await?;
    }
    Ok(())
}

fn ticket_conditions_met(ticket: &Ticket) -> bool {
    (!ticket.tier().requires_review()
        || (((ticket.deliverable != Deliverable::Code && !ticket.integration)
            || ticket
                .acceptance
                .iter()
                .any(|c| c.check == AcceptanceCheck::Review))
            && ticket
                .acceptance
                .iter()
                .any(|c| c.check == AcceptanceCheck::Person)))
        && ticket
            .acceptance
            .iter()
            .all(|condition| condition.met && condition.status != AcceptanceStatus::Skipped)
}

/// Whether a ready report has to know which files this ticket changed.
pub(crate) fn needs_changed_paths(ticket: &Ticket) -> bool {
    let non_code_non_release =
        ticket.deliverable != Deliverable::Code && ticket.deliverable != Deliverable::Release;
    (ticket.tier() < RiskTier::R2 || non_code_non_release) && ticket.session_id.is_some()
}

/// The files a ticket changed, for [`prepare_ready_ticket`]. It asks git, so
/// call it without [`CHANGES`].
pub(crate) async fn ready_paths(state: &AppState, ticket: &Ticket) -> Option<Vec<String>> {
    if !needs_changed_paths(ticket) {
        return None;
    }
    match crate::verifier::changed_paths(state, ticket).await {
        Ok(paths) => Some(paths),
        Err(error) => {
            if ticket.tier() < RiskTier::R2 {
                tracing::warn!(
                    "could not list ticket {}'s changes for its sensitive paths: {}",
                    ticket.key,
                    error.message
                );
            }
            None
        }
    }
}

/// When a worker reports ready, a change under one of its workspace's
/// sensitive paths raises the ticket to R2. Rules never lower a
/// tier. A change Tendly cannot list is left to the tier the ticket had.
/// `changed` is what [`ready_paths`] found for this ticket.
pub(crate) async fn prepare_ready_ticket(
    state: &AppState,
    ticket: &mut Ticket,
    changed: Option<&[String]>,
) -> Result<(), ApiError> {
    if ticket.tier() < RiskTier::R2
        && let Some(changed) = changed
    {
        let patterns = crate::workspace_memory::sensitive_paths(state, ticket.workspace_id).await?;
        if !patterns.is_empty() {
            let hits: Vec<String> = tendly_domain::sensitive_hits(&patterns, changed)
                .into_iter()
                .map(str::to_owned)
                .collect();
            let mut risk = ticket.risk();
            let mut acknowledged = None;
            let mut lowered = false;
            for change in risk.history.iter().rev() {
                if change.by == RiskSource::Rule {
                    acknowledged = lowered.then_some(change);
                    break;
                }
                lowered |= change.by == RiskSource::Person
                    && change.from.is_some_and(|from| from >= RiskTier::R2)
                    && change.to < RiskTier::R2;
            }
            if let Some(first) = hits
                .iter()
                .find(|path| acknowledged.is_none_or(|change| !change.paths.contains(path)))
            {
                let reason = format!("changed a sensitive path: {first}");
                risk.raise(RiskTier::R2, RiskSource::Rule, reason, hits, Utc::now());
                reset_review_gate(&mut ticket.acceptance);
                ticket.risk_record = Some(risk);
            }
        }
    }
    let tier = ticket.tier();
    let has_code_changes = if ticket.deliverable == Deliverable::Code || ticket.integration {
        true
    } else if ticket.deliverable == Deliverable::Release {
        false
    } else {
        changed.is_some_and(|paths| !paths.is_empty())
    };
    let req_id = ticket.requirement_id;
    let targets = db(state, move |store| {
        let Some(req) = store.requirement(req_id)? else {
            return Ok(HashMap::new());
        };
        store.integration_review_targets(req.brain_session_id)
    })
    .await?;
    let defer = targets.contains_key(&ticket.id);
    if tier.requires_review() || ticket.integration || !auto_delivery(state).await || defer {
        if code_review_required(
            ticket.deliverable,
            tier,
            ticket.integration,
            has_code_changes,
        ) && ticket.review == Some(false)
        {
            ticket.review = None;
        }
        configure_review(
            state,
            &mut ticket.acceptance,
            ticket.deliverable,
            ticket.review,
            tier,
            ticket.integration,
            defer,
            has_code_changes,
        )
        .await?;
    }
    Ok(())
}

/// Whether low-risk tickets deliver themselves (Preferences, on unless
/// turned off).
pub(crate) async fn auto_delivery(state: &AppState) -> bool {
    crate::preferences::load(state)
        .await
        .map_or(true, |preferences| preferences.auto_deliver_low_risk())
}

fn implicit_person(condition: &Acceptance) -> bool {
    condition.implicit && condition.check == AcceptanceCheck::Person
}

/// Apply the current delivery preference to a low-risk ticket in review.
/// Return whether a person condition was added or confirmed.
fn apply_delivery_preference(ticket: &mut Ticket, enabled: bool) -> bool {
    let tier = ticket.tier();
    if ticket.stage != TicketStage::Review || !tier.delivers_itself() {
        return false;
    }
    if !enabled {
        return ensure_person_condition(&mut ticket.acceptance, ticket.deliverable);
    }
    if !ticket
        .acceptance
        .iter()
        .filter(|condition| !implicit_person(condition))
        .all(|condition| condition.met && condition.status != AcceptanceStatus::Skipped)
    {
        return false;
    }
    let now = Utc::now();
    let mut confirmed = false;
    for condition in ticket.acceptance.iter_mut().filter(|c| implicit_person(c)) {
        if condition.met {
            continue;
        }
        condition.met = true;
        condition.met_at = Some(now);
        condition.status = AcceptanceStatus::Passed;
        condition.checked_at = Some(now);
        condition.judged_by = Some(Judge::Tendly);
        condition.output = Some(format!(
            "Delivered automatically at {}: every other condition passed.",
            tier.as_str()
        ));
        confirmed = true;
    }
    confirmed
}

async fn deliver_if_met(state: &AppState, mut ticket: Ticket) -> Result<bool, ApiError> {
    if !crate::remote_dispatch::may_deliver(state, &ticket).await {
        return Ok(false);
    }
    let changed = apply_delivery_preference(&mut ticket, auto_delivery(state).await);
    if ticket.stage == TicketStage::Review && ticket_conditions_met(&ticket) {
        ticket.stage = TicketStage::Delivered;
        ticket.updated_at = Utc::now();
        return db(state, move |store| {
            store.update_ticket_with_report(&ticket, None)
        })
        .await;
    }
    if changed {
        save_ticket(state, ticket).await?;
    }
    Ok(false)
}

fn ensure_review(ticket: &Ticket) -> Result<(), ApiError> {
    if ticket.stage == TicketStage::Review {
        Ok(())
    } else {
        Err(ApiError::conflict(format!(
            "Ticket {} is not waiting for acceptance",
            ticket.key
        )))
    }
}

/// Write the person's condition changes and the report ID together, including
/// the stage transition if this is the last condition.
async fn confirm_ticket_report(
    state: &AppState,
    mut ticket: Ticket,
    report_id: Option<i64>,
) -> Result<bool, ApiError> {
    let delivered = ticket_conditions_met(&ticket);
    if delivered {
        crate::remote_dispatch::refuse_unreported(state, &ticket).await?;
        ticket.stage = TicketStage::Delivered;
    }
    ticket.updated_at = Utc::now();
    let updated = db(state, move |store| {
        store.update_ticket_with_report(&ticket, Some(report_id))
    })
    .await?;
    if !updated {
        return Err(ApiError::conflict(
            "The ready report changed. Refresh the ticket and review the latest report before accepting.",
        ));
    }
    Ok(delivered)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CheckTarget {
    Ticket(TicketId),
    Requirement(RequirementId),
}

static RUNNING_CHECKS: StdMutex<Option<HashSet<CheckTarget>>> = StdMutex::new(None);

fn try_claim_check(target: CheckTarget) -> bool {
    RUNNING_CHECKS
        .lock()
        .expect("running checks")
        .get_or_insert_with(HashSet::new)
        .insert(target)
}

fn release_check(target: CheckTarget) {
    if let Some(set) = RUNNING_CHECKS.lock().expect("running checks").as_mut() {
        set.remove(&target);
    }
}

pub(crate) fn ticket_check_running(id: TicketId) -> bool {
    is_check_running(CheckTarget::Ticket(id))
}

fn is_check_running(target: CheckTarget) -> bool {
    RUNNING_CHECKS
        .lock()
        .expect("running checks")
        .as_ref()
        .is_some_and(|set| set.contains(&target))
}

struct CheckGuard(CheckTarget);

impl Drop for CheckGuard {
    fn drop(&mut self) {
        release_check(self.0);
    }
}

#[derive(Clone)]
pub(crate) struct CheckContext {
    pub(crate) cwd: PathBuf,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) env_remove: Vec<String>,
}

fn build_check_env(
    state: &AppState,
    session: Option<&Session>,
    cwd: &FsPath,
) -> Result<CheckContext, ApiError> {
    let mut env = BTreeMap::new();
    let mut env_remove: Vec<String> = crate::bridge::tendly_secrets()
        .chain(crate::bridge::host_client_session())
        .chain(
            std::env::vars()
                .map(|(key, _)| key)
                .filter(|key| key.starts_with("GIT_")),
        )
        .collect();
    // No session can set it again: its environment takes no TENDLY_ name.
    crate::launch::withhold_state_dir(&mut env, &mut env_remove);
    if let Some(session) = session {
        if let Some(proxy) = session
            .endpoint_snapshot
            .as_ref()
            .and_then(|profile| profile.proxy_url.as_deref())
        {
            for key in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                env.insert(key.into(), proxy.to_owned());
            }
            for key in ["NO_PROXY", "no_proxy"] {
                env.insert(key.into(), String::new());
            }
        }
        let main_model = session
            .endpoint_snapshot
            .as_ref()
            .and_then(crate::providers::resolve_model);
        let main_context = main_model.as_deref().and_then(|model| {
            crate::model_limits::window_for(&state.state_dir, session.endpoint_profile_id, model)
        });
        let mut spec = tendly_runtime::SpawnSpec {
            program: String::new(),
            args: Vec::new(),
            cwd: cwd.to_path_buf(),
            env,
            env_remove,
        };
        crate::launch::apply_environment(
            state,
            session,
            &session.environment,
            &mut spec,
            crate::environment::Launch {
                main_model: main_model.as_deref(),
                main_context,
            },
        )?;
        spec.env_remove.retain(|key| !spec.env.contains_key(key));
        return Ok(CheckContext {
            cwd: spec.cwd,
            env: spec.env,
            env_remove: spec.env_remove,
        });
    }
    Ok(CheckContext {
        cwd: cwd.to_path_buf(),
        env,
        env_remove,
    })
}

pub(crate) async fn ticket_check_context(
    state: &AppState,
    ticket: &Ticket,
) -> Result<CheckContext, ApiError> {
    let session = match ticket.session_id {
        Some(sid) => db(state, move |store| store.get_session(sid)).await?,
        None => None,
    };
    let cwd = match &session {
        Some(session) => crate::checkouts::work_cwd(state, ticket, session).await?,
        None => crate::root(state, ticket.workspace_id).await?,
    };
    let state = state.clone();
    tokio::task::spawn_blocking(move || build_check_env(&state, session.as_ref(), &cwd))
        .await
        .map_err(ApiError::internal)?
}

async fn requirement_check_context(
    state: &AppState,
    requirement: &Requirement,
    index: usize,
) -> Result<CheckContext, ApiError> {
    let brain = crate::session_record(state, requirement.brain_session_id).await?;
    let workspace = requirement.acceptance[index].workspace.as_deref();
    let workspace = resolve_workspace(state, workspace).await?;
    let cwd = crate::root(state, workspace).await?;
    let state = state.clone();
    tokio::task::spawn_blocking(move || build_check_env(&state, Some(&brain), &cwd))
        .await
        .map_err(ApiError::internal)?
}

/// Check that `relative` names an existing file or directory inside `checkout`,
/// refusing absolute paths, `..` traversal, and symlinks resolving outside.
fn check_file_path(checkout: &FsPath, relative: &str) -> (bool, Option<String>) {
    if relative.trim().is_empty() || relative.as_bytes().contains(&0) {
        return (false, Some(format!("Invalid path: {relative}")));
    }
    let canonical_root = match dunce::canonicalize(checkout) {
        Ok(path) if path.is_dir() => path,
        Ok(_) => return (false, Some("Checkout root is not a directory".to_owned())),
        Err(error) => {
            return (
                false,
                Some(format!("Checkout directory is unavailable: {error}")),
            );
        }
    };
    let path = FsPath::new(relative);
    if path.is_absolute() {
        return (
            false,
            Some(format!("Path escapes checkout directory: {relative}")),
        );
    }
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(part) => clean.push(part),
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => {
                return (
                    false,
                    Some(format!("Path escapes checkout directory: {relative}")),
                );
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return (false, Some(format!("Invalid path: {relative}")));
    }
    let candidate = canonical_root.join(&clean);
    match std::fs::symlink_metadata(&candidate) {
        Ok(_) => match dunce::canonicalize(&candidate) {
            Ok(canonical) if canonical.starts_with(&canonical_root) => (true, None),
            Ok(_) => (
                false,
                Some(format!("Path escapes checkout directory: {relative}")),
            ),
            Err(error) => (false, Some(format!("Cannot resolve {relative}: {error}"))),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            (false, Some(format!("File not found: {relative}")))
        }
        Err(error) => (false, Some(format!("Cannot inspect {relative}: {error}"))),
    }
}

#[derive(Default)]
struct TailBuf(String);

impl TailBuf {
    fn push(&mut self, text: &str) {
        self.0.push_str(text);
        if self.0.len() > CHECK_OUTPUT_TAIL * 2 {
            let mut cut = self.0.len() - CHECK_OUTPUT_TAIL;
            while !self.0.is_char_boundary(cut) {
                cut += 1;
            }
            self.0.drain(..cut);
        }
    }
    fn line(&mut self, text: impl AsRef<str>) {
        if !self.0.is_empty() && !self.0.ends_with('\n') {
            self.0.push('\n');
        }
        self.push(text.as_ref());
    }
    fn tail(&self) -> Option<String> {
        let text: String = self
            .0
            .split_inclusive('\n')
            .filter(|line| !crate::user_shell::is_job_control_notice(line))
            .collect();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        if text.len() <= CHECK_OUTPUT_TAIL {
            return Some(trimmed.to_owned());
        }
        let mut cut = text.len() - CHECK_OUTPUT_TAIL;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        Some(format!("…{}", text[cut..].trim_end()))
    }
}

async fn run_shell_check(
    run: &str,
    ctx: &CheckContext,
    timeout: Duration,
) -> (bool, Option<String>) {
    let shell = crate::user_shell::shell();
    let mut std_cmd = crate::user_shell::command(&shell, run);
    tendly_runtime::process::own_group(&mut std_cmd);
    let mut process = tokio::process::Command::from(std_cmd);
    for key in &ctx.env_remove {
        process.env_remove(key);
    }
    for (key, value) in &ctx.env {
        process.env(key, value);
    }
    process
        .current_dir(&ctx.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) => return (false, Some(format!("Could not start {shell}: {error}"))),
    };
    let mut group = tendly_runtime::process::OwnedGroup::new(child.id());
    let log = Arc::new(StdMutex::new(TailBuf::default()));
    let read = |stream: Option<Box<dyn tokio::io::AsyncRead + Unpin + Send>>| {
        let log = log.clone();
        async move {
            let Some(mut stream) = stream else {
                return;
            };
            let mut buffer = [0u8; 4096];
            while let Ok(n) = stream.read(&mut buffer).await {
                if n == 0 {
                    break;
                }
                log.lock()
                    .expect("check log")
                    .push(&String::from_utf8_lossy(&buffer[..n]));
            }
        }
    };
    let stdout = child.stdout.take().map(|s| Box::new(s) as Box<_>);
    let stderr = child.stderr.take().map(|s| Box::new(s) as Box<_>);
    let finished = tokio::time::timeout(timeout, async {
        tokio::join!(read(stdout), read(stderr));
        child.wait().await
    })
    .await;
    match finished {
        Ok(Ok(status)) if status.success() => {
            group.finish();
            let tail = log.lock().expect("check log").tail();
            (true, tail)
        }
        Ok(Ok(status)) => {
            group.finish();
            let mut buf = log.lock().expect("check log");
            match status.code() {
                Some(code) => buf.line(format!("Exited with code {code}.")),
                None => buf.line(format!("Exited with {status}.")),
            }
            if status.code() == Some(COMMAND_NOT_FOUND) {
                buf.line(COMMAND_NOT_FOUND_HINT);
            }
            (false, buf.tail())
        }
        Ok(Err(error)) => {
            group.finish();
            let mut buf = log.lock().expect("check log");
            buf.line(error.to_string());
            (false, buf.tail())
        }
        Err(_) => {
            group.terminate();
            let _ = tokio::time::timeout(Duration::from_millis(200), child.wait()).await;
            group.finish();
            let _ = child.wait().await;
            let mut buf = log.lock().expect("check log");
            buf.line(format!("Timed out after {}s.", timeout.as_secs()));
            (false, buf.tail())
        }
    }
}

fn check_detail(check: &AcceptanceCheck) -> String {
    match check {
        AcceptanceCheck::Command { run } => format!("command `{run}`"),
        AcceptanceCheck::File { path } => format!("file `{path}`"),
        AcceptanceCheck::Person => "person".to_owned(),
        AcceptanceCheck::Review => "review".to_owned(),
    }
}

#[derive(Clone, Copy)]
struct CheckedReport {
    session: Option<SessionId>,
    ready: Option<i64>,
}

impl CheckedReport {
    async fn capture(state: &AppState, ticket: &Ticket) -> Result<Self, ApiError> {
        Ok(Self {
            session: ticket.session_id,
            ready: ticket_handoff_report(state, ticket)
                .await?
                .map(|report| report.id),
        })
    }

    async fn save(
        self,
        state: &AppState,
        mut ticket: Ticket,
        deliver: bool,
    ) -> Result<Option<bool>, ApiError> {
        if ticket.session_id != self.session {
            return Ok(None);
        }
        let deliver = deliver && crate::remote_dispatch::may_deliver(state, &ticket).await;
        if deliver {
            apply_delivery_preference(&mut ticket, auto_delivery(state).await);
        }
        if deliver && ticket.stage == TicketStage::Review && ticket_conditions_met(&ticket) {
            ticket.stage = TicketStage::Delivered;
        }
        ticket.updated_at = Utc::now();
        db(state, move |store| {
            store.update_ticket_for_check(&ticket, self.ready)
        })
        .await
    }
}

/// Run file checks before returning and command checks in the background.
/// A stale round can call back into this entry point after releasing its claim.
pub fn evaluate_ticket(
    state: &AppState,
    ticket_id: TicketId,
    recheck_all: bool,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), ApiError>> + Send + '_>> {
    Box::pin(evaluate_ticket_round(state, ticket_id, recheck_all))
}

async fn evaluate_ticket_round(
    state: &AppState,
    ticket_id: TicketId,
    recheck_all: bool,
) -> Result<(), ApiError> {
    let target = CheckTarget::Ticket(ticket_id);
    let (ticket, requirement, checked, file_targets, cmd_targets, guard) = {
        let _change = CHANGES.lock().await;
        let Some(ticket) = db(state, move |store| store.ticket(ticket_id)).await? else {
            return Ok(());
        };
        let (requirement, _) = load(state, ticket.requirement_id).await?;
        // Never run commands from an unapproved draft plan.
        if requirement.status != RequirementStatus::Active
            || matches!(
                ticket.stage,
                TicketStage::Draft | TicketStage::Delivered | TicketStage::Cancelled
            )
        {
            return Ok(());
        }
        if !try_claim_check(target) {
            return Ok(());
        }
        let guard = CheckGuard(target);
        let checked = CheckedReport::capture(state, &ticket).await?;
        let mut files = Vec::new();
        let mut cmds = Vec::new();
        for (index, condition) in ticket.acceptance.iter().enumerate() {
            let should_check = if recheck_all {
                !condition.manual
            } else {
                !condition.met
            };
            if !should_check {
                continue;
            }
            match &condition.check {
                AcceptanceCheck::File { path } => files.push((index, path.clone())),
                AcceptanceCheck::Command { run } => cmds.push((
                    index,
                    condition.run_as.clone().unwrap_or_else(|| run.clone()),
                )),
                AcceptanceCheck::Person | AcceptanceCheck::Review => {}
            }
        }
        (ticket, requirement, checked, files, cmds, guard)
    };

    if file_targets.is_empty() && cmd_targets.is_empty() {
        let result = {
            let _change = CHANGES.lock().await;
            let mut current = ticket_record(state, ticket_id).await?;
            let changed = apply_delivery_preference(&mut current, auto_delivery(state).await);
            if current.stage != TicketStage::Review
                || (!changed && !ticket_conditions_met(&current))
            {
                return Ok(());
            }
            let result = checked.save(state, current, true).await?;
            if result == Some(true) {
                settle(state, requirement.id).await?;
            }
            result
        };
        drop(guard);
        if result.is_none() {
            return evaluate_ticket(state, ticket_id, true).await;
        }
        if result == Some(true) {
            maybe_evaluate_requirement(state, requirement.id).await?;
        }
        return Ok(());
    }

    let ctx = match ticket_check_context(state, &ticket).await {
        Ok(ctx) => ctx,
        Err(error) => {
            // A missing checkout or unavailable check environment prevented
            // the checks from running. Keep the diagnostic on the conditions.
            let _change = CHANGES.lock().await;
            let Some(mut current) = db(state, move |store| store.ticket(ticket_id)).await? else {
                return Ok(());
            };
            if matches!(
                current.stage,
                TicketStage::Draft | TicketStage::Delivered | TicketStage::Cancelled
            ) {
                return Ok(());
            }
            let now = Utc::now();
            for (index, _) in file_targets.iter().chain(cmd_targets.iter()) {
                if let Some(cond) = current.acceptance.get_mut(*index)
                    && !cond.manual
                {
                    cond.met = false;
                    cond.met_at = None;
                    cond.status = AcceptanceStatus::Failed;
                    cond.checked_at = Some(now);
                    cond.judged_by = Some(Judge::Tendly);
                    cond.output = Some(error.message.clone());
                }
            }
            let saved = checked.save(state, current, false).await?;
            drop(_change);
            drop(guard);
            if saved.is_none() {
                return evaluate_ticket(state, ticket_id, true).await;
            }
            return Ok(());
        }
    };

    let file_results: Vec<(usize, bool, Option<String>)> = if file_targets.is_empty() {
        Vec::new()
    } else {
        let cwd = ctx.cwd.clone();
        tokio::task::spawn_blocking(move || {
            file_targets
                .into_iter()
                .map(|(index, path)| {
                    let (ok, output) = check_file_path(&cwd, &path);
                    (index, ok, output)
                })
                .collect()
        })
        .await
        .map_err(ApiError::internal)?
    };

    let (saved, spawn_commands, file_failures) = {
        let _change = CHANGES.lock().await;
        let Some(mut current) = db(state, move |store| store.ticket(ticket_id)).await? else {
            return Ok(());
        };
        if matches!(
            current.stage,
            TicketStage::Draft | TicketStage::Delivered | TicketStage::Cancelled
        ) {
            return Ok(());
        }
        let now = Utc::now();
        let mut failed_files = Vec::new();
        for (index, passed, output) in file_results {
            if let Some(cond) = current.acceptance.get_mut(index)
                && !cond.manual
            {
                cond.met = passed;
                cond.met_at = passed.then_some(now);
                cond.status = if passed {
                    AcceptanceStatus::Passed
                } else {
                    AcceptanceStatus::Failed
                };
                cond.checked_at = Some(now);
                cond.judged_by = Some(Judge::Tendly);
                cond.output = output;
                if !passed {
                    failed_files.push(crate::scheduler::FailedCheckItem {
                        label: cond.label.clone(),
                        detail: check_detail(&cond.check),
                        output: cond.output.clone(),
                        analysis: None,
                    });
                }
            }
        }
        let mut to_spawn: Vec<(usize, String)> = Vec::new();
        for (index, run) in cmd_targets {
            if let Some(cond) = current.acceptance.get_mut(index)
                && !cond.manual
            {
                cond.met = false;
                cond.met_at = None;
                // A new round: the verifier may ask for reruns again.
                cond.reruns = 0;
                cond.status = AcceptanceStatus::Running;
                to_spawn.push((index, run));
            }
        }
        let saved = checked.save(state, current, to_spawn.is_empty()).await?;
        if saved == Some(true) {
            settle(state, requirement.id).await?;
        }
        (saved, to_spawn, failed_files)
    };
    let Some(delivered) = saved else {
        drop(guard);
        return evaluate_ticket(state, ticket_id, true).await;
    };

    if spawn_commands.is_empty() && !file_failures.is_empty() {
        crate::scheduler::notify_check_failures(crate::scheduler::CheckFailureNotice {
            id: 0,
            brain_session_id: requirement.brain_session_id,
            requirement_id: requirement.id,
            ticket_id: Some(ticket.id),
            key: Some(ticket.key.clone()),
            title: ticket.title.clone(),
            provider: Some(ticket.provider),
            failures: file_failures.clone(),
        });
    }

    if delivered {
        maybe_evaluate_requirement(state, requirement.id).await?;
        crate::scheduler::wake();
        return Ok(());
    }

    if !spawn_commands.is_empty() {
        let state = state.clone();
        let brain_id = requirement.brain_session_id;
        let requirement_id = requirement.id;
        let ticket_key = ticket.key.clone();
        let ticket_title = ticket.title.clone();
        let ticket_provider = ticket.provider;
        tokio::spawn(async move {
            let mut results = Vec::new();
            for (index, run) in spawn_commands {
                let timeout = crate::scheduler::check_timeout(&state);
                let (passed, output) = run_shell_check(&run, &ctx, timeout).await;
                results.push((index, passed, output));
            }
            let result = record_command_results(&state, ticket_id, checked, results).await;
            drop(guard);
            let Ok(result) = result else { return };
            let Some((delivered, failed_commands)) = result else {
                let _ = evaluate_ticket(&state, ticket_id, true).await;
                return;
            };
            if delivered {
                let _ = maybe_evaluate_requirement(&state, requirement_id).await;
            } else if !file_failures.is_empty() || !failed_commands.is_empty() {
                // A failed command reaches the brain with what it printed.
                let mut failures = file_failures;
                if let Ok(Some(ticket)) = db(&state, move |store| store.ticket(ticket_id)).await {
                    failures.extend(
                        failed_commands
                            .iter()
                            .filter_map(|index| ticket.acceptance.get(*index))
                            .map(failed_item),
                    );
                }
                if !failures.is_empty() {
                    crate::scheduler::notify_check_failures(crate::scheduler::CheckFailureNotice {
                        id: 0,
                        brain_session_id: brain_id,
                        requirement_id,
                        ticket_id: Some(ticket_id),
                        key: Some(ticket_key),
                        title: ticket_title,
                        provider: Some(ticket_provider),
                        failures,
                    });
                }
            }
            crate::scheduler::wake();
        });
    }

    Ok(())
}

/// Apply the round's results and any delivery in a single report-guarded
/// write. A person may have decided one of the conditions during the run.
async fn record_command_results(
    state: &AppState,
    ticket_id: TicketId,
    checked: CheckedReport,
    results: Vec<(usize, bool, Option<String>)>,
) -> Result<Option<(bool, Vec<usize>)>, ApiError> {
    let _change = CHANGES.lock().await;
    let Some(mut current) = db(state, move |store| store.ticket(ticket_id)).await? else {
        return Ok(None);
    };
    let requirement_id = current.requirement_id;
    let now = Utc::now();
    let mut failed = Vec::new();
    for (index, passed, output) in results {
        if let Some(cond) = current.acceptance.get_mut(index)
            && !cond.manual
        {
            cond.met = passed;
            cond.met_at = passed.then_some(now);
            cond.status = if passed {
                AcceptanceStatus::Passed
            } else {
                AcceptanceStatus::Failed
            };
            cond.checked_at = Some(now);
            cond.judged_by = Some(Judge::Tendly);
            cond.output = output;
            if !passed {
                failed.push(index);
            }
        }
    }
    let delivered = checked.save(state, current, true).await?;
    if delivered == Some(true) {
        settle(state, requirement_id).await?;
    }
    Ok(delivered.map(|delivered| (delivered, failed)))
}

/// The item a failed condition is reported to the brain as, with what the
/// verifier concluded about it.
pub(crate) fn failed_item(condition: &Acceptance) -> crate::scheduler::FailedCheckItem {
    let mut detail = check_detail(&condition.check);
    if let Some(run_as) = &condition.run_as {
        detail.push_str(&format!(", run as `{run_as}`"));
    }
    crate::scheduler::FailedCheckItem {
        label: condition.label.clone(),
        detail,
        output: condition.output.clone(),
        analysis: condition.verifier.as_ref().map(|note| {
            let mut text = format!("{}: {}", note.verdict.as_str(), note.summary);
            for issue in &note.issues {
                text.push_str(&format!("\n- {issue}"));
            }
            text
        }),
    }
}

/// When every live ticket of an active requirement is delivered and the
/// requirement itself has unmet `file`/`command` conditions, evaluate them in
/// the workspace directory.
async fn maybe_evaluate_requirement(
    state: &AppState,
    requirement_id: RequirementId,
) -> Result<(), ApiError> {
    let should_eval = {
        let _change = CHANGES.lock().await;
        let (requirement, tickets) = load(state, requirement_id).await?;
        if requirement.status != RequirementStatus::Active {
            return Ok(());
        }
        let counted: Vec<&Ticket> = tickets.iter().filter(|t| live(t)).collect();
        !counted.is_empty()
            && counted.iter().all(|t| t.stage == TicketStage::Delivered)
            && requirement.acceptance.iter().any(|c| {
                !c.met
                    && matches!(
                        c.check,
                        AcceptanceCheck::File { .. } | AcceptanceCheck::Command { .. }
                    )
            })
    };
    if should_eval {
        evaluate_requirement(state, requirement_id, false).await?;
    }
    Ok(())
}

/// Evaluate automated (`file` and `command`) acceptance conditions on a
/// requirement, rooted in its brain's workspace directory.
pub async fn evaluate_requirement(
    state: &AppState,
    requirement_id: RequirementId,
    recheck_all: bool,
) -> Result<(), ApiError> {
    let (requirement, file_targets, cmd_targets) = {
        let _change = CHANGES.lock().await;
        let (requirement, _) = load(state, requirement_id).await?;
        if requirement.status != RequirementStatus::Active {
            return Ok(());
        }
        let mut files = Vec::new();
        let mut cmds = Vec::new();
        for (index, condition) in requirement.acceptance.iter().enumerate() {
            let should_check = if recheck_all {
                !condition.manual
            } else {
                !condition.met
            };
            if !should_check {
                continue;
            }
            match &condition.check {
                AcceptanceCheck::File { path } => files.push((index, path.clone())),
                AcceptanceCheck::Command { run } => cmds.push((index, run.clone())),
                AcceptanceCheck::Person | AcceptanceCheck::Review => {}
            }
        }
        if files.is_empty() && cmds.is_empty() {
            settle(state, requirement_id).await?;
            return Ok(());
        }
        (requirement, files, cmds)
    };

    let mut file_results = Vec::new();
    for (index, path) in file_targets {
        let (passed, output) = match requirement_check_context(state, &requirement, index).await {
            Ok(ctx) => tokio::task::spawn_blocking(move || check_file_path(&ctx.cwd, &path))
                .await
                .map_err(ApiError::internal)?,
            Err(error) => (false, Some(error.message)),
        };
        file_results.push((index, passed, output));
    }

    let (spawn_commands, file_failures) = {
        let _change = CHANGES.lock().await;
        let (mut current, _) = load(state, requirement_id).await?;
        if current.status != RequirementStatus::Active {
            return Ok(());
        }
        let now = Utc::now();
        let mut failed_files = Vec::new();
        for (index, passed, output) in file_results {
            if let Some(cond) = current.acceptance.get_mut(index)
                && !cond.manual
            {
                cond.met = passed;
                cond.met_at = passed.then_some(now);
                cond.status = if passed {
                    AcceptanceStatus::Passed
                } else {
                    AcceptanceStatus::Failed
                };
                cond.checked_at = Some(now);
                cond.judged_by = Some(Judge::Tendly);
                cond.output = output;
                if !passed {
                    failed_files.push(crate::scheduler::FailedCheckItem {
                        label: cond.label.clone(),
                        detail: check_detail(&cond.check),
                        output: cond.output.clone(),
                        analysis: None,
                    });
                }
            }
        }
        let mut to_spawn: Vec<(usize, String)> = Vec::new();
        if !cmd_targets.is_empty() && try_claim_check(CheckTarget::Requirement(requirement_id)) {
            for (index, run) in cmd_targets {
                if let Some(cond) = current.acceptance.get_mut(index)
                    && !cond.manual
                {
                    if recheck_all {
                        cond.met = false;
                        cond.met_at = None;
                    }
                    cond.status = AcceptanceStatus::Running;
                    to_spawn.push((index, run));
                }
            }
            if to_spawn.is_empty() {
                release_check(CheckTarget::Requirement(requirement_id));
            }
        }
        save_requirement(state, current).await?;
        if to_spawn.is_empty() {
            settle(state, requirement_id).await?;
        }
        (to_spawn, failed_files)
    };

    if !file_failures.is_empty() {
        crate::scheduler::notify_check_failures(crate::scheduler::CheckFailureNotice {
            id: 0,
            brain_session_id: requirement.brain_session_id,
            requirement_id: requirement.id,
            ticket_id: None,
            key: None,
            title: requirement.title.clone(),
            provider: None,
            failures: file_failures.clone(),
        });
    }

    if !spawn_commands.is_empty() {
        let state = state.clone();
        let brain_id = requirement.brain_session_id;
        let title = requirement.title.clone();
        tokio::spawn(async move {
            let _guard = CheckGuard(CheckTarget::Requirement(requirement_id));
            let mut failed_items = file_failures;
            for (index, run) in spawn_commands {
                let timeout = crate::scheduler::check_timeout(&state);
                let (passed, output, ran) =
                    match requirement_check_context(&state, &requirement, index).await {
                        Ok(ctx) => {
                            let (passed, output) = run_shell_check(&run, &ctx, timeout).await;
                            (passed, output, true)
                        }
                        Err(error) => (false, Some(error.message), false),
                    };
                let _change = CHANGES.lock().await;
                let Ok((mut current, _)) = load(&state, requirement_id).await else {
                    return;
                };
                if current.status != RequirementStatus::Active {
                    return;
                }
                let now = Utc::now();
                if let Some(cond) = current.acceptance.get_mut(index)
                    && !cond.manual
                {
                    cond.met = passed;
                    cond.met_at = passed.then_some(now);
                    cond.status = if passed {
                        AcceptanceStatus::Passed
                    } else {
                        AcceptanceStatus::Failed
                    };
                    cond.checked_at = Some(now);
                    cond.output = output;
                    if !passed && ran {
                        failed_items.push(crate::scheduler::FailedCheckItem {
                            label: cond.label.clone(),
                            detail: check_detail(&cond.check),
                            output: cond.output.clone(),
                            analysis: None,
                        });
                    }
                }
                let _ = save_requirement(&state, current).await;
            }
            {
                let _change = CHANGES.lock().await;
                let _ = settle(&state, requirement_id).await;
            }
            if !failed_items.is_empty() {
                crate::scheduler::notify_check_failures(crate::scheduler::CheckFailureNotice {
                    id: 0,
                    brain_session_id: brain_id,
                    requirement_id,
                    ticket_id: None,
                    key: None,
                    title,
                    provider: None,
                    failures: failed_items,
                });
            }
            crate::scheduler::wake();
        });
    }

    Ok(())
}

async fn get_settings(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    // The scheduling view carries the native-chat count beside the slots: the
    // number a refused start names is the number the panel shows, read from
    // the one place that also releases what nothing stands behind any more.
    let mut view = serde_json::to_value(crate::scheduler::configured_settings(&state).await?)
        .map_err(ApiError::internal)?;
    view["native_chats"] = json!(crate::conversations::chat_load(&state));
    view["native_chats"]["idle_stop"] = json!(crate::idle_stop::summary(&state).await);
    // One count for both, the one the scheduler decides by.
    let pool = crate::endpoint_routing::Pool::load(&state).await?;
    view["endpoint_load"] = json!(pool.telemetry(&crate::scheduler::settings(&state)));
    view["slots_in_use"] = json!(crate::slots::InUse::new(pool.running, &pool.remote, true));
    Ok(Json(view))
}

async fn put_settings(
    State(state): State<AppState>,
    Json(settings): Json<crate::scheduler::Settings>,
) -> Result<Json<Value>, ApiError> {
    crate::scheduler::save_settings(&state, &settings).await?;
    // Resuming, or a slot more, can start what waits now rather than at the next tick.
    crate::scheduler::wake();
    Ok(Json(json!(settings)))
}

/// The report a ticket stands at. Once a worker on another machine goes on in
/// the same session, Tendly's note that it was held up is no longer it.
async fn standing_report(
    state: &AppState,
    ticket: &Ticket,
    session: SessionId,
) -> Result<Option<tendly_domain::AgentReport>, ApiError> {
    let goes_on = ticket.machine.is_some() && ticket.stall.is_none();
    db(state, move |store| {
        if goes_on {
            store.latest_report_said(session)
        } else {
            store.latest_worker_report(session)
        }
    })
    .await
}

/// The report the person is shown. What held up a worker on another machine is
/// told by `stall` and `remote`, in the page's own words; Tendly's note of it
/// would only cover what the worker itself said last.
async fn shown_report(
    state: &AppState,
    ticket: &Ticket,
    session: SessionId,
) -> Result<Option<tendly_domain::AgentReport>, ApiError> {
    if ticket.machine.is_none() {
        return standing_report(state, ticket, session).await;
    }
    db(state, move |store| store.latest_report_said(session)).await
}

/// Whether only automated checks running now stand between handed-over work
/// and its delivery, as the screen's `checksUnderWay` has it. A check a
/// restart left behind has no runner and stays the person's to start again.
fn checks_under_way(ticket: &Ticket) -> bool {
    let mut conditions = ticket.acceptance.clone();
    normalize_conditions(&mut conditions, CheckTarget::Ticket(ticket.id));
    let running = |c: &Acceptance| {
        c.status == AcceptanceStatus::Running
            && matches!(
                c.check,
                AcceptanceCheck::Command { .. } | AcceptanceCheck::File { .. }
            )
    };
    let follows = |c: &Acceptance| {
        c.check == AcceptanceCheck::Review
            && c.status == AcceptanceStatus::Pending
            && c.output.is_none()
            && c.review_retry
                .as_ref()
                .is_none_or(|retry| retry.last_failure.is_none())
    };
    ticket.stage == TicketStage::Review
        && conditions.iter().any(|c| !c.met && running(c))
        && conditions
            .iter()
            .all(|c| c.status != AcceptanceStatus::Skipped && (c.met || running(c) || follows(c)))
}

/// Whether a ticket waits for the person, by the same rules as the screen's
/// "waiting for you" bar (apps/web/src/features/orchestrator.ts): a failed
/// start, work to accept, or a worker that asks, is stuck or waits for an
/// approval. Not a worker whose turn ended without a report (Tendly reminds
/// it), nor handed-over work the brain sent back and that is being worked on,
/// nor work that only waits for its running checks.
fn needs_person(
    ticket: &Ticket,
    activity: Option<&str>,
    report: Option<ReportState>,
    start_failed: bool,
) -> bool {
    match ticket.stage {
        TicketStage::Queued => start_failed,
        TicketStage::Review => {
            !matches!(activity, Some("working" | "starting")) && !checks_under_way(ticket)
        }
        TicketStage::Running if ticket.stall.is_some() => ticket
            .stall
            .as_ref()
            .is_some_and(|stall| !stall.pending_failover),
        TicketStage::Running => {
            activity == Some("waiting_for_approval")
                || matches!(
                    report,
                    Some(ReportState::Waiting | ReportState::Blocked | ReportState::Failed)
                )
        }
        _ => false,
    }
}

/// Coarse reasons for notifications. The original error or report stays in the ledger.
fn worker_quota_exhausted(state: &AppState, session: SessionId) -> bool {
    state
        .chats
        .get(session)
        .is_some_and(|chat| chat.quota_exhausted())
}

fn checks_failed(conditions: &[Acceptance]) -> bool {
    conditions
        .iter()
        .any(|condition| condition.effective_status() == AcceptanceStatus::Failed)
}

/// Whether a ticket that does not wait for the person counts as running, as
/// the drawer's "Running" filter has it: a worker in a turn or between turns
/// having reported, or handed-over work sent back and being worked on or having
/// its checks run. Not a
/// worker idle after a turn without a report.
async fn reads_running(state: &AppState, ticket: &Ticket) -> Result<bool, ApiError> {
    if ticket.stall.is_some() {
        return Ok(false);
    }
    let working = |session| {
        matches!(
            crate::agent_sessions::activity(state, session),
            "working" | "starting"
        )
    };
    match (ticket.stage, ticket.session_id) {
        (TicketStage::Review, Some(session)) => Ok(working(session) || checks_under_way(ticket)),
        (TicketStage::Running, None) => Ok(true),
        (TicketStage::Running, Some(session)) => {
            if working(session) {
                return Ok(true);
            }
            Ok(!db(state, move |store| store.last_worker_turn(session))
                .await?
                .is_some_and(|turn| !turn.reported))
        }
        _ => Ok(false),
    }
}

/// Every brain, with how much it has running and how much waits for the
/// person, for the sidebar's entry; and the sessions it owns, which the
/// workspace lists leave out.
async fn list_brains(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let settings = crate::scheduler::settings(&state);
    let (ids, archived_ids) = db(&state, |store| {
        use tendly_domain::AgentRole;
        Ok((
            store.sessions_with_role(AgentRole::Brain, false)?,
            store.sessions_with_role(AgentRole::Brain, true)?,
        ))
    })
    .await?;
    let mut managed_sessions = db(&state, |store| {
        let mut managed = store.sessions_with_role(AgentRole::Verifier, false)?;
        managed.extend(store.sessions_with_role(AgentRole::Reviewer, false)?);
        Ok(managed)
    })
    .await?;
    let mut brains = Vec::new();
    for id in ids {
        managed_sessions.extend(db(&state, move |store| store.agent_children(id)).await?);
        let Some(session) = db(&state, move |store| store.get_session(id)).await? else {
            continue;
        };
        let requirements = db(&state, move |store| store.requirements_of(id)).await?;
        let (mut running, mut waiting) = (0, 0);
        let mut open = Vec::new();
        let mut workers = Vec::new();
        let mut ticket_sessions = Vec::new();
        let mut ticket_notices = Vec::new();
        let mut requirement_notices = Vec::new();
        for requirement in requirements {
            let rid = requirement.id;
            let tickets = db(&state, move |store| store.tickets_of(rid)).await?;
            workers.extend(tickets.iter().filter_map(|ticket| ticket.session_id));
            workers.extend(
                tickets
                    .iter()
                    .flat_map(|ticket| ticket.restarts.iter())
                    .filter_map(|restart| restart.from_session_id),
            );
            ticket_sessions.extend(ticket_session_marks(&state, &tickets).await?);
            requirement_notices.push(json!({
                "id": requirement.id, "title": requirement.title, "status": requirement.status,
                "acceptance_failed": checks_failed(&requirement.acceptance),
            }));
            for draft in tickets.iter().filter(|ticket| {
                ticket.stage == TicketStage::Draft && ticket.follow_up_to.is_some()
            }) {
                ticket_notices.push(json!({
                    "id": draft.id, "requirement_id": requirement.id, "requirement_title": requirement.title,
                    "key": draft.key, "stage": draft.stage, "follow_up_to": draft.follow_up_to,
                }));
            }
            let mut here = 0;
            match requirement.status {
                RequirementStatus::Draft => here += 1,
                RequirementStatus::Active => {
                    for ticket in &tickets {
                        // The one of this machine only stands in for a worker elsewhere.
                        let remote = crate::remote_dispatch::view(&state, ticket).await?;
                        let activity = match &remote {
                            Some(remote) => remote["activity"].as_str(),
                            None => ticket
                                .session_id
                                .map(|id| crate::agent_sessions::activity(&state, id)),
                        };
                        let there = remote
                            .as_ref()
                            .filter(|_| ticket.stage == TicketStage::Running)
                            .and_then(crate::remote_dispatch::needs_person);
                        let report = match (ticket.stage, ticket.session_id) {
                            (TicketStage::Running, Some(id)) => {
                                standing_report(&state, ticket, id).await?
                            }
                            _ => None,
                        };
                        let report_state = report.as_ref().map(|report| report.state);
                        let switching = ticket
                            .stall
                            .as_ref()
                            .is_some_and(|stall| stall.pending_failover);
                        let worker_quota = !switching
                            && ticket.stage == TicketStage::Running
                            && ticket
                                .session_id
                                .is_some_and(|id| worker_quota_exhausted(&state, id));
                        let approvals = ticket_permissions(&state, ticket).await;
                        let has_approval = !approvals.is_empty();
                        let watchdog_waiting = if let (TicketStage::Running, Some(id)) =
                            (ticket.stage, ticket.session_id)
                        {
                            crate::worker_watchdog::observation(&state, id)
                                .await
                                .warning
                                .is_some()
                        } else {
                            false
                        };
                        let reserve =
                            crate::quota_reserve::for_ticket(&state, ticket, &settings, false)
                                .await?;
                        let quota_reserve = reserve
                            .as_ref()
                            .is_some_and(|reserve| reserve.below_reserve)
                            && (ticket.stage == TicketStage::Running
                                && ticket.stall.is_none()
                                && !matches!(
                                    ticket.routing.work_phase,
                                    Some(
                                        tendly_domain::WorkPhase::Verification
                                            | tendly_domain::WorkPhase::WrapUp
                                    )
                                )
                                && ticket
                                    .session_id
                                    .is_some_and(|id| crate::agent::live(&state, id)));
                        let start_error = crate::scheduler::start_error(ticket.id).or_else(|| {
                            (ticket.stage == TicketStage::Queued)
                                .then(|| crate::scheduler::ticket_blocked(&state, ticket))
                                .flatten()
                        });
                        if matches!(
                            ticket.stage,
                            TicketStage::Queued | TicketStage::Running | TicketStage::Review
                        ) {
                            let blocked_report = report.as_ref().filter(|report| {
                                matches!(report.state, ReportState::Blocked | ReportState::Failed)
                            });
                            ticket_notices.push(json!({
                                "id": ticket.id, "requirement_id": requirement.id, "requirement_title": requirement.title,
                                "key": ticket.key, "stage": ticket.stage, "activity": activity, "report": report_state,
                                "start_failed": start_error.is_some(), "approvals": approvals,
                                "worker_quota": worker_quota, "quota_reserve": quota_reserve,
                                "stall": ticket.stall.as_ref().filter(|_| !switching).map(|stall| stall.kind),
                                "quota": start_error.as_deref().is_some_and(crate::failure::is_quota)
                                    || blocked_report.is_some_and(|report| crate::failure::is_quota(&report.summary) || report.detail.as_deref().is_some_and(crate::failure::is_quota)),
                                "acceptance_failed": checks_failed(&ticket.acceptance) || ticket.acceptance.iter().any(|condition|
                                    condition.check == AcceptanceCheck::Review && !condition.met
                                        && condition.output.as_deref().is_some_and(|output| output.starts_with(crate::verifier::REVIEW_UNAVAILABLE))),
                                "acceptance_running": ticket.acceptance.iter().any(|condition|
                                    if condition.check == AcceptanceCheck::Review {
                                        !condition.met && (condition.status == AcceptanceStatus::Running
                                            || (condition.status == AcceptanceStatus::Pending && condition.output.is_none()))
                                    } else {
                                        condition.status == AcceptanceStatus::Running && is_check_running(CheckTarget::Ticket(ticket.id))
                                    }),
                            }));
                        }
                        if has_approval
                            || watchdog_waiting
                            || quota_reserve
                            || worker_quota
                            || there.unwrap_or_else(|| {
                                needs_person(ticket, activity, report_state, start_error.is_some())
                            })
                        {
                            here += 1;
                        } else if reads_running(&state, ticket).await? {
                            running += 1;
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
        managed_sessions.push(id);
        managed_sessions.extend(workers.iter().copied());
        brains.push(json!({
            "session": session, "running": running, "waiting": waiting,
            "requirements": open, "worker_session_ids": workers,
            "ticket_sessions": ticket_sessions,
            "approvals": crate::conversations::pending_permissions(&state, id),
            "ticket_notices": ticket_notices, "requirement_notices": requirement_notices,
        }));
    }
    managed_sessions.sort();
    managed_sessions.dedup();
    Ok(Json(
        json!({ "brains": brains, "archived_brain_ids": archived_ids, "managed_session_ids": managed_sessions }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrainInput {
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

/// A new brain: a structured session of any agent client, kept, with the
/// role given before it ever starts.
async fn create_brain(
    State(state): State<AppState>,
    Json(input): Json<BrainInput>,
) -> Result<(axum::http::StatusCode, Json<Value>), ApiError> {
    let session = new_brain(
        &state,
        input.provider,
        input.endpoint_profile_id,
        None,
        input.title,
        None,
    )
    .await?;
    if let Some(endpoint) = session.endpoint_profile_id {
        crate::preferences::remember_endpoint(&state, input.provider, endpoint).await;
    }
    Ok((axum::http::StatusCode::CREATED, Json(json!(session))))
}

/// Create a brain session on `provider` and a usable endpoint, in a new
/// neutral directory. `handoff_source` copies that session's conversation in,
/// to be carried with the first message (a handoff between clients).
pub(crate) async fn new_brain(
    state: &AppState,
    provider: ProviderKind,
    endpoint_profile_id: Option<Uuid>,
    model: Option<String>,
    title: Option<String>,
    handoff_source: Option<SessionId>,
) -> Result<Session, ApiError> {
    if crate::adapters::adapter(provider).is_none() {
        return Err(ApiError::bad(format!(
            "{} cannot be the brain: only an agent client can.",
            provider.label(),
        )));
    }
    // Named, and usable now: there is no default endpoint to fall back on.
    let endpoint =
        crate::endpoint_usability::require(state, endpoint_profile_id, provider, model.as_deref())
            .await?
            .id;
    let title = title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("Super agent")
        .to_owned();
    let mut create = json!({
        "interaction_mode": "structured",
        "provider": provider,
        "title": title,
        "endpoint_profile_id": endpoint,
        "ephemeral": false,
    });
    if let Some(model) = model {
        create["model"] = json!(model);
    }
    let create: crate::CreateSession =
        serde_json::from_value(create).map_err(|error| ApiError::bad(error.to_string()))?;
    let directory = state
        .state_dir
        .join("brains")
        .join(Uuid::new_v4().to_string());
    tokio::fs::create_dir_all(&directory)
        .await
        .map_err(ApiError::internal)?;
    let directory = directory
        .to_str()
        .ok_or_else(|| ApiError::internal("Invalid brain directory"))?
        .to_owned();
    let backing = db(state, move |store| store.create_brain_directory(&directory)).await?;
    let (_, Json(session)) =
        crate::create_session(State(state.clone()), Path(backing.id), Json(create)).await?;
    let id = session.id;
    db(state, move |store| {
        // Copied messages must see the role too: the first prompt names
        // ordinary chats, but a brain keeps its chosen or default name.
        store.set_session_role(id, Some(tendly_domain::AgentRole::Brain))?;
        if let Some(source) = handoff_source {
            store.carry_conversation(source, id)?;
        }
        store
            .get_session(id)?
            .ok_or(tendly_persistence::DbError::QueryReturnedNoRows)
    })
    .await
}
