<script setup lang="ts">
/**
 * A menu opened at the pointer by a right-click.
 *
 * Teleported to the body so no overflow clipping can cut it off, with a
 * backdrop so any press elsewhere closes it. The backdrop is gone by the time
 * the browser asks what was right-clicked, so a right-click on another row
 * closes this menu and opens that row's in one go.
 * Items are plain <button>s and <hr>s in the default slot, with
 * .context-menu-label headings and .context-menu-note text; an item closes the
 * menu itself by calling the owner's close. Every right-click and long-press
 * menu in the app is this one, so they share keys, look and, on a phone, the
 * bottom sheet they become (styles.css), titled by `label`.
 */
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { followFocus, returnFocusToOpener, surroundings } from "./dialog-focus";
import { modalDialogs } from "./modal-layer";

const props = withDefaults(defineProps<{ x: number; y: number; label: string; width?: number }>(), { width: 200 });
const emit = defineEmits<{ close: [] }>();
const menu = ref<HTMLElement>();
/**
 * Its size and the window's. Long items make it wider than asked, a question
 * takes the place of its list, and the window can change under it: it stays
 * inside through all of them.
 */
const room = ref({ width: 0, height: 0, right: 0, bottom: 0 });
const EDGE = 8;
function measure() {
  room.value = {
    width: menu.value?.offsetWidth ?? 0,
    height: menu.value?.offsetHeight ?? 0,
    right: window.innerWidth,
    bottom: window.innerHeight,
  };
}
const style = computed(() => ({
  left: Math.max(EDGE, Math.min(props.x, room.value.right - room.value.width - EDGE)) + "px",
  top: Math.max(EDGE, Math.min(props.y, room.value.bottom - room.value.height - EDGE)) + "px",
  minWidth: `min(${props.width}px, 100vw - ${2 * EDGE}px)`,
}));
let sizes: ResizeObserver | undefined;
/**
 * Beneath an open modal dialog everything is inert, so a menu asked for in one
 * opens inside it.
 */
const layer = computed(() => modalDialogs.value.at(-1) ?? "body");
function items() {
  return Array.from(menu.value?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? []);
}
function move(event: KeyboardEvent) {
  const list = items();
  if (event.key === "Home" || event.key === "End") {
    event.preventDefault();
    (event.key === "Home" ? list[0] : list[list.length - 1])?.focus();
    return;
  }
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  event.preventDefault();
  const index = list.indexOf(document.activeElement as HTMLButtonElement);
  list[(index + (event.key === "ArrowDown" ? 1 : -1) + list.length) % list.length]?.focus();
}
onMounted(async () => {
  await nextTick();
  measure();
  if (menu.value && typeof ResizeObserver !== "undefined") {
    sizes = new ResizeObserver(measure);
    sizes.observe(menu.value);
  }
  window.addEventListener("resize", measure);
  items()[0]?.focus({ preventScroll: true });
});
/**
 * Closing hands the focus back to whatever had it, unless an item sent it
 * elsewhere: the row the menu is about, or the one beside it once that is gone.
 */
const returnTo = typeof document === "undefined" ? null : (document.activeElement as HTMLElement | null),
  around = typeof document === "undefined" ? [] : surroundings(returnTo);
onBeforeUnmount(() => {
  sizes?.disconnect();
  window.removeEventListener("resize", measure);
  const now = document.activeElement;
  if (!now || now === document.body || menu.value?.contains(now))
    void nextTick(() => {
      // What the item opened may have taken the focus in the meantime.
      returnFocusToOpener(returnTo, around);
      followFocus(returnTo, around);
    });
});
const TAKES_FOCUS = "a[href], button, input, select, textarea, summary, [tabindex], [contenteditable]";
/**
 * A press beside the menu closes it, and the rest of that press goes to what
 * was beneath: on nothing in particular, it would take the focus from the row.
 */
function closeBeside() {
  const press = (event: MouseEvent) => {
    if (!(event.target as Element).closest?.(TAKES_FOCUS)) event.preventDefault();
  };
  window.addEventListener("mousedown", press, { capture: true, once: true });
  setTimeout(() => window.removeEventListener("mousedown", press, { capture: true }), 700);
  emit("close");
}
</script>

<template>
  <Teleport :to="layer">
    <div class="context-menu-backdrop" @pointerdown="closeBeside" @contextmenu.prevent="emit('close')">
      <nav
        ref="menu"
        class="context-menu"
        :style="style"
        role="menu"
        :aria-label="label"
        @pointerdown.stop
        @contextmenu.prevent.stop
        @keydown.esc.stop.prevent="emit('close')"
        @keydown="move"
      >
        <div class="context-menu-title" aria-hidden="true">{{ label }}</div>
        <slot />
      </nav>
    </div>
  </Teleport>
</template>

<style>
.context-menu-backdrop {
  position: fixed;
  inset: 0;
  z-index: 70;
}
.context-menu {
  position: fixed;
  /* As wide as its longest item wherever it opens, not as what is left of the window there. */
  width: max-content;
  max-width: calc(100vw - 16px);
  max-height: calc(100vh - 16px);
  max-height: calc(100dvh - 16px);
  overflow: hidden auto;
  overscroll-behavior: contain;
  padding: 5px;
  background: var(--surface);
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-lg);
}
.context-menu > button {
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
.context-menu > button > svg {
  flex: none;
  color: var(--violet);
}
.context-menu > button:hover:not(:disabled),
.context-menu > button:focus-visible {
  background: var(--fill);
  color: var(--ink);
  outline: none;
}
.context-menu > button:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.context-menu > button.danger {
  color: var(--danger);
}
.context-menu > button.danger:hover:not(:disabled) {
  background: var(--danger-soft);
  color: var(--danger);
}
.context-menu > hr {
  border: 0;
  border-top: 1px solid var(--line);
  margin: 4px 6px;
}
.context-menu > .context-menu-note {
  max-width: 240px;
  margin: 0;
  padding: 6px 10px;
  font-size: var(--text-xs);
  line-height: 1.6;
  color: var(--ink-soft);
  white-space: normal;
}
.context-menu > .context-menu-title {
  display: none;
}
@media (max-width: 760px) {
  .context-menu > .context-menu-title {
    display: block;
    overflow: hidden;
    padding: 4px 12px 8px;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--muted);
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .context-menu > .context-menu-note {
    max-width: none;
    font-size: var(--text-sm);
  }
}
.context-menu > .context-menu-label {
  padding: 5px 10px 3px;
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--faint);
}
@media (pointer: coarse) {
  .context-menu > button {
    min-height: 44px;
  }
}
</style>
