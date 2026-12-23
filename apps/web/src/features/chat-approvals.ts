import { json, request, sessionPath } from "./api";

/**
 * How a client's request for permission is shown: which of its choices the
 * pane offers, what they are called, and its text split into the reason the
 * client gave and the detail behind it.
 */

/** The answers the pane can give a request. A client may offer others; those are left out. */
export type ApprovalDecision = "accept" | "accept_session" | "decline" | "cancel";

const DECISIONS: readonly string[] = ["accept", "accept_session", "decline", "cancel"];

/** The choices a request offered that the pane knows how to give, in the client's order. */
export function approvalChoices(item: { choices: readonly string[] }): ApprovalDecision[] {
  return item.choices.filter(choice => DECISIONS.includes(choice)) as ApprovalDecision[];
}

export const DECISION_LABEL: Record<ApprovalDecision, string> = {
  accept: "Allow once",
  accept_session: "Allow for this session",
  decline: "Decline",
  cancel: "Cancel turn",
};
export const ACCESS_LABEL: Record<string, string> = {
  read: "Read",
  write: "Write",
  execute: "Run a command",
  network: "Network access",
};

const COMMAND = "Allow this command to run?",
  EDIT = "Allow changes to this file?",
  READ = "Allow reading this file?",
  SEARCH = "Allow searching these files?";
/** What allowing each of Claude Code's own tools does. */
const TOOL_TITLE: Record<string, string> = {
  Bash: COMMAND,
  Write: EDIT,
  Edit: EDIT,
  MultiEdit: EDIT,
  NotebookEdit: EDIT,
  Read: READ,
  NotebookRead: READ,
  Glob: SEARCH,
  Grep: SEARCH,
  LS: SEARCH,
  WebFetch: "Allow opening this web page?",
  WebSearch: "Allow this web search?",
};
/** The fixed titles Tendly's bridges give the requests of the other clients. */
const NATIVE_TITLE: Record<string, string> = {
  "Approve native command": COMMAND,
  "Approve native file changes": "Allow these file changes?",
  "Approve native permission request": "Allow these extra permissions?",
  "Approve MCP tool call": "Allow this MCP tool call?",
};
/**
 * A request's title as what allowing it does: an English sentence to
 * translate. Only the titles Tendly itself writes are reworded; a title in the
 * client's own words, or of a tool not known here, stays as it is.
 */
export function approvalTitle(title: string): string {
  if (Object.hasOwn(NATIVE_TITLE, title)) return NATIVE_TITLE[title]!;
  const tool = /^Allow (\w+)\?$/.exec(title)?.[1];
  return tool && Object.hasOwn(TOOL_TITLE, tool) ? TOOL_TITLE[tool]! : title;
}
export const APPROVAL_TITLES: readonly string[] = [
  ...new Set([...Object.values(TOOL_TITLE), ...Object.values(NATIVE_TITLE)]),
  "Claude Code needs your input",
  "Native client needs your input",
];

/** Where the server cuts a scope's command (`approval_scope` in native_chat/launch.rs), its "…" included. */
const SCOPE_COMMAND_LIMIT = 600;

/**
 * The command a request would run. The server cuts the scope's copy, so the end
 * of a long one is read from the client's own request; `clipped` when that does
 * not hold it either, and what is returned is only its beginning.
 */
export function approvalCommand(request: { text: string; scope?: { command?: string } }): {
  text: string;
  clipped: boolean;
} {
  const text = request.scope?.command ?? "";
  if (text.length < SCOPE_COMMAND_LIMIT || !text.endsWith("…")) return { text, clipped: false };
  // The cut can fall inside a surrogate pair, which leaves one broken character before the "…".
  const start = text.slice(0, SCOPE_COMMAND_LIMIT - 2);
  try {
    const body = JSON.parse(request.text);
    const whole = [body?.input?.CommandLine, body?.input?.command, body?.command]
      .map(value => (Array.isArray(value) ? value.join(" ") : value))
      .find(value => typeof value === "string" && value.startsWith(start));
    if (whole) return { text: whole, clipped: false };
  } catch {
    // Text that is not JSON, or was itself cut, has no command to read.
  }
  return { text, clipped: true };
}

/** What exactly a request is about: its command, file, address or search; nothing when it does not say. */
export function approvalTarget(request: { text: string; scope?: { command?: string } }): string {
  if (request.scope?.command) return approvalCommand(request).text;
  try {
    const body = JSON.parse(request.text);
    const params = body?.input ?? body;
    return (
      [
        params?.command,
        params?.file_path,
        params?.path,
        params?.target,
        params?.notebook_path,
        params?.url,
        params?.query,
        params?.pattern,
        // An MCP server's request says what it is about in one sentence.
        typeof body?.server === "string" ? body.message : undefined,
      ].find(value => typeof value === "string" && value.trim()) ?? ""
    );
  } catch {
    return "";
  }
}

/** The one line the conversation keeps of a request: once decided, what it was about rather than the question. */
export function approvalRecord(item: {
  title: string;
  text: string;
  resolved: boolean;
  scope?: { access?: string; command?: string };
}): { label: string; target: string } {
  const target = approvalTarget(item).replace(/\s+/g, " ").trim();
  const done = item.resolved && target ? ACCESS_LABEL[item.scope?.access ?? ""] : undefined;
  return { label: done ?? approvalTitle(item.title), target };
}

/**
 * A native request's text is usually the client's own JSON. Its reason reads
 * as a sentence; the rest is detail, folded away rather than shown raw. Text
 * that is not a JSON object has neither, and is shown as it is.
 */
export function approvalBody(text: string): { reason?: string; detail?: string } | undefined {
  try {
    const parsed: unknown = JSON.parse(text);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return undefined;
    const { reason, ...rest } = parsed as Record<string, unknown>;
    const detail = Object.fromEntries(
      Object.entries(rest).filter(([, value]) => value !== undefined && value !== null),
    );
    return {
      reason: typeof reason === "string" && reason.trim() ? reason : undefined,
      detail: Object.keys(detail).length ? JSON.stringify(detail, null, 2) : undefined,
    };
  } catch {
    return undefined;
  }
}

export interface PermissionRequest {
  session_id: string;
  id: string;
  title: string;
  text: string;
  choices: string[];
  scope?: { access?: string; command?: string; outside?: string[] };
}

export const permissionKey = (request: PermissionRequest) => `${request.session_id}:${request.id}`;

export function permissionTarget(request: PermissionRequest): string {
  const scope = approvalCommand(request).text || request.scope?.outside?.join(", ");
  if (scope) return scope;
  try {
    const body = JSON.parse(request.text);
    const params = body?.input ?? body;
    return (
      [
        params?.command,
        params?.file_path,
        params?.path,
        params?.target,
        params?.notebook_path,
        params?.url,
        params?.cwd,
      ].find(value => typeof value === "string" && value.trim()) ?? ""
    );
  } catch {
    return request.text;
  }
}

export function permissionLabel(decision: ApprovalDecision): string {
  return decision === "accept" ? "Allow" : DECISION_LABEL[decision];
}

export function decidePermission(request: PermissionRequest, decision: ApprovalDecision) {
  return submitApproval(request.session_id, request.id, decision);
}

export function submitApproval(
  sessionId: string,
  requestId: string,
  decision: ApprovalDecision,
  answers?: Record<string, string[]>,
) {
  return request(
    `${sessionPath(sessionId)}/conversation/approval`,
    json("POST", { request_id: requestId, decision, answers }),
  );
}
