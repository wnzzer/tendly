/**
 * How a brain's conversation reads in the super agent's pane: the batches of
 * worker reports Tendly hands it fold to one line each, and a plan it makes
 * shows as a table of its tickets. Ordinary chats are untouched: the pane
 * provides the context, and without it nothing here applies.
 */
import type { InjectionKey, Ref } from "vue";
import type { EndpointProfile, Session } from "@tendly/protocol";
import type { ObjectRef, ReportState, RequirementView, RowActionId, RowActions, Ticket } from "./orchestrator";

/**
 * How the scheduler's message to the brain begins (crates/server/src/scheduler.rs,
 * `reports_message_with_failures`): with worker reports, or with only other
 * updates (a requirement delivered, a check that failed, a worker that stalled).
 */
export const REPORTS_PREFIX = "Tendly: your workers reported.";
export const UPDATES_PREFIX = "Tendly: updates need your attention.";

export interface BatchReport {
  key: string;
  title: string;
  client: string;
  ticketId: string;
  state: ReportState | string;
  summary: string;
  /** The report's number in the ledger (`[report:N]`), when the line names it. */
  reportId?: string;
  /** From a worker since replaced; kept for its history. */
  superseded?: boolean;
  /** Listed under "Recent progress (for context)", not as something to decide. */
  context?: boolean;
  question?: string;
  /** The worktree the reporting worker ran in, when Tendly recorded it. */
  checkout?: string;
}

/** Any other line of the batch: a requirement delivered, a failed check, a stalled worker. */
export interface BatchNotice {
  text: string;
  /** The indented lines under it (failed checks, issues found). */
  detail?: string;
  ticketId?: string;
  requirementId?: string;
}

export interface ReportBatch {
  reports: BatchReport[];
  notices: BatchNotice[];
}

const UUID = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
// `- KEY title (Client, ticket ID) state [report:N]: summary`; progress lines
// write `ticket:ID`, and lines from before object references had no `[…]`.
const REPORT_LINE = new RegExp(`^- (\\S+) (.*) \\((.+?), ticket[ :](${UUID})\\) ([a-z_]+)(?: \\[([^\\]]*)\\])?: (.*)$`);
const WORKTREE_LINE = /^ {2}Worktree: (.*)$/;
const QUESTION_LINE = /^ {2}Asks the person: (.*)$/;
const PROGRESS_HEADING = /^Recent progress\b/;
const NOTICE_TICKET = new RegExp(`ticket[ :](${UUID})\\)`);
const NOTICE_REQUIREMENT = new RegExp(`^Requirement "[^"]*" \\((${UUID})\\)`);
/** Ids the brain needs and the person does not: `(ID)`, `(ticket ID)`, `, ticket ID)`. */
const BARE_ID = new RegExp(` \\((?:ticket[ :])?${UUID}\\)|, ticket[ :]${UUID}(?=\\))`, "g");

/** The reports and other updates in a message Tendly sent the brain, or nothing when it is not one. */
export function parseReportBatch(text: string): ReportBatch | undefined {
  if (!text.startsWith(REPORTS_PREFIX) && !text.startsWith(UPDATES_PREFIX)) return undefined;
  const reports: BatchReport[] = [];
  const notices: BatchNotice[] = [];
  let last: BatchReport | BatchNotice | undefined;
  let context = false;
  for (const line of text.split("\n").slice(1)) {
    if (PROGRESS_HEADING.test(line)) {
      context = true;
      last = undefined;
      continue;
    }
    const report = REPORT_LINE.exec(line);
    if (report) {
      const [, key, title, client, ticketId, state, reference, summary] = report;
      const item: BatchReport = { key, title, client, ticketId, state, summary };
      const reportId = reference && /(?:^|\s)report:(\d+)/.exec(reference)?.[1];
      if (reportId) item.reportId = reportId;
      if (reference?.includes("previous worker")) item.superseded = true;
      if (context) item.context = true;
      reports.push(item);
      last = item;
      continue;
    }
    if (line.startsWith("- ")) {
      const body = line.slice(2).trim();
      // The server's mark that it cut the message short (MORE_EVENTS): not an update of its own.
      if (body.startsWith("…more;")) {
        last = undefined;
        continue;
      }
      const notice: BatchNotice = { text: body.replace(BARE_ID, "") };
      const ticketId = NOTICE_TICKET.exec(body)?.[1];
      const requirementId = NOTICE_REQUIREMENT.exec(body)?.[1];
      if (ticketId) notice.ticketId = ticketId;
      if (requirementId) notice.requirementId = requirementId;
      notices.push(notice);
      last = notice;
      continue;
    }
    if (!line.startsWith("  ") || !last) continue;
    if ("state" in last) {
      const worktree = WORKTREE_LINE.exec(line);
      if (worktree) last.checkout = worktree[1];
      const question = QUESTION_LINE.exec(line);
      if (question) last.question = question[1];
    } else {
      const detail = line.trim();
      if (detail) last.detail = last.detail ? `${last.detail}\n${detail}` : detail;
    }
  }
  if (!reports.length && !notices.length) {
    const rest = text.split("\n").slice(1).join("\n").trim();
    if (rest) notices.push({ text: rest });
  }
  return { reports, notices };
}

/** What each report state is called on screen (English, to translate). */
export const REPORT_STATE_LABEL: Record<string, string> = {
  progress: "Progress",
  waiting: "Asks",
  ready: "Ready",
  blocked: "Blocked",
  failed: "Failed",
  no_action: "Nothing to do",
};

/** One line for a folded batch: who said what, shortest first. `label` names a state (translated on screen). */
export function batchSummary(batch: ReportBatch, label: (state: string) => string = state => state): string {
  return [
    ...batch.reports.map(report => `${report.key} ${label(report.state)}`),
    ...batch.notices.map(notice => notice.text),
  ].join(" · ");
}

/**
 * What a folded batch is called: its reports and its other updates, counted.
 * `t` translates (English source strings, as elsewhere).
 */
export function batchTitle(
  batch: ReportBatch,
  t: (source: string, values?: Record<string, string | number>) => string = (source, values = {}) =>
    source.replace(/\{(\w+)\}/g, (_, name) => String(values[name] ?? "")),
): string {
  const parts: string[] = [];
  if (batch.reports.length) parts.push(t("{count} reports", { count: batch.reports.length }));
  if (batch.notices.length) parts.push(t("{count} updates", { count: batch.notices.length }));
  return parts.join(" · ") || t("Tendly notice");
}

/** How the server answers `plan`, and no other action: the new requirement's id, then its draft status. */
const PLAN_RESULT = /\{\s*"requirement_id"\s*:\s*"([0-9a-f-]{36})"\s*,\s*"status"\s*:\s*"draft"/;
/** A plan's arguments cut short before they end: its title comes before its tickets. */
const PLAN_START = /^\{\s*"action"\s*:\s*"plan"\s*,\s*"title"\s*:\s*("(?:[^"\\]|\\.)*")/;

/** What a call's text says it was asked, when the client shows the arguments (on the first line). */
function ticketCall(text: string): { action: string; title?: string } | undefined {
  const line = text.split("\n", 1)[0]!;
  if (!line.startsWith('{"')) return undefined;
  try {
    const { action, title } = JSON.parse(line) as Record<string, unknown>;
    if (typeof action !== "string") return undefined;
    return { action, ...(typeof title === "string" ? { title } : {}) };
  } catch {
    const title = PLAN_START.exec(line)?.[1];
    try {
      return title ? { action: "plan", title: JSON.parse(title) as string } : undefined;
    } catch {
      return undefined;
    }
  }
}

/**
 * The requirement a `tendly_ticket` call planned: only `plan` makes one, though
 * other actions name one too. The tool's name carries the client's MCP prefix
 * (`mcp__tendly__tendly_ticket`, …). What the call's text holds is also the
 * client's: Claude Code and Gemini show the result, Pi the arguments and then
 * the result, Codex the arguments alone, so there the plan is found among
 * `requirements` by its title (the newest, should two share it).
 */
export function plannedRequirement(
  tool: { name: string; text?: string; status?: string },
  requirements: readonly { id: string; title: string; created_at: string }[] = [],
): string | undefined {
  if (!/tendly_ticket$/.test(tool.name) || tool.status === "failed" || !tool.text) return undefined;
  const asked = ticketCall(tool.text);
  if (asked && asked.action !== "plan") return undefined;
  const planned = PLAN_RESULT.exec(tool.text)?.[1];
  if (planned || !asked || tool.status === "running") return planned;
  return requirements
    .filter(requirement => requirement.title === asked.title)
    .reduce<(typeof requirements)[number] | undefined>(
      (newest, one) => (newest && Date.parse(newest.created_at) >= Date.parse(one.created_at) ? newest : one),
      undefined,
    )?.id;
}

/** What the super agent's pane offers the brain's conversation inside it. */
export interface OrchestratorChat {
  /** Where the top line of the super agent's pane takes the brain's restart entry. */
  restartSlot?: Ref<HTMLElement | undefined>;
  views: Ref<RequirementView[]>;
  focusedRequirement?: Ref<string | undefined>;
  workspaceLabel: (id: string) => string;
  matchesWorkspace: (ticket: Ticket) => boolean;
  /** Show only what the person and the brain said, not reports and tool calls. */
  conversationOnly: Ref<boolean>;
  approve: (requirementId: string) => void;
  openTicket: (ticketId: string) => void;
  openTicketFile: (
    ticketId: string,
    reference: { path: string; line?: number },
    reportCheckout?: string | null,
  ) => void;
  busy: Ref<string>;
  /** What is on its way for a requirement or ticket, as words for its button. */
  pendingLabel?: (id: string) => string | undefined;
  /** What a ticket's row offers, and doing one of them: the drawer's own. */
  rowActions?: (ticket: Ticket) => RowActions;
  perform?: (ticket: Ticket, id: RowActionId) => void;
  /** The endpoints a ticket's executor may be given. */
  profiles: Ref<readonly EndpointProfile[]>;
  showTicket: (ticketId: string) => void;
  editRisk?: (ticket: Ticket) => void;
  /** Show another super agent in this pane: the one a handoff made. */
  openBrain?: (session: Session) => void;
  /** Insertions requested from the ledger's row menus, consumed by the composer. */
  referenceRequests?: Ref<ObjectRef[]>;
  /** Show a requirement in the drawer. */
  showRequirement?: (requirementId: string) => void;
}
export const ORCHESTRATOR_CHAT: InjectionKey<OrchestratorChat> = Symbol("orchestrator-chat");

/** Whether a conversation item stays when only the conversation is shown. */
export function isConversation(item: { type: string; role?: string; text?: string }): boolean {
  if (item.type === "message") return !(item.role === "user" && parseReportBatch(item.text ?? ""));
  return item.type !== "tool_run" && item.type !== "tool";
}
