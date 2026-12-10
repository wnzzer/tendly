/**
 * How a brain's conversation reads in the super agent's pane: the batches of
 * worker reports Tendly hands it fold to one line each, and a plan it makes
 * shows as a table of its tickets. Ordinary chats are untouched: the pane
 * provides the context, and without it nothing here applies.
 */
import type { InjectionKey, Ref } from "vue";
import type { EndpointProfile, Session } from "@tendly/protocol";
import type { ObjectRef, ReportState, RequirementView, Ticket } from "./orchestrator";

/** How the scheduler's message to the brain begins (crates/server/src/scheduler.rs). */
export const REPORTS_PREFIX = "Tendly: your workers reported.";

export interface BatchReport {
  key: string;
  title: string;
  client: string;
  ticketId: string;
  state: ReportState | string;
  summary: string;
  question?: string;
  /** The worktree the reporting worker ran in, when Tendly recorded it. */
  checkout?: string;
}

const REPORT_LINE = /^- (\S+) (.*) \((.+?), ticket ([0-9a-f-]{36})\) ([a-z_]+): (.*)$/;
const WORKTREE_LINE = /^ {2}Worktree: (.*)$/;
const QUESTION_LINE = /^ {2}Asks the person: (.*)$/;

/** The reports in a message Tendly sent the brain, or nothing when it is not one. */
export function parseReportBatch(text: string): BatchReport[] | undefined {
  if (!text.startsWith(REPORTS_PREFIX)) return undefined;
  const reports: BatchReport[] = [];
  for (const line of text.split("\n")) {
    const report = REPORT_LINE.exec(line);
    if (report) {
      const [, key, title, client, ticketId, state, summary] = report;
      reports.push({ key, title, client, ticketId, state, summary });
      continue;
    }
    const worktree = WORKTREE_LINE.exec(line);
    if (worktree && reports.length) {
      reports[reports.length - 1].checkout = worktree[1];
      continue;
    }
    const question = QUESTION_LINE.exec(line);
    if (question && reports.length) reports[reports.length - 1].question = question[1];
  }
  return reports;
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
export function batchSummary(
  reports: readonly BatchReport[],
  label: (state: string) => string = state => state,
): string {
  return reports.map(report => `${report.key} ${label(report.state)}`).join(" · ");
}

/**
 * The requirement a `tendly_ticket` call planned, read from its result. The
 * name carries the client's MCP prefix (`mcp__tendly__tendly_ticket`, …).
 */
export function plannedRequirement(tool: { name: string; text?: string; status?: string }): string | undefined {
  if (!/tendly_ticket$/.test(tool.name) || tool.status === "failed" || !tool.text) return undefined;
  return /"requirement_id"\s*:\s*"([0-9a-f-]{36})"/.exec(tool.text)?.[1];
}

/** What the super agent's pane offers the brain's conversation inside it. */
export interface OrchestratorChat {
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
  /** The endpoints a ticket's executor may be given. */
  profiles: Ref<readonly EndpointProfile[]>;
  showTicket: (ticketId: string) => void;
  editRisk?: (ticket: Ticket) => void;
  /** Show another super agent in this pane: the one a handoff made. */
  openBrain?: (session: Session) => void;
  /** What the composer's next message references (tickets and requirements), set from a row's menu too. */
  mentions?: Ref<ObjectRef[]>;
  /** Counts the references a full list refused, so the composer can say why nothing was added. */
  mentionsRefused?: Ref<number>;
  /** Show a requirement in the drawer. */
  showRequirement?: (requirementId: string) => void;
}
export const ORCHESTRATOR_CHAT: InjectionKey<OrchestratorChat> = Symbol("orchestrator-chat");

/** Whether a conversation item stays when only the conversation is shown. */
export function isConversation(item: { type: string; role?: string; text?: string }): boolean {
  if (item.type === "message") return !(item.role === "user" && parseReportBatch(item.text ?? ""));
  return item.type !== "tool_run" && item.type !== "tool";
}
