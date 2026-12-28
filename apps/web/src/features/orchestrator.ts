/**
 * The super agent's ledger as the screen reads it (docs/super-agent.md): the
 * brains, their requirements and tickets, and what waits for the person.
 * Everything here is computed by the server or derived from what it sent;
 * nothing is read out of the brain's replies.
 */
import {
  machineHeld,
  machineName,
  machineWaiting,
  remoteChoices,
  remoteKind,
  remoteText,
  remoteTrouble,
  type TicketRemote,
} from "./ticket-remote";
import { serverText } from "./server-text";
import type { EndpointProfile, ProviderKind, Session } from "@tendly/protocol";
import { computed, reactive, ref, shallowRef } from "vue";
import { json, request } from "./api";
import { permissionTarget, type PermissionRequest } from "./chat-approvals";
import { profileUsable } from "./profile-preferences";
import { formatDuration } from "./system-format";
import type { RequirementNoticeState, TicketNoticeState } from "./ticket-notifications";
import type { TicketTokens } from "./ticket-run";

export interface ObjectRef {
  kind:
    | "requirement"
    | "ticket"
    | "session"
    | "report"
    | "event"
    | "condition"
    | "evidence"
    | "operation"
    | "message"
    | "approval";
  id: string;
}

export interface RoutingReceipt {
  accepted?: boolean;
  delivery?: "delivered" | "steered" | "queued" | "parked" | "closed" | "uncertain" | "withdrawn";
  reason?: string;
  replaces_session?: ObjectRef | null;
}

export type TicketStage = "draft" | "queued" | "running" | "review" | "delivered" | "cancelled";
export type RequirementStatus = "draft" | "active" | "done" | "cancelled";
export type Deliverable = "code" | "file" | "conclusion" | "external" | "release";
export type ReportState = "progress" | "waiting" | "ready" | "blocked" | "failed" | "no_action";

export type AcceptanceStatus = "pending" | "running" | "passed" | "failed" | "skipped";

/** Who decided a condition's state: Tendly (exit code, file), the verifier (a review), or the person. */
export type Judge = "tendly" | "verifier" | "person";
export type Verdict = "pass" | "blocking" | "environment" | "real_failure";

export interface ReviewBudgetUsage {
  tool_calls: number;
  max_tool_calls: number;
  duration_secs: number;
  max_duration_secs: number;
  warning_sent?: boolean;
  limit_reached?: boolean;
  timed_out?: boolean;
}

export interface IntegrationTarget {
  id: string;
  key: string;
  title: string;
  stage: TicketStage;
}

export interface VerifierNote {
  session_id: string;
  verdict: Verdict;
  summary: string;
  issues?: string[];
  suggestions?: string[];
  reviewed_head?: string;
  limited?: boolean;
  uncovered?: string[];
  budget?: ReviewBudgetUsage | null;
  at: string;
}

export type ReviewFailureKind = "launch" | "turn" | "exited" | "model" | "quota" | "rate_limit" | "auth" | "gone";

/** How the last review attempt failed: which endpoint and reviewer session, and why. */
export interface ReviewFailure {
  kind: ReviewFailureKind;
  /** Absent when the reviewer session was gone and its endpoint is not known. */
  endpoint?: string | null;
  endpoint_name?: string | null;
  session?: string | null;
  error: string;
  at: string;
}

export interface Acceptance {
  workspace?: string;
  label: string;
  kind: "command" | "file" | "person" | "review";
  run?: string;
  path?: string;
  met: boolean;
  met_at?: string | null;
  status?: AcceptanceStatus;
  checked_at?: string | null;
  output?: string | null;
  manual?: boolean;
  judged_by?: Judge | null;
  /** The equivalent command Tendly runs instead, as the verifier proposed it. */
  run_as?: string | null;
  verifier?: VerifierNote | null;
  review_retry?: {
    requested?: boolean;
    post_delivery?: boolean;
    delivery_head?: string;
    rounds?: VerifierNote[];
    repair_attempts?: number;
    repair_message?: string;
    repair_stopped?: string;
    paused?: boolean;
    /** The review round under way: its reviewer session. */
    round?: { id: string; reviewer: string } | null;
    last_failure?: ReviewFailure | null;
    /** Ended by hand before it concluded: no more rounds, retries or failure notices. */
    ended?: { by: Settler; at: string } | null;
    budget?: ReviewBudgetUsage | null;
  };
  reruns?: number;
}

/** Who settled a ticket or ended its review by hand. */
export type Settler = "person" | "brain";
/**
 * What settling a ticket would do now, as the server says: deliver one
 * waiting for acceptance (`confirm` at R2/R3: a reason and a confirmation),
 * or end the review a delivered one still has open.
 */
export interface SettleOffer {
  action: "settle" | "end_review";
  confirm: boolean;
}

/** A ticket's progress note (see docs/agent-tools.md, tendly_report `notes`). */
export interface ProgressNote {
  done: string;
  current: string;
  next: string;
  findings: string;
  uncommitted: string;
  /** How many updates it has had. */
  revision: number;
  updated_at: string;
}

export interface Report {
  id: number;
  state: ReportState;
  summary: string;
  detail?: string | null;
  question?: string | null;
  /** What a question offers beyond its text, and who answered it (only on a question). */
  ask?: ReportAsk | null;
  created_at: string;
}

/** A worker's question made quick to answer (see docs/agent-tools.md, tendly_report). */
export interface ReportAsk {
  report_id: number;
  /** Replies the person sends with one click. */
  options: string[];
  /** One command the person is asked to run; shown with a copy button. */
  command?: string | null;
  /** A read-only check Tendly runs; when it succeeds the worker goes on by itself. */
  check?: {
    run: string;
    expect?: string | null;
    every_seconds: number;
    until: string;
    status: "watching" | "met" | "expired" | "stopped";
    runs: number;
    next_at?: string | null;
    last_at?: string | null;
    last_output?: string | null;
  } | null;
  /** Who answered: the person, the brain, or the check (`auto`). */
  answer?: { by: "person" | "brain" | "auto"; text: string; at: string } | null;
}

/** A question someone (the person, the brain or its check) already answered: the worker goes on. */
export const questionAnswered = (report: Report | null | undefined) =>
  report?.state === "waiting" && !!report.ask?.answer;

/** What stopped a ticket's worker (see docs/super-agent.md, "Worker 中断"). */
export type StallKind = "quota" | "rate_limit" | "auth" | "failed" | "exited" | "no_progress" | "unreported";

export interface StallRecovery {
  action: "resume_interrupted" | "interrupt_tool" | "restart" | "switch_endpoint";
  reason: string;
  at: string;
}

const RECOVERY_LABEL = {
  resume_interrupted: "Automatic resume",
  interrupt_tool: "Automatic interruption",
  restart: "Automatic restart",
  switch_endpoint: "Automatic endpoint switch",
} as const;

export function recoveryText(recovery: StallRecovery, t: (text: string, args?: Record<string, string>) => string) {
  return t("{action}: {reason}", {
    action: t(RECOVERY_LABEL[recovery.action]),
    reason: serverText(recovery.reason, t),
  });
}

/** Why a started ticket is held up: its worker ran out of quota, failed a turn or exited. */
export interface Stall {
  kind: StallKind;
  /** One line for the person, e.g. "哈基米 pro 额度用尽，3h51m 后重置". */
  reason: string;
  /** What the client said, clipped. */
  detail?: string | null;
  /** The worker session that stopped. */
  session_id: string;
  endpoint_id?: string | null;
  /** When the endpoint said its limit resets, if it said. */
  resets_at?: string | null;
  since: string;
  pending_failover?: boolean;
}

/** A started ticket moved to a new worker session in the same checkout. */
export interface TicketRestart {
  from_session_id: string | null;
  from_provider: ProviderKind;
  from_endpoint_id: string | null;
  to_session_id: string;
  to_provider: ProviderKind;
  to_endpoint_id: string | null;
  by: "brain" | "person" | "automatic" | "scheduler" | "watchdog";
  reason?: string | null;
  at: string;
}

/** An endpoint that gets no new tickets until `until` (out of quota, rate-limited or refused). */
export interface EndpointHold {
  endpoint_id: string;
  kind: StallKind;
  reason: string;
  since: string;
  until: string;
}

export function ticketSwitches(ticket: Ticket) {
  return [
    ...(ticket.dispatch_switch ? [ticket.dispatch_switch] : []),
    ...(ticket.restarts ?? [])
      .filter(restart => restart.by === "automatic" && restart.to_endpoint_id && restart.reason)
      .map(restart => ({ endpoint_id: restart.to_endpoint_id!, reason: restart.reason!, at: restart.at })),
  ];
}

export function ticketFallbacks(ticket: Ticket) {
  return ticket.fallback_options?.map(option => option.name ?? option.id).join(" → ") ?? "";
}

export interface Waiting {
  kind:
    | "account_slots"
    | "endpoint_slots"
    | "global_slots"
    | "requirement_slots"
    | "native_chat_slots"
    | "switch_slot"
    | "review_first"
    | "quota_reserve"
    // For a ticket that goes to another machine: what that machine lacks.
    | "machine"
    | "machine_away"
    | "machine_endpoint"
    | "machine_slots";
  endpoint?: string | null;
  used?: number | null;
  limit?: number | null;
  /** The scheduler's own sentence. */
  reason: string;
  /** Place in the line of waiting tickets, from 1. */
  position?: number | null;
}

type Translate = (source: string, values?: Record<string, string>) => string;

/** What a ticket in review waits for: its review, or the repair after one, queues for a slot like a new ticket does. */
export const reviewWaiting = (ticket: Pick<Ticket, "stage" | "waiting_for">) =>
  ticket.stage === "review" || ticket.stage === "delivered" ? (ticket.waiting_for ?? undefined) : undefined;

/** How many of the slots taken now are runs other machines sent here, or none. */
export const slotsForOthers = () => schedulerSettings.value.slots_in_use?.remote_runs ?? 0;
/** What a slot count says of them; empty when there are none, which is what most machines have. */
export function slotsForOthersText(t: Translate): string {
  const n = slotsForOthers();
  return n ? t("{n} of them for tickets other machines sent here", { n: String(n) }) : "";
}

/** What a queued ticket waits for, in a sentence: "Waiting for a free slot on claude code max (3/3)". */
export function waitingText(
  waiting: Waiting,
  t: Translate,
  ticket?: Pick<Ticket, "machine" | "machine_name" | "remote">,
): string {
  const count = waiting.used != null && waiting.limit != null ? ` (${waiting.used}/${waiting.limit})` : "";
  const endpoint = waiting.endpoint ?? "";
  switch (waiting.kind) {
    case "account_slots":
      return t("Waiting for a free account slot for {endpoint}", { endpoint }) + count;
    case "endpoint_slots":
      return t("Waiting for a free slot on {endpoint}", { endpoint }) + count;
    case "global_slots":
      return [t("Waiting for a free worker slot") + count, slotsForOthersText(t)].filter(Boolean).join(" · ");
    case "requirement_slots":
      return t("Waiting for a free slot in this requirement") + count;
    case "native_chat_slots":
      return t("Waiting for a free client process slot") + count;
    case "switch_slot":
      return t("Waiting for a worker slot to switch endpoints");
    case "review_first":
      return t("Free slots go to waiting reviews and repairs first");
    case "quota_reserve":
      return t("Waiting for {endpoint} quota to reset", { endpoint });
    default:
      return machineWaiting(waiting, ticket ? machineName(ticket, t) : t("another machine"), t) ?? waiting.reason;
  }
}

/** The short word beside a queued ticket that only waits: "Queued · No. 2". */
export const queueWord = (waiting: Waiting, t: Translate) =>
  waiting.position ? t("Queued · No. {n}", { n: String(waiting.position) }) : t("Queued");

export interface QuotaReserve {
  below_reserve: boolean;
  unknown: boolean;
  message?: string | null;
}

/**
 * How much acceptance a ticket needs (docs/super-agent.md, "风险档位"): R0 a
 * read-only conclusion, R1 ordinary code, R2 sensitive code, R3 a release or
 * production. Tendly's rules only raise it; only the person lowers it, with a
 * reason.
 */
export type RiskTier = "R0" | "R1" | "R2" | "R3";
export const RISK_TIERS: readonly RiskTier[] = ["R0", "R1", "R2", "R3"];
/** Who set a ticket's tier: inferred, the brain's plan, one of Tendly's rules, or the person. */
export type RiskSource = "default" | "brain" | "rule" | "person";
/** What "accept anyway" takes at a tier (crates/domain/src/risk.rs). */
export type ForcePolicy = "allowed" | "needs_reason" | "emergency_only";
export interface RiskChange {
  from?: RiskTier | null;
  to: RiskTier;
  by: RiskSource;
  reason?: string | null;
  paths?: string[];
  at: string;
}
export interface Risk {
  tier: RiskTier;
  source: RiskSource;
  reason?: string | null;
  /** Sensitive paths the worker's change touched, when a path rule raised it. */
  paths?: string[];
  history?: RiskChange[];
}
/** The person accepted a ticket with conditions still unmet. */
export interface ForcedAcceptance {
  tier: RiskTier;
  reason?: string | null;
  /** Released from the requirement page in an emergency (R3). */
  emergency?: boolean;
  /** Settled as done rather than accepted anyway, and by whom. */
  settled_by?: Settler | null;
  unmet?: string[];
  at: string;
}
/** A requirement's tier: its highest live ticket's, and where that came from. */
export interface RequirementRisk {
  tier: RiskTier;
  source: RiskSource;
  reason?: string | null;
  paths?: string[];
  ticket_id: string;
  key: string;
  /** Live tickets by tier, only the tiers that have any. */
  counts?: Partial<Record<RiskTier, number>>;
}
export interface RequirementOverride {
  ticket_id: string;
  key: string;
  tier: RiskTier;
  reason?: string | null;
  emergency?: boolean;
  unmet?: string[];
  at: string;
}
/** The longest reason the server keeps for a tier or an override, in characters. */
export const RISK_REASON_LIMIT = 500;

export interface Ticket {
  kind?: string;
  follow_up_to?: string;
  review_report_confirmed?: boolean;
  ref?: ObjectRef;
  last_progress_at?: string | null;
  watchdog_warning?: string | null;
  stall_recoveries?: StallRecovery[];
  approvals?: PermissionRequest[];
  permission_mode?: string;
  id: string;
  requirement_id: string;
  workspace_id: string;
  key: string;
  title: string;
  task: string;
  deliverable: Deliverable;
  stage: TicketStage;
  provider: ProviderKind;
  endpoint_id: string | null;
  /** The paired machine it runs on; absent for this one. `endpoint_id` is then that machine's. */
  machine?: string;
  /** Null when it is no longer paired. */
  machine_name?: string | null;
  /** How its run there stands; absent before it was sent. */
  remote?: TicketRemote | null;
  fallback_endpoints?: string[];
  providers?: ProviderKind[];
  fallback_options?: { id: string; name: string | null }[];
  dispatch_switch?: { endpoint_id: string; reason: string; at: string };
  work_phase?: "coding" | "verification" | "wrap_up";
  model: string | null;
  effort: string | null;
  codex_fast?: boolean;
  effective_model?: string | null;
  effective_effort?: string | null;
  effort_ignored?: boolean;
  isolated: boolean;
  base?: string | null;
  push_to?: string[];
  review?: boolean | null;
  integration?: boolean;
  review_deferred_to?: IntegrationTarget | null;
  scope: string[];
  depends_on: string[];
  depends_on_keys: string[];
  acceptance: Acceptance[];
  session_id: string | null;
  created_by: string;
  created_at: string;
  updated_at: string;
  start_error: string | null;
  /** Why this ticket is held instead of starting. */
  blocked?: string | null;
  base_error?: string | null;
  /** Queued only because a resource is busy (a slot, an endpoint's quota): not a failure, it starts by itself. */
  waiting_for?: Waiting | null;
  last_report?: Report | null;
  /** What its worker wrote for whoever takes over; kept by Tendly, not in the worktree. */
  progress_note?: ProgressNote | null;
  /** The newest report that handed the work over (`ready`), kept past later progress reports. */
  delivery_report?: Report | null;
  /** Its worker's last finished turn ended without a report; Tendly reminds it once on its own. */
  unreported?: boolean;
  /** What its worker does now: running, idle, waiting_for_approval, stopped… */
  activity?: string;
  quota_exhausted?: boolean;
  /** The worktree its worker works in, or null for the workspace directory. */
  checkout_path?: string | null;
  /** The branch its worker is on, when it works in a worktree. */
  checkout_branch?: string | null;
  /** Set while a running ticket is held up; cleared when its worker reports or it is restarted. */
  stall?: Stall | null;
  /** Each time it moved to a new worker session, oldest first. */
  restarts?: TicketRestart[];
  /** A queued ticket whose endpoint is held: it starts when the hold ends. */
  quota_reserve?: QuotaReserve | null;
  held_endpoint?: EndpointHold | null;
  /** Its verifier session, once one reviewed or triaged it. */
  verifier_session_id?: string | null;
  reviewer?: { session_id: string; provider: Ticket["provider"]; endpoint?: string | null; model?: string | null };
  verifier_activity?: string;
  /** Why Tendly stopped its worker on its own once idle (its work was over), while it stays stopped. */
  worker_stop_reason?: string | null;
  /** The same for its reviewer or verifier. */
  verifier_stop_reason?: string | null;
  /** While a worker's turn runs: when it began and the tool it is in (its name only). */
  run?: { turn_started_at: string; tool: string | null } | null;
  /** Its risk tier; absent from a server older than tiers. */
  risk?: Risk | null;
  force_policy?: ForcePolicy;
  forced?: ForcedAcceptance | null;
  /** What "Settle as done" or "End review" would do; absent when neither applies. */
  settle?: SettleOffer | null;
}

export interface Requirement {
  ref?: ObjectRef;
  id: string;
  brain_session_id: string;
  title: string;
  goal: string;
  priority: number;
  status: RequirementStatus;
  acceptance: Acceptance[];
  created_at: string;
  updated_at: string;
  /** Null before it has tickets; absent from a server older than tiers. */
  risk?: RequirementRisk | null;
  /** Tickets the person delivered with conditions unmet. */
  overrides?: RequirementOverride[];
  /** An R2 or R3 ticket was delivered with conditions unmet. */
  partially_accepted?: boolean;
}

export interface Progress {
  tickets: number;
  delivered: number;
  stages: Partial<Record<TicketStage, number>>;
  /** 0–1, by stage: an estimate, and shown as one. */
  estimate: number;
  critical_path: string[];
  off_path: string[];
  acceptance: { met: number; total: number };
  requirement_acceptance: { met: number; total: number };
}

export interface RequirementView {
  requirement: Requirement;
  tickets: Ticket[];
  progress: Progress;
  /** In the answer to an action: why the ticket lost its Fast by it. */
  codex_fast_note?: string;
  /** From the panel's brief list: long text is cut and a finished requirement's
   * tickets lack their reports and reviewer details; its page reads it in full. */
  brief?: boolean;
}

/** A session of a ticket as the sidebar marks it: its key and what the session is for. */
export interface TicketSessionMark {
  session_id: string;
  ticket_key: string;
  role: "worker" | "reviewer" | "verifier";
  /** Of a session that only stands in for the worker on another machine: that machine, and the ticket to open. */
  machine?: string;
  machine_name?: string | null;
  ticket_id?: string;
  requirement_id?: string;
}

export interface BrainSummary {
  approvals?: PermissionRequest[];
  session: Session;
  running: number;
  waiting: number;
  /** `waiting`: how many of its tickets wait for the person. */
  requirements: { id: string; title: string; status: RequirementStatus; progress: Progress; waiting: number }[];
  /** Sessions it started for tickets: listed under it, not in their workspace. */
  worker_session_ids: string[];
  /** Its tickets' workers, reviewers and verifiers, each with the ticket key. */
  ticket_sessions?: TicketSessionMark[];
  ticket_notices?: TicketNoticeState[];
  requirement_notices?: RequirementNoticeState[];
}

/** The sessions the super agent owns, which workspace lists leave out unless asked. */
export function superAgentSessionIds(brains: readonly BrainSummary[]): string[] {
  return brains.flatMap(brain => [
    brain.session.id,
    ...brain.worker_session_ids,
    ...(brain.ticket_sessions ?? []).map(mark => mark.session_id),
  ]);
}

/** Each ticket session by id, for the sidebar's mark; a worker's, a reviewer's and a verifier's differ. */
export function ticketSessionMarks(brains: readonly BrainSummary[]): ReadonlyMap<string, TicketSessionMark> {
  return new Map(brains.flatMap(brain => (brain.ticket_sessions ?? []).map(mark => [mark.session_id, mark] as const)));
}

const base = "/orchestrator";
export const listBrains = () => request<{ brains: BrainSummary[] }>(`${base}/brains`).then(body => body.brains);
/** A new super agent, always on an endpoint named for it: there is no default. */
export const createBrain = (provider: ProviderKind, endpointId: string, title?: string) =>
  request<Session>(
    `${base}/brains`,
    json("POST", {
      provider,
      endpoint_profile_id: endpointId,
      ...(title?.trim() && { title: title.trim() }),
    }),
  );
/** What the person addressed lately from this brain, newest first, as `kind:id` values. */
export const loadRecentRefs = (brainId: string) =>
  request<{ refs: { ref: ObjectRef }[] }>(`${base}/brains/${encodeURIComponent(brainId)}/recent-refs`).then(body =>
    body.refs.map(item => `${item.ref.kind}:${item.ref.id}`),
  );
/** Where one routed message stands now, as the brain's ledger has it. */
export const loadMessageDelivery = (brainId: string, messageId: string) =>
  request<{ message?: { delivery?: RoutingReceipt["delivery"]; reason?: string | null } }>(
    `${base}/brains/${encodeURIComponent(brainId)}/objects/${encodeURIComponent(`message:${messageId}`)}?detail=true`,
  ).then(view => view.message);
/**
 * Takes back a message the person sent from this brain's composer while it is
 * still queued or parked. `withdrawn` is false when it already went (or was
 * refused), with the delivery it ended in.
 */
export const withdrawBrainMessage = (brainId: string, messageId: string) =>
  request<{ withdrawn: boolean; delivery: NonNullable<RoutingReceipt["delivery"]> }>(
    `${base}/brains/${encodeURIComponent(brainId)}/messages/${encodeURIComponent(messageId)}/withdraw`,
    { method: "POST" },
  );
/**
 * The brains as last read, shared: the sidebar keeps it fresh, and opening a
 * session asks it whether that session is a brain, which opens in the super
 * agent's pane rather than as a plain conversation. Shallow: replaced whole,
 * with an entry for every ticket's session.
 */
export const knownBrains = shallowRef<BrainSummary[]>([]);
/** The ticket a session belongs to and its part in it, for the sidebar row's mark. */
export const ticketMarks = computed(() => ticketSessionMarks(knownBrains.value));
/**
 * What an open super agent's pane says waits for the person, by pane: read more
 * often than the brains are, and by the screen's own rules, so the sidebar
 * takes that number over the server's while there is one.
 */
export const paneWaiting = reactive(new Map<string, { brain: string; count: number }>());
/** How much waits for the person at a super agent, its own requests included. */
export function brainWaiting(brain: Pick<BrainSummary, "session" | "waiting" | "approvals">): number {
  for (const shown of paneWaiting.values()) if (shown.brain === brain.session.id) return shown.count;
  return brain.waiting + (brain.approvals?.length ?? 0);
}
export const archivedBrainIds = ref<string[]>([]);
export const managedTicketSessions = ref<ReadonlySet<string>>(new Set());
/**
 * The first answer is still to come: which sessions are a super agent's is not
 * known yet. The session list waits for it instead of drawing a row for every
 * ticket's session and taking them all out again; a failed read ends the wait.
 */
export const brainsPending = ref(false);
/** The brains have been read at least once: none listed then means there are none. */
export const brainsRead = ref(false);
let refreshingBrains: Promise<BrainSummary[]> | undefined;
export function refreshBrains(): Promise<BrainSummary[]> {
  if (!brainsRead.value) brainsPending.value = true;
  return (refreshingBrains ??= request<{
    brains: BrainSummary[];
    archived_brain_ids?: string[];
    managed_session_ids?: string[];
  }>(`${base}/brains`)
    .then(({ brains, archived_brain_ids, managed_session_ids }) => {
      archivedBrainIds.value = archived_brain_ids ?? [];
      managedTicketSessions.value = new Set(managed_session_ids ?? brains.flatMap(brain => brain.worker_session_ids));
      brainsRead.value = true;
      return (knownBrains.value = brains);
    })
    .finally(() => {
      refreshingBrains = undefined;
      brainsPending.value = false;
    }));
}
export const isBrain = (sessionId: string) =>
  archivedBrainIds.value.includes(sessionId) || knownBrains.value.some(brain => brain.session.id === sessionId);
/** A brain's ledger; `brief` is the panel's list (see `RequirementView.brief`). */
export const listRequirements = (brainId: string, brief = false, signal?: AbortSignal) =>
  request<{ requirements: RequirementView[] }>(
    `${base}/requirements?brain_session_id=${encodeURIComponent(brainId)}${brief ? "&brief=true" : ""}`,
    { signal },
  ).then(body => body.requirements);
/** One requirement in full, as its page shows it. */
export const getRequirement = (id: string, signal?: AbortSignal) =>
  request<RequirementView>(`${base}/requirements/${encodeURIComponent(id)}`, { signal });
/** Tokens by ticket id, over every worker session each has had. */
export const loadTicketTokens = (brainId: string, since: string) =>
  request<{ tickets: Record<string, TicketTokens> }>(
    `${base}/usage?brain_session_id=${encodeURIComponent(brainId)}&since=${encodeURIComponent(since)}`,
  ).then(body => body.tickets);
export interface SchedulerSettings {
  slots: number;
  per_requirement?: number | null;
  per_endpoint?: Record<string, number>;
  /** Per signed-in account across its endpoints. Null means unlimited, undefined on older servers. */
  account_soft_limit?: number | null;
  quota_reserve_percent?: number;
  /** Start nothing new; running workers go on. */
  paused?: boolean;
  /** Maximum seconds an acceptance command check may run (default 900). */
  check_timeout_secs?: number;
  /** The most native chat processes that may run at once on this host
   * (default 32). Absent from a server that cannot change it. */
  native_chat_limit?: number;
  /** Minutes a finished worker or reviewer may sit idle before it is stopped
   * (default 15, 0 off). Absent from a server that does not stop them. */
  idle_stop_minutes?: number;
  /** Maximum tool calls a reviewer may make per round (default 30). */
  review_max_tool_calls?: number;
  /** Maximum seconds a review round may run before timing out (default 300). */
  review_max_duration_secs?: number;
  /** Read-only: native chat processes Tendly supervises, and the most it may
   * run at once. The same count a refused start names. Never sent back. */
  native_chats?: NativeChats;
  /** Read-only: the slots taken now across every super agent, as the
   * scheduler counts them, how many of them are reviews and repairs, and how
   * many run on each endpoint. */
  slots_in_use?: {
    total: number;
    reviews?: number;
    repairs?: number;
    /** Of `total`, runs for tickets of other machines; absent when there are none. */
    remote_runs?: number;
    by_endpoint: Record<string, number>;
    tickets?: SlotHolder[];
  };
  endpoint_load?: EndpointLoad[];
}
/** A worker or reviewer that holds a slot, by its ticket, as the scheduler counts it (any super agent's). */
export interface SlotHolder {
  id: string;
  key: string;
  title: string;
  requirement_id: string;
  /** The endpoint it works on: a reviewer's own. */
  endpoint_id: string | null;
  /** Absent from a server that counts workers only. */
  work?: "worker" | "review" | "repair";
}
/** What a holder does with its slot. */
export const SLOT_WORK_TEXT = {
  worker: "working",
  review: "reviewing",
  repair: "repairing or answering",
} as const;
/** Why a worker that is in a turn holds no slot. */
export type SlotlessReason = "review" | "stalled" | "finished";
/** What the panel's hover and slots' panel say for each reason. */
export const SLOTLESS_REASON_TEXT: Record<SlotlessReason, string> = {
  review: "in review",
  stalled: "held up",
  finished: "work handed over",
};
/**
 * Workers in a turn that hold no slot, and why. The server names the holders
 * (crates/server/src/slots.rs): a worker that just handed its ticket over is
 * still finishing its turn without one, and so are held-up and finished ones.
 * They are never part of the count of slots taken, only named beside it.
 */
export function workingWithoutSlot(
  tickets: readonly Ticket[],
  holders: readonly SlotHolder[] = [],
): { ticket: Ticket; reason: SlotlessReason }[] {
  const held = new Set(holders.filter(holder => holder.work !== "review").map(holder => holder.id));
  return tickets.flatMap(ticket => {
    if (held.has(ticket.id)) return [];
    if (!ticket.session_id || ticket.activity !== "working" || ticket.stage === "cancelled") return [];
    const reason: SlotlessReason | null =
      ticket.stage === "review"
        ? "review"
        : ticket.stage === "delivered"
          ? "finished"
          : ticket.stage === "running" && ticket.stall
            ? "stalled"
            : null;
    return reason ? [{ ticket, reason }] : [];
  });
}
export interface EndpointLoad {
  id: string;
  name: string;
  running: number;
  /** Of `running`, reviewers. */
  reviewing?: number;
  soft_limit: number;
  account_running: number | null;
  account_limit: number | null;
  last_failure: string | null;
  last_failed_at: string | null;
  cooldown: string | null;
}
export interface NativeChats {
  running: number;
  limit: number;
  /** Of `running`, by what each is doing. */
  activity?: Record<string, number>;
  /** Registrations the server released because nothing was behind them. */
  released?: number;
  /** Seconds since a start was last refused for the limit; none when none
   * was, or when a later start got its place. */
  refused_secs_ago?: number | null;
  /** Idle helpers whose work is over (workers of delivered or cancelled
   * tickets, reviewers with a verdict) and when the first is put to sleep. */
  idle_stop?: IdleStop;
}
export interface IdleStop {
  /** Minutes idle before they are stopped; 0 when that is off. */
  minutes: number;
  /** How many sit idle now, waiting for it. */
  idle: number;
  /** Seconds until the first of them is stopped. */
  next_secs?: number | null;
}
/** The waits offered for putting idle helpers to sleep, in minutes; 0 is off. */
export const IDLE_STOP_CHOICES = [0, 5, 15, 30, 60, 120] as const;
export const DEFAULT_IDLE_STOP_MINUTES = 15;
/** The popover's line on idle helpers, as copy to translate and its values. */
export function idleStopLine(load: NativeChats | null): { text: string; values?: Record<string, string> } | null {
  const idle = load?.idle_stop;
  if (!idle) return null;
  if (idle.minutes <= 0) return { text: "Idle helpers are not put to sleep automatically" };
  if (idle.idle > 0) {
    const minutes = Math.ceil((idle.next_secs ?? 0) / 60);
    return minutes > 0
      ? {
          text: "{count} idle · asleep in {minutes} min",
          values: { count: String(idle.idle), minutes: String(minutes) },
        }
      : { text: "{count} idle · going to sleep now", values: { count: String(idle.idle) } };
  }
  return {
    text: "Finished workers and reviewers go to sleep after {minutes} min idle",
    values: { minutes: String(idle.minutes) },
  };
}
/** Strip scheduler telemetry before saving settings. */
function settingsToSave(settings: SchedulerSettings): SchedulerSettings {
  const { native_chats: _, slots_in_use: __, endpoint_load: ___, ...rest } = settings;
  return rest;
}
export const MAX_WORKER_SLOTS = 16;
/** What the panel shows beside the slots: none until the server has said. */
export function nativeChats(settings: SchedulerSettings): NativeChats | null {
  return settings.native_chats ?? null;
}
/** The server takes 8 to 128 for `native_chat_limit`; these are the steps offered. */
export const DEFAULT_NATIVE_CHATS = 32;
export const NATIVE_CHAT_LIMITS = [8, 16, 24, 32, 48, 64, 96, 128] as const;
export const DEFAULT_REVIEW_MAX_TOOL_CALLS = 30;
export const REVIEW_TOOL_CALL_CHOICES = [15, 20, 30, 50, 80, 120] as const;
export const DEFAULT_REVIEW_MAX_DURATION_SECS = 300;
export const REVIEW_DURATION_CHOICES = [180, 300, 600, 900, 1800] as const;
/** From this share of the limit on, the panel says so. */
const NATIVE_CHATS_NEAR = 0.8;
/** A refusal is news for this long: the scheduler retries a refused start within a minute. */
const NATIVE_CHATS_REFUSED_SECS = 120;
/**
 * Whether the native processes are worth a line of their own in the panel:
 * `refused` when a start was just turned away for the limit, `near` from 80%
 * of it on, nothing otherwise -- well under the limit it is nobody's concern.
 */
export function nativeChatsWarning(load: NativeChats | null): "refused" | "near" | null {
  if (!load || load.limit <= 0) return null;
  const refused = load.refused_secs_ago;
  if (typeof refused === "number" && refused <= NATIVE_CHATS_REFUSED_SECS) return "refused";
  return load.running >= load.limit * NATIVE_CHATS_NEAR ? "near" : null;
}
/** What that warning says, as copy the UI can translate. */
export function nativeChatsWarningText(warning: "refused" | "near"): string {
  return warning === "refused"
    ? "A start was just refused: the native process limit is reached. End sessions you no longer need, or raise it."
    : "Close to the limit: at the limit, new sessions and workers do not start.";
}
/** The server's word for what a chat is doing, as copy the UI can translate. */
export function nativeChatActivity(activity: string): string {
  return (
    {
      starting: "Starting up",
      working: "Working on a turn",
      idle: "Idle between turns",
      waiting_for_approval: "Waiting for approval",
    }[activity] ?? activity.replaceAll("_", " ")
  );
}
/** `2 Working on a turn, 1 Starting up`: what the count is made of, in the
 * order the server sends it. `label` translates the activity words; without
 * one they stay as the server names them. */
export function nativeChatDetail(load: NativeChats, label: (activity: string) => string = nativeChatActivity): string {
  return Object.entries(load.activity ?? {})
    .map(([activity, count]) => `${count} ${label(activity)}`)
    .join(", ");
}
export const schedulerSettings = ref<SchedulerSettings>({ slots: 4 });
export const schedulerReady = ref(false);
export const schedulerSaving = ref(false);
let settingsRevision = 0;

export function stepSlots(slots: number, delta: number) {
  return Math.max(1, Math.min(MAX_WORKER_SLOTS, slots + delta));
}

export function endpointLimits(settings: SchedulerSettings, id: string, limit: number | null) {
  const limits = { ...settings.per_endpoint };
  if (limit === null) delete limits[id];
  else limits[id] = limit;
  return limits;
}

export async function refreshSchedulerSettings() {
  if (schedulerSaving.value) return;
  const revision = ++settingsRevision;
  const settings = await getSettings();
  if (revision !== settingsRevision) return;
  schedulerSettings.value = settings;
  schedulerReady.value = true;
}

export async function updateSchedulerSettings(update: (current: SchedulerSettings) => Partial<SchedulerSettings>) {
  if (!schedulerReady.value || schedulerSaving.value) return;
  schedulerSaving.value = true;
  ++settingsRevision;
  try {
    const current = await getSettings();
    const saved = await saveSettings({ ...current, ...update(current) });
    // The answer to a save carries only what was saved; the counts read just before stay shown.
    // The limit is the one part of the count a save can move.
    const chats = current.native_chats && {
      ...current.native_chats,
      limit: saved.native_chat_limit ?? current.native_chats.limit,
    };
    schedulerSettings.value = {
      ...saved,
      native_chats: chats,
      slots_in_use: current.slots_in_use,
      endpoint_load: current.endpoint_load,
    };
  } finally {
    schedulerSaving.value = false;
  }
}

/** Saving holds the one switch every window shares, so neither half of it may go unanswered for ever. */
const SETTINGS_WAIT = 30_000;
export const getSettings = () =>
  request<SchedulerSettings>(`${base}/settings`, { signal: AbortSignal.timeout(SETTINGS_WAIT) });
export const saveSettings = (settings: SchedulerSettings) =>
  request<SchedulerSettings>(`${base}/settings`, {
    ...json("PUT", settingsToSave(settings)),
    signal: AbortSignal.timeout(SETTINGS_WAIT),
  });
const post = (path: string, body?: unknown) => request<RequirementView>(`${base}${path}`, json("POST", body));
export const approveRequirement = (id: string) => post(`/requirements/${encodeURIComponent(id)}/approve`);
export const cancelRequirement = (id: string) => post(`/requirements/${encodeURIComponent(id)}/cancel`);
export const acceptTicket = (ticket: Ticket, force = false, reason?: string) =>
  post(`/tickets/${encodeURIComponent(ticket.id)}/accept`, {
    report_id: ticket.delivery_report?.id ?? null,
    ...(force ? { force: true } : {}),
    ...(force && reason?.trim() ? { reason: reason.trim() } : {}),
  });
/** The person sets a ticket's tier; lowering it needs a reason. */
export const setTicketRisk = (id: string, risk: RiskTier, reason?: string) =>
  request<RequirementView>(
    `${base}/tickets/${encodeURIComponent(id)}/risk`,
    json("PUT", { risk, ...(reason?.trim() ? { reason: reason.trim() } : {}) }),
  );
/**
 * The only way past an R3 ticket's unmet conditions: from its requirement
 * page, with a reason, after the person confirmed a second time.
 */
export const emergencyRelease = (requirementId: string, reason: string, ticketIds?: readonly string[]) =>
  post(`/requirements/${encodeURIComponent(requirementId)}/emergency-release`, {
    reason: reason.trim(),
    confirmed: true,
    ...(ticketIds ? { ticket_ids: ticketIds } : {}),
  });
/** A review failed on one endpoint: leave it out and send the review to another now. */
export const switchReviewEndpoint = (id: string) => post(`/tickets/${encodeURIComponent(id)}/review/switch-endpoint`);
/** Take the last reply of a worker that never reported as its delivery report. */
export const adoptReport = (id: string) => post(`/tickets/${encodeURIComponent(id)}/adopt-report`);
/** Settle a finished ticket: deliver it (ending any open review), or end a delivered one's review. */
export const settleTicket = (id: string, reason?: string) =>
  post(`/tickets/${encodeURIComponent(id)}/settle`, {
    ...(reason?.trim() ? { reason: reason.trim(), confirmed: true } : {}),
  });
export interface EndReviewResult {
  ended: { ticket_id: string; key: string }[];
  skipped: { ticket_id: string; key: string; reason: string }[];
}
/** End the reviews still going on after delivery, for one or many tickets at once. */
export const endReviews = (ticketIds: readonly string[]) =>
  request<EndReviewResult>(`${base}/tickets/end-review`, json("POST", { ticket_ids: ticketIds }));
/**
 * The lines a ticket's details show about settling by hand: who settled it
 * and why, and a review someone ended. English, to translate; empty when
 * neither happened.
 */
export function settleNotes(ticket: Ticket): { text: string; reason?: string }[] {
  const notes: { text: string; reason?: string }[] = [];
  const by = ticket.forced?.settled_by;
  if (by && ticket.stage === "delivered")
    notes.push({
      text: by === "brain" ? "Settled by the brain" : "Settled by you",
      reason: ticket.forced?.reason ?? undefined,
    });
  const ended = ticket.acceptance.find(condition => condition.review_retry?.ended)?.review_retry?.ended;
  if (ended) notes.push({ text: ended.by === "brain" ? "Review ended by the brain" : "Review ended by you" });
  return notes;
}
/** A ticket the person can settle now: waiting for acceptance. */
export const settleable = (ticket: Ticket) => ticket.settle?.action === "settle";
/** How many conditions the question before settling names; the rest are counted. All are listed above it. */
const SETTLE_NAMED = 3;
/** What settling a ticket passes over, and whether a review is still open that it ends: said before it is done. */
export function settleQuestion(
  ticket: Pick<Ticket, "acceptance">,
  t: (source: string, values?: Record<string, string>) => string,
): { ask: string; unmet: string; rest: string } {
  const failed = (condition: Acceptance) => acceptanceStatus(condition) === "failed";
  const unmet = ticket.acceptance.filter(
    // A check that was skipped is overridden too, as the server counts it.
    condition => !condition.met || (condition.status === "skipped" && condition.kind !== "person"),
  );
  const labels = [...unmet.filter(failed), ...unmet.filter(condition => !failed(condition))].map(({ label }) =>
    label === "Cross-review" ? t("Cross-review") : label,
  );
  const more = labels.length - SETTLE_NAMED;
  const reviewing = ticket.acceptance.some(
    condition =>
      condition.kind === "review" &&
      (condition.status === "running" || (!condition.met && !condition.manual && !failed(condition))),
  );
  return {
    ask: unmet.length
      ? t("Settle it as done with this unmet?")
      : ticket.acceptance.length
        ? t("Every condition is met. Settle it as done?")
        : t("Settle it as done?"),
    unmet: labels.slice(0, SETTLE_NAMED).join(t(", ")),
    // Apart from the names: long ones are cut short, this is not.
    rest: [
      more > 0 ? t("{count} more", { count: String(more) }) : "",
      reviewing ? t("The review still open ends with it.") : "",
    ]
      .filter(Boolean)
      .join(" · "),
  };
}
/** A delivered ticket whose review is still running or retrying. */
export const reviewEndable = (ticket: Ticket) => ticket.settle?.action === "end_review";
export const recheckTicket = (id: string) => post(`/tickets/${encodeURIComponent(id)}/recheck`);
export const recheckRequirement = (id: string) => post(`/requirements/${encodeURIComponent(id)}/recheck`);
export const cancelTicket = (id: string) => post(`/tickets/${encodeURIComponent(id)}/cancel`);
/** Try a queued ticket's start again now, without waiting out the backoff. */
export const retryTicket = (id: string) => post(`/tickets/${encodeURIComponent(id)}/retry`);
export interface TicketConfiguration {
  provider: ProviderKind;
  endpointId: string;
  model: string;
  effort: string;
  /** Left out unless the person chose a speed: the server decides whether the ticket's own can go on. */
  codex_fast?: boolean;
}

export const setExecutor = (id: string, to: TicketConfiguration) =>
  request<RequirementView>(
    `${base}/tickets/${encodeURIComponent(id)}/executor`,
    json("PUT", {
      provider: to.provider,
      endpoint_id: to.endpointId,
      model: to.model,
      effort: to.effort,
      codex_fast: to.codex_fast,
    }),
  );

/**
 * Continue in the same worktree and branch on the ticket's or chosen
 * configuration. `stopped` is the worker the person saw stopped: once another
 * has taken over, asking again starts nothing. `machine` is where it goes on,
 * empty for this one: one that has a machine is only restarted with it named.
 */
export const restartTicket = (id: string, to?: TicketConfiguration, stopped?: string, machine?: string) =>
  post(
    `/tickets/${encodeURIComponent(id)}/restart`,
    to
      ? {
          provider: to.provider,
          endpoint_id: to.endpointId,
          model: to.model,
          effort: to.effort,
          codex_fast: to.codex_fast,
          machine,
        }
      : stopped
        ? { session_id: stopped }
        : {},
  );
/** Let a worker on another machine go on that was cut off; `resend` is a message it may not have got. */
export const continueTicket = (id: string, resend?: string) =>
  post(`/tickets/${encodeURIComponent(id)}/continue`, resend ? { resend } : {});
/** Endpoints that get no new tickets now, and until when. */
export const listEndpointHolds = () =>
  request<{ holds: EndpointHold[] }>(`${base}/endpoint-holds`).then(body => body.holds);
/** The person says an endpoint works again before its hold ends. */
export const releaseEndpointHold = (endpointId: string) =>
  request<{ released: boolean }>(`${base}/endpoint-holds/${encodeURIComponent(endpointId)}`, { method: "DELETE" });
export const checkRequirement = (id: string, index: number, met: boolean) =>
  post(`/requirements/${encodeURIComponent(id)}/acceptance/${index}`, { met });
export const checkTicket = (ticket: Ticket, index: number, met: boolean) =>
  post(`/tickets/${encodeURIComponent(ticket.id)}/acceptance/${index}`, {
    met,
    report_id: ticket.delivery_report?.id ?? null,
  });

/**
 * What waits for the person, most urgent first (docs/super-agent.md). Only
 * what the person has to act on: a failed start, a question, an approval, a
 * plan, work to accept, a stuck worker. A worker whose turn ended without a
 * report is not one: Tendly reminds it and the brain follows it up.
 */
export type AttentionKind =
  "start_failed" | "held" | "reserve" | "question" | "approval" | "plan" | "ready" | "stuck" | "watchdog";
const ATTENTION_ORDER: readonly AttentionKind[] = [
  "start_failed",
  "held",
  "reserve",
  "question",
  "approval",
  "plan",
  "ready",
  "stuck",
  "watchdog",
];

export interface AttentionItem {
  kind: AttentionKind;
  requirement: Requirement;
  ticket?: Ticket;
  /** What it is about, in the server's words: an error, a question, a summary. */
  text: string;
}

/** Whether a ticket's worker is in a turn now (or starting one). */
export const isWorking = (ticket: Pick<Ticket, "activity">) =>
  ticket.activity === "working" || ticket.activity === "starting";

/** Its worker was put to sleep by Tendly once its work was over, and is still stopped. */
export const workerAsleep = (ticket: Pick<Ticket, "activity" | "worker_stop_reason">) =>
  (ticket.activity ?? "stopped") === "stopped" && !!ticket.worker_stop_reason;

export const workingAfterDelivery = (ticket: Ticket) =>
  ticket.stage === "delivered" &&
  (isWorking(ticket) || ticket.activity === "waiting_for_approval" || !!ticket.approvals?.length);

/**
 * Whether only automated checks that are running now stand between handed-over
 * work and its delivery: nothing to do until they end. The server says
 * "running" of a command or file only while it runs one; a check left behind by
 * a restart comes as "pending" and is not started again by itself, so that one,
 * like a failed one or an open confirmation, stays the person's.
 */
export function checksUnderWay(ticket: Ticket): boolean {
  if (ticket.stage !== "review" || !ticket.acceptance?.length) return false;
  if (isWorking(ticket) || ticket.approvals?.length || reviewInProgress(ticket)) return false;
  if (ticket.acceptance.some(condition => acceptanceStatus(condition) === "skipped")) return false;
  const unmet = unmetConditions(ticket.acceptance);
  // A review that has not begun and has nothing to say yet follows by itself.
  const follows = ({ condition, status }: UnmetCondition) =>
    condition.kind === "review" && status === "pending" && !condition.output && !reviewFailure(condition);
  const running = unmet.filter(({ condition, status }) => condition.kind !== "person" && status === "running");
  return running.length > 0 && unmet.every(entry => running.includes(entry) || follows(entry));
}

/** What a ticket needs from the person now, if anything. */
export function ticketAttention(ticket: Ticket): { kind: AttentionKind; text: string } | undefined {
  if (ticket.stage === "cancelled") return undefined;
  const approval = ticket.approvals?.[0];
  if (approval) return { kind: "approval", text: permissionTarget(approval) || approval.title };
  if (ticket.stage === "delivered") {
    return ticket.activity === "waiting_for_approval" ? { kind: "approval", text: "" } : undefined;
  }
  const report = ticket.last_report;
  if (remoteTrouble(ticket)?.yours) return { kind: "stuck", text: ticket.remote!.message };
  if (ticket.stage === "queued" && ticket.start_error) return { kind: "start_failed", text: ticket.start_error };
  // A queued ticket below its endpoint's reserve only waits (`waiting_for`); a running one is the person's to move.
  if (
    ticket.quota_reserve?.below_reserve &&
    ticket.stage === "running" &&
    !ticket.stall &&
    ticket.activity !== "stopped" &&
    ticket.work_phase !== "verification" &&
    ticket.work_phase !== "wrap_up"
  )
    return { kind: "reserve", text: ticket.blocked ?? ticket.quota_reserve.message ?? "" };
  if (ticket.stage === "queued" && ticket.blocked) return { kind: "held", text: ticket.blocked };
  // Handed over, but the brain sent it back to work: nothing to accept until it hands over again.
  if (ticket.stage === "review" && isWorking(ticket)) return undefined;
  if (ticket.stage === "review" && ticket.review_report_confirmed && reviewInProgress(ticket)) return undefined;
  if (checksUnderWay(ticket)) return undefined;
  if (ticket.stage === "review")
    return { kind: "ready", text: ticket.delivery_report?.summary ?? report?.summary ?? "" };
  if (ticket.stage !== "running") return undefined;
  // The person has decided, and what held it up goes once its machine took that.
  if (ticket.machine && ticket.remote && remoteKind(ticket.remote) === "continuing") return undefined;
  if (ticket.stall) return ticket.stall.pending_failover ? undefined : { kind: "stuck", text: ticket.stall.reason };
  if (ticket.quota_exhausted) return { kind: "stuck", text: report?.summary ?? "" };
  if (report?.state === "waiting" && !questionAnswered(report))
    return { kind: "question", text: report.question ?? report.summary };
  if (ticket.activity === "waiting_for_approval")
    return { kind: "approval", text: ticket.remote?.message ?? report?.summary ?? "" };
  if (report?.state === "blocked" || report?.state === "failed") return { kind: "stuck", text: report.summary };
  if (ticket.watchdog_warning) return { kind: "watchdog", text: ticket.watchdog_warning };
  return undefined;
}

/** What a ticket needs, translated when they are the server's words; a worker's own stay as written. */
export function attentionText(ticket: Ticket, need: { text: string } | undefined, t: Translate): string {
  if (!need?.text) return "";
  if (ticket.remote && need.text === ticket.remote.message) return remoteText(ticket, t);
  const server = [
    ticket.start_error,
    ticket.blocked,
    ticket.stall?.reason,
    ticket.quota_reserve?.message,
    ticket.watchdog_warning,
  ];
  return server.includes(need.text) ? heldText(ticket, need.text, t) : need.text;
}
/** The server's words about a ticket: one for another machine may be held by what only that has. */
export const heldText = (ticket: Pick<Ticket, "machine">, text: string | null | undefined, t: Translate): string =>
  (ticket.machine && text ? machineHeld(text, t) : undefined) ?? serverText(text, t);

/**
 * What a waiting row says under its title: the question or the reason itself,
 * and for work to accept what it still lacks, a failed check apart. `state`
 * asks for the state in words as well, where the text alone would not say it.
 */
export function attentionLine(
  item: Pick<AttentionItem, "kind" | "ticket" | "text">,
  t: (source: string, values?: Record<string, string>) => string,
): { state: boolean; failed: string; text: string } {
  if (item.kind === "plan" || item.kind === "watchdog") return { state: true, failed: "", text: "" };
  if (item.kind === "ready" && item.ticket) {
    const { failed, rest } = acceptanceHint(item.ticket.acceptance, t);
    if (failed || rest) return { state: false, failed, text: rest };
  }
  const text = oneLine(item.ticket ? attentionText(item.ticket, item, t) : item.text);
  // A sentence about another machine says the state itself.
  const whole = ["question", "stuck", "ready"].includes(item.kind) || item.text === item.ticket?.remote?.message;
  return { state: !text || !whole, failed: "", text };
}

/** All the client said when its worker stopped, when the one-line reason leaves some of it out. */
export function stallDetail(ticket: Pick<Ticket, "stall">): string | undefined {
  const detail = ticket.stall?.detail?.trim();
  return detail && !ticket.stall!.reason.includes(oneLine(detail)) ? detail : undefined;
}

/** A failed check on work to accept is the worker's to fix; without a session there is nobody to ask. */
export const fixable = (ticket: Ticket) =>
  !!ticket.session_id &&
  ticketAttention(ticket)?.kind === "ready" &&
  !!ticketAcceptanceActions(ticket) &&
  !reviewInProgress(ticket) &&
  hasFailedChecks(ticket.acceptance);

/** A ticket's tier, or none from a server older than tiers. */
export const ticketTier = (ticket: Pick<Ticket, "risk">): RiskTier | undefined => ticket.risk?.tier ?? undefined;
const tierRank = (tier: RiskTier) => RISK_TIERS.indexOf(tier);
/** Lowering a tier is the person's to do, and needs a reason. */
export const riskLowering = (from: RiskTier | undefined, to: RiskTier) => !!from && tierRank(to) < tierRank(from);
/** The tier a row shows as a badge: R0 reads as nothing special and stays hidden. */
export const riskBadge = (ticket: Pick<Ticket, "risk">): RiskTier | undefined => {
  const tier = ticketTier(ticket);
  return tier && tier !== "R0" ? tier : undefined;
};
/** The sensitive paths that raised it, for the hint beside its badge. */
export const sensitivePaths = (ticket: Pick<Ticket, "risk">): string[] =>
  ticket.risk?.source === "rule" ? (ticket.risk.paths ?? []) : [];
/** What "accept anyway" takes for this ticket; a server older than tiers allows it. */
export function forcePolicy(ticket: Pick<Ticket, "risk" | "force_policy">): ForcePolicy {
  if (ticket.force_policy) return ticket.force_policy;
  const tier = ticketTier(ticket);
  return tier === "R3" ? "emergency_only" : tier === "R2" ? "needs_reason" : "allowed";
}
/** The automated conditions still unmet, as the server counts them for an override. */
export const unmetAutomated = (ticket: Pick<Ticket, "acceptance">): Acceptance[] =>
  ticket.acceptance.filter(
    condition => (!condition.met || condition.status === "skipped") && condition.kind !== "person",
  );
/**
 * Whether a row or the ticket's page offers "accept anyway": never at R3,
 * whose unmet conditions only the requirement page's emergency release passes.
 */
export const forceOffered = (ticket: Ticket) =>
  !!ticketAcceptanceActions(ticket)?.force && forcePolicy(ticket) !== "emergency_only";
/** The R3 tickets of a requirement waiting for acceptance with automated conditions unmet. */
export const emergencyCandidates = (view: RequirementView): Ticket[] =>
  view.requirement.status === "active"
    ? view.tickets.filter(
        ticket => ticket.stage === "review" && ticketTier(ticket) === "R3" && unmetAutomated(ticket).length > 0,
      )
    : [];
/** Whether the person may still change a ticket's tier: until it is delivered or cancelled. */
export const riskEditable = (ticket: Pick<Ticket, "stage" | "risk">) =>
  !!ticket.risk && ticket.stage !== "delivered" && ticket.stage !== "cancelled";
/** Who set a tier, as copy the UI can translate. */
export const RISK_SOURCE_LABEL: Record<RiskSource, string> = {
  default: "Default",
  brain: "Super agent",
  rule: "Tendly rule",
  person: "You",
};
/** What a tier means, as copy the UI can translate. */
export const RISK_TIER_LABEL: Record<RiskTier, string> = {
  R0: "Read-only conclusion",
  R1: "Ordinary change",
  R2: "Sensitive change",
  R3: "Release or production",
};

/**
 * What accepting a ticket looks like now. The row can deliver in one click only
 * when every condition is already met. Overriding (`force`) is offered only
 * where accepting cannot do it: the person's own confirmations are given by
 * accepting, so they alone never ask for it.
 */
export function ticketAcceptanceActions(ticket: Ticket): { row: "accept" | "details"; force: boolean } | undefined {
  if (
    ticketAttention(ticket)?.kind !== "ready" &&
    !checksUnderWay(ticket) &&
    !(ticket.stage === "review" && ticket.review_report_confirmed && reviewInProgress(ticket))
  )
    return undefined;
  const unmet = unmetConditions(ticket.acceptance);
  return { row: unmet.length ? "details" : "accept", force: unmet.some(entry => entry.condition.kind !== "person") };
}

export type RowActionId =
  | "retry"
  | "decide"
  | "restart"
  | "swap"
  | "executor"
  | "open"
  | "message"
  | "answer"
  | "accept"
  | "conditions"
  | "force"
  | "recheck"
  | "adopt"
  | "settle"
  | "end_review"
  | "interrupt"
  | "mention"
  | "cancel";
/** One thing a row can do: an English label to translate. */
export interface RowAction {
  id: RowActionId;
  label: string;
  danger?: boolean;
}
/** A ticket row's one main action and the few others behind its menu. */
export interface RowActions {
  primary?: RowAction;
  menu: RowAction[];
}

const ROW = {
  retry: { id: "retry", label: "Retry start" },
  restart: { id: "restart", label: "Restart" },
  /** Only opens the details, where going on and sending out anew are. */
  decide: { id: "decide", label: "Choose what next…" },
  swapQueued: { id: "swap", label: "Change endpoint" },
  swapRunning: { id: "swap", label: "Continue on another endpoint" },
  executor: { id: "executor", label: "Change executor" },
  open: { id: "open", label: "Open session" },
  openThere: { id: "open", label: "Open its session there" },
  message: { id: "message", label: "Send message" },
  answer: { id: "answer", label: "Answer" },
  /** Only opens the details, where the button that accepts is: named apart from it. */
  accept: { id: "accept", label: "Open to accept" },
  conditions: { id: "conditions", label: "View conditions" },
  failure: { id: "conditions", label: "See failure" },
  force: { id: "force", label: "Accept anyway" },
  recheck: { id: "recheck", label: "Recheck" },
  adopt: { id: "adopt", label: "Adopt as delivery report" },
  settle: { id: "settle", label: "Settle as done" },
  endReview: { id: "end_review", label: "End review" },
  interrupt: { id: "interrupt", label: "Interrupt", danger: true },
  cancel: { id: "cancel", label: "Cancel ticket", danger: true },
  cancelRequirement: { id: "cancel", label: "Cancel requirement", danger: true },
} as const satisfies Record<string, RowAction>;

/** The main actions a list row keeps out as a pill: those that are the person's to do. */
const PILL_ACTIONS: readonly RowAction[] = [
  ROW.answer,
  ROW.accept,
  ROW.failure,
  ROW.restart,
  ROW.decide,
  ROW.endReview,
];
export const isPillAction = (action: RowAction): boolean =>
  PILL_ACTIONS.some(pill => pill.id === action.id && pill.label === action.label);

/**
 * What a ticket's row offers in the drawer, the requirement page and the
 * waiting list alike: one main action that follows its state, and a short menu.
 * Only cancelling asks first; every other action is one click.
 */
export function ticketRowActions(ticket: Ticket, context: { session: boolean }): RowActions {
  const actions = localRowActions(ticket, context);
  if (!ticket.machine) return actions;
  // Its worker is on another machine: an endpoint of this one does not run it, and it is not started or
  // stopped from here. One that was cut off takes no message either.
  const cut = remoteTrouble(ticket)?.kind;
  const offered = (action: RowAction) =>
    !ONLY_HERE.includes(action.id) &&
    !(action.id === "message" && ["interrupted", "lost", "refused"].includes(cut ?? ""));
  const named = (action: RowAction) => (action.id === "open" ? ROW.openThere : action);
  const primary = actions.primary && offered(actions.primary) ? named(actions.primary) : undefined;
  const menu = actions.menu.filter(offered).map(named);
  if (!remoteChoices(ticket)) return { primary, menu };
  // A message or its session may still be the way out; what else there is stands in its details.
  return primary && isPillAction(primary)
    ? { primary, menu: [ROW.decide, ...menu] }
    : { primary: ROW.decide, menu: [...(primary ? [primary] : []), ...menu] };
}
const ONLY_HERE: readonly RowActionId[] = ["swap", "executor", "restart", "interrupt"];
function localRowActions(ticket: Ticket, context: { session: boolean }): RowActions {
  const open: RowAction[] = context.session ? [ROW.open] : [];
  const endReview = reviewEndable(ticket) ? [ROW.endReview] : [];
  if (workingAfterDelivery(ticket) && context.session && ticket.activity !== "starting") {
    return { primary: ROW.open, menu: [...endReview, ROW.interrupt] };
  }
  // A review going on after delivery is the one thing left to do: end it.
  if (ticket.stage === "delivered" && endReview.length) return { primary: ROW.endReview, menu: open };
  if (ticket.stage === "delivered" || ticket.stage === "cancelled") return { menu: open };
  const settle = settleable(ticket) ? ROW.settle : undefined;
  const need = ticketAttention(ticket);
  const swap = ticket.stage === "running" ? ROW.swapRunning : ROW.swapQueued;
  const rows = (primary: RowAction | undefined, ...menu: (RowAction | undefined)[]): RowActions => ({
    primary,
    menu: [...menu.filter((action): action is RowAction => !!action), ROW.cancel],
  });
  if (ticket.stage === "draft") return rows(undefined, ROW.executor);
  if (ticket.stage === "queued") {
    if (need?.kind === "start_failed") return rows(ROW.retry, ROW.swapQueued);
    if (need?.kind === "held") return ticket.base_error ? rows(ROW.retry) : rows(ROW.swapQueued, ROW.retry);
    if (need?.kind === "reserve") return rows(ROW.swapQueued);
    return rows(undefined, ROW.executor);
  }
  if (ticket.stall?.pending_failover && !need) return rows(undefined, swap, ...open);
  // Checks under way keep the menu of work to accept: overriding, settling and rechecking stay possible.
  switch (need?.kind ?? (checksUnderWay(ticket) ? "ready" : undefined)) {
    case "approval":
      return rows(undefined, ...open);
    case "reserve":
      return rows(swap, ...open, ROW.message);
    case "stuck":
      // Idle after a reminder, never reported: its last reply may be the result.
      if (ticket.stall?.kind === "unreported") return rows(ROW.adopt, ROW.message, ...open, swap);
      return ticket.stall?.kind === "exited"
        ? rows(ROW.restart, swap, ...open, ROW.message)
        : rows(swap, ...open, ROW.message);
    case "question":
      return rows(ROW.answer, ...open);
    case "watchdog":
      return rows(ROW.message, ...open, ROW.interrupt);
    case "ready": {
      const acceptance = ticketAcceptanceActions(ticket);
      if (!acceptance) return rows(undefined, settle, ...open);
      if (acceptance.row === "accept") return rows(ROW.accept, ...open);
      // Settling is the ordinary way to call it done: at every tier, right after the conditions.
      // "Accept anyway" stays for R0-R2; an R3 ticket is not forced from its row.
      // Only the person's own confirmation left: that is accepting it, which a row opens the details for.
      const main = hasFailedChecks(ticket.acceptance) ? ROW.failure : acceptance.force ? ROW.conditions : ROW.accept;
      return rows(
        main,
        settle,
        hasAutoChecks(ticket.acceptance) ? ROW.recheck : undefined,
        forceOffered(ticket) ? ROW.force : undefined,
        ROW.message,
      );
    }
  }
  // Waiting for acceptance while something else holds it up (a question, an approval): still settleable.
  if (settle && ticket.stage === "review") return rows(open[0], settle, ROW.message);
  // Between turns with nothing reported: a nudge is what helps; while it works, its session.
  if (ticket.stage === "running" && ticket.unreported && !isWorking(ticket))
    return rows(ROW.message, ...open, ROW.interrupt);
  return rows(open[0], ROW.message, ROW.interrupt, ROW.swapRunning);
}

/** The endpoints a ticket can move to: usable ones, not those on hold, which would only stall it again. */
export function swapDestinations(
  profiles: readonly EndpointProfile[],
  holds: readonly Pick<EndpointHold, "endpoint_id">[],
): EndpointProfile[] {
  return profiles.filter(profile => profileUsable(profile) && !holds.some(hold => hold.endpoint_id === profile.id));
}

/** A plan waiting for approval or a requirement under way can still be dropped; a finished one cannot. */
export const requirementCancellable = (requirement: Pick<Requirement, "status">) =>
  requirement.status === "draft" || requirement.status === "active";

/** What a requirement's row and its page offer besides opening it. */
export function requirementRowActions(requirement: Requirement): RowActions {
  return {
    menu: [
      ...(requirement.status === "active" && hasAutoChecks(requirement.acceptance) ? [ROW.recheck] : []),
      ...(requirementCancellable(requirement) ? [ROW.cancelRequirement] : []),
    ],
  };
}

/**
 * The endpoint a move opens on, so the person sees where it will go: the
 * ticket's own while it can run, else the one its client last used, else the
 * first there is. Empty when nowhere is left.
 */
export function swapDefault(
  ticket: Pick<Ticket, "endpoint_id" | "provider">,
  destinations: readonly EndpointProfile[],
  lastUsed?: string | null,
): string {
  const usable = (id?: string | null) => (id && destinations.some(profile => profile.id === id) ? id : "");
  const preferred =
    lastUsed && destinations.some(profile => profile.id === lastUsed && profile.provider === ticket.provider)
      ? lastUsed
      : "";
  return usable(ticket.endpoint_id) || preferred || destinations[0]?.id || "";
}

export type TicketTone = "wait" | "ask" | "danger" | "run" | "ok" | "idle";
/** How a ticket's state reads in a row: a tone for its dot and text, and an English label to translate. */
export interface TicketStatus {
  tone: TicketTone;
  label: string;
  /** Whether it is one of the "for you" items. */
  waiting: boolean;
  /** Whether it counts as running in the drawer's filter. */
  running: boolean;
}
const ATTENTION_STATUS: Record<AttentionKind, { tone: TicketTone; label: string }> = {
  start_failed: { tone: "danger", label: "Could not start" },
  held: { tone: "danger", label: "Endpoint unavailable" },
  reserve: { tone: "wait", label: "Below quota reserve" },
  question: { tone: "ask", label: "Waiting for your answer" },
  approval: { tone: "wait", label: "Waits for approval" },
  plan: { tone: "wait", label: "Plan to approve" },
  ready: { tone: "wait", label: "Waiting for your review" },
  stuck: { tone: "danger", label: "Stuck" },
  watchdog: { tone: "wait", label: "Worker progress" },
};
export function reviewInProgress(ticket: Ticket): Acceptance | undefined {
  if (ticket.stage !== "review" && ticket.stage !== "delivered") return undefined;
  return ticket.acceptance.find(
    condition =>
      condition.kind === "review" &&
      condition.status === "running" &&
      (ticket.stage === "review" || condition.review_retry?.post_delivery),
  );
}

/** The failure of a review that could not be carried out and waits for another try. */
export function reviewFailure(condition: Acceptance): ReviewFailure | undefined {
  if (condition.kind !== "review" || condition.met || condition.status !== "pending") return undefined;
  return condition.review_retry?.last_failure ?? undefined;
}

/** The reviewer's session to open: the one reviewing now, else the one that failed. Never read from text. */
export function reviewSessionId(condition: Acceptance): string | undefined {
  if (condition.kind !== "review" || condition.met) return undefined;
  if (condition.status === "running") return condition.review_retry?.round?.reviewer ?? undefined;
  return reviewFailure(condition)?.session ?? undefined;
}

/**
 * Why a review failed, in a few English words for `t()`: the kind says it, and
 * for a turn or launch that failed the HTTP status the client reported.
 */
export function reviewFailureReason(failure: ReviewFailure): { key: string; params?: Record<string, string> } {
  switch (failure.kind) {
    case "gone":
      return { key: "the reviewer is gone" };
    case "exited":
      return { key: "the client stopped" };
    case "quota":
      return { key: "quota used up" };
    case "rate_limit":
      return { key: "rate limited" };
    case "auth":
      return { key: "sign-in failed" };
    case "model":
      return { key: "model unavailable" };
    default: {
      const status = /\b(?:HTTP|status(?: code)?)[\s:=]*([45]\d\d)\b/i.exec(failure.error)?.[1];
      if (status) return { key: "HTTP {status}", params: { status } };
      return { key: failure.kind === "launch" ? "launch failed" : "the turn failed" };
    }
  }
}

export function reviewRepair(ticket: Ticket) {
  return ticket.acceptance.find(condition => condition.kind === "review")?.review_retry;
}

export function reviewDeferredText(
  ticket: Pick<Ticket, "review_deferred_to" | "stage">,
  t: (source: string, values?: Record<string, string>) => string,
): string {
  if (ticket.stage === "cancelled" || !ticket.review_deferred_to) return "";
  return t("Will be reviewed in {key}", { key: ticket.review_deferred_to.key });
}

export function latestReviewBudget(ticket: Pick<Ticket, "acceptance">): ReviewBudgetUsage | undefined {
  for (const condition of ticket.acceptance) {
    if (condition.kind !== "review") continue;
    if (condition.review_retry?.budget) return condition.review_retry.budget;
    const roundBudget = condition.review_retry?.rounds?.at(-1)?.budget ?? condition.verifier?.budget;
    if (roundBudget) return roundBudget;
  }
  return undefined;
}

export function reviewBudgetSummary(
  budget: ReviewBudgetUsage,
  t: (source: string, values?: Record<string, string>) => string,
): string {
  return t("{tools}/{maxTools} tools · {elapsed}/{maxTime}", {
    tools: String(budget.tool_calls),
    maxTools: String(budget.max_tool_calls),
    elapsed: formatDuration(budget.duration_secs),
    maxTime: formatDuration(budget.max_duration_secs),
  });
}

export function ticketStatus(ticket: Ticket): TicketStatus {
  const need = ticketAttention(ticket);
  const diskHold = ticket.stage === "queued" && ticket.blocked;
  if (diskHold === "Disk space low, waiting for space" || diskHold === "Cannot read free disk space, waiting for space")
    return { tone: "wait", label: diskHold, waiting: true, running: false };
  if (ticket.stall?.pending_failover && !need)
    return { tone: "wait", label: "Waiting for a backup endpoint", waiting: false, running: false };
  if ((!need || need.kind === "ready") && reviewInProgress(ticket)) {
    return { tone: "run", label: "Under review", waiting: need?.kind === "ready", running: true };
  }
  if (
    (!need || need.kind === "ready") &&
    ticket.stage === "review" &&
    reviewRepair(ticket)?.repair_stopped &&
    ticket.acceptance.some(condition => condition.kind === "review" && condition.status === "failed" && !condition.met)
  ) {
    return { tone: "danger", label: "Review blocked", waiting: true, running: false };
  }
  if (checksUnderWay(ticket)) return { tone: "run", label: "Running checks", waiting: false, running: true };
  if (workingAfterDelivery(ticket)) {
    return { tone: "run", label: "Working after delivery", waiting: need?.kind === "approval", running: true };
  }
  if (need) {
    const status = ATTENTION_STATUS[need.kind];
    const trouble = remoteTrouble(ticket);
    const label = trouble?.yours
      ? trouble.label
      : need.kind === "held" && ticket.base_error
        ? "Base unavailable"
        : need.kind === "held" && ticket.machine
          ? "Cannot be sent"
          : need.kind === "stuck" && ticket.stall?.kind === "exited"
            ? "Stuck (worker exited)"
            : status.label;
    return {
      ...status,
      tone: trouble?.yours ? trouble.tone : status.tone,
      label: need.kind === "watchdog" ? need.text : label,
      waiting: true,
      running:
        (need.kind === "reserve" && ticket.stage === "running") || (need.kind === "watchdog" && isWorking(ticket)),
    };
  }
  const quiet = (label: string, tone: TicketTone = "idle") => ({ tone, label, waiting: false, running: false });
  const trouble = remoteTrouble(ticket);
  if (trouble) return quiet(trouble.label, trouble.tone);
  switch (ticket.stage) {
    case "running":
    case "review":
      // A worker between turns that has not reported is idle, not "late": it is reminded on its own.
      if (ticket.stage === "running" && ticket.unreported && !isWorking(ticket)) return quiet("Idle, no report");
      return { tone: "run", label: "Running", waiting: false, running: true };
    case "queued":
      return quiet("Queued");
    case "draft":
      return quiet("Draft");
    case "delivered":
      return quiet("Delivered", "ok");
    default:
      return quiet("Cancelled");
  }
}

/** Whether a running-stage ticket is at work now, by the panel's own count: one only waiting is not. */
export function stageAtWork(tickets: readonly Ticket[]) {
  return tickets.some(ticket => ticket.stage === "running" && ticketStatus(ticket).running);
}

/** Where a ticket's review stands, when that is its state: the round, and for one under way how long and whether the report is already accepted. */
function reviewRound(ticket: Ticket, label: string, now: number) {
  const review = reviewInProgress(ticket);
  if (label === "Under review" && review) {
    const since = review.checked_at ? Date.parse(review.checked_at) : now;
    return {
      blocked: false,
      round: (review.review_retry?.rounds?.length ?? 0) + 1,
      minutes: Math.max(0, Math.floor((now - since) / 60000)),
      accepted: !!ticket.review_report_confirmed,
    };
  }
  if (label !== "Review blocked") return undefined;
  const round = Math.max(1, ...ticket.acceptance.map(condition => condition.review_retry?.rounds?.length ?? 0));
  return { blocked: true, round, minutes: 0, accepted: false };
}

/**
 * The state for a ticket's row, whose column is narrow. A review is its round
 * and how long it has run ("Review 2 · 7m"), with `accepted` for the mark that
 * stands in for "Accepted · waiting for review"; `full` is the sentence
 * `ticketStatusText` gives the details, for the hover. Any other state reads
 * the same in both.
 */
export function ticketStatusBrief(
  ticket: Ticket,
  t: (source: string, values?: Record<string, string>) => string,
  now = Date.now(),
): { text: string; full: string; accepted: boolean; review: boolean } {
  const full = ticketStatusText(ticket, t, now);
  const review = reviewRound(ticket, ticketStatus(ticket).label, now);
  if (!review) return { text: full, full, accepted: false, review: false };
  const round = String(review.round);
  const text = review.blocked
    ? t("Review {round} blocked", { round })
    : t("Review {round} · {elapsed}", { round, elapsed: formatDuration(review.minutes * 60) });
  return { text, full, accepted: review.accepted, review: true };
}

/**
 * The state as a word or two. The watchdog's own sentence is the note under
 * it; beside the dot it says only how long nothing has moved.
 */
export function ticketStatusText(
  ticket: Ticket,
  t: (source: string, values?: Record<string, string>) => string,
  now = Date.now(),
): string {
  const text = statusWords(ticket, t, now);
  return workerAsleep(ticket) ? `${text} · ${t("Asleep")}` : text;
}

function statusWords(
  ticket: Ticket,
  t: (source: string, values?: Record<string, string>) => string,
  now: number,
): string {
  if (ticket.stage === "queued" && ticket.waiting_for && !ticketAttention(ticket))
    return queueWord(ticket.waiting_for, t);
  const label = ticketStatus(ticket).label;
  const review = reviewRound(ticket, label, now);
  if (review?.blocked) return t("Review still blocked in round {round}", { round: String(review.round) });
  if (review) {
    const progress = t("Reviewing · Round {round} · {minutes} min", {
      round: String(review.round),
      minutes: String(review.minutes),
    });
    return review.accepted ? `${t("Accepted · waiting for review")} · ${progress}` : progress;
  }
  if (!ticket.watchdog_warning || label !== ticket.watchdog_warning) return t(label);
  if (!ticket.last_progress_at) return t("Needs attention");
  const minutes = Math.max(0, Math.floor((now - Date.parse(ticket.last_progress_at)) / 60000));
  return t("No progress for {minutes} min", { minutes: String(minutes) });
}

/** Whitespace folded to one line: a summary is shown as one, the full text is a click away. */
export const oneLine = (text: string | null | undefined) => (text ?? "").replace(/\s+/g, " ").trim();

/** A ticket's push_to: branch names, and `refs/tags/<name>` entries that authorize creating one new tag. */
export function pushTargets(ticket: Ticket) {
  const targets = ticket.push_to ?? [];
  return {
    branches: targets.filter(target => !target.startsWith("refs/tags/")),
    tags: targets.filter(target => target.startsWith("refs/tags/")).map(target => target.slice("refs/tags/".length)),
  };
}

export function ticketBranches(ticket: Ticket, t: (source: string, values?: Record<string, string>) => string): string {
  const { branches, tags } = pushTargets(ticket);
  return [
    ticket.base && t("Based on {ref}", { ref: ticket.base }),
    branches.length && t("Can push to {branches}", { branches: branches.join(", ") }),
    tags.length && t("Can create tag {tags}", { tags: tags.join(", ") }),
  ]
    .filter(Boolean)
    .join(" · ");
}

/** The line under a ticket: what needs the person, else what its worker last said. */
export function ticketNote(ticket: Ticket, t: Translate = source => source): string {
  const said = (text: string | null | undefined) => serverText(text, t);
  if (ticket.start_error) return oneLine(said(ticket.start_error));
  if (ticket.stall?.pending_failover)
    return oneLine([said(ticket.stall.reason), said(ticket.blocked)].filter(Boolean).join("\n"));
  const need = ticketAttention(ticket);
  return oneLine(need ? attentionText(ticket, need, t) : ticket.last_report?.summary);
}

export function attention(views: readonly RequirementView[]): AttentionItem[] {
  const items: AttentionItem[] = [];
  for (const view of views) {
    if (view.requirement.status === "draft")
      items.push({
        kind: "plan",
        requirement: view.requirement,
        text: `${view.progress.tickets}`,
      });
    for (const ticket of view.tickets) {
      if (view.requirement.status !== "active" && ticket.stage !== "delivered") continue;
      const need = ticketAttention(ticket);
      if (need) items.push({ ...need, requirement: view.requirement, ticket });
    }
  }
  // Stable: within a kind, requirements keep the server's priority order.
  return items
    .map((item, index) => ({ item, index }))
    .sort((a, b) => ATTENTION_ORDER.indexOf(a.item.kind) - ATTENTION_ORDER.indexOf(b.item.kind) || a.index - b.index)
    .map(({ item }) => item);
}

/** A requirement's bar: how many tickets in each stage, furthest first. */
export const SEGMENT_STAGES = ["delivered", "review", "running", "queued"] as const;
export type SegmentStage = (typeof SEGMENT_STAGES)[number];
export function segments(progress: Progress): { stage: SegmentStage; count: number; share: number }[] {
  const total = progress.tickets;
  if (!total) return [];
  return SEGMENT_STAGES.map(stage => {
    // Drafts wait to be approved: on the bar they wait like queued ones.
    const count = (progress.stages[stage] ?? 0) + (stage === "queued" ? (progress.stages.draft ?? 0) : 0);
    return { stage, count, share: count / total };
  }).filter(segment => segment.count > 0);
}

/**
 * How much a ticket needs the person, for ordering lists, most first:
 * `attention` waits for them (work to accept, a question or approval, a
 * blocked or failed start, a draft to approve), `active` is under way (a
 * worker or a verifier at it, or a worker between turns), `queued` waits for
 * its turn, and `ended` is over (delivered with nothing left open, cancelled).
 */
export const TICKET_RANKS = ["attention", "active", "queued", "ended"] as const;
export type TicketRank = (typeof TICKET_RANKS)[number];

export function ticketRank(ticket: Ticket): TicketRank {
  if (ticket.stage === "cancelled") return "ended";
  const status = ticketStatus(ticket);
  if (status.waiting || ticket.stage === "draft") return "attention";
  if (status.running) return "active";
  if (ticket.stage === "delivered") return "ended";
  if (ticket.stage === "queued") return "queued";
  return "active";
}

const stamp = (time: string | null | undefined) => {
  const value = time ? Date.parse(time) : NaN;
  return Number.isFinite(value) ? value : 0;
};

/** When anything last happened on a ticket (ms since the epoch; 0 when unknown). */
export function ticketActivityAt(ticket: Ticket): number {
  return Math.max(
    stamp(ticket.updated_at),
    stamp(ticket.last_progress_at),
    stamp(ticket.last_report?.created_at),
    stamp(ticket.run?.turn_started_at),
  );
}

/**
 * The order of a requirement's tickets: what waits for the person, then under
 * way, queued, and what is over last; within a rank the latest activity
 * first, and ties keep the server's order.
 */
export function ticketOrder(tickets: readonly Ticket[]): Ticket[] {
  return tickets
    .map((ticket, index) => ({
      ticket,
      index,
      rank: TICKET_RANKS.indexOf(ticketRank(ticket)),
      at: ticketActivityAt(ticket),
    }))
    .sort((a, b) => a.rank - b.rank || b.at - a.at || a.index - b.index)
    .map(({ ticket }) => ticket);
}

/**
 * When a finished requirement finished. The ledger keeps no completion time:
 * a requirement's `updated_at` is written when it turns done or cancelled
 * (`save_requirement` on the server) and, in practice, not after; one still
 * active whose every ticket was cancelled finished with its last ticket.
 */
export function requirementFinishedAt(view: RequirementView): number {
  const own = stamp(view.requirement.updated_at);
  if (view.requirement.status === "done" || view.requirement.status === "cancelled") return own;
  return Math.max(own, ...view.tickets.map(ticket => stamp(ticket.updated_at)));
}

/** The finished requirements, the most recently finished first; ties keep the server's order. */
export function finishedOrder<View extends RequirementView>(views: readonly View[]): View[] {
  return views
    .map((view, index) => ({ view, index, at: requirementFinishedAt(view) }))
    .sort((a, b) => b.at - a.at || a.index - b.index)
    .map(({ view }) => view);
}

/** How many finished requirements the folded section lists at first, and each "Show more" adds. */
export const FINISHED_PAGE = 10;

/** The day a finished requirement is listed under: today, yesterday (local time) or earlier. */
export type FinishedDay = "today" | "yesterday" | "earlier";
export function finishedDay(at: number, now = Date.now()): FinishedDay {
  const midnight = new Date(now);
  midnight.setHours(0, 0, 0, 0);
  if (at >= midnight.getTime()) return "today";
  midnight.setDate(midnight.getDate() - 1);
  return at >= midnight.getTime() ? "yesterday" : "earlier";
}

export interface FinishedSection<View extends RequirementView> {
  day: FinishedDay;
  items: { view: View; at: number }[];
}

/**
 * The finished list as the panel shows it: the most recently finished first,
 * only the first `limit`, under a heading per day; `hidden` is how many more
 * "Show more" would bring.
 */
export function finishedSections<View extends RequirementView>(
  views: readonly View[],
  limit = FINISHED_PAGE,
  now = Date.now(),
): { sections: FinishedSection<View>[]; hidden: number } {
  const ordered = finishedOrder(views);
  const sections: FinishedSection<View>[] = [];
  for (const view of ordered.slice(0, Math.max(0, limit))) {
    const at = requirementFinishedAt(view);
    const day = finishedDay(at, now);
    const last = sections[sections.length - 1];
    if (last?.day === day) last.items.push({ view, at });
    else sections.push({ day, items: [{ view, at }] });
  }
  return { sections, hidden: Math.max(0, ordered.length - Math.max(0, limit)) };
}

/** Running and waiting counts for a requirement's line. */
export function counts(view: RequirementView): { running: number; waiting: number } {
  let running = 0,
    waiting = view.requirement.status === "draft" ? 1 : 0;
  for (const ticket of view.tickets) {
    if (ticket.stage === "running" && !ticket.stall?.pending_failover) running++;
    if ((view.requirement.status === "active" || ticket.stage === "delivered") && ticketAttention(ticket)) waiting++;
  }
  return { running, waiting };
}

/** "3m", "2h", "4d": how long ago, for a narrow column. */
export function since(time: string | null | undefined, now = Date.now()): string {
  if (!time) return "";
  const seconds = Math.max(0, Math.round((now - Date.parse(time)) / 1000));
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h`;
  return `${Math.floor(seconds / 86400)}d`;
}

/** The keys of what a queued ticket still waits on. */
export function waitingOn(ticket: Ticket, tickets: readonly Ticket[]): string[] {
  return tickets
    .filter(other => ticket.depends_on.includes(other.id) && other.stage !== "delivered")
    .map(other => other.key);
}

/**
 * The worktree a ticket's worker works in, or `null` for the workspace
 * directory. Prefers the live session list, falls back to what the ledger view
 * or a report batch recorded, and uses `fallback` (the brain's checkout) only
 * when the ticket has no worker checkout of its own.
 */
export function ticketCheckout(
  ticket: Pick<Ticket, "session_id" | "checkout_path"> | undefined,
  sessions: readonly Pick<Session, "id" | "checkout_path">[],
  reportCheckout?: string | null,
  fallback: string | null = null,
): string | null {
  if (ticket?.session_id) {
    const live = sessions.find(session => session.id === ticket.session_id);
    if (live) return live.checkout_path ?? null;
    if (ticket.checkout_path !== undefined) return ticket.checkout_path ?? null;
  }
  if (ticket?.checkout_path) return ticket.checkout_path;
  if (reportCheckout !== undefined) return reportCheckout ?? null;
  return fallback;
}

/**
 * Resolve a file reference named in a worker report or ticket against that
 * worker's worktree rather than the brain's checkout.
 */
export function ticketFileReference(
  reference: { path: string; line?: number },
  ticket: Pick<Ticket, "session_id" | "checkout_path"> | undefined,
  sessions: readonly Pick<Session, "id" | "checkout_path">[],
  options: { reportCheckout?: string | null; fallbackCheckout?: string | null; fallbackSession?: string } = {},
): { path: string; line?: number; checkout: string | null; session?: string } {
  const checkout = ticketCheckout(ticket, sessions, options.reportCheckout, options.fallbackCheckout ?? null);
  const session = ticket?.session_id ?? options.fallbackSession;
  return {
    ...reference,
    checkout,
    ...(session ? { session } : {}),
  };
}

/** Normalize an acceptance condition's evaluation status, including legacy rows. */
export function acceptanceStatus(condition: Acceptance): AcceptanceStatus {
  if (condition.kind === "review" && condition.review_retry?.delivery_head && condition.status) return condition.status;
  if (condition.status === "running" || condition.status === "skipped") return condition.status;
  if (condition.met || condition.status === "passed") return "passed";
  if (condition.status === "failed") return "failed";
  return "pending";
}

/** Whether a condition list has any automated (`command` or `file`) checks. */
export function hasAutoChecks(conditions: readonly Acceptance[]): boolean {
  return conditions.some(condition => condition.kind === "command" || condition.kind === "file");
}

/** Whether any condition is currently running in the background. */
export function isAcceptanceRunning(conditions: readonly Acceptance[]): boolean {
  return conditions.some(condition => acceptanceStatus(condition) === "running");
}

/** Whether any unmet condition has failed. */
export function hasFailedChecks(conditions: readonly Acceptance[]): boolean {
  return conditions.some(condition => !condition.met && acceptanceStatus(condition) === "failed");
}

export interface UnmetCondition {
  condition: Acceptance;
  index: number;
  status: AcceptanceStatus;
}

/** Unmet acceptance conditions in declaration order, with their normalized status. */
export function unmetConditions(conditions: readonly Acceptance[]): UnmetCondition[] {
  const unmet: UnmetCondition[] = [];
  for (let index = 0; index < conditions.length; index++) {
    const condition = conditions[index];
    if (!condition.met) unmet.push({ condition, index, status: acceptanceStatus(condition) });
  }
  return unmet;
}

/**
 * What keeps a ticket from being delivered, in words that say whose turn it
 * is: a check that failed, one still running or to come, or the person's own
 * confirmation. `failed` is apart so only it reads as trouble.
 */
export function acceptanceHint(
  conditions: readonly Acceptance[],
  t: (source: string, values?: Record<string, string>) => string,
): { failed: string; rest: string } {
  const unmet = unmetConditions(conditions);
  const failed = unmet.filter(entry => entry.status === "failed");
  const running = unmet.filter(entry => entry.status === "running");
  const waiting = unmet.filter(entry => !failed.includes(entry) && !running.includes(entry));
  const person = waiting.filter(entry => entry.condition.kind === "person");
  const other = waiting.filter(entry => entry.condition.kind !== "person");
  const labels = (entries: readonly UnmetCondition[]) =>
    entries
      .map(({ condition }) => (condition.label === "Cross-review" ? t("Cross-review") : condition.label))
      .join(t(", "));
  const alone = person.length === unmet.length;
  return {
    failed: failed.length ? t("Check failed: {labels}", { labels: labels(failed) }) : "",
    rest: [
      running.length ? t("Checking acceptance: {labels}", { labels: labels(running) }) : "",
      other.length ? t("Still needed: {labels}", { labels: labels(other) }) : "",
      !person.length
        ? ""
        : alone
          ? t("Please confirm: {labels}", { labels: labels(person) })
          : t("{count} more for you to confirm", { count: String(person.length) }),
    ]
      .filter(Boolean)
      .join(" · "),
  };
}

/** Aggregate acceptance state counts and blocking conditions for UI display. */
export function acceptanceSummary(conditions: readonly Acceptance[]) {
  let met = 0,
    running = 0,
    failed = 0,
    pending = 0;
  const blocking: UnmetCondition[] = [];
  for (let index = 0; index < conditions.length; index++) {
    const condition = conditions[index];
    const status = acceptanceStatus(condition);
    if (condition.met) {
      met++;
    } else {
      blocking.push({ condition, index, status });
      if (status === "running") running++;
      else if (status === "failed") failed++;
      else pending++;
    }
  }
  return { met, total: conditions.length, running, failed, pending, blocking };
}

/**
 * Who decided a condition's current state. Rows from before the server said
 * so: a manual override or a person condition is the person's, a met command
 * or file Tendly's; an undecided condition has no judge.
 */
export function conditionJudge(condition: Acceptance): Judge | null {
  if (condition.judged_by) return condition.judged_by;
  if (condition.manual || (condition.kind === "person" && condition.met)) return "person";
  if ((condition.kind === "command" || condition.kind === "file") && acceptanceStatus(condition) !== "pending")
    return acceptanceStatus(condition) === "running" ? null : "tendly";
  return null;
}

/** Short command or path detail for an automated acceptance condition. */
export function acceptanceDetail(condition: Acceptance): string {
  if (condition.kind === "command") return condition.run_as ?? condition.run ?? "";
  if (condition.kind === "file") return condition.path ?? "";
  return "";
}

export interface RequirementSummary {
  count: number;
  active: number;
  draft: number;
  label: string;
  detail: string;
  estimate: number | null;
  segments: { stage: SegmentStage; count: number; share: number }[];
}

/**
 * Single-line summary for the progress strip above the super agent's chat:
 * empty state for 0, the requirement's own title for 1, and a compact count
 * breakdown with aggregated progress for multiple open requirements.
 */
export function requirementSummary(
  openViews: readonly RequirementView[],
  t: (key: string, values?: Record<string, string | number>) => string,
): RequirementSummary {
  const count = openViews.length;
  if (count === 0) {
    return {
      count: 0,
      active: 0,
      draft: 0,
      label: t("No open requirements"),
      detail: "",
      estimate: null,
      segments: [],
    };
  }
  if (count === 1) {
    const view = openViews[0];
    const isDraft = view.requirement.status === "draft";
    return {
      count: 1,
      active: isDraft ? 0 : 1,
      draft: isDraft ? 1 : 0,
      label: view.requirement.title,
      detail: isDraft ? t("Draft") : `${Math.round(view.progress.estimate * 100)}%`,
      estimate: isDraft ? null : view.progress.estimate,
      segments: segments(view.progress),
    };
  }
  let active = 0;
  let draft = 0;
  let totalTickets = 0;
  let delivered = 0;
  let weightedEstimate = 0;
  let estimateWeight = 0;
  const stages: Partial<Record<TicketStage, number>> = {};
  for (const view of openViews) {
    if (view.requirement.status === "draft") draft++;
    else {
      active++;
      const weight = Math.max(1, view.progress.tickets);
      weightedEstimate += view.progress.estimate * weight;
      estimateWeight += weight;
    }
    totalTickets += view.progress.tickets;
    delivered += view.progress.delivered;
    for (const [stage, n] of Object.entries(view.progress.stages) as [TicketStage, number | undefined][]) {
      if (n) stages[stage] = (stages[stage] ?? 0) + n;
    }
  }
  const parts = [t("{count} requirements", { count })];
  if (active > 0) parts.push(t("{count} in progress", { count: active }));
  if (draft > 0) parts.push(t("{count} draft", { count: draft }));
  const estimate = estimateWeight > 0 ? weightedEstimate / estimateWeight : null;
  const aggregated: Progress = {
    tickets: totalTickets,
    delivered,
    stages,
    estimate: estimate ?? 0,
    critical_path: [],
    off_path: [],
    acceptance: { met: 0, total: 0 },
    requirement_acceptance: { met: 0, total: 0 },
  };
  return {
    count,
    active,
    draft,
    label: parts.join(" · "),
    detail: estimate === null ? "" : `${Math.round(estimate * 100)}%`,
    estimate,
    segments: segments(aggregated),
  };
}
