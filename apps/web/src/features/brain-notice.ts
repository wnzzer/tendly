/**
 * What the person is told about a super agent whose client keeps its own
 * tools (server adapters `gates_brain_tools`, today Antigravity): Tendly can
 * only decline them when the client asks, so the notice says exactly where
 * that falls short, with what Tendly read (read only) from the person's own
 * client configuration, and what to expect of how it coordinates. Each line
 * is English source copy for `t()` with its values.
 */
import { ref, type Ref } from "vue";
import { request } from "./api";
import type { Interpolation } from "../i18n";
import type { ProviderKind } from "@tendly/protocol";

/** What the server read from the configuration the brain launches with. */
export interface BrainExposure {
  /** `detected`: read; `unavailable`: could not be read, so only the general warning applies. */
  status: "detected" | "unavailable";
  /** `own`: the person's own client home; `tendly`: a home Tendly keeps, with none of theirs. */
  source?: "own" | "tendly";
  allow_rules?: number;
  /** How many allow rules of each kind (`command`, `mcp`, `write_file`…); never a rule's own text. */
  allow_kinds?: Record<string, number>;
  mcp_servers?: string[];
  disabled_mcp_servers?: string[];
}
export interface BrainExposureReply {
  /** Whether the client's own tools are declined when asked rather than taken away. */
  gated: boolean;
  exposure: BrainExposure | null;
}

export const brainExposure = (query: { provider?: ProviderKind; endpointId?: string; sessionId?: string }) => {
  const params = new URLSearchParams();
  if (query.sessionId) params.set("session_id", query.sessionId);
  else {
    if (query.provider) params.set("provider", query.provider);
    if (query.endpointId) params.set("endpoint_profile_id", query.endpointId);
  }
  return request<BrainExposureReply>(`/orchestrator/brain-exposure?${params}`);
};

export interface NoticeLine {
  text: string;
  values?: Interpolation;
}

/**
 * The permission risk: what can never be closed, then the gap this
 * configuration leaves. `undefined` while it is being read; `null` where the
 * server read nothing.
 */
export function riskLines(exposure: BrainExposure | null | undefined): NoticeLine[] {
  const lines: NoticeLine[] = [
    {
      text: "Its own tools cannot be removed, only declined: when it asks to run a command, change a file, use git, read outside its folder, go on the web or the browser, schedule a task, start a subagent or make an image, Tendly says no. Only Tendly's own tools (mcp_tendly_*) are allowed. This limit is permanent.",
    },
    {
      text: "Some tools never ask, so Tendly cannot decline them: reading files in its own folder, list_resources, read_resource and manage_task.",
    },
  ];
  const own = exposure?.status === "detected" && exposure.source === "own";
  if (exposure?.status === "detected" && exposure.source === "tendly") {
    lines.push({
      text: "This endpoint runs in a configuration Tendly keeps: none of your own Antigravity allow rules or MCP servers come with it.",
    });
    return lines;
  }
  if (!own) {
    lines.push(
      {
        text: "Commands your own Antigravity settings allow (permissions.allow) run without asking, and Tendly never sees them.",
      },
      { text: "Your global Antigravity MCP servers come with it; Tendly declines their calls." },
    );
    // Still being read: no claim yet that it could not be.
    if (exposure !== undefined)
      lines.push({ text: "Tendly could not read your Antigravity settings, so this cannot say how many there are." });
    return lines;
  }
  const rules = exposure.allow_rules ?? 0;
  if (rules > 0) {
    const kinds = Object.entries(exposure.allow_kinds ?? {})
      .sort(([a, x], [b, y]) => y - x || a.localeCompare(b))
      .map(([kind, count]) => `${kind} × ${count}`)
      .join(", ");
    lines.push({
      text: "Your Antigravity settings allow {count} rules ({kinds}): what they cover runs without asking, and Tendly never sees it.",
      values: { count: rules, kinds },
    });
  } else {
    lines.push({ text: "Your Antigravity settings allow nothing without asking: every other tool asks first." });
  }
  const servers = exposure.mcp_servers ?? [];
  if (servers.length) {
    lines.push({
      text: "Your global MCP servers come with it: {names}. Tendly declines their calls.",
      values: { names: servers.join(", ") },
    });
  } else {
    lines.push({ text: "You have no global MCP servers switched on." });
  }
  return lines;
}

/** What to expect of how it coordinates: unproven, and what the trial run showed. */
export function expectationLines(): NoticeLine[] {
  return [
    {
      text: "How well Antigravity coordinates (splitting a requirement into tickets, handing them out, reading reports, keeping to the rules) has not been proven over time and may be less steady than Claude Code or Codex. Try it on a small requirement first; you can go back to a super agent on Claude Code or Codex at any time.",
    },
    {
      text: "In Tendly's trial run it tried a command it was not asked to run (ls). A declined tool ends its turn at once, with no reply.",
    },
    { text: "Each call to a Tendly tool waits 1.5–5 seconds for Antigravity's own safety check." },
    {
      text: "Its role held after context compaction, but it is set once per conversation: notes added later reach it through tendly_note.",
    },
  ];
}

/**
 * Whether the notice is open. "Got it" folds it to its marker; a running
 * brain's choice is kept (`persist`), a choice in the new super agent form is
 * not, so the notice shows each time that client is picked.
 */
const states = new Map<string, Ref<boolean>>();
const STORAGE = "tendly.brain-notice.dismissed.";
function stored(key: string): boolean {
  try {
    return globalThis.localStorage?.getItem(STORAGE + key) === "1";
  } catch {
    return false;
  }
}
export function noticeOpen(key: string, persist: boolean): Ref<boolean> {
  let state = states.get(key);
  if (!state) {
    state = ref(!(persist && stored(key)));
    states.set(key, state);
  }
  return state;
}
export function setNoticeOpen(key: string, persist: boolean, open: boolean) {
  noticeOpen(key, persist).value = open;
  if (!persist) return;
  try {
    if (open) globalThis.localStorage?.removeItem(STORAGE + key);
    else globalThis.localStorage?.setItem(STORAGE + key, "1");
  } catch {
    // Storage refused: the choice lasts until the page reloads.
  }
}
