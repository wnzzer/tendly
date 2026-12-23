type Translate = (key: string) => string;

/** What each of Tendly's own tools does, in words: an English label to translate. */
const OWN: Record<string, string> = {
  tendly_ticket: "Update tickets",
  tendly_report: "Report progress",
  tendly_status: "Check status",
  tendly_session: "Manage sessions",
  tendly_list: "List sessions and tickets",
  tendly_spawn: "Start a session",
  tendly_note: "Project notes",
  tendly_show: "Show files",
  tendly_verdict: "Give a review verdict",
  tendly_review_diff: "Read the diff under review",
  tendly_endpoint: "Manage endpoints",
  tendly_usage: "Check usage",
  tendly_preferences: "Preferences for agents",
  tendly_canvas: "Update the canvas",
  tendly_machines: "List machines",
  tendly_balance: "Check balances",
  tendly_workspace: "Manage workspaces",
};
/** Names Tendly itself gives a client's unnamed calls; every other name is the client's own. */
const GIVEN = new Set(["Command", "File changes", "Native tool"]);

/** `tendly_x`, however the client spells a tool of the server named tendly. */
const ownTool = (name: string) => /^(?:mcp__tendly__|mcp_tendly_|tendly \/ )?(tendly_[a-z_]+)$/.exec(name)?.[1];
/** Another MCP server's tool: Claude Code writes `mcp__server__tool`, Codex `server / tool`. */
function mcpTool(name: string) {
  const match = /^mcp__(.+?)__(.+)$/.exec(name) ?? /^([\w.-]+) \/ ([\w.-]+)$/.exec(name);
  return match ? { server: match[1]!, tool: match[2]! } : undefined;
}

/**
 * A tool call's name as the conversation shows it: Tendly's own tools say what
 * they do, another MCP server's tool comes before its server, and a client's
 * own tools keep the name the client gives them. `brief` leaves the server
 * out, for a list of names that is itself separated by dots. For display only: whatever
 * matches on a tool matches on its raw name.
 */
export function toolName(name: string, t: Translate, brief = false): string {
  const own = ownTool(name);
  if (own) return Object.hasOwn(OWN, own) ? t(OWN[own]!) : own;
  const mcp = mcpTool(name);
  if (mcp) return brief ? mcp.tool : `${mcp.tool} · ${mcp.server}`;
  return GIVEN.has(name) ? t(name) : name;
}
/** Shown as words rather than as a name in code. */
export const toolInWords = (name: string) => {
  const own = ownTool(name);
  return (!!own && Object.hasOwn(OWN, own)) || GIVEN.has(name);
};
export const TOOL_LABELS: readonly string[] = [...Object.values(OWN), ...GIVEN];
