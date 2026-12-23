type Translate = (key: string) => string;

/** What each of Tendly's own tools is for: an English phrase to translate. One
 * tool both reads and changes, so the phrase names its subject, not one action. */
const OWN: Record<string, string> = {
  tendly_ticket: "Plan, view or change tickets",
  tendly_report: "Report to Tendly",
  tendly_status: "This session's details",
  tendly_session: "Follow or manage sessions",
  tendly_list: "List workspaces, sessions, endpoints or clients",
  tendly_spawn: "Start a session",
  tendly_note: "Remembered notes",
  tendly_show: "Show in the Tendly window",
  tendly_verdict: "Give a review verdict",
  tendly_review_diff: "Read the diff under review",
  tendly_endpoint: "Endpoint profiles",
  tendly_usage: "Check usage",
  tendly_preferences: "Read or change settings",
  tendly_canvas: "The canvas",
  tendly_machines: "Paired machines",
  tendly_balance: "Check balances",
  tendly_workspace: "Workspaces",
};
/** Names Tendly itself gives a client's unnamed calls. */
const GIVEN = new Set(["Command", "File changes", "Native tool"]);

/** `tendly_x`, however the client spells a tool of the server named tendly. */
const ownTool = (name: string) => /^(?:mcp__tendly__|mcp_tendly_|tendly \/ )?(tendly_[a-z_]+)$/.exec(name)?.[1];

/**
 * A tool call's name as the conversation shows it: the tool's own name, never
 * translated. An MCP tool loses the client's `mcp__server__` spelling but keeps
 * its server in front, unless its name already starts with it. For display
 * only: whatever matches on a tool matches on its raw name.
 */
export function toolName(name: string): string {
  const own = ownTool(name);
  if (own) return own;
  const mcp = /^mcp__(.+?)__(.+)$/.exec(name);
  if (!mcp) return name;
  const [, server, tool] = mcp;
  return tool!.startsWith(`${server}_`) ? tool! : `${server} / ${tool}`;
}

/** The call in words, for a hover and a screen reader; empty when there is nothing to add to the name. */
export function toolHint(name: string, t: Translate): string {
  const own = ownTool(name);
  const phrase = own && Object.hasOwn(OWN, own) ? OWN[own] : GIVEN.has(name) ? name : undefined;
  const words = phrase ? t(phrase) : "";
  return words === name ? "" : words;
}

/** A hover: the words, then the name as the client wrote it. */
export const toolTip = (name: string, t: Translate) => [toolHint(name, t), name].filter(Boolean).join("\n");

export const TOOL_LABELS: readonly string[] = [...Object.values(OWN), ...GIVEN];
