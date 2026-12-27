<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { CHORDS, isRemove, isRename, matches } from "./shortcuts";
import { moveInList } from "./list-keys";
import type { ProviderKind, Session, Workspace } from "@tendly/protocol";
import { providerLabel } from "./api";
import { PROVIDER_KINDS } from "./clients";
import { filterSessionList, isEphemeralSession, isSessionArchived } from "./session-list";
import type { SessionArchiveFilter, SessionEphemeralFilter } from "./session-list";
import { invertSelection, selectRange } from "./session-selection";
import { isBrain, ticketMarks } from "./orchestrator";
import { standInMachine } from "./ticket-remote";
import PageShell from "./PageShell.vue";
import RowMore from "./RowMore.vue";
import SessionBadge from "./SessionBadge.vue";
import { STATE_HINT, STATE_LABEL, sessionState, type SessionState } from "./session-badge";
import SessionRunInfo from "./SessionRunInfo.vue";
import { sessionMenu } from "./session-menu";
import Icon from "./Icon.vue";
import ActionButton from "./ActionButton.vue";
import Skeleton from "./Skeleton.vue";
import Spinner from "./Spinner.vue";
import LeavingRows from "./LeavingRows.vue";
import { vLeaving } from "./leaving-rows";
import { vConfirmBar } from "./confirm-bar";
import ProviderIcon from "./ProviderIcon.vue";
import { useI18n } from "../i18n";

/**
 * Every session, as a page: find one, filter by workspace, client, status or
 * archive state, and archive, restore or delete several at once. It used to be
 * squeezed into the sidebar; a table has room for what tells sessions apart.
 */
const props = withDefaults(
  defineProps<{
    workspaces: Workspace[];
    sessions: Session[];
    selectedSessionId?: string;
    archiveSupported?: boolean;
    archiveBusyIds?: string[];
    keepBusyIds?: string[];
    deleteBusyIds?: string[];
    sessionsLoading?: boolean;
    /** Both lists have been read: an empty one is empty, not still on its way. */
    known?: boolean;
    /** Filters to start from, for "locate" landing on an archived or temporary session. */
    initialArchive?: SessionArchiveFilter;
    highlightId?: string;
  }>(),
  {
    archiveSupported: false,
    archiveBusyIds: () => [],
    keepBusyIds: () => [],
    deleteBusyIds: () => [],
    sessionsLoading: false,
    known: true,
    initialArchive: "current",
  },
);
const emit = defineEmits<{
  back: [];
  openSession: [session: Session];
  renameRequest: [id: string];
  sessionEnvironment: [id: string];
  archiveSession: [session: Session, archived: boolean];
  archiveSessions: [sessions: Session[], archived: boolean];
  deleteSessions: [sessions: Session[]];
  keepSession: [session: Session];
  refreshSessions: [];
  addWorkspace: [];
  newSession: [];
}>();
const { t } = useI18n();

const query = ref(""),
  workspaceId = ref(""),
  provider = ref<ProviderKind | "">(""),
  status = ref<SessionState | "">("");
const archive = ref<SessionArchiveFilter>(props.initialArchive),
  ephemeral = ref<SessionEphemeralFilter>("all");
watch(
  () => props.initialArchive,
  value => {
    archive.value = value;
  },
);
const statuses: SessionState[] = ["waiting", "working", "starting", "idle", "open", "stopped", "failed"];
const filtered = computed(() =>
  filterSessionList(props.sessions, props.workspaces, {
    query: query.value,
    workspaceId: workspaceId.value,
    provider: provider.value,
    status: status.value,
    archive: archive.value,
    ephemeral: ephemeral.value,
    statusLabels: Object.fromEntries(statuses.map(entry => [entry, t(STATE_LABEL[entry])])),
  }),
);
const hasFilters = computed(() =>
  Boolean(
    query.value ||
    workspaceId.value ||
    provider.value ||
    status.value ||
    archive.value !== "current" ||
    ephemeral.value !== "all",
  ),
);
/** The number is of what is listed; of how many, once that is not all. */
const counted = computed(() =>
  filtered.value.length === props.sessions.length
    ? t("{count} sessions", { count: props.sessions.length })
    : t("{shown} / {count} sessions", { shown: filtered.value.length, count: props.sessions.length }),
);
function clearSearch() {
  query.value = "";
  searchInput.value?.focus();
}
function clearFilters() {
  query.value = "";
  workspaceId.value = "";
  provider.value = "";
  status.value = "";
  archive.value = "current";
  ephemeral.value = "all";
  // The button pressed goes with the filters.
  void nextTick(() => focusRow());
}

const table = ref<HTMLElement>(),
  emptyAction = ref<HTMLButtonElement>();
/** The row of `id`, else the first; with none on show, the button that stands in their place. */
function focusRow(id = visibleIds.value[0]) {
  const row = [...(table.value?.querySelectorAll<HTMLElement>("[data-row-session]") ?? [])].find(
    element => element.dataset.rowSession === id,
  );
  (row?.querySelector<HTMLElement>(".sessions-title") ?? emptyAction.value)?.focus();
}
/** What there is to do when nothing is listed. One button, so the focus stays on it as its words change. */
const nextStep = computed(() =>
  hasFilters.value
    ? { label: "Clear session filters", run: clearFilters }
    : props.workspaces.length
      ? { label: "New session", icon: "plus", run: () => emit("newSession") }
      : { label: "Add workspace", icon: "plus", run: () => emit("addWorkspace") },
);
const emptyText = computed(() =>
  hasFilters.value
    ? "No session matches these filters."
    : props.sessions.length
      ? "Every session here is archived."
      : props.workspaces.length
        ? "No sessions yet."
        : "No sessions yet. Add a workspace first.",
);

const busy = (id: string) =>
  props.archiveBusyIds.includes(id) || props.deleteBusyIds.includes(id) || props.keepBusyIds.includes(id);
/** Only rows the filters show can be ticked, so a bulk action never reaches a session you cannot see. */
const checkedIds = ref<string[]>([]),
  confirmBulkDelete = ref(false);
let lastChecked: string | undefined;
const visibleIds = computed(() => filtered.value.map(entry => entry.session.id));
const checkedSet = computed(() => new Set(checkedIds.value));
const checked = computed(() =>
  filtered.value.map(entry => entry.session).filter(session => checkedSet.value.has(session.id)),
);
const toArchive = computed(() => checked.value.filter(session => !isSessionArchived(session)));
const toRestore = computed(() => checked.value.filter(isSessionArchived));
const toDelete = computed(() =>
  checked.value.filter(session => isSessionArchived(session) || isEphemeralSession(session)),
);
const allChecked = computed(
  () => visibleIds.value.length > 0 && visibleIds.value.every(id => checkedSet.value.has(id)),
);
watch(visibleIds, ids => {
  const visible = new Set(ids);
  checkedIds.value = checkedIds.value.filter(id => visible.has(id));
});
watch(checkedIds, () => {
  if (!bulk.value) confirmBulkDelete.value = false;
});
function check(session: Session, event: { shiftKey: boolean }) {
  checkedIds.value = selectRange(
    visibleIds.value,
    checkedIds.value,
    session.id,
    event.shiftKey ? lastChecked : undefined,
  );
  lastChecked = session.id;
}
/** The bar may come up over the very row that was ticked. */
async function keepInView(event: Event) {
  const row = (event.currentTarget as HTMLElement).closest(".sessions-row");
  await nextTick();
  row?.scrollIntoView({ block: "nearest" });
}
function checkAll() {
  checkedIds.value = allChecked.value ? [] : [...visibleIds.value];
}
function invert() {
  checkedIds.value = invertSelection(visibleIds.value, checkedIds.value);
}
/** What the bar is doing to several at once. It stays, and so does the choice, until that is over. */
const bulk = ref<{ kind: "archive" | "restore" | "delete"; ids: string[] }>();
const bulkBar = ref<HTMLElement>(),
  deleteButton = ref<HTMLButtonElement>();
/** What was listed when it began, to find the row beside those it took. */
let listedBefore: string[] = [];
const bulkBusy = computed(() => !!bulk.value?.ids.some(id => busy(id)));
const BULK_LABELS = {
  archive: "Archiving {count} sessions…",
  restore: "Restoring {count} sessions…",
  delete: "Deleting {count} sessions…",
};
async function startBulk(kind: "archive" | "restore" | "delete", list: Session[]) {
  if (bulk.value || !list.length) return;
  bulk.value = { kind, ids: list.map(session => session.id) };
  listedBefore = [...visibleIds.value];
  if (kind === "delete") emit("deleteSessions", list);
  else emit("archiveSessions", list, kind === "archive");
  await nextTick();
  // One that asks something of its own first (a super agent) is not under way.
  if (!bulkBusy.value) endBulk();
}
function endBulk() {
  const at = listedBefore.findIndex(id => bulk.value?.ids.includes(id));
  bulk.value = undefined;
  checkedIds.value = [];
  confirmBulkDelete.value = false;
  void focusBeside(at);
}
/** The bar goes, and the focus with it: to the row that is now where the first of them was, else the one before. */
async function focusBeside(at: number) {
  if (!table.value) return;
  const held = document.activeElement;
  // Someone who went elsewhere meanwhile stays there.
  if (held && held !== document.body && !bulkBar.value?.contains(held)) return;
  await nextTick();
  // The page may be gone by now, or a dialog of its own (a super agent's) have come up.
  if (!table.value || document.querySelector('[aria-modal="true"]')) return;
  const here = new Set(visibleIds.value);
  focusRow(
    listedBefore.slice(Math.max(at, 0)).find(id => here.has(id)) ??
      listedBefore
        .slice(0, Math.max(at, 0))
        .reverse()
        .find(id => here.has(id)),
  );
}
/** The last row went by itself (its menu, a key) with the focus in it. */
watch(
  () => visibleIds.value.length,
  async count => {
    if (count || !table.value?.contains(document.activeElement)) return;
    await nextTick();
    emptyAction.value?.focus();
  },
);
async function cancelBulkDelete() {
  confirmBulkDelete.value = false;
  await nextTick();
  deleteButton.value?.focus();
}
watch(bulkBusy, now => {
  if (!now && bulk.value) endBulk();
});
function bulkArchive(archived: boolean) {
  if (props.archiveSupported)
    void startBulk(archived ? "archive" : "restore", archived ? toArchive.value : toRestore.value);
}
const bulkDelete = () => void startBulk("delete", toDelete.value);

const mores = new Map<string, InstanceType<typeof RowMore>>();
function recordMore(id: string, more: unknown) {
  if (more) mores.set(id, more as InstanceType<typeof RowMore>);
  else mores.delete(id);
}
const menuItems = (session: Session) =>
  sessionMenu(
    session,
    {
      open: () => emit("openSession", session),
      info: () => (infoId.value = session.id),
      rename: () => emit("renameRequest", session.id),
      environment: ticketMarks.value.get(session.id)?.machine
        ? undefined
        : () => emit("sessionEnvironment", session.id),
      keep: () => emit("keepSession", session),
      archive: archived => emit("archiveSession", session, archived),
      remove: () => emit("deleteSessions", [session]),
      brain: isBrain(session.id),
      archiveSupported: props.archiveSupported,
      archiveBusy: props.archiveBusyIds.includes(session.id),
      keepBusy: props.keepBusyIds.includes(session.id),
      deleteBusy: props.deleteBusyIds.includes(session.id),
    },
    t,
  );
/** The machine its worker is really on, of a session that only stands in for it. */
const onMachine = (session: Session) => {
  const mark = ticketMarks.value.get(session.id);
  return mark?.machine ? standInMachine(mark, t) : "";
};
const infoId = ref<string>();
const infoSession = computed(() => props.sessions.find(session => session.id === infoId.value));
/**
 * The list's keys, on a session's title: ↑ ↓ Home End move, Shift+↑ ↓ select
 * a range, Space ticks it, Enter opens it, F2 renames, Delete (⌘⌫ on a Mac)
 * archives it -- or, for one already archived, asks to delete it.
 */
function rowKeydown(event: KeyboardEvent, session: Session) {
  const own = event.currentTarget as HTMLElement,
    table = own.closest(".sessions-table") ?? document;
  if (moveInList(event, table, ".sessions-title")) return;
  if (event.shiftKey && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
    event.preventDefault();
    const ids = visibleIds.value,
      next = ids[ids.indexOf(session.id) + (event.key === "ArrowDown" ? 1 : -1)];
    if (!next) return;
    if (!checkedSet.value.has(session.id)) check(session, { shiftKey: false });
    checkedIds.value = selectRange(ids, checkedIds.value, next, lastChecked ?? session.id);
    table.querySelectorAll<HTMLElement>(".sessions-title")[ids.indexOf(next)]?.focus();
    return;
  }
  if (event.key === " ") {
    event.preventDefault();
    check(session, event);
    void keepInView(event);
    return;
  }
  if (isRename(event)) {
    event.preventDefault();
    emit("renameRequest", session.id);
    return;
  }
  if (!isRemove(event)) return;
  event.preventDefault();
  if (isSessionArchived(session) || isEphemeralSession(session)) {
    if (isBrain(session.id)) emit("deleteSessions", [session]);
    else if (!busy(session.id)) mores.get(session.id)?.ask("delete");
    return;
  }
  if (props.archiveSupported && !busy(session.id)) emit("archiveSession", session, true);
}
/** Find, here, is this page's search. */
const searchInput = ref<HTMLInputElement>();
function pageKeydown(event: KeyboardEvent) {
  if (!matches(event, CHORDS.find) || document.querySelector('[aria-modal="true"]')) return;
  event.preventDefault();
  searchInput.value?.focus();
  searchInput.value?.select();
}
onMounted(() => document.addEventListener("keydown", pageKeydown));
onBeforeUnmount(() => document.removeEventListener("keydown", pageKeydown));
const busySessions = computed(() => [...props.archiveBusyIds, ...props.deleteBusyIds]);
type Entry = (typeof filtered.value)[number];
const entryId = (entry: Entry) => entry.session.id;
/** Why there is no mark, where the word alone leaves it open. */
const stateHint = (session: Session) => {
  const hint = STATE_HINT[sessionState(session)];
  return hint && t(hint);
};
/** What is being done to a session, in place of its status. */
const doing = (session: Session) =>
  props.deleteBusyIds.includes(session.id)
    ? t("Deleting…")
    : props.archiveBusyIds.includes(session.id)
      ? t(isSessionArchived(session) ? "Restoring…" : "Archiving…")
      : "";

function relative(at?: string | null) {
  const time = Date.parse(at ?? "");
  if (!Number.isFinite(time)) return t("Not run yet");
  const minutes = Math.round((Date.now() - time) / 60000);
  if (minutes < 1) return t("just now");
  if (minutes < 60) return t("{n} min ago", { n: minutes });
  const hours = Math.round(minutes / 60);
  if (hours < 24) return t("{n} h ago", { n: hours });
  return t("{n} d ago", { n: Math.round(hours / 24) });
}
</script>

<template>
  <PageShell named-above :title="t('All sessions')" :subtitle="counted" @back="emit('back')">
    <template #actions
      ><ActionButton class="secondary-button" :busy="sessionsLoading" @click="emit('refreshSessions')">
        <Icon name="refresh" :size="14" />{{ t("Refresh") }}
      </ActionButton></template
    >
    <div class="sessions-page">
      <div class="sessions-toolbar">
        <div class="sessions-search field-box">
          <Icon name="search" :size="15" /><input
            ref="searchInput"
            v-model="query"
            type="search"
            :aria-label="t('Search all sessions')"
            @keydown.down.prevent="
              ($event.currentTarget as HTMLElement)
                .closest('.sessions-page, body')
                ?.querySelector<HTMLElement>('.sessions-title')
                ?.focus()
            "
            :placeholder="t('Find a session…')"
          /><button
            v-if="query"
            type="button"
            class="icon-button"
            :aria-label="t('Clear the search')"
            :title="t('Clear the search')"
            @click="clearSearch"
          >
            <Icon name="close" :size="14" />
          </button>
        </div>
        <div class="sessions-segments" role="group" :aria-label="t('Filter sessions by archive state')">
          <button
            v-for="entry in ['current', 'archived', 'all'] as const"
            :key="entry"
            type="button"
            :class="{ selected: archive === entry }"
            :aria-pressed="archive === entry"
            @click="archive = entry"
          >
            {{
              t(entry === "current" ? "Current sessions" : entry === "archived" ? "Archived sessions" : "All sessions")
            }}
          </button>
        </div>
      </div>
      <div class="sessions-filters">
        <select v-model="workspaceId" :aria-label="t('Filter sessions by workspace')">
          <option value="">{{ t("All workspaces") }}</option>
          <option v-for="workspace in workspaces" :key="workspace.id" :value="workspace.id">
            {{ workspace.name }}
          </option>
        </select>
        <select v-model="provider" :aria-label="t('Filter sessions by provider')">
          <option value="">{{ t("All providers") }}</option>
          <option v-for="entry in PROVIDER_KINDS" :key="entry" :value="entry">
            {{ entry === "terminal" ? t("Terminal") : providerLabel(entry) }}
          </option>
        </select>
        <select v-model="status" :aria-label="t('Filter sessions by status')">
          <option value="">{{ t("All statuses") }}</option>
          <option v-for="entry in statuses" :key="entry" :value="entry">{{ t(STATE_LABEL[entry]) }}</option>
        </select>
        <select v-model="ephemeral" :aria-label="t('Filter temporary windows')">
          <option value="all">{{ t("Permanent and temporary") }}</option>
          <option value="only">{{ t("Only temporary windows") }}</option>
          <option value="hidden">{{ t("Hide temporary windows") }}</option>
        </select>
        <button v-if="hasFilters" class="text-button" @click="clearFilters">{{ t("Clear session filters") }}</button>
      </div>

      <div
        ref="table"
        :class="['sessions-table', { 'has-bar': checked.length || bulk }]"
        role="table"
        :aria-label="t('All sessions')"
        :aria-busy="sessionsLoading"
      >
        <div class="sessions-row head" role="row">
          <span role="columnheader"
            ><label class="sessions-check"
              ><input
                type="checkbox"
                :checked="allChecked"
                :indeterminate="checked.length > 0 && !allChecked"
                :aria-label="t(allChecked ? 'Select none' : 'Select all')"
                @change="checkAll" /></label
          ></span>
          <span role="columnheader">{{ t("Session") }}</span><span role="columnheader">{{ t("Workspace") }}</span
          ><span role="columnheader">{{ t("Status") }}</span
          ><span role="columnheader">{{ t("Updated") }}</span
          ><span role="columnheader" />
        </div>
        <LeavingRows :rows="filtered" :row-key="entryId" :busy="busySessions" v-slot="{ row: entry, leaving }"
          ><div
            v-leaving="leaving"
            :data-row-session="entry.session.id"
            role="row"
            :class="[
              'sessions-row',
              {
                checked: checkedSet.has(entry.session.id),
                current: entry.session.id === selectedSessionId,
                highlight: entry.session.id === highlightId,
                busy: leaving || busy(entry.session.id),
              },
            ]"
            data-menu-row
          >
            <span role="cell"
              ><label class="sessions-check"
                ><input
                  type="checkbox"
                  :checked="checkedSet.has(entry.session.id)"
                  :aria-label="t('Select {session}', { session: entry.session.title })"
                  @click="
                    check(entry.session, $event);
                    keepInView($event);
                  " /></label
            ></span>
            <button
              role="cell"
              type="button"
              class="sessions-title"
              data-menu-focus
              @click="emit('openSession', entry.session)"
              @keydown="rowKeydown($event, entry.session)"
            >
              <ProviderIcon :provider="entry.session.provider" :size="15" />
              <span
                ><strong>{{ entry.session.title }}</strong
                ><small
                  >{{ entry.session.provider === "terminal" ? t("Terminal") : providerLabel(entry.session.provider)
                  }}<template v-if="ticketMarks.get(entry.session.id)">
                    ·
                    <span :class="['session-ticket-mark', ticketMarks.get(entry.session.id)!.role]"
                      >{{ ticketMarks.get(entry.session.id)!.ticket_key
                      }}{{
                        ticketMarks.get(entry.session.id)!.role === "reviewer"
                          ? ` · ${t("Review session")}`
                          : ticketMarks.get(entry.session.id)!.role === "verifier"
                            ? ` · ${t("Acceptance session")}`
                            : ""
                      }}{{ onMachine(entry.session) && ` · ${onMachine(entry.session)}` }}</span
                    ></template
                  ><template v-if="isEphemeralSession(entry.session)"> · {{ t("Temporary") }}</template
                  ><template v-if="isSessionArchived(entry.session)"> · {{ t("Archived") }}</template></small
                ><small v-if="entry.session.preview" class="session-row-preview">{{
                  entry.session.preview
                }}</small></span
              >
            </button>
            <span role="cell" class="sessions-muted">{{ entry.workspace?.name ?? "—" }}</span>
            <span role="cell"
              ><span v-if="doing(entry.session)" class="status-pill"
                ><Spinner :size="11" />{{ doing(entry.session) }}</span
              ><span v-else-if="onMachine(entry.session)" class="status-pill">{{ t("On another machine") }}</span
              ><span v-else :class="['status-pill', sessionState(entry.session)]" :title="stateHint(entry.session)"
                ><SessionBadge inline :session="entry.session" />{{ t(STATE_LABEL[sessionState(entry.session)]) }}</span
              ></span
            >
            <span role="cell" class="sessions-muted">{{ relative(entry.session.updated_at) }}</span>
            <span role="cell"
              ><RowMore
                :ref="more => recordMore(entry.session.id, more)"
                class="icon-button"
                :items="() => menuItems(entry.session)"
                :label="entry.session.title"
                :button-label="t('Session actions for {session}', { session: entry.session.title })"
                :size="16"
            /></span></div
        ></LeavingRows>
        <Skeleton v-if="!sessions.length && !known" kind="rows" :count="6" :label="t('Loading sessions…')" />
        <div v-else-if="!filtered.length" class="sessions-empty">
          <p role="status">{{ t(emptyText) }}</p>
          <button ref="emptyAction" type="button" class="secondary-button" @click="nextStep.run">
            <Icon v-if="nextStep.icon" :name="nextStep.icon" :size="14" />{{ t(nextStep.label) }}
          </button>
        </div>
      </div>

      <!-- After the list, so that it pushes no row aside as it comes and covers none at the end. -->
      <div
        v-if="checked.length || bulk"
        ref="bulkBar"
        class="sessions-bulk"
        role="toolbar"
        :aria-label="t('Selected sessions')"
      >
        <strong v-if="bulk" class="sessions-bulk-running" role="status"
          ><Spinner :size="13" />{{ t(BULK_LABELS[bulk.kind], { count: bulk.ids.length }) }}</strong
        >
        <strong v-else>{{ t("{count} selected", { count: checked.length }) }}</strong>
        <button class="text-button" :disabled="!!bulk" @click="invert">{{ t("Invert selection") }}</button>
        <span class="flex-spacer" />
        <div v-if="confirmBulkDelete" v-confirm-bar class="sessions-bulk-confirm">
          <span class="sessions-bulk-warning">{{
            t("Delete {count} sessions? Their records and conversations are removed and cannot be restored.", {
              count: toDelete.length,
            })
          }}</span>
          <button class="small-button" data-cancel :disabled="!!bulk" @click="cancelBulkDelete">
            {{ t("Cancel") }}
          </button>
          <ActionButton class="small-button danger" :busy="!!bulk" :busy-label="t('Deleting…')" @click="bulkDelete">{{
            t("Delete permanently")
          }}</ActionButton>
        </div>
        <template v-else>
          <button
            class="small-button"
            :disabled="!archiveSupported || !!bulk || !toArchive.length"
            @click="bulkArchive(true)"
          >
            <Icon name="archive" :size="13" />{{ t("Archive") }}
          </button>
          <button
            class="small-button"
            :disabled="!archiveSupported || !!bulk || !toRestore.length"
            @click="bulkArchive(false)"
          >
            <Icon name="restore" :size="13" />{{ t("Restore") }}
          </button>
          <button
            ref="deleteButton"
            class="small-button danger"
            :disabled="!!bulk || !toDelete.length"
            :title="t('Only archived or temporary sessions can be deleted.')"
            @click="confirmBulkDelete = true"
          >
            {{ t("Delete") }}
          </button>
        </template>
      </div>

      <Teleport to="body"
        ><SessionRunInfo v-if="infoSession" :session="infoSession" @close="infoId = undefined"
      /></Teleport>
    </div>
  </PageShell>
</template>

<style scoped>
.sessions-page {
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
}
.sessions-toolbar {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-3);
  align-items: center;
}
.sessions-search {
  flex: 1;
  min-width: 220px;
  display: flex;
  align-items: center;
  gap: 8px;
  height: 38px;
  padding: 0 12px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--surface);
  color: var(--muted);
}
.sessions-search input {
  flex: 1;
  min-width: 0;
  border: 0;
  background: none;
  font-size: var(--text-md);
  color: var(--ink);
}
.sessions-segments {
  display: inline-flex;
  padding: 3px;
  border-radius: var(--radius-md);
  background: var(--fill);
}
.sessions-segments button {
  min-height: 30px;
  padding: 0 12px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  color: var(--ink-soft);
  font-size: var(--text-sm);
  cursor: pointer;
}
.sessions-segments button.selected {
  background: var(--surface);
  color: var(--ink);
  box-shadow: var(--shadow-sm);
  font-weight: 600;
}
.sessions-filters {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
  align-items: center;
}
.sessions-filters select {
  height: 32px;
  min-width: 0;
  max-width: 200px;
  padding: 0 10px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--surface);
  color: var(--ink-soft);
  font-size: var(--text-sm);
}
/* The browser's own, blue and unlike any other here. */
.sessions-search input::-webkit-search-cancel-button {
  display: none;
}
.sessions-search > .icon-button {
  position: relative;
  margin-right: -6px;
}
/* Held at the bottom of the window while there are rows below it. */
.sessions-bulk {
  position: sticky;
  z-index: 1;
  /* Into the page's own padding: 8px from its edge. */
  bottom: -16px;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-2);
  padding: 8px 12px;
  border-radius: var(--radius-md);
  background: var(--accent-soft);
  box-shadow: var(--shadow-md);
  font-size: var(--text-sm);
  color: var(--accent-ink);
}
/* What is scrolled to, by a key or a tick, stops clear of the bar. */
.sessions-table.has-bar :is(.sessions-row, .sessions-title, input, .icon-button) {
  scroll-margin-bottom: 64px;
}
.sessions-bulk-running {
  display: inline-flex;
  align-items: center;
  gap: var(--space-2);
}
.sessions-bulk-confirm {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: var(--space-2);
}
.sessions-bulk-warning {
  color: var(--danger-ink);
}
.sessions-table {
  border-radius: var(--radius-lg);
  background: var(--surface);
  box-shadow: var(--shadow-card);
  overflow: hidden;
}
.sessions-row {
  display: grid;
  grid-template-columns: 40px minmax(0, 2.4fr) minmax(0, 1fr) 120px 110px 44px;
  align-items: center;
  gap: var(--space-2);
  min-height: 52px;
  padding: 0 var(--space-2) 0 var(--space-3);
  border-bottom: 1px solid var(--border);
  font-size: var(--text-sm);
}
.sessions-row:last-of-type {
  border-bottom: 0;
}
.sessions-row.head {
  min-height: 38px;
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--muted);
  background: var(--sunken);
}
.sessions-row:not(.head):hover,
.sessions-row[data-menu-open] {
  background: var(--sunken);
}
.sessions-row.checked {
  background: var(--accent-soft);
}
.sessions-row.highlight {
  box-shadow: inset 3px 0 0 var(--accent);
}
.sessions-row.busy {
  opacity: 0.55;
}
.sessions-row input[type="checkbox"] {
  width: 16px;
  height: 16px;
  cursor: pointer;
}
.sessions-title {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  /* Room at the sides for the focus ring, taken from the gap. */
  margin: 0 -5px;
  padding: 6px 5px;
  border-radius: var(--radius-sm);
  border: 0;
  background: none;
  text-align: left;
  cursor: pointer;
  color: inherit;
}
.sessions-title > span {
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.sessions-title strong {
  font-weight: 600;
  color: var(--ink);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.sessions-title small {
  font-size: var(--text-xs);
  color: var(--muted);
}
/* The row leaves no room for the ring outside; the table would cut it off. */
.sessions-title:focus-visible {
  outline-offset: -2px;
}
.sessions-title:hover strong {
  color: var(--accent-ink);
}
.sessions-row.current .sessions-title strong {
  color: var(--accent-ink);
}
.sessions-muted {
  color: var(--ink-soft);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.status-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 8px;
  border-radius: var(--radius-full);
  background: var(--fill);
  color: var(--ink-soft);
  font-size: var(--text-xs);
}
.status-pill.waiting {
  background: var(--warn-soft);
  color: var(--warn-ink);
}
.status-pill.failed {
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.sessions-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-3);
  padding: var(--space-6);
  text-align: center;
  color: var(--muted);
  font-size: var(--text-sm);
}
.session-ticket-mark.reviewer,
.session-ticket-mark.verifier {
  color: var(--violet);
  font-weight: 500;
}
@media (max-width: 760px) {
  .sessions-row {
    grid-template-columns: 40px minmax(0, 1fr) auto 40px;
    padding-left: 0;
  }
  .sessions-row.head {
    min-height: 40px;
  }
  .sessions-check {
    display: grid;
    place-items: center;
    height: 40px;
  }
  .sessions-row > :nth-child(3),
  .sessions-row > :nth-child(5) {
    display: none;
  }
  .sessions-row {
    min-height: 60px;
  }
  /* 40px to a finger, whatever it looks like. */
  .sessions-search > .icon-button::after {
    content: "";
    position: absolute;
    inset: -6px;
  }
  .sessions-bulk {
    bottom: -8px;
  }
  .sessions-empty button {
    min-height: 40px;
  }
  .sessions-table.has-bar :is(.sessions-row, .sessions-title, input, .icon-button) {
    scroll-margin-bottom: 104px;
  }
  .sessions-filters select {
    flex: 1 1 140px;
    max-width: none;
    height: 40px;
  }
}
.session-row-preview {
  display: block;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--muted);
}
</style>
