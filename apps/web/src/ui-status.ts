// A throwaway entry for screenshots of the shared status indicators: the sidebar's
// ordinary sessions, a worker, the brain and the ticket rows side by side.
// Fixtures only; nothing here talks to a server.
import { createApp, defineComponent, h } from "vue";
import type { Session } from "@tendly/protocol";
import "@fontsource-variable/instrument-sans";
import "@fontsource-variable/jetbrains-mono";
import "./features/theme";
import "./features/appearance";
import SidebarSessionRow from "./features/SidebarSessionRow.vue";
import TicketStateIcon from "./features/TicketStateIcon.vue";
import type { Ticket } from "./features/orchestrator";
import "./styles.css";

const session = (
  id: string,
  title: string,
  status: Session["status"],
  provider: Session["provider"],
  activity?: Session["activity"],
) =>
  ({
    id,
    workspace_id: "w",
    provider,
    title,
    status,
    activity,
    interaction_mode: provider === "terminal" ? "pty" : "structured",
    created_at: new Date().toISOString(),
    updated_at: new Date().toISOString(),
    endpoint_profile_id: null,
    provider_session_id: null,
    error: null,
  }) as Session;
const rows: Session[] = [
  session("a", "Fix the flaky login test", "running", "claude_code", "working"),
  session("g", "Done, client still open", "running", "claude_code", "idle"),
  session("h", "Terminal", "running", "terminal"),
  session("b", "Write the release notes", "waiting", "codex"),
  session("c", "Refactor the exporter", "starting", "claude_code"),
  session("d", "Upgrade dependencies", "failed", "pi"),
  session("e", "Old spike", "stopped", "codex"),
];
const ticket = (key: string, stage: string, activity: string, extra: Record<string, unknown> = {}) =>
  ({
    id: key,
    key,
    title: key,
    provider: "claude_code",
    stage,
    activity,
    session_id: "s",
    ...extra,
  }) as unknown as Ticket;
const tickets: [string, Ticket][] = [
  ["running", ticket("T-1", "running", "working")],
  ["starting", ticket("T-2", "running", "starting")],
  ["idle", ticket("T-3", "running", "idle")],
  ["queued", ticket("T-4", "queued", "idle")],
  ["delivered", ticket("T-6", "delivered", "idle")],
  ["cancelled", ticket("T-7", "cancelled", "idle")],
  ["draft", ticket("T-8", "draft", "idle")],
];
const Harness = defineComponent(
  () => () =>
    h("div", { style: "display:flex;gap:32px;padding:24px;align-items:flex-start;background:var(--surface)" }, [
      h(
        "ul",
        { style: "width:280px;list-style:none;margin:0;padding:8px;background:var(--sunken);border-radius:12px" },
        rows.map(s => h(SidebarSessionRow, { key: s.id, session: s, workspaceName: "agentdock" })),
      ),
      h(
        "div",
        { style: "display:grid;gap:10px;--badge-ground:var(--surface);font-size:13px" },
        tickets.map(([name, t]) =>
          h("div", { style: "display:flex;gap:10px;align-items:center" }, [
            h(TicketStateIcon, { ticket: t, size: 16 }),
            name,
          ]),
        ),
      ),
    ]),
);
createApp(Harness).mount("#root");
