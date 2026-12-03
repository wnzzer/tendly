/**
 * The super agent's ledger as the screen reads it (docs/super-agent.md): the
 * brains, their requirements and tickets, and what waits for the person.
 * Everything here is computed by the server or derived from what it sent;
 * nothing is read out of the brain's replies.
 */
import type { ProviderKind, Session } from "@tendly/protocol";
import { ref } from "vue";
import { json, request } from "./api";

export type TicketStage = "draft" | "queued" | "running" | "review" | "delivered" | "cancelled";
export type RequirementStatus = "draft" | "active" | "done" | "cancelled";
export type Deliverable = "code" | "file" | "conclusion" | "external";
export type ReportState = "progress" | "waiting" | "ready" | "blocked" | "failed" | "no_action";

export type AcceptanceStatus = "pending" | "running" | "passed" | "failed";

export interface Acceptance {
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
}

export interface Report {
  id: number;
  state: ReportState;
  summary: string;
  detail?: string | null;
  question?: string | null;
  created_at: string;
}

/** What stopped a ticket's worker (see docs/super-agent.md, "Worker 中断"). */
export type StallKind = "quota" | "rate_limit" | "auth" | "failed" | "exited";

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
}

/** A started ticket moved to a new worker session in the same checkout. */
export interface TicketRestart {
  from_session_id: string | null;
  from_provider: ProviderKind;
  from_endpoint_id: string | null;
  to_session_id: string;
  to_provider: ProviderKind;
  to_endpoint_id: string | null;
  by: "brain" | "person";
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

export interface Ticket {
  id: string;
  requirement_id: string;
  key: string;
  title: string;
  task: string;
  deliverable: Deliverable;
  stage: TicketStage;
  provider: ProviderKind;
  endpoint_id: string | null;
  model: string | null;
  isolated: boolean;
  scope: string[];
  depends_on: string[];
  depends_on_keys: string[];
  acceptance: Acceptance[];
  session_id: string | null;
  created_by: string;
  created_at: string;
  updated_at: string;
  start_error: string | null;
  last_report?: Report | null;
  unreported?: boolean;
  /** What its worker does now: running, idle, waiting_for_approval, stopped… */
  activity?: string;
  /** The worktree its worker works in, or null for the workspace directory. */
  checkout_path?: string | null;
  /** The branch its worker is on, when it works in a worktree. */
  checkout_branch?: string | null;
  /** Set while a running ticket is held up; cleared when its worker reports or it is restarted. */
  stall?: Stall | null;
  /** Each time it moved to a new worker session, oldest first. */
  restarts?: TicketRestart[];
  /** A queued ticket whose endpoint is held: it starts when the hold ends. */
  held_endpoint?: EndpointHold | null;
}

export interface Requirement {
  id: string;
  brain_session_id: string;
  title: string;
  goal: string;
  priority: number;
  status: RequirementStatus;
  acceptance: Acceptance[];
  created_at: string;
  updated_at: string;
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
}

export interface BrainSummary {
  session: Session;
  running: number;
  waiting: number;
  /** `waiting`: how many of its tickets wait for the person. */
  requirements: { id: string; title: string; status: RequirementStatus; progress: Progress; waiting: number }[];
  /** Sessions it started for tickets: listed under it, not in their workspace. */
  worker_session_ids: string[];
}

/** The sessions the super agent owns, which workspace lists leave out unless asked. */
export function superAgentSessionIds(brains: readonly BrainSummary[]): string[] {
  return brains.flatMap(brain => [brain.session.id, ...brain.worker_session_ids]);
}

const base = "/orchestrator";
export const listBrains = () => request<{ brains: BrainSummary[] }>(`${base}/brains`).then(body => body.brains);
export const createBrain = (workspaceId: string, provider: ProviderKind, endpointId?: string | null, title?: string) =>
  request<Session>(
    `${base}/brains`,
    json("POST", {
      workspace_id: workspaceId,
      provider,
      ...(endpointId && { endpoint_profile_id: endpointId }),
      ...(title?.trim() && { title: title.trim() }),
    }),
  );
/** A super agent's name: the one the person gave it, else its workspace's. */
export function superAgentName(session: Session, workspaceName: string): string {
  return session.title && session.title !== "Super agent" ? session.title : workspaceName;
}
/**
 * The brains as last read, shared: the sidebar keeps it fresh, and opening a
 * session asks it whether that session is a brain, which opens in the super
 * agent's pane rather than as a plain conversation.
 */
export const knownBrains = ref<BrainSummary[]>([]);
export async function refreshBrains(): Promise<BrainSummary[]> {
  knownBrains.value = await listBrains();
  return knownBrains.value;
}
export const isBrain = (sessionId: string) => knownBrains.value.some(brain => brain.session.id === sessionId);
export const listRequirements = (brainId: string) =>
  request<{ requirements: RequirementView[] }>(
    `${base}/requirements?brain_session_id=${encodeURIComponent(brainId)}`,
  ).then(body => body.requirements);
export interface SchedulerSettings {
  slots: number;
  per_requirement?: number | null;
  per_endpoint?: Record<string, number>;
  /** Start nothing new; running workers go on. */
  paused?: boolean;
  /** Maximum seconds an acceptance command check may run (default 900). */
  check_timeout_secs?: number;
}
export const getSettings = () => request<SchedulerSettings>(`${base}/settings`);
export const saveSettings = (settings: SchedulerSettings) =>
  request<SchedulerSettings>(`${base}/settings`, json("PUT", settings));
const post = (path: string, body?: unknown) => request<RequirementView>(`${base}${path}`, json("POST", body));
export const approveRequirement = (id: string) => post(`/requirements/${encodeURIComponent(id)}/approve`);
export const cancelRequirement = (id: string) => post(`/requirements/${encodeURIComponent(id)}/cancel`);
export const acceptTicket = (id: string, force = false) =>
  post(`/tickets/${encodeURIComponent(id)}/accept`, force ? { force: true } : undefined);
export const recheckTicket = (id: string) => post(`/tickets/${encodeURIComponent(id)}/recheck`);
export const recheckRequirement = (id: string) => post(`/requirements/${encodeURIComponent(id)}/recheck`);
export const cancelTicket = (id: string) => post(`/tickets/${encodeURIComponent(id)}/cancel`);
/** Who runs a ticket not yet started: a client and its endpoint, or its default (`null`). */
export const setExecutor = (id: string, provider: string, endpointId: string | null) =>
  request<RequirementView>(
    `${base}/tickets/${encodeURIComponent(id)}/executor`,
    json("PUT", { provider, endpoint_id: endpointId }),
  );
/**
 * Move a started ticket (running, or held up) to a new worker session in the
 * same worktree and branch. Omitted: the ticket's client; its endpoint while
 * the client stays the same, else the client's default; the endpoint's model.
 */
export const restartTicket = (
  id: string,
  to: { provider?: ProviderKind; endpointId?: string | null; model?: string | null } = {},
) =>
  post(`/tickets/${encodeURIComponent(id)}/restart`, {
    ...(to.provider && { provider: to.provider }),
    ...(to.endpointId && { endpoint_id: to.endpointId }),
    ...(to.model && { model: to.model }),
  });
/** Endpoints that get no new tickets now, and until when. */
export const listEndpointHolds = () =>
  request<{ holds: EndpointHold[] }>(`${base}/endpoint-holds`).then(body => body.holds);
/** The person says an endpoint works again before its hold ends. */
export const releaseEndpointHold = (endpointId: string) =>
  request<{ released: boolean }>(`${base}/endpoint-holds/${encodeURIComponent(endpointId)}`, { method: "DELETE" });
export const checkRequirement = (id: string, index: number, met: boolean) =>
  post(`/requirements/${encodeURIComponent(id)}/acceptance/${index}`, { met });
export const checkTicket = (id: string, index: number, met: boolean) =>
  post(`/tickets/${encodeURIComponent(id)}/acceptance/${index}`, { met });

/** What waits for the person, most urgent first (docs/super-agent.md). */
export type AttentionKind = "start_failed" | "question" | "approval" | "plan" | "ready" | "stuck" | "unreported";
const ATTENTION_ORDER: readonly AttentionKind[] = [
  "start_failed",
  "question",
  "approval",
  "plan",
  "ready",
  "stuck",
  "unreported",
];

export interface AttentionItem {
  kind: AttentionKind;
  requirement: Requirement;
  ticket?: Ticket;
  /** What it is about, in the server's words: an error, a question, a summary. */
  text: string;
}

/** What a ticket needs from the person now, if anything. */
export function ticketAttention(ticket: Ticket): { kind: AttentionKind; text: string } | undefined {
  if (ticket.stage === "cancelled" || ticket.stage === "delivered") return undefined;
  const report = ticket.last_report;
  if (ticket.stage === "queued" && ticket.start_error) return { kind: "start_failed", text: ticket.start_error };
  if (ticket.stage === "review") return { kind: "ready", text: report?.summary ?? "" };
  if (ticket.stage !== "running") return undefined;
  if (ticket.stall) return { kind: "stuck", text: ticket.stall.reason };
  if (report?.state === "waiting") return { kind: "question", text: report.question ?? report.summary };
  if (ticket.activity === "waiting_for_approval") return { kind: "approval", text: report?.summary ?? "" };
  if (report?.state === "blocked" || report?.state === "failed") return { kind: "stuck", text: report.summary };
  if (ticket.unreported) return { kind: "unreported", text: report?.summary ?? "" };
  return undefined;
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
    if (view.requirement.status !== "active") continue;
    for (const ticket of view.tickets) {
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

/** The drawer's order within a requirement: what waits for the person, then running, then the rest. */
export function ticketOrder(tickets: readonly Ticket[]): Ticket[] {
  const rank = (ticket: Ticket) => {
    const need = ticketAttention(ticket);
    if (need) return ATTENTION_ORDER.indexOf(need.kind);
    return (
      ATTENTION_ORDER.length + ["running", "queued", "draft", "review", "delivered", "cancelled"].indexOf(ticket.stage)
    );
  };
  return tickets
    .map((ticket, index) => ({ ticket, index }))
    .sort((a, b) => rank(a.ticket) - rank(b.ticket) || a.index - b.index)
    .map(({ ticket }) => ticket);
}

/** Running and waiting counts for a requirement's line. */
export function counts(view: RequirementView): { running: number; waiting: number } {
  let running = 0,
    waiting = view.requirement.status === "draft" ? 1 : 0;
  for (const ticket of view.tickets) {
    if (ticket.stage === "running") running++;
    if (view.requirement.status === "active" && ticketAttention(ticket)) waiting++;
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
  if (condition.status === "running") return "running";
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

/** Short command or path detail for an automated acceptance condition. */
export function acceptanceDetail(condition: Acceptance): string {
  if (condition.kind === "command") return condition.run ?? "";
  if (condition.kind === "file") return condition.path ?? "";
  return "";
}
