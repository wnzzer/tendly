<script setup lang="ts">
import WorkspaceBranchMenu from "./WorkspaceBranchMenu.vue";
import { brainsPending, brainsRead, isBrain } from "./orchestrator";
import SuperAgentNav from "./SuperAgentNav.vue";
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import type { EndpointProfile, ProviderKind, Session, Workspace } from "@tendly/protocol";
import { providerLabel } from "./api";
import {
  emptyWorkspaceGroupPreferences,
  groupWorkspaces,
  loadWorkspaceGroupPreferences,
  saveWorkspaceGroupPreferences,
  workspaceGroupStorageKey,
} from "./workspace-groups";
import type { WorkspaceGroup } from "./workspace-groups";
import { recentDays } from "./recent-sessions";
import { isSessionArchived } from "./session-list";
import { STATE_LABEL, type SessionState } from "./session-badge";
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";
import Icon from "./Icon.vue";
import { lastQuickProvider } from "./quick-session";
import { AGENT_CLIENTS } from "./clients";
import { useFreshKeys } from "./fresh-keys";
import { vLeaving } from "./leaving-rows";
import LeavingRows from "./LeavingRows.vue";
import SidebarSessionRow from "./SidebarSessionRow.vue";
import RowMore from "./RowMore.vue";
import type { MaybeEntry } from "./row-menu";
import OtherMachines from "./OtherMachines.vue";
import type { MachineSessions } from "./peers";
import Skeleton from "./Skeleton.vue";
import { readSidebarHead, saveSidebarHead } from "./sidebar-head";

const props = withDefaults(
  defineProps<{
    workspaces: Workspace[];
    sessions: Session[];
    selectedWorkspaceId?: string;
    selectedSessionId?: string;
    historySupported?: boolean;
    archiveSupported?: boolean;
    ephemeralSupported?: boolean;
    archiveBusyIds?: string[];
    keepBusyIds?: string[];
    deleteBusyIds?: string[];
    sessionsLoading?: boolean;
    /** The workspaces and sessions have not arrived yet. */
    loading?: boolean;
    storageKey?: string;
    /** Branch of each workspace directory, where known. */
    workspaceBranches?: Record<string, string>;
    /** The page shown over the canvas, if any, for the navigation's current item. */
    currentPage?: string;
  }>(),
  {
    historySupported: false,
    archiveSupported: false,
    ephemeralSupported: false,
    archiveBusyIds: () => [],
    keepBusyIds: () => [],
    deleteBusyIds: () => [],
    sessionsLoading: false,
    loading: false,
  },
);
const emit = defineEmits<{
  /** The super agent's pane, on one brain and requirement when named. */
  openOrchestrator: [brainId?: string | null, requirementId?: string];
  branchSwitched: [id: string];
  selectWorkspace: [id: string];
  openSession: [session: Session];
  openRemoteSession: [machine: { id: string; name: string }, session: { id: string; title: string; provider: string }];
  newRemoteSession: [machine: { id: string; name: string }, workspace: Workspace, profiles: EndpointProfile[]];
  sessionEnvironment: [id: string];
  renameSession: [session: Session, title: string];
  openFiles: [id: string];
  openChanges: [id: string];
  /** What Tendly remembers for this workspace. */
  workspaceMemory: [id: string];
  newSession: [id: string, provider?: ProviderKind];
  quickSession: [id: string, provider: ProviderKind, ephemeral: boolean];
  loadHistory: [id: string];
  addWorkspace: [];
  allSessions: [];
  system: [];
  usage: [];
  /** A session the workspace groups do not list (archived, temporary): find it in the library page. */
  showInSessions: [id: string, archived: boolean];
  canvas: [];
  archiveSession: [session: Session, archived: boolean];
  archiveSessions: [sessions: Session[], archived: boolean];
  deleteSessions: [sessions: Session[]];
  keepSession: [session: Session];
  refreshSessions: [];
  revealSession: [id: string];
  /** Settings → Machines, from the other machines' list. */
  machines: [];
}>();
const { t } = useI18n();
const query = ref("");
const preferences = ref(emptyWorkspaceGroupPreferences());
const searchExpanded = ref<Record<string, boolean>>({});
const sidebarElement = ref<HTMLElement>();
const archiveBusySet = computed(() => new Set(props.archiveBusyIds));
const keepBusySet = computed(() => new Set(props.keepBusyIds));
/** Sessions just created come in; the list around them stands still. */
const freshSessions = useFreshKeys(() => props.sessions.map(session => session.id));
const deleteBusySet = computed(() => new Set(props.deleteBusyIds));
/** Archived or deleted, a row leaves its list; one that a poll or a filter took away just goes. */
const busySessions = computed(() => [...props.archiveBusyIds, ...props.deleteBusyIds]);
const sessionId = (session: Session) => session.id;
const sessionCount = computed(() => new Set(props.sessions.map(session => session.id)).size);
const persistenceKey = computed(() =>
  workspaceGroupStorageKey(props.storageKey ?? (typeof window === "undefined" ? "default" : window.location.origin)),
);
/** The super agent's own sessions, listed under it rather than here; the focused one stays findable. */
const superAgentHidden = ref<Set<string>>(new Set());
const listedSessions = computed(() =>
  brainsPending.value
    ? []
    : props.sessions.filter(
        session =>
          !isBrain(session.id) && (!superAgentHidden.value.has(session.id) || session.id === props.selectedSessionId),
      ),
);
/** What the page calls each state, for the search. */
const statusLabels = computed(() =>
  Object.fromEntries((Object.keys(STATE_LABEL) as SessionState[]).map(state => [state, t(STATE_LABEL[state])])),
);
const groups = computed(() =>
  groupWorkspaces(props.workspaces, listedSessions.value, {
    query: query.value,
    statusLabels: statusLabels.value,
    selectedWorkspaceId: props.selectedWorkspaceId,
    preferences: preferences.value,
    searchExpanded: searchExpanded.value,
    selectedSessionId: props.selectedSessionId,
    recentDays: recentDays.value,
  }),
);
const canvasWorkspaceId = computed(() =>
  props.workspaces.some(workspace => workspace.id === props.selectedWorkspaceId)
    ? props.selectedWorkspaceId
    : props.workspaces[0]?.id,
);

function storage(): Storage | undefined {
  try {
    return typeof localStorage === "undefined" ? undefined : localStorage;
  } catch {
    return undefined;
  }
}
/**
 * On a cold start the workspaces are drawn once, where they will stay. What
 * comes above them (the search field, a row per super agent) arrives in two
 * answers, so the room it took last time is held meanwhile. A browser with
 * nothing to go by does not guess: it shows a placeholder until both are in.
 */
const listed = computed(() => props.workspaces.length > 0 || !props.loading);
const settled = ref(false);
const lastHead = readSidebarHead(storage());
const agentRows = ref(0);
/** The paired machines as last listed below: their super agents have a row above. */
const machines = ref<MachineSessions[]>();
const otherMachines = ref<InstanceType<typeof OtherMachines>>();
/** A super agent list that never answers must not keep the workspaces away. */
const HEAD_WAIT = 5000;
let headTimer: ReturnType<typeof setTimeout> | undefined;
watch(
  () => [listed.value, brainsPending.value] as const,
  ([here, pending]) => {
    if (settled.value || !here) return;
    if (!pending) settled.value = true;
    else if (typeof window !== "undefined") headTimer ??= setTimeout(() => (settled.value = true), HEAD_WAIT);
  },
  { immediate: true },
);
onBeforeUnmount(() => clearTimeout(headTimer));
const placed = computed(() => settled.value || !!lastHead);
const searchShown = computed(() => (listed.value ? props.workspaces.length > 0 : !!lastHead?.search));
watch(
  () => settled.value && listed.value && brainsRead.value && { agents: agentRows.value, search: searchShown.value },
  head => head && saveSidebarHead(head, storage()),
);
function persist() {
  saveWorkspaceGroupPreferences(persistenceKey.value, preferences.value, storage());
}
watch(
  persistenceKey,
  key => {
    preferences.value = loadWorkspaceGroupPreferences(key, storage());
    query.value = "";
    searchExpanded.value = {};
  },
  { immediate: true },
);
watch(query, () => {
  searchExpanded.value = {};
});

function setExpanded(id: string, value: boolean) {
  if (query.value.trim()) searchExpanded.value = { ...searchExpanded.value, [id]: value };
  else {
    preferences.value.expanded = { ...preferences.value.expanded, [id]: value };
    persist();
  }
}
function toggleOlder(id: string) {
  preferences.value.olderExpanded = { ...preferences.value.olderExpanded, [id]: !preferences.value.olderExpanded[id] };
  persist();
}
function selectWorkspace(group: WorkspaceGroup) {
  setExpanded(group.workspace.id, true);
  emit("selectWorkspace", group.workspace.id);
}
function togglePin(group: WorkspaceGroup) {
  const id = group.workspace.id;
  preferences.value.pinned = group.pinned
    ? preferences.value.pinned.filter(value => value !== id)
    : [id, ...preferences.value.pinned.filter(value => value !== id)];
  persist();
}
/** Quick create never opens the dialog here; the owner decides if a choice is unavoidable. */
function quick(id: string, provider: ProviderKind, ephemeral = false) {
  emit("quickSession", id, provider, ephemeral);
  if (!ephemeral) quickProvider.value = provider;
}
/** The kind "+" makes: the one made last, read again whenever a menu opens (another view may have made one since). */
const quickProvider = ref<ProviderKind>(lastQuickProvider());
const quickLabel = computed(() =>
  quickProvider.value === "terminal" ? t("Terminal") : providerLabel(quickProvider.value),
);
function menuItems(group: WorkspaceGroup): MaybeEntry[] {
  const { id, root_path: path } = group.workspace,
    kind = quickProvider.value;
  return [
    { heading: t("New") },
    // One row for the kind made last, every kind beside it, as in the canvas's menus.
    {
      id: "new",
      label: quickLabel.value,
      title: kind === "terminal" ? t("New terminal") : t("New {provider} session", { provider: quickLabel.value }),
      ...(kind === "terminal" ? { icon: "terminal" } : { provider: kind }),
      run: () => quick(id, kind),
      items: [
        ...AGENT_CLIENTS.map(client => ({
          label: t("New {provider} session", { provider: providerLabel(client) }),
          provider: client,
          run: () => quick(id, client),
        })),
        { label: t("New terminal"), icon: "terminal", run: () => quick(id, "terminal") },
        "-",
        !!props.ephemeralSupported && {
          label: t("New temporary window"),
          icon: "clock",
          title: t("Discarded when its window is closed, and not kept in the session list."),
          run: () => quick(id, kind, true),
        },
      ],
    },
    { label: t("New session… (more options)"), icon: "settings", run: () => emit("newSession", id) },
    { heading: t("Open") },
    { id: "files", label: t("Files"), icon: "folder", run: () => emit("openFiles", id) },
    { id: "changes", label: t("Changes"), icon: "git", run: () => emit("openChanges", id) },
    {
      id: "history",
      label: t("Load existing session"),
      icon: "clock",
      off: !props.historySupported && t("Upgrade the backend to load native session history."),
      run: () => emit("loadHistory", id),
    },
    { heading: t("Workspace") },
    { id: "copy-path", label: t("Copy path"), icon: "clipboard", copy: path },
    { id: "memory", label: t("Memory…"), icon: "file", run: () => emit("workspaceMemory", id) },
    {
      id: "pin",
      label: t(group.pinned ? "Unpin workspace" : "Pin workspace"),
      icon: "check",
      run: () => togglePin(group),
    },
  ];
}
function navigateWorkspace(event: KeyboardEvent, group: WorkspaceGroup) {
  if (event.altKey || event.ctrlKey || event.metaKey) return;
  if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
    event.preventDefault();
    event.stopPropagation();
    setExpanded(group.workspace.id, event.key === "ArrowRight");
  }
}
function archiveSession(session: Session, archived: boolean) {
  if (props.archiveSupported && !archiveBusySet.value.has(session.id)) emit("archiveSession", session, archived);
}
function renameSession(session: Session, title: string) {
  emit("renameSession", session, title);
}
function deleteSession(session: Session) {
  if (!deleteBusySet.value.has(session.id)) emit("deleteSessions", [session]);
}
function keepSession(session: Session) {
  if (!keepBusySet.value.has(session.id)) emit("keepSession", session);
}

/** Reveal the actual bound session without changing the canvas selection or launching a client. */
async function revealSession(id: string): Promise<boolean> {
  const session = props.sessions.find(item => item.id === id);
  if (!session) return false;
  query.value = "";
  searchExpanded.value = {};
  preferences.value.expanded = { ...preferences.value.expanded, [session.workspace_id]: true };
  persist();
  preferences.value.olderExpanded = { ...preferences.value.olderExpanded, [session.workspace_id]: true };
  persist();
  // Archived sessions are absent from the workspace groups, so the library is
  // where revealing one has to land. Temporary windows are listed with theirs.
  const needsLibrary =
    isSessionArchived(session) || !props.workspaces.some(workspace => workspace.id === session.workspace_id);
  if (needsLibrary) {
    emit("showInSessions", id, isSessionArchived(session));
    return true;
  }
  await nextTick();
  const container = sidebarElement.value?.querySelector(".workspace-groups");
  const row = Array.from(container?.querySelectorAll<HTMLElement>("[data-sidebar-session-id]") ?? []).find(
    element => element.dataset.sidebarSessionId === id,
  );
  row?.scrollIntoView?.({ block: "nearest", inline: "nearest", behavior: "auto" });
  row?.querySelector<HTMLButtonElement>(".workspace-session")?.focus({ preventScroll: true });
  return true;
}
defineExpose({ revealSession });
</script>

<template>
  <div ref="sidebarElement" class="workspace-sidebar">
    <SuperAgentNav
      :reserve="settled ? 0 : lastHead?.agents"
      :machines="machines"
      @look-again="otherMachines?.load()"
      @rows="count => (agentRows = count)"
      @open="(brain, requirement) => emit('openOrchestrator', brain, requirement)"
      @hidden="ids => (superAgentHidden = new Set(ids))"
      @archived="id => emit('showInSessions', id, true)"
    />
    <div v-if="placed && searchShown" class="workspace-group-search field-box">
      <Icon name="search" :size="14" /><input
        v-model="query"
        data-sidebar-search
        :disabled="!listed"
        :aria-label="t('Search workspaces and sessions')"
        @keydown.down.prevent="sidebarElement?.querySelector<HTMLElement>('[data-sidebar-row-focus]')?.focus()"
        @keydown.esc="query && !isComposingKey($event) && ($event.stopPropagation(), (query = ''))"
        :placeholder="t('Find a workspace or session…')"
      /><button v-if="query" class="icon-button" :aria-label="t('Clear navigation search')" @click="query = ''">
        <Icon name="close" :size="12" />
      </button>
    </div>
    <header v-if="placed" class="workspace-group-label">
      <span>{{ t("Workspaces") }}</span><small>{{ workspaces.length }}</small
      ><button
        :class="['icon-button', 'workspace-all-sessions-button', { selected: currentPage === 'sessions' }]"
        :aria-current="currentPage === 'sessions' ? 'page' : undefined"
        :aria-label="t('All sessions')"
        :title="`${t('All sessions')} (${sessionCount})`"
        @click="emit('allSessions')"
      >
        <Icon name="clock" :size="14" /></button
      ><!-- Finding the open session in the list belongs to the list, like an
         explorer's "select opened file": it acts on whichever view has focus. --><button
        class="icon-button workspace-locate-button"
        :disabled="!selectedSessionId"
        :aria-label="t('Locate the focused session in the list')"
        :title="t('Locate the focused session in the list')"
        @click="selectedSessionId && emit('revealSession', selectedSessionId)"
      >
        <Icon name="locate" :size="14" /></button
      ><button
        class="icon-button"
        :aria-label="t('Add workspace')"
        :title="t('Add workspace')"
        @click="emit('addWorkspace')"
      >
        <Icon name="plus" :size="15" />
      </button>
    </header>
    <Skeleton v-if="!placed || !listed" kind="rows" :count="6" />
    <nav v-if="placed" class="workspace-groups" :aria-label="t('Workspaces and sessions')">
      <section
        v-for="group in groups"
        :key="group.workspace.id"
        class="workspace-group"
        :class="{ selected: selectedWorkspaceId === group.workspace.id }"
        :aria-label="group.workspace.name"
      >
        <div class="workspace-group-header" data-menu-row>
          <button
            class="icon-button workspace-disclosure"
            :class="{ expanded: group.expanded }"
            :aria-expanded="group.expanded"
            :aria-label="
              t(group.expanded ? 'Collapse {workspace} sessions' : 'Expand {workspace} sessions', {
                workspace: group.workspace.name,
              })
            "
            :aria-controls="`workspace-sessions-${group.workspace.id}`"
            @click="setExpanded(group.workspace.id, !group.expanded)"
          >
            <Icon name="chevron" :size="12" />
          </button>
          <!-- One line: the name leads, its branch trails in a quieter tone, and
               the counts sit at the end until the row is pointed at, when its
               + and ⋯ take their place. -->
          <div class="workspace-group-title">
            <button
              class="workspace-group-name"
              data-menu-focus
              :title="`${group.workspace.name}\n${group.workspace.root_path}`"
              :aria-expanded="group.expanded"
              :aria-controls="`workspace-sessions-${group.workspace.id}`"
              @click="selectWorkspace(group)"
              @keydown="navigateWorkspace($event, group)"
            >
              <strong>{{ group.workspace.name }}</strong><svg
                v-if="group.pinned"
                width="10"
                height="10"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="1.8"
                stroke-linecap="round"
                stroke-linejoin="round"
                :aria-label="t('Pinned workspace')"
              >
                <path d="m16 3 5 5-4 1-4 5v4l-3-3-6 6 6-6-3-3h4l5-5z" />
              </svg>
            </button>
            <WorkspaceBranchMenu
              v-if="workspaceBranches?.[group.workspace.id]"
              compact
              :workspace-id="group.workspace.id"
              :branch="workspaceBranches[group.workspace.id]"
              @switched="emit('branchSwitched', group.workspace.id)"
              @changed="emit('branchSwitched', group.workspace.id)"
            />
          </div>
          <span
            v-if="group.waitingCount"
            class="workspace-active-count waiting"
            :title="t('{count} waiting for you', { count: group.waitingCount })"
            :aria-label="t('{count} waiting for you', { count: group.waitingCount })"
            ><i class="state-dot waiting" />{{ group.waitingCount }}</span
          >
          <span
            v-else-if="group.workingCount"
            class="workspace-active-count"
            :title="t('{count} sessions at work', { count: group.workingCount })"
            :aria-label="t('{count} sessions at work', { count: group.workingCount })"
            >{{ group.workingCount }}</span
          >
          <div class="workspace-group-actions">
            <button
              class="icon-button workspace-new-action"
              :title="
                t('New {provider} session in {workspace}', { provider: quickLabel, workspace: group.workspace.name })
              "
              :aria-label="
                t('New {provider} session in {workspace}', { provider: quickLabel, workspace: group.workspace.name })
              "
              @click="quick(group.workspace.id, quickProvider)"
            >
              <Icon name="plus" :size="15" />
            </button>
            <RowMore
              class="icon-button workspace-more-button"
              :items="() => menuItems(group)"
              :label="group.workspace.name"
              :button-label="t('Workspace actions for {workspace}', { workspace: group.workspace.name })"
              @toggle="quickProvider = lastQuickProvider()"
            />
          </div>
        </div>
        <ul
          v-show="group.expanded"
          :id="`workspace-sessions-${group.workspace.id}`"
          class="workspace-session-list"
          :aria-label="t('Sessions in {workspace}', { workspace: group.workspace.name })"
        >
          <LeavingRows
            :rows="group.recentSessions"
            :row-key="sessionId"
            :busy="busySessions"
            v-slot="{ row: session, leaving }"
            ><SidebarSessionRow
              v-leaving="leaving"
              :class="{ reveal: freshSessions.has(session.id) }"
              :session="session"
              :selected="selectedSessionId === session.id"
              :archive-supported="archiveSupported"
              :archive-busy="archiveBusySet.has(session.id) || leaving"
              :keep-busy="keepBusySet.has(session.id)"
              :delete-busy="deleteBusySet.has(session.id)"
              @open="emit('openSession', $event)"
              @delete="deleteSession"
              @rename="renameSession"
              @environment="emit('sessionEnvironment', $event)"
              @archive="archiveSession"
              @keep="keepSession"
          /></LeavingRows>
          <li v-if="group.olderSessions.length" class="workspace-older-toggle">
            <button
              :aria-expanded="Boolean(preferences.olderExpanded[group.workspace.id])"
              @click="toggleOlder(group.workspace.id)"
            >
              <Icon name="chevron" :size="10" /><span>{{ t("Earlier") }}</span
              ><small>{{ group.olderSessions.length }}</small>
            </button>
          </li>
          <template v-if="preferences.olderExpanded[group.workspace.id]">
            <LeavingRows
              :rows="group.olderSessions"
              :row-key="sessionId"
              :busy="busySessions"
              v-slot="{ row: session, leaving }"
              ><SidebarSessionRow
                v-leaving="leaving"
                class="older"
                :session="session"
                :selected="selectedSessionId === session.id"
                :archive-supported="archiveSupported"
                :archive-busy="archiveBusySet.has(session.id) || leaving"
                :keep-busy="keepBusySet.has(session.id)"
                :delete-busy="deleteBusySet.has(session.id)"
                @open="emit('openSession', $event)"
                @delete="deleteSession"
                @rename="renameSession"
                @environment="emit('sessionEnvironment', $event)"
                @archive="archiveSession"
                @keep="keepSession"
            /></LeavingRows>
          </template>
          <li v-if="!group.sessions.length && !brainsPending" class="workspace-group-empty">
            <p>{{ t("No sessions in this workspace.") }}</p>
            <button class="text-button" @click="quick(group.workspace.id, quickProvider)">
              <Icon name="plus" :size="12" />{{ t("New {provider} session", { provider: quickLabel }) }}
            </button>
          </li>
        </ul>
      </section>
      <div v-if="workspaces.length && !groups.length" class="workspace-nav-empty">
        <Icon name="search" :size="22" />
        <p>{{ t("No matching workspaces or sessions.") }}</p>
        <button class="text-button" @click="query = ''">{{ t("Clear navigation search") }}</button>
      </div>
      <div v-else-if="listed && !workspaces.length" class="workspace-nav-empty">
        <Icon name="folder" :size="24" />
        <p>{{ t("Add your first workspace") }}</p>
        <button class="secondary-button" @click="emit('addWorkspace')">
          <Icon name="plus" :size="14" />{{ t("Add workspace") }}
        </button>
      </div>
      <OtherMachines
        ref="otherMachines"
        :query="query"
        @listed="list => (machines = list)"
        @settings="emit('machines')"
        @open-session="(machine, session) => emit('openRemoteSession', machine, session)"
        @new-session="(machine, workspace, profiles) => emit('newRemoteSession', machine, workspace, profiles)"
      />
    </nav>
  </div>
</template>

<style scoped>
/* One grid for the whole sidebar: rows are --sidebar-row high, icons and
   chevrons sit in a 16px column 6px in, and a workspace's sessions start
   under its name. Secondary facts (branch, counts) are quieter text, never
   pills; row actions appear only while the row is pointed at. */
.workspace-sidebar {
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  flex: 1;
  overflow: hidden;
}
.workspace-group-search {
  display: flex;
  align-items: center;
  gap: 8px;
  height: var(--sidebar-row);
  padding: 0 7px 0 5px;
  margin: 0 0 var(--space-3);
  border: 1px solid transparent;
  border-radius: var(--radius-sm);
  background: var(--fill);
  color: var(--faint);
  flex-shrink: 0;
  transition: border-color var(--duration-fast);
}
.workspace-group-search > svg {
  flex: none;
  width: 16px;
  color: var(--faint);
}
.workspace-group-search > input {
  width: 100%;
  min-width: 0;
  padding: 0;
  border: 0;
  background: none;
  font-size: var(--text-sm);
  line-height: 18px;
  color: var(--ink);
}
.workspace-group-search > input::placeholder {
  color: var(--faint);
}
.workspace-group-search > .icon-button {
  width: 18px;
  height: 18px;
  padding: 3px;
}

/* The section heading: small and quiet; its tools show when it is pointed at. */
.workspace-group-label {
  display: flex;
  align-items: center;
  gap: 6px;
  height: 26px;
  padding: 0 2px 0 6px;
  font-size: var(--text-xs);
  color: var(--faint);
  flex-shrink: 0;
}
.workspace-group-label > span {
  font-weight: 600;
  color: var(--muted);
}
.workspace-group-label > small {
  font-size: var(--text-xs);
  color: var(--faint);
  font-variant-numeric: tabular-nums;
}
.workspace-group-label > .icon-button {
  width: 24px;
  height: 24px;
  color: var(--muted);
  opacity: 0;
  transition: opacity var(--duration-fast);
}
.workspace-group-label > .icon-button > svg {
  color: var(--muted);
}
.workspace-group-label > .icon-button:first-of-type {
  margin-left: auto;
}
.workspace-group-label:hover > .icon-button,
.workspace-group-label:focus-within > .icon-button,
.workspace-group-label > .icon-button.selected {
  opacity: 1;
}
.workspace-group-label > .workspace-all-sessions-button.selected > svg {
  color: var(--accent);
}
.workspace-group-label:hover > .workspace-locate-button:disabled {
  opacity: 0.4;
}

.workspace-groups {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 0 0 var(--space-3);
}
.workspace-group {
  min-width: 0;
}
.workspace-group + .workspace-group {
  margin-top: var(--space-2);
}
.workspace-group-header {
  position: relative;
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
  height: var(--sidebar-row);
  padding: 0 8px 0 6px;
  border-radius: var(--radius-sm);
  transition: background var(--duration-fast);
}
.workspace-group-header:hover,
.workspace-group-header:focus-within,
.workspace-group-header[data-menu-open] {
  background: var(--fill);
}
.workspace-disclosure {
  flex: none;
  width: 16px;
  height: 24px;
  padding: 0;
  color: var(--faint);
}
.workspace-disclosure:hover {
  background: none;
  color: var(--ink);
}
.workspace-disclosure > svg {
  transition: transform var(--duration-fast) var(--ease-out);
}
.workspace-disclosure.expanded > svg {
  transform: rotate(90deg);
}
.workspace-group-title {
  display: flex;
  flex: 1;
  align-items: baseline;
  gap: 6px;
  min-width: 0;
}
.workspace-group-name {
  display: flex;
  align-items: center;
  gap: 5px;
  flex: 0 1 auto;
  min-width: 0;
  max-width: 100%;
  padding: 0;
  border: 0;
  background: none;
  text-align: left;
  color: var(--ink);
}
.workspace-group-name > strong {
  overflow: hidden;
  font-size: var(--text-sm);
  font-weight: 600;
  line-height: 18px;
  letter-spacing: -0.01em;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.workspace-group-name > svg {
  flex-shrink: 0;
  color: var(--faint);
}
/* The branch is a fact about the workspace, read after its name: plain faint
   text that only lifts when pointed at, as it opens the branch menu. */
.workspace-group-title :deep(.ws-branch.compact) {
  flex: 0 10000 auto;
  gap: 3px;
  min-width: 24px;
  max-width: none;
  margin: 0;
  padding: 0 3px;
  border-radius: var(--radius-xs);
  background: none;
  color: var(--faint);
  font-size: var(--text-xs);
  line-height: 18px;
}
.workspace-group-title :deep(.ws-branch.compact > svg) {
  flex: none;
  opacity: 0.8;
}
.workspace-group-title :deep(.ws-branch.compact:hover),
.workspace-group-title :deep(.ws-branch.compact[aria-expanded="true"]) {
  background: var(--fill-hover);
  color: var(--ink-soft);
}
/* Counts are numbers in the text's own tone; only "waiting for you" is coloured. */
.workspace-active-count {
  display: flex;
  flex: none;
  align-items: center;
  gap: 5px;
  min-width: 16px;
  justify-content: flex-end;
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
  color: var(--faint);
}
.workspace-active-count.waiting {
  color: var(--warn-ink);
  font-weight: 600;
}
.workspace-active-count > .state-dot {
  width: 6px;
  height: 6px;
  box-shadow: none;
}
.workspace-group-actions {
  position: absolute;
  top: 50%;
  right: 3px;
  display: flex;
  align-items: center;
  gap: 1px;
  padding-left: 12px;
  transform: translateY(-50%);
  background: linear-gradient(90deg, transparent, var(--fill) 12px);
  border-radius: 0 var(--radius-sm) var(--radius-sm) 0;
  opacity: 0;
  pointer-events: none;
}
.workspace-group-header:hover > .workspace-group-actions,
.workspace-group-header:focus-within > .workspace-group-actions,
.workspace-group-header[data-menu-open] > .workspace-group-actions {
  opacity: 1;
  pointer-events: auto;
}
.workspace-group-header:hover > .workspace-active-count,
.workspace-group-header:focus-within > .workspace-active-count,
.workspace-group-header[data-menu-open] > .workspace-active-count {
  visibility: hidden;
}
.workspace-group-actions > .icon-button {
  width: 24px;
  height: 24px;
  padding: 4px;
  color: var(--muted);
}
.workspace-group-actions > .icon-button:hover,
.workspace-group-actions > .icon-button.selected {
  background: var(--fill-hover);
  color: var(--ink);
}

/* Sessions hang under the workspace's name: their icons start where it does. */
.workspace-session-list {
  display: flex;
  flex-direction: column;
  gap: 1px;
  list-style: none;
  margin: 1px 0 0 18px;
  padding: 0;
}
.workspace-older-toggle > button {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  height: var(--sidebar-row);
  padding: 0 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  font-size: var(--text-xs);
  color: var(--faint);
  text-align: left;
}
.workspace-older-toggle > button:hover {
  background: var(--fill);
  color: var(--muted);
}
.workspace-older-toggle > button > svg {
  width: 16px;
  transition: transform var(--duration-fast) var(--ease-out);
}
.workspace-older-toggle > button[aria-expanded="true"] > svg {
  transform: rotate(90deg);
}
.workspace-older-toggle small {
  font-size: var(--text-xs);
  color: var(--faint);
  font-variant-numeric: tabular-nums;
}
.workspace-session-list > .older {
  opacity: 0.78;
}
.workspace-group-empty {
  padding: 4px 8px 6px 32px;
  font-size: var(--text-xs);
  color: var(--faint);
  line-height: 18px;
}
.workspace-group-empty > .text-button {
  margin-top: 2px;
  padding: 0;
  font-size: var(--text-xs);
}
.workspace-nav-empty {
  padding: 25px 8px;
  text-align: center;
  color: var(--faint);
}
.workspace-nav-empty p {
  font-size: var(--text-xs);
  line-height: 18px;
  margin: 10px 0;
}
.workspace-nav-empty .secondary-button {
  font-size: var(--text-xs);
  padding: 5px 8px;
}
@media (hover: none) {
  .workspace-group-label > .icon-button,
  .workspace-group-actions {
    opacity: 1;
    pointer-events: auto;
  }
  .workspace-group-actions {
    position: static;
    transform: none;
    padding: 0;
    background: none;
  }
  .workspace-group-actions > .icon-button {
    color: var(--faint);
  }
  .workspace-group-header:hover > .workspace-active-count,
  .workspace-group-header:focus-within > .workspace-active-count {
    visibility: visible;
  }
  .workspace-group-header:hover {
    background: none;
  }
}
@media (pointer: coarse) {
  .workspace-group-search > input {
    font-size: var(--input-text);
  }
  .workspace-group-name > strong {
    font-size: var(--text-md);
  }
  .workspace-disclosure {
    width: 28px;
    height: 44px;
    margin-left: -6px;
  }
  .workspace-group-actions > .icon-button {
    width: 36px;
    height: 44px;
  }
  .workspace-group-label {
    height: 36px;
  }
  .workspace-group-label > .icon-button {
    width: 36px;
    height: 36px;
  }
  .workspace-session-list {
    margin-left: 16px;
  }
}
@media (prefers-reduced-motion: reduce) {
  .workspace-disclosure > svg,
  .workspace-older-toggle > button > svg {
    transition: none;
  }
}
@media (max-width: 760px) {
  /* The lists reach to the drawer's edge, so that they do not cut off what is pressed there. */
  .workspace-sidebar,
  .workspace-groups {
    margin-left: calc(var(--space-2) * -1);
    padding-left: var(--space-2);
  }
  /* From the drawer's edge to the name, which stays where it was. */
  .workspace-disclosure {
    width: 40px;
    margin: 0 -4px 0 -14px;
  }
  .workspace-group-title {
    align-items: center;
  }
  .workspace-group-name {
    min-width: 40px;
    min-height: 40px;
  }
  .workspace-group-title :deep(.ws-branch.compact) {
    min-width: 40px;
    min-height: 40px;
  }
  .workspace-group-actions > .icon-button {
    width: 40px;
  }
  .workspace-group-label {
    height: 40px;
  }
  .workspace-group-label > .icon-button {
    width: 40px;
    height: 40px;
  }
}
</style>
