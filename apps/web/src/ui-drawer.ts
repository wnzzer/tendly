// A throwaway entry for screenshots of the super agent's ticket drawer and the
// ticket details. Fixtures only: the first import replaces fetch and WebSocket,
// so no request ever leaves the page.
import { brain, profiles, requirements, sessions, workspaces } from "./ui-drawer-fixtures";
import { computed, createApp, defineComponent, h, provide, ref } from "vue";
import { createMemoryHistory, createRouter } from "vue-router";
import "@fontsource-variable/instrument-sans";
import "@fontsource-variable/jetbrains-mono";
import "./features/theme";
import "./features/appearance";
import OrchestratorPane from "./features/OrchestratorPane.vue";
import OrchestratorPlan from "./features/OrchestratorPlan.vue";
import PreferencesPanel from "./features/PreferencesPanel.vue";
import { ticketRowActions } from "./features/orchestrator";
import { ORCHESTRATOR_CHAT } from "./features/orchestrator-chat";
import { backendCapabilities } from "./features/backend-capabilities";
import "./styles.css";

const query = new URLSearchParams(location.search);
// The composer scene talks to the brain's conversation as a structured chat.
if (query.get("scene") === "composer") Object.assign(backendCapabilities, { structuredChat: true });
const Harness = defineComponent(
  () => () =>
    h("div", { class: "shot-pane" }, [
      h(OrchestratorPane, {
        paneId: "shot",
        brainSessionId: brain.id,
        requirementId: query.get("requirement") ?? undefined,
        ticketId: query.get("ticket") ?? undefined,
        workspaces,
        sessions,
        profiles,
      }),
    ]),
);
// `?scene=plan`: the plan as the brain's conversation shows it, at a chat column's width.
const PlanScene = defineComponent(() => {
  provide(ORCHESTRATOR_CHAT, {
    views: ref(requirements),
    workspaceLabel: () => "",
    matchesWorkspace: () => true,
    conversationOnly: ref(false),
    busy: ref(""),
    profiles: computed(() => profiles),
    showTicket: () => {},
    approve: () => {},
    openTicket: () => {},
    openTicketFile: () => {},
    rowActions: ticket => ticketRowActions(ticket, { session: true }),
    perform: () => {},
  });
  return () => h("div", { class: "shot-chat" }, [h(OrchestratorPlan, { requirementId: "r-usage" })]);
});
const SettingsScene = defineComponent(
  () => () => h("div", { class: "shot-pane" }, [h(PreferencesPanel, { profiles })]),
);
const router = createRouter({
  history: createMemoryHistory(),
  routes: [{ path: "/:rest(.*)*", component: { render: () => null } }],
});
if (import.meta.env.DEV) {
  const scene = query.get("scene");
  createApp(scene === "plan" ? PlanScene : scene === "settings" ? SettingsScene : Harness)
    .use(router)
    .mount("#root");
}
