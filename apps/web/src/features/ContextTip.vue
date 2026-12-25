<script setup lang="ts">
/**
 * What the composer says of its context, and the tip that says it in full.
 *
 * On a narrow pane only a 14px ring is left, and the browser's own `title` was
 * slow to come and easy to miss there. The mark is a button whose reach goes a
 * little past it without taking any room in the row. The tip is drawn on the
 * body, so neither the row nor the pane clips it.
 */
import { computed, nextTick, onBeforeUnmount, ref, useId, watch } from "vue";
import type { ContextUsage } from "./context-meter";
import { contextReading } from "./context-reading";
import { isComposingKey } from "./ime";
import { tipPosition } from "./tip-position";
import { useI18n } from "../i18n";

const props = defineProps<{
  usage?: ContextUsage;
  reported?: number;
  configured?: number;
  /** What there is to say when nothing can be measured: a count alone, or that none was reported. */
  text?: string;
}>();
const { t } = useI18n();
const reading = computed(() => contextReading(t, props.usage, props.reported, props.configured));
const label = computed(() => reading.value?.label ?? props.text ?? "");

/** Long enough that a pointer passing by opens nothing, short enough to feel immediate. */
const OPEN_DELAY = 80;
/** Time to move from the mark onto the tip. */
const CLOSE_DELAY = 120;
const id = useId();
const trigger = ref<HTMLButtonElement>(),
  tip = ref<HTMLElement>();
const open = ref(false);
const position = ref<{ left: number; top: number; maxHeight?: number }>({ left: 0, top: 0 });
let timer: ReturnType<typeof setTimeout> | undefined;
/** What the last press was made with; a click made from the keyboard has none. */
let pressed = "";

async function show() {
  clearTimeout(timer);
  open.value = true;
  await nextTick();
  place();
}
function hide() {
  clearTimeout(timer);
  open.value = false;
}
function place() {
  const anchor = trigger.value,
    box = tip.value;
  if (!anchor || !box) return;
  // Its pane was hidden under it.
  if (!anchor.getClientRects().length) return hide();
  position.value = tipPosition(
    anchor.getBoundingClientRect(),
    // Its whole height, also while it is being held to less.
    { width: box.offsetWidth, height: box.scrollHeight + box.offsetHeight - box.clientHeight },
    { width: document.documentElement.clientWidth, height: window.visualViewport?.height ?? window.innerHeight },
    // Clear of the row it stands in, whose send button is taller than the mark.
    { gap: 12 },
  );
}
function enter(event: PointerEvent) {
  if (event.pointerType !== "mouse") return;
  clearTimeout(timer);
  if (!open.value) timer = setTimeout(show, OPEN_DELAY);
}
function leave(event: PointerEvent) {
  if (event.pointerType !== "mouse") return;
  clearTimeout(timer);
  timer = setTimeout(hide, CLOSE_DELAY);
}
function focus() {
  if (trigger.value?.matches(":focus-visible")) void show();
}
/** A mouse has it open already; a finger or a key opens it and puts it away. */
function click() {
  if (open.value && pressed !== "mouse") hide();
  else void show();
  pressed = "";
}
function onOutside(event: PointerEvent) {
  const target = event.target as Node;
  if (!trigger.value?.contains(target) && !tip.value?.contains(target)) hide();
}
/** Ahead of the composer, whose own Esc cancels the running turn. */
function onKey(event: KeyboardEvent) {
  if (event.key !== "Escape" || isComposingKey(event)) return;
  event.preventDefault();
  event.stopPropagation();
  hide();
}
function listen(on: boolean) {
  const change = on ? "addEventListener" : "removeEventListener";
  document[change]("pointerdown", onOutside as EventListener, true);
  document[change]("keydown", onKey as EventListener, true);
  document[change]("scroll", place, true);
  window[change]("resize", place);
  window.visualViewport?.[change]("resize", place);
}
watch(open, listen);
// A new reading changes how wide the tip is, and where the mark stands.
watch(label, () => open.value && place(), { flush: "post" });
onBeforeUnmount(() => {
  clearTimeout(timer);
  // Closed in the same update as the unmount, the watcher has not run yet.
  listen(false);
});
</script>

<template>
  <button
    ref="trigger"
    type="button"
    class="context-tip-trigger"
    :aria-label="label"
    :aria-describedby="open ? id : undefined"
    @pointerenter="enter"
    @pointerleave="leave"
    @pointerdown="pressed = $event.pointerType"
    @mousedown.prevent
    @focus="focus"
    @blur="hide"
    @click="click"
  >
    <slot />
  </button>
  <Teleport to="body">
    <div
      v-if="open"
      :id="id"
      ref="tip"
      class="context-tip"
      role="tooltip"
      :style="{
        left: position.left + 'px',
        top: position.top + 'px',
        maxHeight: position.maxHeight === undefined ? undefined : position.maxHeight + 'px',
      }"
      @pointerenter="enter"
      @pointerleave="leave"
    >
      <template v-if="reading">
        <strong :class="reading.meter.level">{{
          t("Context {percent}% used", { percent: reading.meter.percent })
        }}</strong>
        <dl>
          <dt>{{ t("Used / limit") }}</dt>
          <dd>{{ reading.used }} / {{ reading.window }} tokens</dd>
          <dt>{{ t("Limit from") }}</dt>
          <dd>{{ reading.source }}</dd>
        </dl>
        <p v-if="reading.note">{{ reading.note }}</p>
      </template>
      <span v-else>{{ text }}</span>
    </div>
  </Teleport>
</template>

<style scoped>
.context-tip-trigger {
  position: relative;
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  min-height: 0;
  padding: 0;
  border: 0;
  border-radius: var(--radius-xs);
  background: none;
  color: inherit;
  font: inherit;
  white-space: nowrap;
  cursor: default;
}
/* The reach of the mark, not its size: as far as the gap to its neighbours, and
   within the row's height, so a lone ring is a 24 by 28 target. */
.context-tip-trigger::after {
  content: "";
  position: absolute;
  inset: 50% -5px auto;
  height: 28px;
  transform: translateY(-50%);
}
.context-tip {
  position: fixed;
  z-index: 60;
  width: max-content;
  max-width: min(320px, calc(100vw - 16px));
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 8px 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--surface);
  box-shadow: var(--shadow-lg);
  color: var(--ink);
  font-size: var(--text-xs);
  line-height: 1.5;
  animation: fade-in var(--duration-fast) var(--ease-out);
}
.context-tip strong {
  font-weight: 600;
}
.context-tip strong.high {
  color: var(--warn-ink);
}
.context-tip strong.full {
  color: var(--danger);
}
.context-tip dl {
  display: grid;
  grid-template-columns: auto 1fr;
  gap: 2px 12px;
  margin: 4px 0 0;
}
.context-tip dt {
  color: var(--muted);
}
.context-tip dd {
  margin: 0;
  font-variant-numeric: tabular-nums;
}
.context-tip p {
  margin: 4px 0 0;
  color: var(--ink-soft);
}
</style>
