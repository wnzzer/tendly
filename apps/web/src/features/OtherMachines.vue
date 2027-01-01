<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import Icon from "./Icon.vue";
import { machineProblem } from "./machine-problem";
import { machineTurns } from "./machine-reach";
import RowMenu from "./RowMenu.vue";
import { openAt } from "./row-menu";
import { showToast } from "./toasts";
import ProviderIcon from "./ProviderIcon.vue";
import { errorMessage, rememberRemote, request, workspacePath } from "./api";
import { backendCapabilities } from "./backend-capabilities";
import { REMOTE_STATE_LABELS, allPeerSessions, sidebarMachine, type MachineRow, type MachineSessions } from "./peers";
import type { EndpointProfile, ProviderKind, Workspace } from "@tendly/protocol";
import { useI18n } from "../i18n";

/**
 * The sessions of the paired machines, under this machine's own workspaces.
 *
 * They stay that machine's: listed here, and opened in a tab here when it lets
 * this machine control it. Only this list is kept up to date, each machine
 * asked every 30 seconds while the page is in view and at once when it comes
 * back; a session's own content is fetched when its tab is looked at.
 */
const props = defineProps<{ query: string }>();
const emit = defineEmits<{
  settings: [];
  /** Every machine as it answered just now, for the super agents there. */
  listed: [machines: MachineSessions[]];
  openSession: [machine: { id: string; name: string }, session: MachineRow];
  /** The form for a new session there, with what that machine has for it. */
  newSession: [machine: { id: string; name: string }, workspace: Workspace, profiles: EndpointProfile[]];
}>();
const { t } = useI18n();

const STORAGE_KEY = "tendly.sidebar.machines.collapsed";
const POLL = 30_000;
const machines = ref<MachineSessions[]>([]);
const loading = ref(false),
  error = ref("");
const collapsed = ref<Record<string, boolean>>(readCollapsed());

function readCollapsed(): Record<string, boolean> {
  try {
    return JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}") ?? {};
  } catch {
    return {};
  }
}
function toggle(id: string) {
  collapsed.value = { ...collapsed.value, [id]: !collapsed.value[id] };
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(collapsed.value));
  } catch {
    /* private mode keeps it for the page */
  }
}

let timer: ReturnType<typeof setTimeout> | undefined,
  disposed = false,
  /** Something changed while it was being read: that answer may be older. */
  again = false;
async function load() {
  clearTimeout(timer);
  if (!backendCapabilities.peers || disposed) return;
  if (loading.value) {
    again = true;
    return;
  }
  again = false;
  loading.value = true;
  try {
    machines.value = (await allPeerSessions()).machines;
    if (!disposed) emit("listed", machines.value);
    error.value = "";
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    loading.value = false;
  }
  if (again) return load();
  if (!disposed)
    timer = setTimeout(() => {
      if (document.visibilityState === "visible") void load();
      else timer = undefined;
    }, POLL);
}
function onVisible() {
  if (document.visibilityState === "visible" && !loading.value) void load();
}
onMounted(() => {
  void load();
  document.addEventListener("visibilitychange", onVisible);
});
// A tab that found its machine gone, or back, is not to wait here for the next round.
watch(machineTurns, () => void load());
// The page learns what the server can do after it mounts.
watch(
  () => backendCapabilities.peers,
  peers => {
    if (peers) void load();
  },
);
onBeforeUnmount(() => {
  disposed = true;
  clearTimeout(timer);
  document.removeEventListener("visibilitychange", onVisible);
});

defineExpose({ load });

const shown = computed(() =>
  machines.value
    .map(machine => ({ machine, view: sidebarMachine(machine, props.query) }))
    .filter(({ view }) => !view.hidden),
);

/** A tab here, like one of this machine's sessions. What it holds is fetched then, not before. */
function open(machine: MachineSessions, row: MachineRow) {
  if (machine.granted === "control") emit("openSession", { id: machine.id, name: machine.name }, row);
  else showToast(needsControl(machine), { tone: "info" });
}
const needsControl = (machine: MachineSessions) =>
  t(
    "To open sessions there or start new ones here, set this machine to Full control in {name}'s Settings → Machines.",
    {
      name: machine.name,
    },
  );

/** Which of its workspaces a new session is for, where it has several. */
const choosing = ref<{ x: number; y: number; machine: MachineSessions }>();
const preparing = ref<string>(),
  prepareProblem = ref<{ id: string; text: string }>();
function startSession(event: MouseEvent, machine: MachineSessions) {
  if (preparing.value) return;
  if (machine.workspaces.length === 1) return void prepare(machine, machine.workspaces[0]!.id);
  const at = openAt(event);
  if (at) choosing.value = { ...at, machine };
}
/** Read before the menu goes, which it does first. */
const workspaceItems = computed(() => {
  const machine = choosing.value?.machine;
  if (!machine) return [];
  return [
    { heading: t("Workspace") },
    ...machine.workspaces.map(({ id, name }) => ({ label: name, icon: "folder", run: () => prepare(machine, id) })),
  ];
});
async function prepare(machine: MachineSessions, workspaceId: string) {
  preparing.value = machine.id;
  prepareProblem.value = undefined;
  rememberRemote(machine.id, [workspaceId]);
  try {
    const [workspace, profiles] = await Promise.all([
      request<Workspace>(workspacePath(workspaceId)),
      request<EndpointProfile[]>(`/machines/${encodeURIComponent(machine.id)}/endpoint-profiles`),
    ]);
    rememberRemote(
      machine.id,
      profiles.map(profile => profile.id),
    );
    if (!disposed) emit("newSession", { id: machine.id, name: machine.name }, workspace, profiles);
  } catch (cause) {
    const said = machineProblem(errorMessage(cause), t);
    prepareProblem.value = { id: machine.id, text: said.original || said.text };
  } finally {
    preparing.value = undefined;
  }
}
</script>

<template>
  <section v-if="backendCapabilities.peers && machines.length" class="other-machines" :aria-label="t('Other machines')">
    <header class="other-machines-label">
      <span>{{ t("Other machines") }}</span><small>{{ machines.length }}</small>
      <button
        class="icon-button"
        :disabled="loading"
        :aria-label="t('Check again')"
        :title="t('Check again')"
        @click="load"
      >
        <Icon name="refresh" :size="13" />
      </button>
      <button class="icon-button" :aria-label="t('Machines')" :title="t('Machines')" @click="emit('settings')">
        <Icon name="settings" :size="13" />
      </button>
    </header>
    <p v-if="error" class="other-machines-problem">{{ error }}</p>
    <div v-for="{ machine, view } in shown" :key="machine.id" class="other-machine" :data-machine="machine.name">
      <div class="other-machine-top">
        <button class="other-machine-header" :aria-expanded="!collapsed[machine.id]" @click="toggle(machine.id)">
          <Icon name="chevron" :size="11" :class="['other-machine-chevron', { expanded: !collapsed[machine.id] }]" />
          <Icon name="monitor" :size="14" />
          <strong>{{ machine.name }}</strong>
          <i
            :class="['other-machine-dot', machine.online ? 'online' : machine.online === false ? 'offline' : '']"
            :title="machine.online ? t('Reachable') : machineProblem(machine.problem, t).text"
          />
          <span
            v-if="view.waiting"
            class="other-machine-count waiting"
            :title="t('{count} waiting for you', { count: view.waiting })"
            >{{ view.waiting }}</span
          >
          <span
            v-else-if="view.working"
            class="other-machine-count"
            :title="t('{count} sessions at work', { count: view.working })"
            >{{ view.working }}</span
          >
        </button>
        <button
          v-if="machine.online && machine.granted === 'control' && machine.workspaces.length"
          class="icon-button other-machine-new"
          :disabled="!!preparing"
          :aria-busy="preparing === machine.id || undefined"
          :aria-label="t('New session on {machine}', { machine: machine.name })"
          :title="t('New session on {machine}', { machine: machine.name })"
          @click="startSession($event, machine)"
        >
          <Icon name="plus" :size="13" />
        </button>
      </div>
      <p v-if="prepareProblem?.id === machine.id" class="other-machines-problem" role="alert">
        {{ prepareProblem.text }}
      </p>
      <ul v-show="!collapsed[machine.id]" class="other-machine-sessions">
        <li v-if="machine.online !== true" class="other-machine-note" :title="machineProblem(machine.problem, t).text">
          <button v-if="machine.online === null" class="text-button" @click="emit('settings')">
            {{ t("Cannot be used from here yet. See why in Settings → Machines") }}</button><template v-else>{{
            t("Unreachable. It connects again by itself once it is back.")
          }}</template>
        </li>
        <li v-else-if="!view.rows.length" class="other-machine-note">{{ t("No sessions there.") }}</li>
        <li v-for="row in view.rows" :key="row.id">
          <button
            :class="['other-machine-session', { viewonly: machine.granted !== 'control' }]"
            :data-state="row.state"
            :title="`${row.title}${row.workspace ? ` · ${row.workspace}` : ''} · ${t(REMOTE_STATE_LABELS[row.state])}\n${machine.granted === 'control' ? t('Open here') : t('It lets this machine see its sessions only')}`"
            :aria-disabled="machine.granted !== 'control'"
            @click="open(machine, row)"
          >
            <i :class="['other-machine-state', row.state]" role="img" :aria-label="t(REMOTE_STATE_LABELS[row.state])" />
            <ProviderIcon :provider="row.provider as ProviderKind" :size="13" />
            <span class="other-machine-title">{{ row.title }}</span>
            <Icon v-if="machine.granted === 'control'" name="arrow" :size="11" class="other-machine-open" />
          </button>
        </li>
        <li
          v-if="machine.online === true && machine.granted !== 'control'"
          class="other-machine-note other-machine-viewonly"
        >
          {{ needsControl(machine) }}
        </li>
        <li v-if="view.more" class="other-machine-note">
          <button class="text-button" @click="emit('settings')">
            {{ t("{count} more in Settings → Machines", { count: view.more }) }}
          </button>
        </li>
      </ul>
    </div>
    <RowMenu
      v-if="choosing"
      :x="choosing.x"
      :y="choosing.y"
      :label="t('New session on {machine}', { machine: choosing.machine.name })"
      :items="workspaceItems"
      @close="choosing = undefined"
    />
  </section>
</template>

<style scoped>
.other-machines {
  margin-top: 8px;
  padding-top: 8px;
  border-top: 1px solid var(--fill-hover);
  min-width: 0;
}
.other-machines-label {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 8px 8px 6px 10px;
  font-size: var(--text-xs);
  letter-spacing: 0.4px;
  color: var(--muted);
}
.other-machines-label > span {
  font-weight: 600;
}
.other-machines-label > small {
  color: var(--faint);
}
.other-machines-label > .icon-button {
  width: 24px;
  height: 24px;
}
.other-machines-label > .icon-button:first-of-type {
  margin-left: auto;
}
.other-machines-label > .icon-button > svg {
  color: var(--muted);
}
.other-machines-problem {
  margin: 0 10px 6px;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--danger-ink);
}
.other-machine {
  min-width: 0;
  margin-bottom: 4px;
}
.other-machine-top {
  display: flex;
  align-items: center;
  gap: 2px;
}
.other-machine-new {
  flex: none;
  width: 24px;
  height: 24px;
}
.other-machine-header {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: 1;
  min-width: 0;
  min-height: 32px;
  padding: 4px 6px 4px 2px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  text-align: left;
  color: var(--ink);
}
.other-machine-header:hover {
  background: var(--fill);
}
.other-machine-header > svg {
  flex-shrink: 0;
  color: var(--faint);
}
.other-machine-chevron {
  transition: transform var(--duration-fast);
}
.other-machine-chevron.expanded {
  transform: rotate(90deg);
}
.other-machine-header > strong {
  min-width: 0;
  font-size: var(--text-md);
  font-weight: 600;
  letter-spacing: -0.015em;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.other-machine-dot {
  flex-shrink: 0;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--line-strong);
}
.other-machine-dot.online {
  background: var(--teal);
}
.other-machine-dot.offline {
  background: var(--danger-ink);
}
.other-machine-count {
  margin-left: auto;
  flex-shrink: 0;
  font-size: var(--text-xs);
  padding: 1px 6px;
  border-radius: var(--radius-sm);
  background: var(--ok-soft);
  color: var(--accent-ink);
}
.other-machine-count.waiting {
  color: var(--warn-ink);
  font-weight: 600;
}
.other-machine-sessions {
  list-style: none;
  margin: 2px 0 4px 12px;
  padding: 0;
}
.other-machine-session {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  min-height: 30px;
  padding: 4px 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  text-align: left;
  font-size: var(--text-sm);
  color: var(--ink);
}
.other-machine-session:hover {
  background: var(--fill);
}
.other-machine-session.viewonly {
  cursor: default;
}
.other-machine-session.viewonly:hover {
  background: none;
}
.other-machine-session > svg {
  flex-shrink: 0;
}
.other-machine-title {
  min-width: 0;
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.other-machine-open {
  color: var(--faint);
  opacity: 0;
}
.other-machine-session:hover > .other-machine-open,
.other-machine-session:focus-visible > .other-machine-open {
  opacity: 1;
}
.other-machine-state {
  flex-shrink: 0;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--line-strong);
}
.other-machine-state.working {
  background: var(--accent);
}
/* As for the sessions here: nothing under way, no mark. */
.other-machine-state:is(.idle, .open) {
  background: none;
}
.other-machine-state.waiting {
  background: var(--warn);
}
.other-machine-state.failed {
  background: var(--danger);
}
.other-machine-note {
  padding: 5px 8px;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--faint);
}
.other-machine-note > .text-button {
  font-size: var(--text-xs);
  text-align: left;
}
@media (pointer: coarse) {
  .other-machine-header {
    min-height: 44px;
  }
  .other-machine-new {
    width: 40px;
    height: 40px;
  }
  .other-machine-session {
    min-height: 44px;
  }
  .other-machine-open {
    opacity: 1;
  }
}
@media (prefers-reduced-motion: reduce) {
  .other-machine-chevron {
    transition: none;
  }
}
</style>
