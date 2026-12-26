//! The super agent's ledger: requirements, the tickets they are split into,
//! and what each must meet to count as done (docs/super-agent.md).
//!
//! The ledger, not the brain, says how far a piece of work is: a ticket's
//! stage moves only by what Tendly saw happen (approved, started, reported
//! ready, accepted), and a requirement is done when its tickets are
//! delivered and its acceptance conditions met.

use crate::{ProviderKind, SessionId, WorkspaceId};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub type RequirementId = Uuid;
pub type TicketId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequirementStatus {
    /// Planned, not yet approved to start.
    Draft,
    Active,
    /// Every ticket delivered and every condition met.
    Done,
    Cancelled,
}

/// What a ticket hands over, which says what "delivered" means for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deliverable {
    /// A reviewed diff, merged into its target branch.
    Code,
    /// A file at a path, accepted by the person.
    File,
    /// A conclusion in a report, adopted by the person.
    Conclusion,
    /// Something done outside Tendly, confirmed by the person.
    External,
    /// A release or a production operation.
    Release,
}

/// Where a ticket is. Moves forward only on what Tendly saw happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketStage {
    /// Planned; waits for the person to approve the start.
    Draft,
    /// Approved; waits for what it depends on and a free slot.
    Queued,
    /// A worker has it.
    Running,
    /// The worker reported it ready; waits for acceptance.
    Review,
    Delivered,
    Cancelled,
}

impl TicketStage {
    /// How far this stage is toward delivery, for an estimate that says it
    /// is one.
    pub fn weight(&self) -> f64 {
        match self {
            TicketStage::Draft | TicketStage::Queued | TicketStage::Cancelled => 0.0,
            TicketStage::Running => 0.35,
            TicketStage::Review => 0.75,
            TicketStage::Delivered => 1.0,
        }
    }
}

/// How a condition is checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AcceptanceCheck {
    /// A command in the ticket's directory that must exit 0.
    Command { run: String },
    /// A file that must exist, relative to the ticket's directory.
    File { path: String },
    /// The person says it is met.
    Person,
    /// An independent review finds nothing blocking.
    Review,
}

/// Latest evaluation state of an acceptance condition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcceptanceStatus {
    /// Not yet evaluated (or waiting for human / review confirmation).
    #[default]
    Pending,
    /// Currently running in the background.
    Running,
    /// Passed automatically or marked met by the person.
    Passed,
    /// Failed (non-zero exit, timeout, missing/escaping file, etc.).
    Failed,
    /// Legacy review that was skipped when no reviewer endpoint was eligible.
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Acceptance {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    pub label: String,
    /// A requirement check's workspace. Stored as an id after planning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(flatten)]
    pub check: AcceptanceCheck,
    #[serde(default)]
    pub met: bool,
    #[serde(default)]
    pub met_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub status: AcceptanceStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// True when the person manually marked or overrode a non-person check.
    #[serde(default)]
    pub manual: bool,
    /// Who decided its latest state: Tendly (an exit code, a file), the
    /// verifier (a review), or the person. Absent on rows from before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judged_by: Option<Judge>,
    /// For a `command`: the equivalent command Tendly runs instead, as the
    /// verifier proposed it (the original wrapped, e.g. `corepack pnpm test`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_as: Option<String>,
    /// What the verifier concluded about it last: a review's verdict, or its
    /// triage of a failed command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier: Option<VerifierNote>,
    /// Reruns the verifier asked for after fixing the environment, this round.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reruns: u8,
    /// Dispatch history survives a new reviewer session and a server restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_retry: Option<ReviewRetry>,
    /// The person check Tendly added because the plan named none. At R0/R1,
    /// with automatic delivery on, Tendly confirms it itself once every
    /// other condition passes; a person check the brain named is never
    /// implicit.
    #[serde(default, skip_serializing_if = "is_false")]
    pub implicit: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRetry {
    pub endpoints: BTreeMap<Uuid, ReviewEndpointRetry>,
    pub unavailable_notified: bool,
    pub paused: bool,
    /// A follow-up was requested without changing the active review round.
    #[serde(default)]
    pub requested: bool,
    /// The dispatched round that may still record a verdict on this condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<ReviewRound>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_head: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rounds: Vec<VerifierNote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_head: Option<String>,
    #[serde(default)]
    pub post_delivery: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_head: Option<String>,
    #[serde(default)]
    pub repair_attempts: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_message: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_stopped: Option<String>,
    /// How the last review attempt failed, until a new round starts: which
    /// endpoint, which reviewer session and why. The person's "retry on another
    /// endpoint" excludes `endpoint`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure: Option<ReviewFailure>,
    /// Ended by hand before it concluded: no more rounds, retries or
    /// failure notices for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<ReviewEnded>,
    /// Live or latest review budget usage for the active/last review round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<ReviewBudgetUsage>,
}

/// One failed review attempt, structured for the ticket view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewFailure {
    pub kind: ReviewFailureKind,
    /// The reviewer's endpoint profile; absent when it is not known (the
    /// reviewer session was gone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_name: Option<String>,
    /// The reviewer session that failed, when there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// What the client or Tendly said, clipped.
    pub error: String,
    pub at: DateTime<Utc>,
}

/// Who ended a review by hand, and when.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewEnded {
    pub by: crate::Settler,
    pub at: DateTime<Utc>,
}

/// Tool-call and duration budget usage for a review round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewBudgetUsage {
    pub tool_calls: usize,
    pub max_tool_calls: usize,
    pub duration_secs: u64,
    pub max_duration_secs: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub warning_sent: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub limit_reached: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub timed_out: bool,
}

/// Summary of the integration ticket that covers a constituent ticket's review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationTarget {
    pub id: TicketId,
    pub key: String,
    pub title: String,
    pub stage: TicketStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRound {
    pub id: Uuid,
    pub reviewer: SessionId,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewEndpointRetry {
    pub failures: u8,
    pub retry_at: Option<DateTime<Utc>>,
    pub last_error: String,
    pub notified: BTreeSet<ReviewFailureKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewFailureKind {
    Launch,
    Turn,
    Exited,
    Model,
    Quota,
    RateLimit,
    Auth,
    /// The assigned reviewer session no longer exists.
    Gone,
}

fn is_zero(value: &u8) -> bool {
    *value == 0
}

/// Who decided a condition's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Judge {
    /// Tendly itself: a command's exit code, a file's presence.
    Tendly,
    /// The verifier session, for a `review` condition.
    Verifier,
    Person,
}

/// A verifier's conclusion about one condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Review: nothing blocking.
    Pass,
    /// Review: something must change first.
    Blocking,
    /// Command triage: the environment, not the work, made it fail.
    Environment,
    /// Command triage: the work itself fails.
    RealFailure,
}

impl Verdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Blocking => "blocking",
            Verdict::Environment => "environment",
            Verdict::RealFailure => "real_failure",
        }
    }
    pub fn parse(name: &str) -> Option<Verdict> {
        [
            Verdict::Pass,
            Verdict::Blocking,
            Verdict::Environment,
            Verdict::RealFailure,
        ]
        .into_iter()
        .find(|verdict| verdict.as_str() == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifierNote {
    pub session_id: SessionId,
    pub verdict: Verdict,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_head: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub limited: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncovered: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<ReviewBudgetUsage>,
    pub at: DateTime<Utc>,
}

impl Acceptance {
    pub fn person(label: &str) -> Self {
        Acceptance {
            id: Uuid::new_v4(),
            workspace: None,
            label: label.to_owned(),
            check: AcceptanceCheck::Person,
            met: false,
            met_at: None,
            status: AcceptanceStatus::Pending,
            checked_at: None,
            output: None,
            manual: false,
            judged_by: None,
            run_as: None,
            verifier: None,
            reruns: 0,
            review_retry: None,
            implicit: false,
        }
    }
    /// Status taking legacy rows into account (older rows may have `met: true`
    /// without an explicit `status`).
    pub fn effective_status(&self) -> AcceptanceStatus {
        if self.status == AcceptanceStatus::Pending && self.met {
            AcceptanceStatus::Passed
        } else {
            self.status
        }
    }
    /// What a ticket of this kind must meet when its plan names nothing.
    pub fn defaults(deliverable: Deliverable) -> Vec<Acceptance> {
        vec![Acceptance {
            implicit: true,
            ..Acceptance::person(match deliverable {
                Deliverable::Code => "Diff reviewed",
                Deliverable::File => "File accepted",
                Deliverable::Conclusion => "Conclusion adopted",
                Deliverable::External | Deliverable::Release => "Confirmed done",
            })
        }]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Requirement {
    pub id: RequirementId,
    /// The brain that planned it, and whose conversation follows it.
    pub brain_session_id: SessionId,
    pub title: String,
    pub goal: String,
    /// Higher goes first.
    pub priority: i64,
    pub status: RequirementStatus,
    pub acceptance: Vec<Acceptance>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ticket {
    pub id: TicketId,
    pub requirement_id: RequirementId,
    /// Its short name within the requirement ("A", "B"), as the plan named it.
    pub key: String,
    pub title: String,
    /// The complete, self-contained task its worker is sent.
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up_to: Option<TicketId>,
    pub deliverable: Deliverable,
    pub stage: TicketStage,
    pub provider: ProviderKind,
    pub endpoint_id: Option<Uuid>,
    /// The paired machine its worker runs on, by pairing id; `None` is this
    /// machine. `endpoint_id` is then one of that machine's endpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<Uuid>,
    #[serde(flatten)]
    pub routing: TicketRouting,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Requested Codex speed, independently of reasoning effort.
    #[serde(default)]
    pub codex_fast: bool,
    pub workspace_id: WorkspaceId,
    /// A worktree and branch of its own.
    pub isolated: bool,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub push_to: Vec<String>,
    /// The worker's starting commit, preserved when the worker is restarted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<bool>,
    /// Integration ticket: defers R0/R1 constituent code reviews until integration.
    #[serde(default, skip_serializing_if = "is_false")]
    pub integration: bool,
    /// Paths it expects to change, to warn when two running tickets overlap.
    pub scope: Vec<String>,
    pub depends_on: Vec<TicketId>,
    pub acceptance: Vec<Acceptance>,
    /// The worker session that has it now, if any.
    pub session_id: Option<SessionId>,
    /// `brain` or `person`.
    pub created_by: String,
    /// Why its worker stopped working on it, while it is held up: the
    /// client ran out of quota, failed a turn or exited. Cleared when the
    /// worker reports again or the ticket is restarted.
    #[serde(default)]
    pub stall: Option<Stall>,
    /// Each time it was moved to a new worker session, oldest first.
    #[serde(default)]
    pub restarts: Vec<Restart>,
    /// Its risk tier and where it came from. Absent on a ticket from before
    /// tiers: [`Ticket::risk`] infers one.
    #[serde(default, rename = "risk", skip_serializing_if = "Option::is_none")]
    pub risk_record: Option<crate::Risk>,
    /// The person accepted it with conditions still unmet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forced: Option<crate::ForcedAcceptance>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stall_recoveries: Vec<StallRecovery>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Ticket {
    /// Its tier, inferred for a ticket from before tiers.
    pub fn risk(&self) -> crate::Risk {
        self.risk_record
            .clone()
            .unwrap_or_else(|| crate::Risk::legacy(self.deliverable, &self.push_to))
    }

    pub fn tier(&self) -> crate::RiskTier {
        self.risk_record
            .as_ref()
            .map(|risk| risk.tier)
            .unwrap_or_else(|| crate::default_tier(self.deliverable, &self.push_to))
    }
}

/// An automatic recovery claimed by the watchdog, even if the launch fails.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StallRecovery {
    pub action: StallRecoveryAction,
    pub reason: String,
    pub at: DateTime<Utc>,
    pub session_id: SessionId,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct TicketRouting {
    /// None infers compatible endpoints; an empty explicit list pins the ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_endpoints: Option<Vec<Uuid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub providers: Option<Vec<ProviderKind>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_phase: Option<WorkPhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_switch: Option<EndpointSwitch>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StallRecoveryAction {
    ResumeInterrupted,
    InterruptTool,
    Restart,
    SwitchEndpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkPhase {
    Coding,
    Verification,
    WrapUp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndpointSwitch {
    pub endpoint_id: Uuid,
    pub reason: String,
    pub at: DateTime<Utc>,
}

/// What stopped a ticket's worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StallKind {
    /// The endpoint's quota or credit is used up.
    Quota,
    /// The endpoint limits how fast it is called.
    RateLimit,
    /// The endpoint refused the account or key.
    Auth,
    /// The client failed the turn for another reason.
    Failed,
    /// The client process ended by itself.
    Exited,
    /// The watchdog exhausted the options for a worker making no progress.
    NoProgress,
    /// The worker finished turns, was reminded, and still sent no report (or
    /// cannot: its client has no Tendly tools). Its last reply is kept as a
    /// candidate report.
    Unreported,
}

impl StallKind {
    /// Whether the endpoint itself is out of service, so no new ticket
    /// should be sent to it until it recovers.
    pub fn holds_endpoint(&self) -> bool {
        matches!(
            self,
            StallKind::Quota | StallKind::RateLimit | StallKind::Auth
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stall {
    pub kind: StallKind,
    /// One line for the person, e.g. "Gemini Pro: quota used up, resets in 3h51m".
    pub reason: String,
    /// What the client said, clipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The worker session that stopped.
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_id: Option<Uuid>,
    /// When the endpoint said its limit resets, if it said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
    pub since: DateTime<Utc>,
    /// The scheduler must attempt recovery before notifying the brain.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending_failover: bool,
    /// `unreported`: the worker's last reply in full, which the person or the
    /// brain can adopt as its delivery report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<String>,
}

/// A started ticket moved to a new worker session in the same checkout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Restart {
    pub from_session_id: Option<SessionId>,
    pub from_provider: ProviderKind,
    pub from_endpoint_id: Option<Uuid>,
    pub to_session_id: SessionId,
    pub to_provider: ProviderKind,
    pub to_endpoint_id: Option<Uuid>,
    /// `brain` or `person`.
    pub by: String,
    /// Why it was restarted: the stall it was in, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub at: DateTime<Utc>,
}
