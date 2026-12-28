<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, provide, ref, watch } from "vue";
import type { EndpointProfile, PaneNode, Session } from "@tendly/protocol";
import ActionButton from "./ActionButton.vue";
import Icon from "./Icon.vue";
import { machineTurned } from "./machine-reach";
import MachineProblem from "./MachineProblem.vue";
import Skeleton from "./Skeleton.vue";
import SessionPane from "./SessionPane.vue";
import { errorMessage, rememberRemote, request, sessionPath } from "./api";
import { paneString } from "./pane-context";
import { openPeerWindow, opensWindow, readPeers } from "./peers";
import { IS_REMOTE_PANE, REMOTE_RETURNS } from "./remote-session";
import { useI18n } from "../i18n";

/**
 * A session of a paired machine, in a tab here. Only the tab in front is
 * mounted, so nothing is asked of that machine until this tab is looked at,
 * and its connection ends when another tab is. Everything below is the same
 * SessionPane as here: `api.ts` sends what it asks to the right machine.
 */
const props = defineProps<{ pane: PaneNode }>();
const emit = defineEmits<{
  openSession: [machine: { id: string; name: string }, session: Session];
  openFile: [
    machine: { id: string; name: string },
    workspaceId: string,
    reference: { path: string; line?: number; checkout?: string | null; cwd?: string; session?: string },
  ];
}>();
const { t } = useI18n();
provide(IS_REMOTE_PANE, true);
const returns = ref(0);
provide(REMOTE_RETURNS, returns);

const REFRESH = 15_000,
  /** While it does not answer: soon enough that it is noticed when it does. */
  RETRY = 5_000;
const machine = computed(() => ({
  id: paneString(props.pane, "machine_id")!,
  name: paneString(props.pane, "machine_name") ?? "",
}));
const sessionId = computed(() => paneString(props.pane, "remote_session_id")!);
const session = ref<Session>(),
  profiles = ref<EndpointProfile[]>([]),
  problem = ref(""),
  checking = ref(false);
// The sidebar's mark of the machine is not to say another thing than this tab.
watch(() => !!problem.value, machineTurned);
/** A terminal has no conversation to read again: it is opened anew. */
const paneKey = computed(() =>
  session.value?.provider === "terminal" || session.value?.interaction_mode === "pty"
    ? `session:${session.value.id}:${returns.value}`
    : `session:${session.value?.id}`,
);

let timer: ReturnType<typeof setTimeout> | undefined,
  disposed = false;
async function load() {
  clearTimeout(timer);
  checking.value = true;
  rememberRemote(machine.value.id, [sessionId.value]);
  try {
    const found = await request<Session>(sessionPath(sessionId.value));
    if (disposed) return;
    // Its endpoint too: the pane asks for its models before the list of them is here.
    rememberRemote(machine.value.id, [found.workspace_id, found.endpoint_profile_id ?? []].flat());
    const back = !!session.value && !!problem.value;
    session.value = found;
    problem.value = "";
    if (back) returns.value++;
    if (!profiles.value.length) void loadProfiles();
  } catch (cause) {
    if (disposed) return;
    problem.value = errorMessage(cause);
    if (!session.value) void askWindow();
  } finally {
    checking.value = false;
  }
  if (!disposed)
    timer = setTimeout(
      () => {
        if (document.visibilityState === "visible") void load();
        else timer = setTimeout(load, REFRESH);
      },
      problem.value ? RETRY : REFRESH,
    );
}
async function loadProfiles() {
  try {
    const list = await request<EndpointProfile[]>(
      `/machines/${encodeURIComponent(machine.value.id)}/endpoint-profiles`,
    );
    rememberRemote(
      machine.value.id,
      list.map(profile => profile.id),
    );
    if (!disposed) profiles.value = list;
  } catch {
    /* The pane works without its list of endpoints. */
  }
}
onMounted(() => {
  void load();
  void loadProfiles();
});
onBeforeUnmount(() => {
  disposed = true;
  clearTimeout(timer);
});

/** Whether a browser gets to its window at all; offered only once that is known. */
const windowOpens = ref(false);
async function askWindow() {
  const listed = await readPeers().catch(() => undefined);
  const peer = listed?.peers.find(({ id }) => id === machine.value.id);
  windowOpens.value = !!peer && peer.granted === "control" && opensWindow(peer);
}
/** The other way there, for a machine too old to be used from here. */
function openWindow() {
  openPeerWindow(machine.value.id, sessionId.value).catch(cause => {
    problem.value = errorMessage(cause);
  });
}
</script>

<template>
  <section class="workspace-pane remote-pane" :data-machine="machine.name">
    <div class="remote-pane-bar">
      <Icon name="monitor" :size="12" /><span>{{ machine.name }}</span>
    </div>
    <!-- What is on screen stays: it is what was said until the machine went away. -->
    <div v-if="session && problem" class="inline-notice remote-pane-down" role="status">
      <div>
        <strong>{{ t("{machine} is out of reach", { machine: machine.name }) }}</strong>
        {{ t("What you see may be out of date. It connects again by itself once the machine is back.") }}
        <MachineProblem :problem="problem" />
      </div>
      <ActionButton class="small-button" :busy="checking" @click="load">{{ t("Check again") }}</ActionButton>
    </div>
    <SessionPane
      v-if="session"
      :key="paneKey"
      :pane-id="pane.id"
      :session="session"
      :sessions="[session]"
      :profiles="profiles"
      @changed="load"
      @select="emit('openSession', machine, $event)"
      @open-file="emit('openFile', machine, session.workspace_id, { checkout: session.checkout_path, ...$event })"
    />
    <div v-else-if="problem" class="pane-empty">
      <Icon name="info" :size="26" />
      <h3>{{ t("This session cannot be reached") }}</h3>
      <MachineProblem :problem="problem" />
      <div class="remote-pane-actions">
        <button type="button" class="small-button" @click="load">{{ t("Check again") }}</button><button
          v-if="windowOpens"
          type="button"
          class="small-button"
          @click="openWindow"
        >
          {{ t("Open its window") }}
        </button>
      </div>
    </div>
    <Skeleton v-else class="remote-pane-loading" />
  </section>
</template>

<style scoped>
.remote-pane {
  display: flex;
  flex: 1;
  min-height: 0;
  min-width: 0;
  flex-direction: column;
  height: 100%;
  overflow: hidden;
}
.remote-pane-loading {
  padding: var(--space-5, 20px);
}
.remote-pane-bar {
  display: flex;
  align-items: center;
  gap: 5px;
  flex: none;
  min-height: 25px;
  padding: 4px 10px;
  border-bottom: 1px solid var(--accent-soft);
  background: var(--sunken);
  color: var(--ink-soft);
  font-size: var(--text-xs);
}
.remote-pane-bar > span {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.remote-pane-down {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 12px;
}
.remote-pane-down > div {
  flex: 1 1 220px;
  min-width: 0;
}
.remote-pane-actions {
  display: flex;
  gap: 8px;
}
</style>
