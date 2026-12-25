<script setup lang="ts">
/**
 * A menu item with a submenu beside it, for any of the app's menus (a
 * ContextMenu, the "+" menu): the row plus its flyout, both rendered as the
 * menu's own children so they take its item styles.
 *
 * The flyout opens on hover, on the right arrow, or on a click when the row
 * has nothing of its own to do. A row that does (`@activate`, as "New Claude
 * Code session" creating the last-used kind) runs it on a click, and offers
 * the rest beside it. A short delay lets the pointer travel across to the
 * flyout; the left arrow or Esc goes back to the row. Where the menu is a
 * phone's bottom sheet, the flyout opens inline below the row instead.
 */
import { computed, nextTick, onBeforeUnmount, ref } from "vue";
import Icon from "./Icon.vue";
import { revealItem, SELECTED_ITEM } from "./menu-fit";

// `@activate` arrives as this prop, so the row can tell whether it has an action of its own.
// `value` is what the row is currently set to, shown before the arrow.
const props = withDefaults(
  defineProps<{ label: string; icon?: string; value?: string; width?: number; onActivate?: () => void }>(),
  { width: 190 },
);
defineOptions({ inheritAttrs: false });

const open = ref(false),
  trigger = ref<HTMLButtonElement>(),
  flyout = ref<HTMLElement>();
const position = ref<{ left: number; top: number; maxHeight?: number }>({ left: 0, top: 0 });
const style = computed(() => ({
  left: position.value.left + "px",
  top: position.value.top + "px",
  minWidth: props.width + "px",
  ...(position.value.maxHeight === undefined ? {} : { maxHeight: position.value.maxHeight + "px" }),
}));
let timer: ReturnType<typeof setTimeout> | undefined;

const EDGE = 8;
let sizes: ResizeObserver | undefined;
/**
 * Beside its row: on the right, on the left where only that has the room, and
 * over the menu where neither has. Kept on screen by its real size: moved up as
 * far as it must, and never taller than the window, so a long list scrolls to
 * its last row. On a phone it opens inline in the sheet, which scrolls instead.
 */
function place() {
  const row = trigger.value?.getBoundingClientRect();
  if (!row) return;
  const menu = flyout.value,
    width = Math.max(props.width, menu?.offsetWidth ?? 0),
    height = menu ? menu.scrollHeight + menu.offsetHeight - menu.clientHeight : 0,
    right = window.innerWidth - EDGE,
    bottom = (window.visualViewport?.height ?? window.innerHeight) - EDGE,
    left = row.right + 4 + width <= right ? row.right + 4 : row.left - 4 - width;
  const top = Math.max(EDGE, Math.min(row.top - 5, bottom - height));
  position.value = {
    left: left >= EDGE ? left : Math.max(EDGE, right - width),
    top,
    ...(menu && { maxHeight: Math.max(0, bottom - top) }),
  };
}
async function show(focus: boolean) {
  clearTimeout(timer);
  place();
  open.value = true;
  await nextTick();
  place();
  const menu = flyout.value;
  if (menu && typeof ResizeObserver !== "undefined") {
    sizes?.disconnect();
    sizes = new ResizeObserver(place);
    sizes.observe(menu);
  }
  await nextTick();
  if (menu && getComputedStyle(menu).position === "fixed") revealItem(menu, menu.querySelector(SELECTED_ITEM));
  if (focus) flyout.value?.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
}
function keep() {
  clearTimeout(timer);
}
function leave() {
  clearTimeout(timer);
  timer = setTimeout(() => {
    open.value = false;
  }, 180);
}
function hide(focusTrigger: boolean) {
  clearTimeout(timer);
  open.value = false;
  if (focusTrigger) trigger.value?.focus();
}
function click() {
  if (props.onActivate) props.onActivate();
  else void show(true);
}
onBeforeUnmount(() => {
  clearTimeout(timer);
  sizes?.disconnect();
});
</script>

<template>
  <button
    ref="trigger"
    type="button"
    role="menuitem"
    class="menu-flyout-trigger"
    aria-haspopup="menu"
    :aria-expanded="open"
    v-bind="$attrs"
    @click="click"
    @mouseenter="show(false)"
    @mouseleave="leave"
    @keydown.right.prevent="show(true)"
  >
    <slot name="icon"><Icon v-if="icon" :name="icon" :size="14" /></slot
    ><span class="menu-flyout-label">{{ label }}</span
    ><small v-if="value" class="menu-flyout-value">{{ value }}</small
    ><Icon name="chevron" :size="13" class="menu-flyout-chevron" />
  </button>
  <nav
    v-if="open"
    ref="flyout"
    class="menu-flyout"
    role="menu"
    :aria-label="label"
    :style="style"
    @mouseenter="keep"
    @mouseleave="leave"
    @keydown.left.stop.prevent="hide(true)"
    @keydown.esc.stop.prevent="hide(true)"
  >
    <slot />
  </nav>
</template>

<style>
/* A plain menu row wherever the menu has no row style of its own; :where keeps it
   below any menu's own (.context-menu>button, the "+" menu's). */
:where(.menu-flyout-trigger) {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  min-height: 30px;
  padding: 6px 10px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  text-align: left;
  font: inherit;
  font-size: var(--text-sm);
  color: var(--ink-soft);
  white-space: nowrap;
  cursor: pointer;
}
:where(.menu-flyout-trigger):hover {
  background: var(--fill);
  color: var(--ink);
}
/* Size and colour at class strength: the app's own button rule otherwise wins over
   :where and left the row a size larger than the menu's others. A menu with its own
   row style (.context-menu>button) still outranks this. */
.menu-flyout-trigger {
  font-size: var(--text-sm);
  color: var(--ink-soft);
}
.menu-flyout-trigger:hover {
  color: var(--ink);
}
.menu-flyout-trigger[aria-expanded="true"] {
  background: var(--fill);
  color: var(--ink);
}
.menu-flyout-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.menu-flyout-chevron {
  flex: none;
  margin-left: 8px;
  color: var(--faint) !important;
}
.menu-flyout-value {
  flex: none;
  margin-left: 8px;
  font-size: var(--text-xs);
  color: var(--muted);
}
/* Looks like .context-menu, without its phone bottom-sheet rules (styles.css). */
.menu-flyout {
  position: fixed;
  z-index: 71;
  width: max-content;
  max-width: calc(100vw - 16px);
  overflow: hidden auto;
  overscroll-behavior: contain;
  padding: 5px;
  background: var(--surface);
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-lg);
}
.menu-flyout > button {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  min-height: 30px;
  padding: 6px 10px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  text-align: left;
  font-size: var(--text-sm);
  color: var(--ink-soft);
  overflow-wrap: anywhere;
  cursor: pointer;
}
.menu-flyout > button > svg {
  flex: none;
}
.menu-flyout > button:hover:not(:disabled),
.menu-flyout > button:focus-visible {
  background: var(--fill);
  color: var(--ink);
  outline: none;
}
.menu-flyout > button:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.menu-flyout > hr {
  border: 0;
  border-top: 1px solid var(--line);
  margin: 4px 6px;
}
.menu-flyout > p {
  margin: 4px 10px 3px;
  max-width: 220px;
  font-size: var(--text-xs);
  line-height: 1.45;
  color: var(--muted);
  white-space: normal;
}
@media (max-width: 760px) {
  .menu-flyout {
    position: static;
    width: auto;
    max-height: none !important;
    overflow: visible;
    min-width: 0 !important;
    padding: 0 0 0 22px;
    border: 0;
    box-shadow: none;
    background: none;
  }
}
@media (pointer: coarse) {
  .menu-flyout > button {
    min-height: 44px;
  }
}
</style>
