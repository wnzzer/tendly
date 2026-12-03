// A throwaway entry for screenshots of the super agent's ticket drawer and the
// ticket details. Fixtures only: the first import replaces fetch and WebSocket,
// so no request ever leaves the page.
import { brain, profiles, sessions, workspaces } from "./ui-drawer-fixtures";
import { createApp, defineComponent, h } from "vue";
import { createMemoryHistory, createRouter } from "vue-router";
import "@fontsource-variable/instrument-sans";
import "@fontsource-variable/jetbrains-mono";
import "./features/theme";
import "./features/appearance";
import OrchestratorPane from "./features/OrchestratorPane.vue";
import "./styles.css";

const query = new URLSearchParams(location.search);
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
const router = createRouter({
  history: createMemoryHistory(),
  routes: [{ path: "/:rest(.*)*", component: { render: () => null } }],
});
if (import.meta.env.DEV) createApp(Harness).use(router).mount("#root");
