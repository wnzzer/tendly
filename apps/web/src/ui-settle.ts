// A throwaway entry for screenshots of settling tickets by hand: a release
// ticket stuck on a reviewer that never concludes, and delivered tickets
// whose reviews keep retrying. Fixtures only, on top of the drawer preview's.
import { brain, profiles, requirements, sessions, ticket, view, workspaces } from "./ui-drawer-fixtures";
import { createApp, defineComponent, h } from "vue";
import { createMemoryHistory, createRouter } from "vue-router";
import "@fontsource-variable/instrument-sans";
import "@fontsource-variable/jetbrains-mono";
import "./features/theme";
import "./features/appearance";
import OrchestratorPane from "./features/OrchestratorPane.vue";
import type { Acceptance, Ticket } from "./features/orchestrator";
import "./styles.css";

const ago = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();
const review = (extra: Partial<Acceptance> = {}): Acceptance => ({
  label: "Cross-review",
  kind: "review",
  met: false,
  status: "pending",
  ...extra,
});
const person = (label: string, met = false): Acceptance => ({ label, kind: "person", met });
const retrying = (minutes: number): Acceptance =>
  review({
    met: true,
    manual: true,
    judged_by: "person",
    status: "pending",
    checked_at: ago(minutes),
    output: "Waiting for a reviewer: the reviewer client stopped on 哈基米 Pro; retrying in 30s",
    review_retry: { post_delivery: true, requested: true },
  });
const release: Ticket[] = [
  ticket("REL152", "发布 0.1.152：打 tag v0.1.152，等 Release 工作流完成", "review", {
    deliverable: "release",
    risk: { tier: "R3", source: "rule", reason: "Release deliverable" },
    force_policy: "emergency_only",
    session_id: "s-2",
    acceptance: [person("Release 页面有 0.1.152 的安装包"), review({ status: "running", checked_at: ago(95) })],
    last_report: { id: 41, state: "ready", summary: "v0.1.152 已发布，Release 工作流全部通过。", created_at: ago(100) },
    settle: { action: "settle", confirm: true },
  }),
  ticket("LOG", "日志页按端点筛选", "review", {
    risk: { tier: "R1", source: "default" },
    session_id: "s-3",
    acceptance: [review({ status: "failed", output: "Waiting for a reviewer: no eligible endpoint" })],
    last_report: { id: 42, state: "ready", summary: "已加端点筛选。", created_at: ago(40) },
    settle: { action: "settle", confirm: false },
  }),
];
const shipped: Ticket[] = [
  ticket("ENV", "端点环境变量：界面可读可改", "delivered", {
    acceptance: [person("截图确认", true), retrying(2)],
    settle: { action: "end_review", confirm: false },
  }),
  ticket("ENV-MCP", "端点环境变量：tendly_endpoint 可读可改", "delivered", {
    acceptance: [person("截图确认", true), retrying(5)],
    settle: { action: "end_review", confirm: false },
  }),
  ticket("ENV-DOC", "端点环境变量：文档", "delivered", {
    acceptance: [person("文档确认", true), retrying(9)],
    settle: { action: "end_review", confirm: false },
  }),
];
requirements.splice(
  0,
  requirements.length,
  view("r-release", "发布 0.1.152", "active", release, ["REL152"]),
  view("r-env", "端点环境变量：通过 MCP（tendly_endpoint）可读可改", "done", shipped, []),
);

// Ending reviews answers like the server: each picked ticket ended.
const previewFetch = window.fetch;
window.fetch = async (input, init) => {
  const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
  if (url.includes("/orchestrator/tickets/end-review")) {
    const ids: string[] = JSON.parse(String(init?.body ?? "{}")).ticket_ids ?? [];
    for (const item of shipped) {
      if (!ids.includes(item.id)) continue;
      item.settle = null;
      item.acceptance = item.acceptance.map(condition =>
        condition.kind === "review"
          ? {
              ...condition,
              output: null,
              review_retry: { post_delivery: false, ended: { by: "person", at: ago(0) } },
            }
          : condition,
      );
    }
    const ended = shipped.filter(item => ids.includes(item.id)).map(item => ({ ticket_id: item.id, key: item.key }));
    return new Response(JSON.stringify({ ended, skipped: [] }), {
      headers: { "Content-Type": "application/json" },
    });
  }
  return previewFetch(input, init);
};

const query = new URLSearchParams(location.search);
const Harness = defineComponent(
  () => () =>
    h("div", { class: "shot-pane" }, [
      h(OrchestratorPane, {
        paneId: "shot",
        brainSessionId: brain.id,
        ticketId: query.get("ticket") ?? undefined,
        workspaces,
        sessions,
        profiles,
      }),
    ]),
);
const router = createRouter({
  history: createMemoryHistory(),
  routes: [{ path: "/:rest(.*)*", component: { render: () => null } }],
});
if (import.meta.env.DEV) createApp(Harness).use(router).mount("#root");
