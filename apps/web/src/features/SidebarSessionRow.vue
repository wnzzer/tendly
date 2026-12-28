<script setup lang="ts">
import { computed, nextTick, ref } from "vue";
import type { Session } from "@tendly/protocol";
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";
import { isRemove, isRename } from "./shortcuts";
import { providerLabel } from "./api";
import { isEphemeralSession, isSessionArchived } from "./session-list";
import { workspaceSessionPane } from "./workspace-groups";
import Icon from "./Icon.vue";
import Spinner from "./Spinner.vue";
import RowMore from "./RowMore.vue";
import { sessionMenu } from "./session-menu";
import SessionRunInfo from "./SessionRunInfo.vue";
import ProviderIcon from "./ProviderIcon.vue";
import { isBrain, ticketMarks } from "./orchestrator";
import { standInMachine } from "./ticket-remote";
import { STATE_HINT, STATE_LABEL, sessionState, type SessionState } from "./session-badge";
import SessionBadge from "./SessionBadge.vue";

const props = withDefaults(
  defineProps<{
    session: Session;
    selected?: boolean;
    workspaceName?: string;
    archiveSupported?: boolean;
    archiveBusy?: boolean;
    keepBusy?: boolean;
    deleteBusy?: boolean;
    /** Shown with a checkbox, for acting on several sessions at once. */
    selectable?: boolean;
    checked?: boolean;
  }>(),
  {
    selected: false,
    archiveSupported: false,
    archiveBusy: false,
    keepBusy: false,
    deleteBusy: false,
    selectable: false,
    checked: false,
  },
);
const emit = defineEmits<{
  open: [session: Session];
  check: [session: Session, range: boolean];
  delete: [session: Session];
  environment: [id: string];
  rename: [session: Session, title: string];
  archive: [session: Session, archived: boolean];
  keep: [session: Session];
}>();
const { t } = useI18n();
const showInfo = ref(false);
const more = ref<InstanceType<typeof RowMore>>();
const menuItems = () =>
  sessionMenu(
    props.session,
    {
      open: () => emit("open", props.session),
      info: () => (showInfo.value = true),
      rename: beginRename,
      // A stand-in runs nothing here to give an environment.
      environment: elsewhere.value === undefined ? () => emit("environment", props.session.id) : undefined,
      keep: () => emit("keep", props.session),
      archive: archiveSession,
      remove: () => emit("delete", props.session),
      brain: isBrain(props.session.id),
      archiveSupported: props.archiveSupported,
      archiveBusy: props.archiveBusy,
      keepBusy: props.keepBusy,
      deleteBusy: props.deleteBusy,
    },
    t,
  );
/** The ticket this session works for: the key, and for a reviewer or verifier its part, so it is not taken for the worker. */
const ticketMark = computed(() => {
  const mark = ticketMarks.value.get(props.session.id);
  if (!mark) return undefined;
  const part = { worker: "", reviewer: t("Review session"), verifier: t("Acceptance session") }[mark.role];
  return {
    role: mark.role,
    text: [mark.ticket_key, part, mark.machine && standInMachine(mark, t)].filter(Boolean).join(" · "),
  };
});
/** The machine its worker is really on, of a session that only stands in for it. */
const elsewhere = computed(() => {
  const mark = ticketMarks.value.get(props.session.id);
  return mark?.machine ? standInMachine(mark, t) : undefined;
});
const asleep = computed(() => props.session.status === "stopped" && !!props.session.stop_reason);
const state = computed(() => sessionState(props.session));
const reviewerStatus = computed(() => {
  if (ticketMark.value?.role !== "reviewer") return undefined;
  if (asleep.value) {
    return { tone: "idle", label: t("Asleep"), tip: props.session.stop_reason || t("Asleep") };
  }
  const tones: Record<SessionState, string> = {
    working: "review",
    starting: "run",
    waiting: "wait",
    failed: "danger",
    stopped: "idle",
    idle: "idle",
    open: "idle",
  };
  const entry = {
    tone: tones[state.value],
    label: t(state.value === "working" ? "Reviewing" : STATE_LABEL[state.value]),
  };
  return { ...entry, tip: props.session.error || props.session.stop_reason || entry.label };
});
const statusTip = computed(() =>
  elsewhere.value !== undefined
    ? t("Runs on {machine}; opens its ticket", { machine: elsewhere.value })
    : asleep.value
      ? `${t("Asleep")}\n${props.session.stop_reason}`
      : props.session.error
        ? `${t(STATE_LABEL[state.value])}\n${props.session.error}`
        : t(STATE_HINT[state.value] ?? STATE_LABEL[state.value]),
);
const renaming = ref(false),
  titleDraft = ref(props.session.title),
  renameInput = ref<HTMLInputElement>();

/**
 * The provider icon already sits next to the title, so repeating "Claude Code"
 * here said nothing. Inside a workspace group the parent names the workspace,
 * leaving last-activity as the one genuinely useful detail for the row.
 */
const lastActive = computed(() => {
  const at = Date.parse(props.session.updated_at ?? "");
  if (!Number.isFinite(at)) return t("Not run yet");
  const minutes = Math.round((Date.now() - at) / 60000);
  if (minutes < 1) return t("just now");
  if (minutes < 60) return t("{n} min ago", { n: minutes });
  const hours = Math.round(minutes / 60);
  if (hours < 24) return t("{n} h ago", { n: hours });
  return t("{n} d ago", { n: Math.round(hours / 24) });
});
function dragSession(event: DragEvent) {
  event.dataTransfer?.setData("application/tendly-pane", JSON.stringify(workspaceSessionPane(props.session)));
  if (event.dataTransfer) event.dataTransfer.effectAllowed = "copyMove";
}
function archiveSession() {
  if (!props.archiveSupported || props.archiveBusy) return;
  emit("archive", props.session, !isSessionArchived(props.session));
}
/**
 * Archiving, one gesture away. On a pointer it is a button beside ···; on a
 * touch screen the row slides left to show it, as phone lists do. Neither asks
 * first: archiving only hides the row, and the notice it leaves can undo it.
 */
const SWIPE_ACTION = 84;
const swipe = ref(0),
  swiping = ref(false),
  revealed = ref(false);
let touch: { x: number; y: number; from: number; decided: boolean } | undefined;
function touchStart(event: TouchEvent) {
  if (!props.archiveSupported || renaming.value || event.touches.length !== 1) return;
  const point = event.touches[0]!;
  touch = { x: point.clientX, y: point.clientY, from: revealed.value ? -SWIPE_ACTION : 0, decided: false };
}
function touchMove(event: TouchEvent) {
  if (!touch) return;
  const point = event.touches[0]!,
    dx = point.clientX - touch.x,
    dy = point.clientY - touch.y;
  // A scroll is a scroll: the row only follows a mostly sideways drag.
  if (!touch.decided) {
    if (Math.abs(dx) < 8 && Math.abs(dy) < 8) return;
    if (Math.abs(dy) > Math.abs(dx)) {
      touch = undefined;
      return;
    }
    touch.decided = true;
    swiping.value = true;
  }
  swipe.value = Math.max(-SWIPE_ACTION * 1.25, Math.min(0, touch.from + dx));
}
function touchEnd() {
  if (!touch) return;
  const moved = touch.decided;
  touch = undefined;
  swiping.value = false;
  if (!moved) return;
  revealed.value = swipe.value < -SWIPE_ACTION / 2;
  swipe.value = revealed.value ? -SWIPE_ACTION : 0;
}
function closeSwipe() {
  revealed.value = false;
  swipe.value = 0;
}
/** A tap on a row that is slid open closes it rather than opening the session. */
function openRow() {
  if (revealed.value) {
    closeSwipe();
    return;
  }
  emit("open", props.session);
}
function archiveFromRow() {
  closeSwipe();
  archiveSession();
}
/**
 * The list's keys: ↑ ↓ Home End move between sessions, F2 renames, Delete
 * (⌘⌫ on a Mac) archives -- or, for one already archived, asks to delete it
 * -- and Space ticks it while choosing several.
 */
function rowKeydown(event: KeyboardEvent) {
  const rows = Array.from(
    (event.currentTarget as HTMLElement)
      .closest(".workspace-sidebar")
      ?.querySelectorAll<HTMLElement>("[data-sidebar-row-focus]") ?? [],
  );
  const index = rows.indexOf(event.currentTarget as HTMLElement);
  const move =
    event.key === "ArrowDown"
      ? index + 1
      : event.key === "ArrowUp"
        ? index - 1
        : event.key === "Home"
          ? 0
          : event.key === "End"
            ? rows.length - 1
            : undefined;
  if (
    move !== undefined &&
    !event.altKey &&
    !event.metaKey &&
    !event.ctrlKey &&
    !(props.selectable && event.shiftKey)
  ) {
    event.preventDefault();
    rows[Math.max(0, Math.min(rows.length - 1, move))]?.focus();
    return;
  }
  // Choosing several, Shift+↑ ↓ extends the choice as Shift+click does.
  if (props.selectable && event.shiftKey && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
    event.preventDefault();
    const next = rows[index + (event.key === "ArrowDown" ? 1 : -1)];
    if (!next) return;
    if (!props.checked) emit("check", props.session, false);
    next.focus();
    next
      .closest(".sidebar-session-row")
      ?.querySelector<HTMLInputElement>("input[type=checkbox]")
      ?.dispatchEvent(new MouseEvent("click", { shiftKey: true, bubbles: true, cancelable: true }));
    return;
  }
  if (isRename(event)) {
    event.preventDefault();
    beginRename();
    return;
  }
  if (event.key === " " && props.selectable) {
    event.preventDefault();
    emit("check", props.session, event.shiftKey);
    return;
  }
  if (!isRemove(event)) return;
  event.preventDefault();
  if (isSessionArchived(props.session)) {
    if (isBrain(props.session.id)) emit("delete", props.session);
    else if (!props.deleteBusy) more.value?.ask("delete");
    return;
  }
  if (!props.archiveSupported || props.archiveBusy) return;
  // The row leaves the list, so the next one takes the focus.
  (rows[index + 1] ?? rows[index - 1])?.focus();
  archiveFromRow();
}
function beginRename() {
  titleDraft.value = props.session.title;
  renaming.value = true;
  void nextTick(() => {
    renameInput.value?.focus();
    renameInput.value?.select();
  });
}
const rowButton = ref<HTMLButtonElement>();
/** Either way out of the name goes back to the row, where F2 came from. */
function cancelRename() {
  renaming.value = false;
  titleDraft.value = props.session.title;
  void nextTick(() => rowButton.value?.focus());
}
function submitRename() {
  const title = titleDraft.value.trim();
  if (!title) {
    renameInput.value?.focus();
    return;
  }
  renaming.value = false;
  emit("rename", props.session, title);
  void nextTick(() => rowButton.value?.focus());
}
</script>

<template>
  <li
    class="sidebar-session-row"
    :class="{
      selected,
      checked,
      archived: isSessionArchived(session),
      swiped: swipe !== 0,
      reviewer: ticketMark?.role === 'reviewer',
      leaving: archiveBusy || deleteBusy,
    }"
    :aria-busy="archiveBusy || deleteBusy || undefined"
    :data-sidebar-session-id="session.id"
    data-menu-row
  >
    <button
      v-if="archiveSupported"
      type="button"
      class="session-swipe-action"
      :tabindex="revealed ? 0 : -1"
      :aria-hidden="!revealed"
      :disabled="archiveBusy"
      @click="archiveFromRow"
    >
      <Icon :name="isSessionArchived(session) ? 'restore' : 'archive'" :size="17" />{{
        t(isSessionArchived(session) ? "Restore" : "Archive")
      }}
    </button>
    <div
      class="sidebar-session-main"
      :class="{ 'is-swiping': swiping }"
      :style="swipe ? { transform: `translateX(${swipe}px)` } : undefined"
      @touchstart.passive="touchStart"
      @touchmove.passive="touchMove"
      @touchend="touchEnd"
      @touchcancel="touchEnd"
    >
      <label v-if="selectable" class="sidebar-session-check" :title="t('Select session')" @click.stop
        ><input
          type="checkbox"
          :checked="checked"
          :aria-label="t('Select {session}', { session: session.title })"
          @click.prevent="emit('check', session, $event.shiftKey)"
      /></label>
      <button
        ref="rowButton"
        class="workspace-session"
        data-sidebar-row-focus
        data-menu-focus
        :class="{ active: selected }"
        @keydown="rowKeydown"
        :aria-current="selected ? 'true' : undefined"
        :title="`${session.title}${ticketMark ? ` (${ticketMark.text})` : ''}\n${workspaceName ? `${workspaceName} · ` : ''}${providerLabel(session.provider)} · ${statusTip}`"
        draggable="true"
        @dragstart="dragSession"
        @click="openRow"
      >
        <span
          :class="[
            'workspace-session-provider',
            session.provider,
            { brain: isBrain(session.id), off: state === 'stopped' },
          ]"
          ><Icon v-if="isBrain(session.id)" name="superAgent" :size="14" /><ProviderIcon
            v-else
            :provider="session.provider"
            :size="14"
          /><SessionBadge :session="session" />
        </span>
        <span class="workspace-session-text"
          ><strong class="workspace-session-title">{{ session.title }}</strong
          ><small v-if="asleep || session.preview" class="workspace-session-preview">{{
            asleep ? t("Asleep") : session.preview
          }}</small></span
        >
        <!-- At rest a row says only what needs saying: the client's icon
             carries the state as a corner badge. When it was last active
             shows with the row's actions, on hover. -->
        <small class="workspace-session-meta"
          ><Spinner v-if="archiveBusy || deleteBusy" :size="11" /><Icon
            v-if="isSessionArchived(session)"
            name="archive"
            :size="11"
            :aria-label="t('Archived session')"
          /><span v-if="ticketMark" :class="['session-ticket-mark', ticketMark.role]">{{ ticketMark.text }}</span
          ><span
            v-if="reviewerStatus"
            :class="['session-reviewer-status', reviewerStatus.tone]"
            :title="reviewerStatus.tip"
            >{{ reviewerStatus.label }}</span
          ><span v-if="isEphemeralSession(session)" class="session-temporary-badge">{{ t("Temporary") }}</span
          ><span v-if="workspaceName" class="workspace-session-when">{{ workspaceName }}</span></small
        >
      </button>
      <div class="sidebar-session-actions">
        <small class="session-last-active">{{ lastActive }}</small>
        <button
          v-if="archiveSupported"
          class="icon-button session-archive-quick"
          :disabled="archiveBusy"
          :aria-label="
            t(isSessionArchived(session) ? 'Restore {session}' : 'Archive {session}', { session: session.title })
          "
          :title="
            t(
              isSessionArchived(session)
                ? 'Restore this session to its workspace list.'
                : 'Archive hides this session from workspace lists without stopping it.',
            )
          "
          @click.stop="archiveSession"
        >
          <Icon :name="isSessionArchived(session) ? 'restore' : 'archive'" :size="14" />
        </button>
        <RowMore
          ref="more"
          class="icon-button session-more-button"
          :items="menuItems"
          :label="session.title"
          :button-label="t('Session actions for {session}', { session: session.title })"
        />
      </div>
    </div>
    <form
      v-if="renaming"
      class="sidebar-session-rename field-box"
      @submit.prevent="submitRename"
      @keydown.esc.prevent.stop="isComposingKey($event) || cancelRename()"
    >
      <input
        ref="renameInput"
        v-model="titleDraft"
        :aria-label="t('Session title')"
        :placeholder="t('Session title')"
        maxlength="200"
      />
      <button type="submit" :aria-label="t('Save session name')" :title="t('Save session name')">
        <Icon name="check" :size="12" />
      </button>
      <button type="button" :aria-label="t('Cancel rename')" :title="t('Cancel rename')" @click="cancelRename">
        <Icon name="close" :size="12" />
      </button>
    </form>
    <Teleport to="body"><SessionRunInfo v-if="showInfo" :session="session" @close="showInfo = false" /></Teleport>
  </li>
</template>

<style scoped>
/* A row's ground is one solid tone (--row-bg), so the actions that slide in
   over its end on hover can fade into it without the title showing through. */
.sidebar-session-row {
  --row-bg: transparent;
  --row-fade: var(--sunken);
  min-width: 0;
  list-style: none;
  scroll-margin-block: 14px;
  border-radius: var(--radius-sm);
}
.sidebar-session-row:hover,
.sidebar-session-row:focus-within,
.sidebar-session-row[data-menu-open] {
  --row-bg: var(--fill);
  --row-fade: var(--fill);
}
.sidebar-session-row.selected {
  --row-bg: var(--row-selected);
  --row-fade: var(--row-selected);
}
.sidebar-session-main {
  position: relative;
  display: flex;
  align-items: center;
  min-width: 0;
  border-radius: var(--radius-sm);
  background: var(--row-bg);
  transition:
    background var(--duration-fast),
    opacity var(--duration-normal) var(--ease-out);
}
/* On its way out (archived or deleted): it dims while asked for, and goes when it is done. */
.leaving > .sidebar-session-main {
  opacity: 0.5;
}
.workspace-session {
  display: flex;
  align-items: center;
  gap: 8px;
  flex: 1;
  min-width: 0;
  min-height: var(--sidebar-row);
  border: 0;
  border-radius: var(--radius-sm);
  padding: 0 8px;
  margin: 0;
  background: none;
  text-align: left;
}
.workspace-session-provider {
  /* The state badge is cut out of the icon by the row's own ground (see StatusBadge). */
  --badge-ground: var(--row-fade);
  position: relative;
  isolation: isolate;
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 16px;
  color: var(--muted);
}
.workspace-session-provider.brain {
  color: var(--accent);
}
/* Stopped wears no mark; its icon steps back, so it is not taken for one that only finished its turn. */
.workspace-session-provider.off > svg {
  opacity: 0.45;
}
.workspace-session-title {
  flex: 1;
  min-width: 0;
  font-size: var(--text-sm);
  font-weight: 400;
  color: var(--ink-soft);
  line-height: 18px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.workspace-session:hover .workspace-session-title {
  color: var(--ink);
}
.workspace-session.active .workspace-session-title {
  color: var(--ink);
  font-weight: 500;
}
.workspace-session-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: none;
  max-width: 45%;
  font-size: var(--text-xs);
  line-height: 16px;
  color: var(--faint);
  white-space: nowrap;
}
.workspace-session-meta:empty {
  display: none;
}
.workspace-session-when {
  overflow: hidden;
  text-overflow: ellipsis;
}
.workspace-session-meta > svg {
  flex: none;
  color: var(--faint);
}
.sidebar-session-actions {
  position: absolute;
  right: 0;
  top: 0;
  bottom: 0;
  display: flex;
  align-items: center;
  gap: 1px;
  padding: 0 3px 0 16px;
  opacity: 0;
  /* Never in the row's way: only its buttons, once shown, take a click; the
     time and the fade before them belong to the row beneath. */
  pointer-events: none;
  border-radius: 0 var(--radius-sm) var(--radius-sm) 0;
  background: linear-gradient(90deg, transparent, var(--row-fade) 14px);
}
.sidebar-session-row:hover .sidebar-session-actions,
.sidebar-session-main:focus-within .sidebar-session-actions,
.sidebar-session-row[data-menu-open] .sidebar-session-actions {
  opacity: 1;
}
.sidebar-session-row:hover .sidebar-session-actions > .icon-button,
.sidebar-session-main:focus-within .sidebar-session-actions > .icon-button,
.sidebar-session-row[data-menu-open] .sidebar-session-actions > .icon-button {
  pointer-events: auto;
}
.sidebar-session-row:hover .workspace-session-meta,
.sidebar-session-main:focus-within .workspace-session-meta {
  visibility: hidden;
}
.session-last-active {
  margin-right: 3px;
  font-size: var(--text-xs);
  color: var(--faint);
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.sidebar-session-actions > .icon-button {
  width: 24px;
  height: 24px;
  padding: 4px;
  color: var(--muted);
}
.sidebar-session-actions > .icon-button:hover {
  background: var(--fill-hover);
  color: var(--ink);
}
.sidebar-session-check {
  display: grid;
  place-items: center;
  flex: none;
  width: 20px;
  height: 28px;
  cursor: pointer;
}
.sidebar-session-check > input {
  width: 12px;
  height: 12px;
  margin: 0;
  accent-color: var(--teal);
  cursor: pointer;
}
.sidebar-session-row.checked > .sidebar-session-main > .workspace-session {
  background: var(--accent-soft);
}
.session-more-button[aria-expanded="true"] {
  color: var(--ink);
  background: var(--fill-hover);
}
.session-ticket-mark {
  flex: none;
  color: var(--faint);
  font-size: var(--text-xs);
}
/* A reviewer or verifier reads apart from a worker's plain key. */
.session-ticket-mark.reviewer,
.session-ticket-mark.verifier {
  padding: 0 5px;
  border-radius: var(--radius-xs);
  background: var(--violet-soft);
  color: var(--violet);
  font-weight: 500;
}
.session-reviewer-status {
  flex: none;
  font-size: var(--text-xs);
  color: var(--muted);
}
.session-reviewer-status.review {
  color: var(--violet);
  font-weight: 500;
}
.session-reviewer-status.run {
  color: var(--accent-ink);
}
.session-reviewer-status.wait {
  color: var(--warn-ink);
  font-weight: 500;
}
.session-reviewer-status.danger {
  color: var(--danger-ink);
  font-weight: 600;
}
.session-temporary-badge {
  flex: none;
  color: var(--faint);
  font-size: var(--text-xs);
}
.sidebar-session-rename {
  display: flex;
  align-items: center;
  gap: 4px;
  margin: 2px 2px 6px 27px;
  padding: 3px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--sunken);
}
.sidebar-session-rename input {
  min-width: 0;
  flex: 1;
  border: 0;
  background: transparent;
  padding: 5px 4px;
  font-size: var(--text-xs);
  color: var(--ink-soft);
}
.sidebar-session-rename button {
  display: grid;
  place-items: center;
  width: 26px;
  height: 26px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  color: var(--ink-soft);
  cursor: pointer;
}
.sidebar-session-rename button:first-of-type {
  color: var(--accent-ink);
}
.sidebar-session-rename button:hover {
  background: var(--accent-soft);
}
@media (pointer: coarse) {
  .workspace-session {
    min-height: 44px;
  }
  .sidebar-session-actions > .icon-button {
    width: 40px;
    height: 44px;
  }
  .sidebar-session-rename {
    min-height: 44px;
  }
  .sidebar-session-rename input {
    font-size: var(--input-text);
  }
  .sidebar-session-rename button {
    width: 36px;
    height: 36px;
  }
  .sidebar-session-actions {
    position: static;
    transform: none;
    opacity: 1;
    padding: 0;
    background: none;
  }
  .sidebar-session-actions > .icon-button {
    pointer-events: auto;
    color: var(--faint);
  }
  /* No hover to reveal it on a touch screen, and the row has no room to keep it. */
  .session-last-active {
    display: none;
  }
  .sidebar-session-row:hover .workspace-session-meta,
  .sidebar-session-main:focus-within .workspace-session-meta {
    visibility: visible;
  }
  .workspace-session-title {
    font-size: var(--text-md);
  }
  .workspace-session-meta {
    font-size: var(--text-sm);
  }
}
/* Title over the last thing said, so rows that share a default name differ. */
.workspace-session-text {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
}
.workspace-session-text > .workspace-session-title {
  flex: none;
}
.workspace-session-preview {
  display: none;
  margin-top: 2px;
  font-size: var(--text-xs);
  line-height: 15px;
  color: var(--muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.session-archive-quick > svg {
  color: var(--muted);
}
/* Cut at the sides only, for the swipe: a running mark's halo reaches past its
   foot, over the next row. One that is leaving is cut all round (motion.css). */
.sidebar-session-row {
  position: relative;
}
.sidebar-session-row:not([data-leaving]) {
  overflow-x: clip;
}
.sidebar-session-row:has(.status-badge.live) {
  z-index: 1;
}
.sidebar-session-main {
  transition: transform var(--duration-fast) var(--ease-out);
}
/* Only while slid: the row covers the action behind it in the sidebar's own colour. */
.sidebar-session-row.swiped > .sidebar-session-main {
  background: var(--sunken);
}
.sidebar-session-main.is-swiping {
  transition: none;
}
.session-swipe-action {
  position: absolute;
  top: 1px;
  bottom: 1px;
  right: 0;
  width: 84px;
  display: none;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 3px;
  border: 0;
  border-radius: var(--radius-sm);
  background: var(--warn-soft);
  color: var(--warn-ink);
  font: inherit;
  font-size: var(--text-xs);
  font-weight: 600;
  cursor: pointer;
}
.sidebar-session-row.swiped > .session-swipe-action {
  display: flex;
}
.archived > .session-swipe-action {
  background: var(--ok-soft);
  color: var(--ok-ink);
}
@media (pointer: coarse) {
  .workspace-session-preview {
    display: block;
    font-size: var(--text-sm);
    line-height: 18px;
  }
  .workspace-session-text > .workspace-session-title {
    white-space: normal;
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-height: 22px;
  }
  .workspace-session {
    align-items: flex-start;
    padding-block: 9px;
  }
  /* Centred on the title's first line (22px), however many lines it takes. */
  .workspace-session-provider,
  .workspace-session-meta {
    height: 22px;
    margin-top: 0;
  }
  .sidebar-session-actions {
    align-self: flex-start;
    margin-top: 2px;
  }
  /* The row is taller than its "more": the room beneath that opens the session too. */
  .workspace-session {
    position: static;
  }
  .workspace-session::after {
    content: "";
    position: absolute;
    inset: 0;
  }
  .sidebar-session-check,
  .sidebar-session-actions {
    position: relative;
    z-index: 1;
  }
  /* A swipe archives here; a second button on every row would only crowd it. */
  .session-archive-quick {
    display: none;
  }
}
.session-waiting-badge {
  flex: none;
  padding: 0 6px;
  border-radius: var(--radius-full);
  background: var(--warn-soft);
  color: var(--warn-ink);
  font-size: var(--text-xs);
  font-weight: 600;
  line-height: 18px;
}
</style>
