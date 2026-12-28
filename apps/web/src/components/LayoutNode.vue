<script setup lang="ts">
import { computed, inject, nextTick, onMounted, onBeforeUnmount, ref, watch } from "vue";
import type { LayoutNode, LeafPaneKind, PaneNode, SplitDirection } from "@tendly/protocol/layout";
import type { ProviderKind } from "@tendly/protocol";
import { isPaneNode, normalizeRatio, snapRatio, SPLIT_GAP, type DockPosition } from "../layout/layout-engine";
import { dockPosition, keyedRatio, keyedTab, splitGrid, tabsAround } from "../features/layout-node";
import { paneDisplayTitle, paneString, paneMenuSessionId } from "../features/pane-context";
import { useI18n } from "../i18n";
import TabIcon from "../features/TabIcon.vue";
import { shortcutHint } from "../features/palette-items";
import { isRemove } from "../features/shortcuts";
import Icon from "../features/Icon.vue";
import ContextMenu from "../features/ContextMenu.vue";
import MenuFlyout from "../features/MenuFlyout.vue";
import { lastQuickProvider } from "../features/quick-session";
import MenuItems from "../features/MenuItems.vue";
import type { MaybeEntry } from "../features/row-menu";
import { appSessionActions, sessionMenuDelete, sessionMenuMain } from "../features/session-menu";
import { isBrain, ticketMarks } from "../features/orchestrator";
import { SESSION_ACTIONS } from "../features/session-actions-context";
import SessionBadge from "../features/SessionBadge.vue";
import { STATE_LABEL, sessionState } from "../features/session-badge";
import { DEFAULT_CLIENT, PROVIDER_KINDS, providerLabel } from "../features/clients";
import { firstAppearance } from "./pane-entrance";
import { draggedTab, insertionIsNoop, tabInsertion } from "../features/tab-drag";
import { vMenuFit } from "../features/menu-fit";
import { EASE_OUT, MOTION } from "../features/motion-time";
const { t } = useI18n();

const props = defineProps<{
  node: LayoutNode;
  selected?: string | null;
  maximized?: string | null;
  locatedPaneId?: string | null;
  workspaceLabels?: Record<string, string>;
  mixedWorkspaces?: boolean;
  workspaceBranches?: Record<string, string>;
  sessionBranches?: Record<string, string>;
  checkoutBranches?: Record<string, string>;
  sessionProviders?: Record<string, ProviderKind>;
  ephemeralSessionIds?: string[];
  ephemeralSupported?: boolean;
}>();
defineSlots<{ pane(props: { pane: PaneNode }): unknown }>();
const emit = defineEmits<{
  select: [pane: PaneNode, groupId?: string];
  split: [id: string, direction: SplitDirection];
  resize: [id: string, ratio: number, final: boolean];
  resizing: [active: boolean];
  close: [id: string];
  maximize: [id: string];
  "drop-pane": [targetId: string, pane: PaneNode, position: DockPosition, before?: string | null];
  "add-pane": [targetId: string, kind: LeafPaneKind];
  "create-session": [targetId: string, provider: ProviderKind, ephemeral: boolean];
}>();

const splitElement = ref<HTMLElement | null>(null);
const paneElement = ref<HTMLElement | null>(null);
const dropPosition = ref<DockPosition | null>(null);
/** A drag over the tab strip: the tab it would land before (`null`: last), and the slot opened for it. */
const tabDrop = ref<{ before: string | null; gap: number; left: number } | null>(null);
const tabStrip = ref<HTMLElement | null>(null);
/**
 * What a drop in the middle does: a tab from another group trades places
 * (Canvas.swapInto), its whole window when it is alone there; anything else
 * (a sidebar row, a tab of this group) joins the tabs.
 */
const centerDropLabel = computed(() => {
  const dragged = draggedTab.value;
  if (!dragged || tabs.value.some(pane => pane.id === dragged.id) || !activePane.value) return t("Add as tab");
  return dragged.alone ? t("Swap windows") : t("Swap with {title}", { title: titleFor(activePane.value) });
});
/** Tabs at and after the drop slide aside by the dragged tab's width. */
function tabShift(index: number) {
  const drop = tabDrop.value;
  if (!drop) return undefined;
  const at = drop.before === null ? tabs.value.length : tabs.value.findIndex(pane => pane.id === drop.before);
  return index >= at ? { transform: `translateX(${drop.gap}px)` } : undefined;
}
// A drag that ends anywhere (dropped elsewhere, or cancelled) closes the gap here.
watch(draggedTab, value => {
  if (!value) {
    tabDrop.value = null;
    dropPosition.value = null;
  }
});
const addMenu = ref<HTMLDetailsElement | null>(null);
/**
 * Tab context menu.
 *
 * Closing tabs one cross at a time is the tedious part of a busy layout, so
 * the bulk actions live here. Each one resolves to a list of panes first and
 * then closes them, because the tab list changes as they go.
 */
const tabMenu = ref<{ pane: PaneNode; x: number; y: number } | null>(null);
function openTabMenu(event: MouseEvent, pane: PaneNode) {
  event.preventDefault();
  tabMenu.value = { pane, x: event.clientX, y: event.clientY };
}
function closeTabMenu() {
  tabMenu.value = null;
}
async function openSessionActions(pane: PaneNode) {
  closeTabMenu();
  select(pane);
  await nextTick();
  const menu = Array.from(document.querySelectorAll<HTMLDetailsElement>("details[data-session-menu-pane]")).find(
    element => element.dataset.sessionMenuPane === pane.id,
  );
  if (menu) {
    menu.open = true;
    await nextTick();
    menu.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
  }
}

const sessionActions = inject(SESSION_ACTIONS, null);
const menuSession = computed(() => {
  const id = paneMenuSessionId(tabMenu.value?.pane);
  return id ? sessionActions?.session(id) : undefined;
});
/** The session's own items, then the tab's: closing a tab ends nothing, deleting does. */
const tabMenuItems = computed<MaybeEntry[]>(() => {
  const pane = tabMenu.value?.pane;
  if (!pane) return [];
  // The menu is gone by the time an item runs, so what it acts on is taken now.
  const session = menuSession.value,
    all = tabs.value,
    { left, right, others } = tabsAround(all, pane.id);
  const actions = session &&
    sessionActions && {
      ...appSessionActions(session, sessionActions, isBrain(session.id)),
      open: undefined,
      ...(ticketMarks.value.get(session.id)?.machine && { environment: undefined }),
    };
  return [
    ...(session && actions ? sessionMenuMain(session, actions, t) : []),
    !!paneMenuSessionId(pane) && {
      id: "more",
      label: t(session ? "More session actions" : "Session actions"),
      icon: "more",
      run: () => openSessionActions(pane),
    },
    "-",
    {
      id: "close",
      label: t("Close tab"),
      icon: "close",
      run: () => closePanes([pane]),
      items: [
        {
          label: t("Close other tabs"),
          icon: "closeOthers",
          off: !others.length && t("There is no other tab."),
          run: () => closePanes(others),
        },
        {
          label: t("Close tabs to the left"),
          icon: "closeLeft",
          off: !left.length && t("There is no tab on that side."),
          run: () => closePanes(left),
        },
        {
          label: t("Close tabs to the right"),
          icon: "closeRight",
          off: !right.length && t("There is no tab on that side."),
          run: () => closePanes(right),
        },
        { label: t("Close all tabs"), icon: "closeAll", run: () => closePanes(all) },
      ],
    },
    "-",
    !!session && !!actions && sessionMenuDelete(session, actions, t),
  ];
});
/** Right-click on a pane's empty space: the tab strip beside the tabs, or an
 * empty pane. Offers what the "+" menu and the header buttons do. */
const paneMenu = ref<{ x: number; y: number } | null>(null);
function openPaneMenu(event: MouseEvent) {
  // A tab's own right-click has already opened the tab menu.
  if (event.defaultPrevented) return;
  event.preventDefault();
  refreshLastKind();
  paneMenu.value = { x: event.clientX, y: event.clientY };
}
function paneAction(run: () => void) {
  paneMenu.value = null;
  run();
}
function closePanes(panes: PaneNode[]) {
  closeTabMenu();
  for (const pane of [...panes]) emit("close", pane.id);
}
const activePane = computed(() => {
  const node = props.node;
  return node.type === "pane"
    ? node
    : node.type === "stack"
      ? (node.panes.find(pane => pane.id === node.activePaneId) ?? node.panes[0])
      : undefined;
});
const tabs = computed(() =>
  props.node.type === "pane" ? [props.node] : props.node.type === "stack" ? props.node.panes : [],
);
/** A pane enters once: not again when this component's section is rebuilt by
 * a split or a maximize, nor when a new instance shows a pane already seen. */
const entering = ref(false);
// By the pane shown, not the instance: one instance may draw a split first and
// a pane later (the canvas root, when a pane is maximized).
// A tab brought forward in a group already on screen is not an entrance either.
watch(
  () => activePane.value?.id,
  (id, previous) => {
    if (!id) return;
    const fresh = firstAppearance(id);
    for (const pane of tabs.value) firstAppearance(pane.id);
    entering.value = previous === undefined && fresh;
  },
  { immediate: true },
);
async function revealActiveTab() {
  await nextTick();
  const active = paneElement.value?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
  const strip = active?.parentElement;
  if (!active || !strip) return;
  const bounds = active.getBoundingClientRect(),
    viewport = strip.getBoundingClientRect();
  if (bounds.right > viewport.right) strip.scrollLeft += bounds.right - viewport.right;
  if (bounds.left < viewport.left) strip.scrollLeft -= viewport.left - bounds.left;
}
watch(() => [activePane.value?.id, tabs.value.map(pane => pane.id).join(",")], revealActiveTab);
onMounted(() => {
  void revealActiveTab();
  window.addEventListener("resize", revealActiveTab);
});
const targetId = computed(() =>
  props.node.type === "stack" ? (props.node.collapsedFrom ?? props.node.id) : props.node.id,
);
const splitStyle = computed(() =>
  props.node.type === "split" ? splitGrid(props.node.direction, props.node.ratio) : {},
);
/**
 * Views that are meaningful while still empty, offered by "+". A session pane
 * is not one of them: an agent tab bound to no session is a dead placeholder,
 * and "+" consistently means "new session" — created through the entries above
 * these. An empty file editor or preview is not one either: opening a file
 * gives it a pane of its own, so an empty one only ever waited for a drop.
 */
const paneTypes: { kind: LeafPaneKind; title: string }[] = [{ kind: "git_diff", title: "Git Changes" }];
const newSessionKinds: { provider: ProviderKind; title: string; values?: Record<string, string> }[] =
  PROVIDER_KINDS.map(provider =>
    provider === "terminal"
      ? { provider, title: "New terminal" }
      : { provider, title: "New {provider} session", values: { provider: providerLabel(provider) } },
  );
/**
 * New sessions are one row, the kind made last time, with every kind beside
 * it: one click for the usual, and a list that does not grow down the menu
 * with each client added. Read again whenever a menu opens.
 */
const lastProvider = ref<ProviderKind>(lastQuickProvider());
const lastKind = computed(
  () => newSessionKinds.find(entry => entry.provider === lastProvider.value) ?? newSessionKinds[0],
);
function refreshLastKind() {
  lastProvider.value = lastQuickProvider();
}
/** The session a tab shows, for the mark it wears there as in the sidebar. */
function tabSession(pane: PaneNode) {
  const id = paneString(pane, "session_id") ?? paneString(pane, "brain_session_id");
  return id ? sessionActions?.session(id) : undefined;
}
/** How it stands, in a word: a tab has room for the mark only, and what has none is told apart by this. */
function tabState(pane: PaneNode) {
  const session = tabSession(pane);
  return session ? ` · ${t(STATE_LABEL[sessionState(session)])}` : "";
}
const titleFor = (pane: PaneNode) => {
  const brainId = paneString(pane, "brain_session_id");
  return paneDisplayTitle(pane, t, brainId ? sessionActions?.session(brainId)?.title : undefined);
};
/** A branch only when the view has one of its own -- a session's worktree,
 * or a file or Git pane opened in one. One in the workspace directory shares
 * the branch the status bar already names. */
function branchFor(pane: PaneNode) {
  const checkout = pane.metadata?.checkout;
  if (typeof checkout === "string" && checkout)
    return props.checkoutBranches?.[checkout] ?? checkout.split(/[\\/]/).pop();
  if (pane.kind !== "agent_chat" && pane.kind !== "terminal") return undefined;
  const session = pane.metadata?.session_id;
  return typeof session === "string" ? props.sessionBranches?.[session] : undefined;
}
function workspaceFor(pane: PaneNode) {
  const id = pane.metadata?.workspace_id;
  return typeof id === "string" ? props.workspaceLabels?.[id] : undefined;
}
const ephemeralIds = computed(() => new Set(props.ephemeralSessionIds ?? []));
function isEphemeral(pane: PaneNode) {
  const id = pane.metadata?.session_id;
  return typeof id === "string" && ephemeralIds.value.has(id);
}
function qualifiedTitle(pane: PaneNode) {
  const workspace = workspaceFor(pane);
  return titleFor(pane) + (workspace ? " · " + workspace : "");
}
function tabLabel(pane: PaneNode) {
  return isEphemeral(pane) ? t("{title} · temporary window", { title: qualifiedTitle(pane) }) : qualifiedTitle(pane);
}
function select(pane: PaneNode) {
  emit("select", pane, props.node.type === "stack" ? props.node.collapsedFrom : undefined);
}
function tabKey(event: KeyboardEvent, pane: PaneNode) {
  // Delete closes the tab, as it removes a row anywhere else; the session lives on.
  if (isRemove(event)) {
    event.preventDefault();
    emit("close", pane.id);
    return;
  }
  if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
  event.preventDefault();
  const nextIndex = keyedTab(
    event.key,
    tabs.value.findIndex(item => item.id === pane.id),
    tabs.value.length,
  );
  if (nextIndex === undefined) return;
  const next = tabs.value[nextIndex];
  if (next) {
    select(next);
    paneElement.value?.querySelectorAll<HTMLElement>("[role=tab]")[nextIndex]?.focus();
  }
}
function add(kind: LeafPaneKind) {
  if (addMenu.value) addMenu.value.open = false;
  emit("add-pane", targetId.value, kind);
}
function createSession(provider: ProviderKind, ephemeral = false) {
  if (addMenu.value) addMenu.value.open = false;
  emit("create-session", targetId.value, provider, ephemeral);
}
function forwardCreate(id: string, provider: ProviderKind, ephemeral: boolean) {
  emit("create-session", id, provider, ephemeral);
}

// Vue emits forward positional arguments, not an $event array. Keep every
// recursive hop typed so nested operations address their original node IDs.
function forwardSelect(pane: PaneNode, groupId?: string) {
  emit("select", pane, groupId);
}
function forwardSplit(id: string, direction: SplitDirection) {
  emit("split", id, direction);
}
function forwardResize(id: string, ratio: number, final: boolean) {
  emit("resize", id, ratio, final);
}
function forwardDrop(id: string, pane: PaneNode, position: DockPosition, before?: string | null) {
  emit("drop-pane", id, pane, position, before);
}
function forwardAdd(id: string, kind: LeafPaneKind) {
  emit("add-pane", id, kind);
}

let cleanupResize: (() => void) | undefined;
function beginResize(event: PointerEvent) {
  if (props.node.type !== "split" || !splitElement.value || event.button !== 0) return;
  event.preventDefault();
  cleanupResize?.();
  const id = props.node.id;
  const horizontal = props.node.direction === "horizontal";
  const bounds = splitElement.value.getBoundingClientRect();
  const available = Math.max(1, (horizontal ? bounds.width : bounds.height) - SPLIT_GAP);
  const origin = horizontal ? bounds.left : bounds.top;
  let ratio = props.node.ratio;
  const previousCursor = document.body.style.cursor;
  const previousSelection = document.body.style.userSelect;
  document.body.style.cursor = horizontal ? "col-resize" : "row-resize";
  document.body.style.userSelect = "none";
  emit("resizing", true);
  const move = (next: PointerEvent) => {
    ratio = normalizeRatio(((horizontal ? next.clientX : next.clientY) - origin - SPLIT_GAP / 2) / available);
    emit("resize", id, ratio, false);
  };
  const cleanup = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", finish);
    window.removeEventListener("pointercancel", finish);
    document.body.style.cursor = previousCursor;
    document.body.style.userSelect = previousSelection;
    cleanupResize = undefined;
  };
  const finish = () => {
    cleanup();
    emit("resize", id, snapRatio(ratio), true);
    emit("resizing", false);
  };
  cleanupResize = cleanup;
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", finish, { once: true });
  window.addEventListener("pointercancel", finish, { once: true });
}
function keyboardResize(event: KeyboardEvent) {
  if (props.node.type !== "split") return;
  const ratio = keyedRatio(event.key, props.node.direction, props.node.ratio, event.shiftKey);
  if (ratio === undefined) return;
  event.preventDefault();
  emit("resize", props.node.id, ratio, true);
}
/**
 * When the tabs change order, or one joins or leaves, each glides from where
 * it was drawn to its new place (FLIP), and a tab that arrived fades in where
 * its slot was. Not on first draw, nor when the pane shows another group.
 */
watch(
  () => tabs.value.map(pane => pane.id).join("\n"),
  (ids, previous) => {
    const strip = tabStrip.value;
    if (!strip || previous === undefined || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const before = new Map(
      Array.from(strip.querySelectorAll<HTMLElement>("[data-pane-tab-id]")).map(element => [
        element.dataset.paneTabId!,
        element.getBoundingClientRect().left,
      ]),
    );
    const old = new Set(previous.split("\n"));
    if (!ids.split("\n").some(id => old.has(id))) return;
    void nextTick(() => {
      for (const element of Array.from(strip.querySelectorAll<HTMLElement>("[data-pane-tab-id]"))) {
        const from = before.get(element.dataset.paneTabId!);
        const dx = from === undefined ? 0 : from - element.getBoundingClientRect().left;
        if (from !== undefined && Math.abs(dx) < 1) continue;
        element.animate(
          from === undefined
            ? [
                { opacity: 0, transform: "translateY(-3px) scale(.96)" },
                { opacity: 1, transform: "none" },
              ]
            : [{ transform: `translateX(${dx}px)` }, { transform: "none" }],
          { duration: MOTION.normal, easing: EASE_OUT },
        );
      }
    });
  },
  { flush: "pre" },
);
function dragStart(event: DragEvent, pane: PaneNode) {
  if (!event.dataTransfer) return;
  event.dataTransfer.effectAllowed = "move";
  event.dataTransfer.setData("application/tendly-pane", JSON.stringify(pane));
  const width = (event.currentTarget as HTMLElement | null)?.offsetWidth ?? 140;
  // After the browser has taken its picture of the tab, so the picture is not the faded one.
  requestAnimationFrame(() => {
    draggedTab.value = { id: pane.id, title: titleFor(pane), width, alone: tabs.value.length === 1 };
  });
}
function dragEnd() {
  draggedTab.value = null;
}
function isPaneDrag(event: DragEvent) {
  return event.dataTransfer?.types.includes("application/tendly-pane");
}
/** An empty pane only ever takes a drop into itself; splitting it would leave it empty beside the drop. */
function detectPosition(event: DragEvent): DockPosition {
  const bounds = paneElement.value?.getBoundingClientRect();
  if (!bounds || !tabs.value.length) return "center";
  const header = paneElement.value?.querySelector<HTMLElement>(".dock-header")?.offsetHeight ?? 0;
  return dockPosition(event.clientX - bounds.left, event.clientY - bounds.top, bounds.width, bounds.height, header);
}
function dragOver(event: DragEvent) {
  if (!isPaneDrag(event)) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.dataTransfer) {
    event.dataTransfer.dropEffect = ["copy", "copyLink"].includes(event.dataTransfer.effectAllowed) ? "copy" : "move";
  }
  dropPosition.value = detectPosition(event);
  tabDrop.value = dropPosition.value === "center" ? detectTabDrop(event) : null;
}
/** Over the tab strip, the drop lands among the tabs, where the gap opens. */
function detectTabDrop(event: DragEvent): typeof tabDrop.value {
  const strip = tabStrip.value;
  if (!strip) return null;
  const bounds = strip.getBoundingClientRect();
  if (event.clientY < bounds.top || event.clientY > bounds.bottom) return null;
  const elements = Array.from(strip.querySelectorAll<HTMLElement>("[data-pane-tab-id]"));
  const slots = elements.map(element => ({
    id: element.dataset.paneTabId!,
    left: element.offsetLeft,
    width: element.offsetWidth,
  }));
  const before = tabInsertion(event.clientX - bounds.left + strip.scrollLeft, slots);
  const dragged = draggedTab.value;
  const noop = insertionIsNoop(
    slots.map(slot => slot.id),
    dragged?.id,
    before,
  );
  const at = before === null ? undefined : slots.find(slot => slot.id === before);
  const last = slots[slots.length - 1];
  const left = at ? at.left : last ? last.left + last.width : 0;
  return { before, gap: noop ? 0 : (dragged?.width ?? 140), left };
}
function dragLeave(event: DragEvent) {
  if (event.relatedTarget instanceof Node && paneElement.value?.contains(event.relatedTarget)) return;
  dropPosition.value = null;
  tabDrop.value = null;
}
function drop(event: DragEvent) {
  if (!isPaneDrag(event)) return;
  event.preventDefault();
  event.stopPropagation();
  const position = dropPosition.value ?? detectPosition(event);
  const before = position === "center" ? (tabDrop.value ?? detectTabDrop(event))?.before : undefined;
  dropPosition.value = null;
  tabDrop.value = null;
  draggedTab.value = null;
  const raw = event.dataTransfer?.getData("application/tendly-pane");
  if (!raw || raw.length > 32768) return;
  try {
    const pane: unknown = JSON.parse(raw);
    if (isPaneNode(pane)) emit("drop-pane", targetId.value, pane, position, before);
  } catch {
    /* Foreign or malformed drag payload. */
  }
}
onBeforeUnmount(() => {
  cleanupResize?.();
  window.removeEventListener("resize", revealActiveTab);
});
</script>

<template>
  <div
    v-if="node.type === 'split'"
    ref="splitElement"
    class="dock-split"
    :class="'is-' + node.direction"
    :style="splitStyle"
    :data-split-id="node.id"
  >
    <div class="dock-child">
      <LayoutNode
        :node="node.first"
        :selected="selected"
        :maximized="maximized"
        :located-pane-id="locatedPaneId"
        :workspace-labels="workspaceLabels"
        :mixed-workspaces="mixedWorkspaces"
        :workspace-branches="workspaceBranches"
        :session-branches="sessionBranches"
        :checkout-branches="checkoutBranches"
        :session-providers="sessionProviders"
        :ephemeral-session-ids="ephemeralSessionIds"
        :ephemeral-supported="ephemeralSupported"
        @select="forwardSelect"
        @split="forwardSplit"
        @resize="forwardResize"
        @resizing="emit('resizing', $event)"
        @close="emit('close', $event)"
        @maximize="emit('maximize', $event)"
        @drop-pane="forwardDrop"
        @add-pane="forwardAdd"
        @create-session="forwardCreate"
      >
        <template #pane="scope"><slot name="pane" :pane="scope.pane" /></template>
      </LayoutNode>
    </div>
    <div
      class="dock-separator"
      role="separator"
      tabindex="0"
      :aria-label="t(node.direction === 'horizontal' ? 'Resize columns' : 'Resize rows')"
      :aria-orientation="node.direction === 'horizontal' ? 'vertical' : 'horizontal'"
      :aria-valuenow="Math.round(node.ratio * 100)"
      :aria-valuemin="5"
      :aria-valuemax="95"
      :title="t('Drag to resize · double-click for 1:1 · arrow keys for precision')"
      @pointerdown="beginResize"
      @keydown="keyboardResize"
      @dblclick="emit('resize', node.id, 0.5, true)"
    />
    <div class="dock-child">
      <LayoutNode
        :node="node.second"
        :selected="selected"
        :maximized="maximized"
        :located-pane-id="locatedPaneId"
        :workspace-labels="workspaceLabels"
        :mixed-workspaces="mixedWorkspaces"
        :workspace-branches="workspaceBranches"
        :session-branches="sessionBranches"
        :checkout-branches="checkoutBranches"
        :session-providers="sessionProviders"
        :ephemeral-session-ids="ephemeralSessionIds"
        :ephemeral-supported="ephemeralSupported"
        @select="forwardSelect"
        @split="forwardSplit"
        @resize="forwardResize"
        @resizing="emit('resizing', $event)"
        @close="emit('close', $event)"
        @maximize="emit('maximize', $event)"
        @drop-pane="forwardDrop"
        @add-pane="forwardAdd"
        @create-session="forwardCreate"
      >
        <template #pane="scope"><slot name="pane" :pane="scope.pane" /></template>
      </LayoutNode>
    </div>
  </div>
  <section
    v-else
    ref="paneElement"
    class="dock-pane"
    @animationend.self="entering = false"
    :class="{
      'is-entering': entering,
      'is-selected': activePane?.id === selected,
      'is-collapsed': node.type === 'stack' && node.collapsedFrom,
      'is-located': !!locatedPaneId && activePane?.id === locatedPaneId,
    }"
    :data-pane-id="activePane?.id"
    :data-node-id="targetId"
    @pointerdown="activePane && select(activePane)"
    @focusin="activePane && activePane.id !== selected && select(activePane)"
    @dragover="dragOver"
    @dragleave="dragLeave"
    @drop="drop"
  >
    <header class="dock-header" @contextmenu="openPaneMenu">
      <div
        ref="tabStrip"
        class="dock-tabs"
        :class="{ 'is-drop-target': !!tabDrop }"
        role="tablist"
        :aria-label="t('Pane tabs')"
      >
        <div
          v-if="tabDrop && tabDrop.gap"
          class="dock-tab-slot"
          :style="{ translate: tabDrop.left + 'px', width: tabDrop.gap + 'px' }"
          aria-hidden="true"
        >
          <span>{{ draggedTab?.title }}</span>
        </div>
        <div
          v-for="(pane, index) in tabs"
          :key="pane.id"
          :style="tabShift(index)"
          :id="`dock-tab-${pane.id}`"
          :data-pane-tab-id="pane.id"
          role="tab"
          class="dock-tab"
          :class="{
            'is-active': pane.id === activePane?.id,
            'is-ephemeral': isEphemeral(pane),
            'is-dragging': draggedTab?.id === pane.id,
          }"
          :aria-selected="pane.id === activePane?.id"
          :aria-controls="`dock-panel-${pane.id}`"
          :aria-label="tabLabel(pane) + tabState(pane)"
          :tabindex="pane.id === activePane?.id ? 0 : -1"
          :title="
            t(isEphemeral(pane) ? '{title} · temporary window · discarded when closed' : '{title} · drag to arrange', {
              title: qualifiedTitle(pane) + tabState(pane),
            })
          "
          draggable="true"
          @contextmenu="openTabMenu($event, pane)"
          @dragstart="dragStart($event, pane)"
          @dragend="dragEnd"
          @click.stop="select(pane)"
          @keydown="tabKey($event, pane)"
          @keydown.enter.prevent="select(pane)"
          @keydown.space.prevent="select(pane)"
        >
          <TabIcon
            :kind="pane.kind"
            :metadata="pane.metadata"
            :session-providers="sessionProviders"
            :off="tabSession(pane)?.status === 'stopped'"
          />
          <span
            v-if="isEphemeral(pane)"
            class="dock-tab-ephemeral"
            role="img"
            :aria-label="t('Temporary window')"
            :title="t('Temporary window')"
          />
          <span class="dock-tab-title">{{ titleFor(pane) }}</span><SessionBadge
            v-if="tabSession(pane)"
            class="dock-tab-status"
            inline
            :session="tabSession(pane)!"
          />
          <span v-if="mixedWorkspaces && workspaceFor(pane) && pane.id === activePane?.id" class="dock-tab-workspace">{{
            workspaceFor(pane)
          }}</span><span
            v-if="branchFor(pane) && pane.id === activePane?.id"
            class="dock-tab-branch"
            :title="branchFor(pane)"
            ><svg viewBox="0 0 16 16" width="9" height="9" aria-hidden="true">
              <path
                d="M5 3v7M5 10a2 2 0 1 0 0 4 2 2 0 0 0 0-4Zm0-7a2 2 0 1 0 0-.01M11 5a2 2 0 1 0 0-.01M11 7c0 2-2 3-6 3"
                fill="none"
                stroke="currentColor"
                stroke-width="1.5"
                stroke-linecap="round"
              /></svg
            >{{ branchFor(pane) }}</span
          >
          <!-- The session menu is teleported here by the active session pane.
               Inactive tabs stay compact and do not reserve an empty action slot. -->
          <!-- Keep every session target mounted. A Teleport menu can outlive a
               tab activation during layout updates; removing its target in
               that frame causes Vue to patch a null vnode. -->
          <span
            v-if="paneMenuSessionId(pane) || pane.metadata?.remote_session_id"
            class="dock-tab-session-actions"
            :id="`session-actions-${pane.id}`"
          />
          <button
            class="dock-tab-close"
            type="button"
            :aria-label="t('Close {title} pane', { title: tabLabel(pane) })"
            :title="
              t(isEphemeral(pane) ? 'Close and discard this temporary session' : 'Close pane (session keeps running)')
            "
            @pointerdown.stop
            @click.stop="emit('close', pane.id)"
          >
            <Icon name="close" :size="12" />
          </button>
        </div>
        <span v-if="!tabs.length" class="dock-empty-label">{{ t("Empty pane") }}</span>
        <ContextMenu
          v-if="tabMenu"
          :x="tabMenu.x"
          :y="tabMenu.y"
          :label="t('Tab actions')"
          :width="200"
          @close="closeTabMenu"
        >
          <div v-if="menuSession" class="context-menu-label tab-menu-title">{{ menuSession.title }}</div>
          <MenuItems :items="tabMenuItems" @close="closeTabMenu" />
        </ContextMenu>
      </div>
      <div class="dock-actions" @pointerdown.stop>
        <button
          v-if="node.type === 'stack' && node.collapsedFrom"
          type="button"
          class="dock-action dock-adaptive"
          :title="t('Reset folded split to 1:1; expands when space allows')"
          :aria-label="t('Restore folded split ratio')"
          @click="emit('resize', targetId, 0.5, true)"
        >
          <Icon name="restore" :size="13" />
        </button>
        <details ref="addMenu" class="dock-add-menu" @toggle="refreshLastKind">
          <summary class="dock-action" :title="t('New session here')" :aria-label="t('New session here')">
            <Icon name="plus" :size="15" />
          </summary>
          <div v-menu-fit="'down'" class="dock-menu-items">
            <MenuFlyout :label="t(lastKind.title, lastKind.values)" @activate="createSession(lastKind.provider)">
              <template #icon
                ><TabIcon
                  :kind="lastKind.provider === 'terminal' ? 'terminal' : 'agent_chat'"
                  :metadata="{ provider: lastKind.provider }"
                  :size="14"
              /></template>
              <button
                v-for="entry in newSessionKinds"
                :key="entry.provider"
                type="button"
                role="menuitem"
                @click="createSession(entry.provider)"
              >
                <TabIcon
                  :kind="entry.provider === 'terminal' ? 'terminal' : 'agent_chat'"
                  :metadata="{ provider: entry.provider }"
                  :size="14"
                />{{ t(entry.title, entry.values) }}
              </button>
              <template v-if="ephemeralSupported"
                ><hr />
                <button type="button" role="menuitem" @click="createSession(DEFAULT_CLIENT, true)">
                  <Icon name="clock" :size="14" />{{ t("New temporary window") }}
                </button></template
              >
            </MenuFlyout>
            <hr />
            <button v-for="type in paneTypes" :key="type.kind" type="button" @click="add(type.kind)">
              <TabIcon :kind="type.kind" :size="14" />{{ t(type.title) }}
            </button>
          </div>
        </details>
        <button
          class="dock-action"
          type="button"
          :aria-label="t('Split side by side')"
          :title="t('Split side by side') + ' · ' + shortcutHint('split-horizontal')"
          @click="emit('split', targetId, 'horizontal')"
        >
          <Icon name="splitHorizontal" :size="15" />
        </button>
        <button
          class="dock-action"
          type="button"
          :aria-label="t('Split top and bottom')"
          :title="t('Split top and bottom') + ' · ' + shortcutHint('split-vertical')"
          @click="emit('split', targetId, 'vertical')"
        >
          <Icon name="splitVertical" :size="15" />
        </button>
        <button
          v-if="activePane"
          class="dock-action"
          type="button"
          :aria-label="t(maximized === activePane.id ? 'Restore pane' : 'Maximize pane')"
          :title="
            t(maximized === activePane.id ? 'Restore layout' : 'Maximize pane') + ' · ' + shortcutHint('maximize-pane')
          "
          @click="emit('maximize', activePane.id)"
        >
          <Icon :name="maximized === activePane.id ? 'minimize' : 'maximize'" :size="14" />
        </button>
        <button
          v-else
          class="dock-action"
          type="button"
          :aria-label="t('Close empty pane')"
          :title="t('Close empty pane')"
          @click="emit('close', targetId)"
        >
          <Icon name="close" :size="14" />
        </button>
      </div>
    </header>
    <div
      v-if="activePane"
      :id="`dock-panel-${activePane.id}`"
      :aria-labelledby="`dock-tab-${activePane.id}`"
      class="dock-content"
      role="tabpanel"
    >
      <slot name="pane" :pane="activePane" />
    </div>
    <div v-else class="dock-empty" @contextmenu="openPaneMenu">
      <span class="dock-empty-symbol"><Icon name="layout" :size="28" /></span
      ><strong>{{ t("A little room for your next idea") }}</strong>
      <p>{{ t("Drop a session here, or add a pane.") }}</p>
      <div class="dock-empty-choices">
        <button v-for="type in paneTypes" :key="type.kind" type="button" @click="add(type.kind)">
          <TabIcon :kind="type.kind" :size="14" />{{ t(type.title) }}
        </button>
      </div>
    </div>
    <ContextMenu v-if="paneMenu" :x="paneMenu.x" :y="paneMenu.y" :label="t('Pane actions')" @close="paneMenu = null">
      <div class="context-menu-label">{{ t("New session here") }}</div>
      <MenuFlyout
        :label="t(lastKind.title, lastKind.values)"
        @activate="paneAction(() => createSession(lastKind.provider))"
      >
        <template #icon
          ><TabIcon
            :kind="lastKind.provider === 'terminal' ? 'terminal' : 'agent_chat'"
            :metadata="{ provider: lastKind.provider }"
            :size="14"
        /></template>
        <button
          v-for="entry in newSessionKinds"
          :key="entry.provider"
          role="menuitem"
          @click="paneAction(() => createSession(entry.provider))"
        >
          <TabIcon
            :kind="entry.provider === 'terminal' ? 'terminal' : 'agent_chat'"
            :metadata="{ provider: entry.provider }"
            :size="14"
          />{{ t(entry.title, entry.values) }}
        </button>
        <template v-if="ephemeralSupported"
          ><hr />
          <button role="menuitem" @click="paneAction(() => createSession(DEFAULT_CLIENT, true))">
            <Icon name="clock" :size="14" />{{ t("New temporary window") }}
          </button></template
        >
      </MenuFlyout>
      <hr />
      <button v-for="type in paneTypes" :key="type.kind" role="menuitem" @click="paneAction(() => add(type.kind))">
        <TabIcon :kind="type.kind" :size="14" />{{ t(type.title) }}
      </button>
      <hr />
      <button role="menuitem" @click="paneAction(() => emit('split', targetId, 'horizontal'))">
        <Icon name="splitHorizontal" :size="14" />{{ t("Split side by side") }}
        <kbd>{{ shortcutHint("split-horizontal") }}</kbd>
      </button>
      <button role="menuitem" @click="paneAction(() => emit('split', targetId, 'vertical'))">
        <Icon name="splitVertical" :size="14" />{{ t("Split top and bottom") }}
        <kbd>{{ shortcutHint("split-vertical") }}</kbd>
      </button>
      <button v-if="activePane" role="menuitem" @click="paneAction(() => emit('maximize', activePane!.id))">
        <Icon :name="maximized === activePane.id ? 'minimize' : 'maximize'" :size="14" />{{
          t(maximized === activePane.id ? "Restore layout" : "Maximize pane")
        }}
        <kbd>{{ shortcutHint("maximize-pane") }}</kbd>
      </button>
      <button v-if="tabs.length" role="menuitem" @click="paneAction(() => closePanes(tabs))">
        <Icon name="closeAll" :size="14" />{{ t("Close all tabs") }}
      </button>
      <button v-else role="menuitem" @click="paneAction(() => emit('close', targetId))">
        <Icon name="close" :size="14" />{{ t("Close empty pane") }}
      </button>
    </ContextMenu>
    <div v-if="dropPosition && !tabDrop" class="dock-drop-overlay" :class="'drop-' + dropPosition">
      <span>{{ dropPosition === "center" ? centerDropLabel : t("Split " + dropPosition) }}</span>
    </div>
  </section>
</template>

<style scoped>
/* Room for its halo beside the title. */
.dock-tab-status {
  margin-inline: 3px;
}
/* The sidebar's mark (SessionBadge); one waiting for you also pulses here. */
.dock-tab-status.status-badge.waiting {
  /* Its ring lies under it, on the tab: the tab holds the two together. */
  isolation: auto;
}
.dock-tab:has(> .dock-tab-status.waiting) {
  isolation: isolate;
}
/* 5px round the mark, drawn at 3px until it swells. */
.dock-tab-status.status-badge.waiting::before {
  content: "";
  position: absolute;
  inset: -5px;
  z-index: -1;
  border-radius: 50%;
  background: var(--warn-soft);
  transform: scale(0.8);
  animation: attention-pulse 1.6s ease-in-out infinite;
}
@keyframes attention-pulse {
  50% {
    transform: none;
  }
}
@media (prefers-reduced-motion: reduce) {
  .dock-tab-status.status-badge.waiting::before {
    animation: none;
  }
}

.dock-split,
.dock-child {
  width: 100%;
  height: 100%;
  min-width: 0;
  min-height: 0;
}
.dock-split {
  display: grid;
}
.dock-child {
  overflow: hidden;
}
.dock-separator {
  position: relative;
  outline: none;
  touch-action: none;
  z-index: 2;
}
.is-horizontal > .dock-separator {
  cursor: col-resize;
}
.is-vertical > .dock-separator {
  cursor: row-resize;
}
.dock-separator::after {
  content: "";
  position: absolute;
  border-radius: var(--radius-xs);
  inset: 1px;
  background: transparent;
  transition: background var(--duration-fast);
}
.dock-separator:hover::after,
.dock-separator:focus-visible::after {
  background: var(--focus);
}
.dock-pane {
  position: relative;
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  width: 100%;
  height: 100%;
  overflow: hidden;
  border: 0;
  border-radius: var(--radius-lg);
  background: var(--surface);
  box-sizing: border-box;
  box-shadow: var(--shadow-card);
  container: dock-pane / inline-size;
  transition: box-shadow var(--duration-normal);
}
.dock-pane.is-selected {
  box-shadow:
    var(--shadow-card),
    0 0 0 1px color-mix(in srgb, var(--accent) 32%, transparent);
}
.dock-pane.is-entering {
  animation: rise var(--duration-slow) var(--ease-out) backwards;
}
@media (prefers-reduced-motion: reduce) {
  .dock-pane.is-entering {
    animation: none;
  }
}
/* The pulse runs on an overlay: animating the pane itself would replace its
   entrance animation, which then played again, from transparent, when the
   pulse ended -- a flash on the pane just moved to. */
.dock-pane.is-located {
  border-color: var(--accent);
  box-shadow:
    inset 0 0 0 1px var(--accent),
    0 0 0 1px var(--accent-soft);
}
.dock-pane.is-located .dock-tab.is-active {
  background: var(--accent-soft);
}
.dock-pane.is-located::after {
  content: "";
  position: absolute;
  inset: 0;
  z-index: 3;
  border-radius: inherit;
  pointer-events: none;
  box-shadow: inset 0 0 0 3px var(--accent-line);
  opacity: 0;
  animation: dock-locate 1.4s ease-out;
}
/* It fades and does not thin out: the ring is as large as the pane, and would
   be painted again every frame. */
@keyframes dock-locate {
  from {
    opacity: 1;
  }
}
@media (prefers-reduced-motion: reduce) {
  .dock-pane.is-located::after {
    animation: none;
  }
}
.dock-header {
  display: flex;
  align-items: flex-end;
  gap: 4px;
  min-width: 0;
  height: 40px;
  min-height: 40px;
  padding: 0 var(--space-2);
  background: var(--sunken);
  border-bottom: 0;
}
.dock-tabs {
  display: flex;
  align-items: flex-end;
  gap: 2px;
  flex: 1;
  min-width: 0;
  height: 100%;
  overflow-x: auto;
}
/* Tabs are reached by clicking, not by dragging a bar, so this one only has to
   show that more exist. A full-width scrollbar would take a quarter of the strip. */
.dock-tabs::-webkit-scrollbar {
  height: 4px;
}
.dock-tabs::-webkit-scrollbar-thumb {
  border-width: 1px;
}
/* Browser-style tabs: inactive tabs rest on --sunken, and the active tab lifts
   into --surface so it merges seamlessly into the pane content below. */
.dock-tab {
  display: flex;
  align-items: center;
  gap: 6px;
  height: 34px;
  max-width: 210px;
  min-width: 96px;
  flex-shrink: 0;
  padding: 0 7px 0 11px;
  border-radius: var(--radius-md) var(--radius-md) 0 0;
  color: var(--muted);
  font-size: var(--text-sm);
  cursor: grab;
  border: 0;
  outline: none;
  user-select: none;
  transition:
    background var(--duration-fast),
    color var(--duration-fast);
}
.dock-tab:hover:not(.is-active) {
  background: color-mix(in srgb, var(--surface) 45%, transparent);
  color: var(--ink-soft);
}
.dock-tab.is-active {
  max-width: 300px;
  color: var(--ink);
  background: var(--surface);
  box-shadow:
    0 -1px 0 var(--border),
    1px 0 0 var(--border),
    -1px 0 0 var(--border);
}
.dock-tab:focus-visible {
  box-shadow: inset 0 0 0 2px var(--focus);
}
.dock-tab-title {
  min-width: 48px;
  flex: 0 1 auto;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-weight: 600;
}
.dock-tab-branch {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  max-width: 96px;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex: 0 1 auto;
  font-size: var(--text-xs);
  border-radius: var(--radius-xs);
  padding: 1px 4px;
  background: var(--fill);
  color: var(--ink-soft);
}
.dock-tab-workspace {
  max-width: 80px;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex: 0 1 auto;
  font-size: var(--text-xs);
  border-radius: var(--radius-xs);
  padding: 1px 4px;
  background: var(--fill);
  color: var(--muted);
}
.dock-tab.is-ephemeral {
  border-top: 2px dashed var(--line-strong);
}
.dock-tab.is-ephemeral.is-active {
  border-top-color: var(--violet);
}
.dock-tab-ephemeral {
  flex-shrink: 0;
  width: 5px;
  height: 5px;
  margin-left: -3px;
  border-radius: 50%;
  background: var(--violet);
  box-shadow: 0 0 0 2px var(--violet-soft);
}
.tab-menu-title {
  overflow: hidden;
  max-width: 240px;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.dock-tab-session-actions {
  position: relative;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
  flex: none;
}
.dock-tab:not(.is-active) > .dock-tab-session-actions {
  display: none;
}
.dock-tab-close {
  display: grid;
  place-items: center;
  border: 0;
  padding: 0;
  background: transparent;
  width: 17px;
  height: 19px;
  color: var(--faint);
  cursor: pointer;
  border-radius: var(--radius-xs);
  font-size: var(--text-base);
  flex-shrink: 0;
}
.dock-tab-close:hover {
  color: var(--danger);
  background: var(--danger-soft);
}
.dock-tab:not(.is-active):not(:hover):not(:focus-within) .dock-tab-close {
  opacity: 0;
}
@media (pointer: coarse) {
  .dock-tab:not(.is-active) .dock-tab-close {
    opacity: 1;
  }
}
.dock-actions {
  display: flex;
  align-items: center;
  align-self: center;
  gap: 1px;
  flex-shrink: 0;
}
.dock-action {
  display: grid;
  place-items: center;
  width: 26px;
  height: 28px;
  padding: 0;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--ink-soft);
  cursor: pointer;
  font-size: var(--text-lg);
  list-style: none;
}
.dock-action:hover,
.dock-action:focus-visible {
  background: var(--fill-hover);
  color: var(--ink);
  outline: none;
}
.dock-action::-webkit-details-marker {
  display: none;
}
.dock-add-menu {
  position: static;
}
.dock-menu-items {
  position: absolute;
  right: 6px;
  top: 42px;
  z-index: 10;
  min-width: 154px;
  background: var(--surface);
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  padding: 4px;
  box-shadow:
    var(--shadow-lg),
    inset 0 1px 0 var(--card-highlight);
}
.dock-menu-items button,
.dock-menu-items :deep(.menu-flyout-trigger) {
  display: flex;
  align-items: center;
  gap: 9px;
  width: 100%;
  border: 0;
  border-radius: var(--radius-sm);
  padding: 8px;
  background: transparent;
  color: var(--ink-soft);
  text-align: left;
  font-size: var(--text-sm);
  cursor: pointer;
}
.dock-menu-items button:hover,
.dock-menu-items :deep(.menu-flyout-trigger):hover,
.dock-menu-items :deep(.menu-flyout-trigger[aria-expanded="true"]) {
  background: var(--fill);
  color: var(--ink);
}
.dock-adaptive {
  color: var(--faint);
  font-size: var(--text-sm);
  padding: 0 3px;
}
.dock-content {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
}
.dock-content :deep(> *) {
  min-width: 0;
  min-height: 0;
}
.dock-empty-label {
  padding: 12px;
  color: var(--faint);
  font-size: var(--text-xs);
}
.dock-empty {
  flex: 1;
  min-height: 0;
  overflow: auto;
  display: flex;
  align-items: center;
  justify-content: center;
  flex-direction: column;
  padding: 20px;
  color: var(--muted);
  text-align: center;
}
.dock-empty-symbol {
  color: var(--faint);
  font-size: 30px;
  margin-bottom: 10px;
}
.dock-empty strong {
  font-size: var(--text-md);
  font-weight: 400;
  color: var(--ink-soft);
}
.dock-empty p {
  font-size: var(--text-xs);
  margin: 6px 0 17px;
}
.dock-empty-choices {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 6px;
  max-width: 350px;
}
.dock-empty-choices button {
  display: flex;
  align-items: center;
  gap: 6px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  padding: 6px 9px;
  background: var(--surface);
  font-size: var(--text-xs);
  color: var(--ink-soft);
  cursor: pointer;
}
.dock-empty-choices button:hover {
  background: var(--fill);
  border-color: var(--line-strong);
  color: var(--ink);
}
/* A tab dragged over a strip: the tabs after the drop slide aside, and the slot they leave shows where it lands. */
.dock-tabs {
  position: relative;
}
.dock-tabs.is-drop-target .dock-tab {
  transition:
    transform var(--duration-normal) var(--ease-out),
    color var(--duration-fast),
    background var(--duration-fast);
}
.dock-tab.is-dragging {
  opacity: 0.35;
}
.dock-tab-slot {
  position: absolute;
  top: 4px;
  bottom: 4px;
  left: 0;
  z-index: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  overflow: hidden;
  padding: 0 8px;
  border: 1.5px dashed var(--focus);
  border-radius: var(--radius-md);
  background: var(--accent-soft);
  color: var(--accent-hover);
  font-size: var(--text-xs);
  font-weight: 600;
  pointer-events: none;
  animation: dock-slot-in var(--duration-normal) var(--ease-out);
  transition: translate var(--duration-normal) var(--ease-out);
}
.dock-tab-slot span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
@keyframes dock-slot-in {
  from {
    opacity: 0;
    transform: scaleX(0.6);
  }
}
.dock-drop-overlay {
  transition:
    top var(--duration-normal) var(--ease-out),
    right var(--duration-normal) var(--ease-out),
    bottom var(--duration-normal) var(--ease-out),
    left var(--duration-normal) var(--ease-out);
  animation: dock-overlay-in var(--duration-normal) var(--ease-out);
}
@keyframes dock-overlay-in {
  from {
    opacity: 0;
    transform: scale(0.97);
  }
}
@media (prefers-reduced-motion: reduce) {
  .dock-tabs.is-drop-target .dock-tab,
  .dock-tab-slot,
  .dock-drop-overlay {
    transition: none;
    animation: none;
  }
}
.dock-drop-overlay {
  position: absolute;
  inset: 5px;
  z-index: 20;
  display: flex;
  align-items: center;
  justify-content: center;
  pointer-events: none;
  border: 2px solid var(--focus);
  border-radius: var(--radius-md);
  background: var(--accent-soft);
  color: var(--accent-hover);
  backdrop-filter: blur(1px);
  font-size: var(--text-sm);
  font-weight: 600;
}
.dock-drop-overlay span {
  border-radius: var(--radius-xl);
  padding: 7px 12px;
  background: color-mix(in srgb, var(--surface) 94%, transparent);
  box-shadow: var(--shadow-md);
}
.drop-left {
  right: 50%;
}
.drop-right {
  left: 50%;
}
.drop-top {
  bottom: 50%;
}
.drop-bottom {
  top: 50%;
}
@container dock-pane (max-width:480px) {
  .dock-tab-workspace,
  .dock-tab-branch {
    display: none;
  }
  .dock-tab,
  .dock-tab.is-active {
    max-width: 180px;
  }
}
@media (max-width: 520px) {
  .dock-tab,
  .dock-tab.is-active {
    min-width: 72px;
    max-width: 180px;
    padding-left: 7px;
    gap: 5px;
  }
  .dock-tab-workspace,
  .dock-tab-branch {
    display: none;
  }
  .dock-action {
    width: 23px;
  }
  .dock-adaptive {
    display: none;
  }
}
</style>
