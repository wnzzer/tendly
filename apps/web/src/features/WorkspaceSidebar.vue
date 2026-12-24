<script setup lang="ts">
import WorkspaceBranchMenu from "./WorkspaceBranchMenu.vue";
import { brainsPending, isBrain } from "./orchestrator";
import SuperAgentNav from "./SuperAgentNav.vue";
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { ComponentPublicInstance } from "vue";
import type { ProviderKind, Session, Workspace } from "@tendly/protocol";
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
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";
import Icon from "./Icon.vue";
import ProviderIcon from "./ProviderIcon.vue";
import { lastQuickProvider } from "./quick-session";
import { AGENT_CLIENTS } from "./clients";
import { useFreshKeys } from "./fresh-keys";
import SidebarSessionRow from "./SidebarSessionRow.vue";
import MenuFlyout from "./MenuFlyout.vue";
import OtherMachines from "./OtherMachines.vue";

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
  },
);
const emit = defineEmits<{
  /** The super agent's pane, on one brain and requirement when named. */
  openOrchestrator: [brainId?: string | null, requirementId?: string];
  branchSwitched: [id: string];
  selectWorkspace: [id: string];
  openSession: [session: Session];
  openRemoteSession: [machine: { id: string; name: string }, session: { id: string; title: string; provider: string }];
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
const openMenuId = ref<string>();
const menuButtons = new Map<string, HTMLElement>();
const sidebarElement = ref<HTMLElement>();
const archiveBusySet = computed(() => new Set(props.archiveBusyIds));
const keepBusySet = computed(() => new Set(props.keepBusyIds));
/** Sessions just created come in; the list around them stands still. */
const freshSessions = useFreshKeys(() => props.sessions.map(session => session.id));
const deleteBusySet = computed(() => new Set(props.deleteBusyIds));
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
const groups = computed(() =>
  groupWorkspaces(props.workspaces, listedSessions.value, {
    query: query.value,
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
function persist() {
  saveWorkspaceGroupPreferences(persistenceKey.value, preferences.value, storage());
}
watch(
  persistenceKey,
  key => {
    preferences.value = loadWorkspaceGroupPreferences(key, storage());
    query.value = "";
    searchExpanded.value = {};
    openMenuId.value = undefined;
  },
  { immediate: true },
);
watch(query, () => {
  searchExpanded.value = {};
  openMenuId.value = undefined;
});
watch(
  () => props.workspaces,
  workspaces => {
    if (openMenuId.value && !workspaces.some(workspace => workspace.id === openMenuId.value))
      openMenuId.value = undefined;
  },
);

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
  openMenuId.value = undefined;
  emit("selectWorkspace", group.workspace.id);
}
function togglePin(group: WorkspaceGroup) {
  const id = group.workspace.id;
  preferences.value.pinned = group.pinned
    ? preferences.value.pinned.filter(value => value !== id)
    : [id, ...preferences.value.pinned.filter(value => value !== id)];
  persist();
  void closeMenu(true);
}
function recordMenuButton(id: string, element: Element | ComponentPublicInstance | null) {
  if (element instanceof HTMLElement) menuButtons.set(id, element);
  else menuButtons.delete(id);
}
async function closeMenu(restoreFocus = false) {
  const id = openMenuId.value;
  openMenuId.value = undefined;
  if (restoreFocus && id) {
    await nextTick();
    menuButtons.get(id)?.focus();
  }
}
function terminal(id: string) {
  openMenuId.value = undefined;
  emit("newSession", id, "terminal");
}
/** Quick create never opens the dialog here; the owner decides if a choice is unavoidable. */
function quick(id: string, provider: ProviderKind, ephemeral = false) {
  openMenuId.value = undefined;
  emit("quickSession", id, provider, ephemeral);
  if (!ephemeral) quickProvider.value = provider;
}
/** The kind "+" makes: the one made last, read again whenever a menu opens (another view may have made one since). */
const quickProvider = ref<ProviderKind>(lastQuickProvider());
watch(openMenuId, id => {
  if (id) quickProvider.value = lastQuickProvider();
});
const quickLabel = computed(() =>
  quickProvider.value === "terminal" ? t("Terminal") : providerLabel(quickProvider.value),
);
function history(id: string) {
  if (props.historySupported) {
    openMenuId.value = undefined;
    emit("loadHistory", id);
  }
}
function escapeMenu(event: KeyboardEvent) {
  if (event.key === "Escape" && openMenuId.value && !isComposingKey(event)) {
    event.preventDefault();
    event.stopPropagation();
    void closeMenu(true);
  }
}
/** A right-click opens this menu without moving focus, so focus alone cannot
 * dismiss it; a pointer landing anywhere outside does. */
function closeMenuOutside(event: PointerEvent) {
  const id = openMenuId.value;
  if (!id) return;
  const target = event.target as Node | null;
  if (!target) return;
  const panel = document.getElementById(`workspace-menu-${id}`);
  if (panel?.contains(target) || menuButtons.get(id)?.contains(target)) return;
  openMenuId.value = undefined;
}
onMounted(() => document.addEventListener("pointerdown", closeMenuOutside));
onBeforeUnmount(() => document.removeEventListener("pointerdown", closeMenuOutside));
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
  openMenuId.value = undefined;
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
  <div ref="sidebarElement" class="workspace-sidebar" @keydown="escapeMenu">
    <SuperAgentNav
      @open="(brain, requirement) => emit('openOrchestrator', brain, requirement)"
      @hidden="ids => (superAgentHidden = new Set(ids))"
      @archived="id => emit('showInSessions', id, true)"
    />
    <div v-if="workspaces.length" class="workspace-group-search">
      <Icon name="search" :size="14" /><input
        v-model="query"
        data-sidebar-search
        :aria-label="t('Search workspaces and sessions')"
        @keydown.down.prevent="sidebarElement?.querySelector<HTMLElement>('[data-sidebar-row-focus]')?.focus()"
        @keydown.esc="query && !isComposingKey($event) && ($event.stopPropagation(), (query = ''))"
        :placeholder="t('Find a workspace or session…')"
      /><button v-if="query" class="icon-button" :aria-label="t('Clear navigation search')" @click="query = ''">
        <Icon name="close" :size="12" />
      </button>
    </div>
    <header class="workspace-group-label">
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
    <nav class="workspace-groups" :aria-label="t('Workspaces and sessions')">
      <section
        v-for="group in groups"
        :key="group.workspace.id"
        class="workspace-group"
        :class="{ selected: selectedWorkspaceId === group.workspace.id }"
        :aria-label="group.workspace.name"
      >
        <div class="workspace-group-header" @contextmenu.prevent="openMenuId = group.workspace.id">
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
            v-else-if="group.activeCount"
            class="workspace-active-count"
            :title="t('{count} active sessions', { count: group.activeCount })"
            :aria-label="t('{count} active sessions', { count: group.activeCount })"
            >{{ group.activeCount }}</span
          >
          <div class="workspace-group-actions" :class="{ open: openMenuId === group.workspace.id }">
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
            <button
              :ref="element => recordMenuButton(group.workspace.id, element)"
              class="icon-button workspace-more-button"
              :class="{ selected: openMenuId === group.workspace.id }"
              :aria-label="t('Workspace actions for {workspace}', { workspace: group.workspace.name })"
              :aria-expanded="openMenuId === group.workspace.id"
              :aria-controls="`workspace-menu-${group.workspace.id}`"
              @click="openMenuId = openMenuId === group.workspace.id ? undefined : group.workspace.id"
            >
              <Icon name="more" :size="15" />
            </button>
          </div>
        </div>
        <div
          v-if="openMenuId === group.workspace.id"
          :id="`workspace-menu-${group.workspace.id}`"
          class="workspace-more-panel"
        >
          <div class="workspace-menu-label">{{ t("New") }}</div>
          <!-- One row for the kind made last, every kind beside it (MenuFlyout), as in the canvas's menus; the "New" heading names the action, so the row names only the kind. -->
          <MenuFlyout
            :label="quickLabel"
            :title="
              quickProvider === 'terminal' ? t('New terminal') : t('New {provider} session', { provider: quickLabel })
            "
            @activate="quick(group.workspace.id, quickProvider)"
          >
            <template #icon
              ><Icon v-if="quickProvider === 'terminal'" name="terminal" :size="13" /><ProviderIcon
                v-else
                :provider="quickProvider"
                :size="13"
            /></template>
            <button
              v-for="client in AGENT_CLIENTS"
              :key="client"
              role="menuitem"
              @click="quick(group.workspace.id, client)"
            >
              <ProviderIcon :provider="client" :size="14" />{{
                t("New {provider} session", { provider: providerLabel(client) })
              }}
            </button>
            <button role="menuitem" @click="quick(group.workspace.id, 'terminal')">
              <Icon name="terminal" :size="14" />{{ t("New terminal") }}
            </button>
            <template v-if="ephemeralSupported"
              ><hr />
              <button
                role="menuitem"
                class="workspace-scratch-action"
                :title="t('Discarded when its window is closed, and not kept in the session list.')"
                @click="quick(group.workspace.id, quickProvider, true)"
              >
                <Icon name="clock" :size="14" />{{ t("New temporary window") }}
              </button></template
            >
          </MenuFlyout>
          <button
            @click="
              openMenuId = undefined;
              emit('newSession', group.workspace.id);
            "
          >
            <Icon name="settings" :size="13" />{{ t("New session… (more options)") }}
          </button>
          <div class="workspace-menu-label">{{ t("Open") }}</div>
          <button
            @click="
              openMenuId = undefined;
              emit('openFiles', group.workspace.id);
            "
          >
            <Icon name="folder" :size="13" />{{ t("Files") }}
          </button>
          <button
            @click="
              openMenuId = undefined;
              emit('openChanges', group.workspace.id);
            "
          >
            <Icon name="git" :size="13" />{{ t("Changes") }}
          </button>
          <span :title="historySupported ? undefined : t('Upgrade the backend to load native session history.')"
            ><button :disabled="!historySupported" @click="history(group.workspace.id)">
              <Icon name="clock" :size="13" />{{ t("Load existing session") }}
            </button></span
          >
          <p v-if="!historySupported">{{ t("Upgrade the backend to load native session history.") }}</p>
          <div class="workspace-menu-label">{{ t("Workspace") }}</div>
          <button
            @click="
              openMenuId = undefined;
              emit('workspaceMemory', group.workspace.id);
            "
          >
            <Icon name="file" :size="13" />{{ t("Memory…") }}
          </button>
          <button @click="togglePin(group)">
            <Icon name="check" :size="13" />{{ t(group.pinned ? "Unpin workspace" : "Pin workspace") }}
          </button>
        </div>
        <ul
          v-show="group.expanded"
          :id="`workspace-sessions-${group.workspace.id}`"
          class="workspace-session-list"
          :aria-label="t('Sessions in {workspace}', { workspace: group.workspace.name })"
        >
          <SidebarSessionRow
            v-for="session in group.recentSessions"
            :key="session.id"
            :class="{ reveal: freshSessions.has(session.id) }"
            :session="session"
            :selected="selectedSessionId === session.id"
            :archive-supported="archiveSupported"
            :archive-busy="archiveBusySet.has(session.id)"
            :keep-busy="keepBusySet.has(session.id)"
            :delete-busy="deleteBusySet.has(session.id)"
            @open="emit('openSession', $event)"
            @delete="deleteSession"
            @rename="renameSession"
            @environment="emit('sessionEnvironment', $event)"
            @archive="archiveSession"
            @keep="keepSession"
          />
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
            <SidebarSessionRow
              v-for="session in group.olderSessions"
              :key="session.id"
              class="older"
              :session="session"
              :selected="selectedSessionId === session.id"
              :archive-supported="archiveSupported"
              :archive-busy="archiveBusySet.has(session.id)"
              :keep-busy="keepBusySet.has(session.id)"
              :delete-busy="deleteBusySet.has(session.id)"
              @open="emit('openSession', $event)"
              @delete="deleteSession"
              @rename="renameSession"
              @environment="emit('sessionEnvironment', $event)"
              @archive="archiveSession"
              @keep="keepSession"
            />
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
      <div v-else-if="!workspaces.length" class="workspace-nav-empty">
        <Icon name="folder" :size="24" />
        <p>{{ t("Add your first workspace") }}</p>
        <button class="secondary-button" @click="emit('addWorkspace')">
          <Icon name="plus" :size="14" />{{ t("Add workspace") }}
        </button>
      </div>
      <OtherMachines
        :query="query"
        @settings="emit('machines')"
        @open-session="(machine, session) => emit('openRemoteSession', machine, session)"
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
  padding: 0 8px 0 6px;
  margin: 0 0 var(--space-3);
  border-radius: var(--radius-sm);
  background: var(--fill);
  color: var(--faint);
  flex-shrink: 0;
  transition:
    background var(--duration-fast),
    box-shadow var(--duration-fast);
}
.workspace-group-search > svg {
  flex: none;
  width: 16px;
  color: var(--faint);
}
.workspace-group-search:focus-within {
  background: var(--surface);
  box-shadow:
    var(--shadow-sm),
    0 0 0 1px var(--line-strong);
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
  outline: 0;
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
.workspace-group-header:focus-within {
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
.workspace-group-actions.open {
  opacity: 1;
  pointer-events: auto;
}
.workspace-group-header:hover > .workspace-active-count,
.workspace-group-header:focus-within > .workspace-active-count {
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

.workspace-more-panel {
  margin: 2px 4px 8px 22px;
  padding: 4px;
  border-radius: var(--radius-md);
  background: var(--surface);
  box-shadow: var(--shadow-md);
}
.workspace-more-panel > button,
.workspace-more-panel > span > button,
.workspace-more-panel :deep(.menu-flyout-trigger) {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  border: 0;
  background: none;
  border-radius: var(--radius-xs);
  padding: 6px 6px;
  text-align: left;
  font-size: var(--text-xs);
  line-height: 15px;
  color: var(--ink-soft);
}
.workspace-more-panel > button:hover:not(:disabled),
.workspace-more-panel > span > button:hover:not(:disabled),
.workspace-more-panel :deep(.menu-flyout-trigger):hover,
.workspace-more-panel :deep(.menu-flyout-trigger[aria-expanded="true"]) {
  background: var(--fill);
  color: var(--ink);
}
.workspace-more-panel > button > svg,
.workspace-more-panel > span > button > svg,
.workspace-more-panel :deep(.menu-flyout-trigger > svg:first-child) {
  color: var(--muted);
}
.workspace-menu-label {
  padding: 5px 6px 2px;
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--faint);
}
.workspace-menu-label:not(:first-child) {
  margin-top: 3px;
  border-top: 1px solid var(--fill);
  padding-top: 6px;
}
.workspace-more-panel p {
  font-size: var(--text-xs);
  line-height: 14px;
  color: var(--warn-ink);
  padding: 1px 6px 6px;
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
  .workspace-more-panel button {
    min-height: 44px;
    font-size: var(--text-sm);
  }
}
@media (prefers-reduced-motion: reduce) {
  .workspace-disclosure > svg,
  .workspace-older-toggle > button > svg {
    transition: none;
  }
}
</style>
