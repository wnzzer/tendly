<script setup lang="ts" generic="T">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { measureElement, observeElementOffset, useVirtualizer, type Virtualizer } from "@tanstack/vue-virtual";

/**
 * A conversation as a window onto its rows, like OpenClaw's: only those near
 * the view are in the page, between two spacers sized from the heights the
 * others were measured at (or estimated, until seen). Rows keep their height
 * by key, so rows put in front shift nothing.
 *
 * Its own component so that scrolling, which moves the window every frame,
 * re-renders this and not the pane around it: the composer, menus and docks
 * are none of a scroll's business.
 */
const props = defineProps<{
  rows: readonly T[];
  keys: readonly string[];
  scrollElement: HTMLElement | undefined;
  /** Where the rows begin inside the scrolled element. */
  scrollMargin: number;
  /** A row's height before it has been measured. */
  estimate: (index: number) => number;
  /** Told each measured height, to be remembered across views. */
  measured?: (index: number, height: number) => void;
  /** The height a row was measured at before, at the width the view has now. */
  known?: (index: number) => number | undefined;
  /** How wide the view is: at another width, every row is another height. */
  width?: number;
  /** The person has their hand on the view, or had just now: nothing else moves it. */
  held?: () => boolean;
  /** What else a row's content depends on, beyond the row itself. */
  memo: readonly unknown[];
}>();
const emit = defineEmits<{
  /** The rows' total height changed: a view following the newest output follows it. */
  resize: [];
  /** Other rows came into the window. */
  range: [];
}>();

/** The rows measured at the width the view has now. */
const sized = new Set<string>();
/** Tells the virtualizer where the view is, as a scroll does. */
type Tell = (offset: number, scrolling: boolean) => void;
let tellOffset: Tell | undefined;
const virtualizer = useVirtualizer(
  computed(() => ({
    count: props.rows.length,
    getScrollElement: () => props.scrollElement ?? null,
    estimateSize: props.estimate,
    measureElement: (
      element: Element,
      entry: ResizeObserverEntry | undefined,
      instance: Parameters<typeof measureElement>[2],
    ) => {
      const height = measureElement(element, entry, instance);
      const index = Number((element as HTMLElement).dataset.index),
        key = props.keys[index];
      if (key !== undefined) sized.add(key);
      props.measured?.(index, height);
      return height;
    },
    overscan: 6,
    getItemKey: (index: number) => props.keys[index] ?? index,
    scrollMargin: props.scrollMargin,
    // A conversation opens at its newest rows: before the scrolled element has
    // been measured (and when rendered on the server) the window is the last ones.
    initialRect: { width: 0, height: 1200 },
    initialOffset: Number.MAX_SAFE_INTEGER,
    observeElementOffset: (instance: Virtualizer<HTMLElement, Element>, tell: Tell) => {
      tellOffset = tell;
      return observeElementOffset(instance, tell);
    },
  })),
);

// A row measured above the view has the view moved by what it grew, to keep
// what is read in place. The virtualizer leaves that out for a row measured
// before when the view is going up; such a row (a call that was left open, a
// width that changed) then pushed what was read by all it had changed.
// iOS WebKit stops a coasting scroll that is moved, so there the virtualizer
// saves those moves for when it stops and makes them all at once: a flick
// through older rows jumped by everything they grew. On iOS, rows measured
// mid-scroll move nothing.
const iosWebKit =
  typeof navigator !== "undefined" &&
  (/iP(hone|od|ad)/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 0));
/** Heights are being taken in for rows out of view, and the place is kept by hand (`takeHeights`). */
let taking = false;
virtualizer.value.shouldAdjustScrollPositionOnItemSizeChange = (item, _delta, instance) => {
  if (taking || (iosWebKit && instance.isScrolling)) return false;
  // Seen for the first time, it counts when it starts above the view; seen before, when it lies wholly above it.
  const offset = (instance.scrollOffset ?? 0) + instance.scrollAdjustments;
  return instance.itemSizeCache.has(item.key) ? item.end <= offset : item.start < offset;
};

const visible = computed(() =>
  virtualizer.value
    .getVirtualItems()
    .map(virtual => ({ key: String(virtual.key), index: virtual.index, row: props.rows[virtual.index]! })),
);
const padding = computed(() => {
  const items = virtualizer.value.getVirtualItems(),
    first = items[0],
    last = items[items.length - 1];
  if (!first || !last) return { top: 0, bottom: 0 };
  return {
    top: first.start - props.scrollMargin,
    bottom: Math.max(0, virtualizer.value.getTotalSize() - (last.end - props.scrollMargin)),
  };
});
// While scrolling, nothing under a resting pointer is hovered: rows passing
// beneath it would otherwise restyle, and animate their hover controls, each frame.
const scrolling = computed(() => virtualizer.value.isScrolling);
const measure = (element: unknown) => {
  if (element instanceof Element) virtualizer.value.measureElement(element);
};

watch(
  () => virtualizer.value.getTotalSize(),
  () => emit("resize"),
);
watch(
  () => visible.value.map(row => row.key).join("\n"),
  () => emit("range"),
);

// It only learns where the view is from a scroll, and a conversation that fits
// has none: still taken to be at its end, its first rows would be left out.
watch(
  () => [props.scrollElement, props.scrollMargin, props.rows.length, virtualizer.value.getTotalSize()],
  () => {
    const el = props.scrollElement,
      { scrollOffset, isScrolling } = virtualizer.value;
    if (!el || isScrolling || scrollOffset === null) return;
    const end = Math.max(0, el.scrollHeight - el.clientHeight);
    if (scrollOffset > end) tellOffset?.(end, false);
  },
  { flush: "post", immediate: true },
);

/**
 * Rows measured before they are seen. Scrolled to unmeasured, each one moves
 * the scroll position (and the scrollbar's thumb) by what its estimate was off,
 * and on iOS what is being read as well. So while the view is at rest and the
 * browser has nothing to do, those out of view are laid out a few at a time in
 * a box that is not shown, nearest first, and their heights taken in without
 * moving what is on the screen.
 */
const gauging = shallowRef<{ key: string; index: number; row: T }[]>([]),
  root = ref<HTMLElement>(),
  gaugeBox = ref<HTMLElement>();
/** After the rows or the width changed, or while the person has their hand on the view. */
const SETTLE_MS = 200;
/** What one turn lays out: one long reply, or a few short rows. More would hold up a key. */
const TURN_HEIGHT = 500;
const TURN_ROWS = 4;
let restTimer: ReturnType<typeof setTimeout> | undefined,
  idle: number | undefined,
  touching = false;
// Safari has no idle callback: there, a pause between turns.
const whenIdle = (run: () => void) =>
  typeof requestIdleCallback === "function" ? requestIdleCallback(run) : window.setTimeout(run, 50);
const cancelIdle = (id: number) =>
  typeof cancelIdleCallback === "function" ? cancelIdleCallback(id) : clearTimeout(id);
function stopGauge() {
  clearTimeout(restTimer);
  if (idle !== undefined) cancelIdle(idle);
  restTimer = idle = undefined;
}
function planGauge(delay: number) {
  stopGauge();
  restTimer = setTimeout(() => (idle = whenIdle(() => void gauge())), delay);
}
const atRest = () => !!props.scrollElement?.clientWidth && !touching && !virtualizer.value.isScrolling;
/** The rows to lay out next, up from the view and then down from it; those whose height is known only need it taken in. */
function nextRows() {
  const items = virtualizer.value.getVirtualItems(),
    known: [index: number, height: number][] = [],
    unseen: number[] = [];
  let height = 0;
  const full = () => height >= TURN_HEIGHT || unseen.length >= TURN_ROWS;
  const look = (index: number) => {
    if (sized.has(props.keys[index]!)) return;
    const before = props.known?.(index);
    if (before !== undefined) return void known.push([index, before]);
    unseen.push(index);
    height += props.estimate(index);
  };
  for (let index = (items[0]?.index ?? props.rows.length) - 1; index >= 0 && !full(); index--) look(index);
  for (let index = (items.at(-1)?.index ?? props.rows.length) + 1; index < props.rows.length && !full(); index++)
    look(index);
  return { known, unseen };
}
async function gauge() {
  idle = undefined;
  // Moving again: the end of the scroll plans the next turn.
  if (!atRest() || gauging.value.length) return;
  if (props.held?.()) return planGauge(SETTLE_MS);
  const { known, unseen } = nextRows();
  if (!known.length && !unseen.length) return;
  gauging.value = unseen.map(index => ({ key: props.keys[index]!, index, row: props.rows[index]! }));
  await nextTick();
  const boxes = [...(gaugeBox.value?.children ?? [])] as HTMLElement[],
    heights = [...known];
  gauging.value.forEach(({ key, index, row }, at) => {
    const height = boxes[at]?.offsetHeight;
    // The rows may have changed while these were laid out.
    if (!height || props.keys[index] !== key || props.rows[index] !== row) return;
    props.measured?.(index, height);
    heights.push([index, height]);
  });
  gauging.value = [];
  if (atRest() && !props.held?.()) await takeHeights(heights);
  planGauge(0);
}
/** Takes in heights of rows out of view, with the row at the top of the view staying where it is. */
async function takeHeights(heights: readonly [index: number, height: number][]) {
  const list = virtualizer.value,
    el = props.scrollElement;
  if (!el) return;
  const top = el.getBoundingClientRect().top,
    held = [...(root.value?.querySelectorAll<HTMLElement>(":scope > .chat-row") ?? [])].find(
      row => row.getBoundingClientRect().bottom > top,
    ),
    at = held?.getBoundingClientRect().top ?? 0,
    index = Number(held?.dataset.index),
    before = held ? list.measurementsCache[index]?.start : undefined;
  taking = true;
  for (const [row, height] of heights) {
    sized.add(props.keys[row]!);
    if (list.measurementsCache[row]?.size !== height) list.resizeItem(row, height);
  }
  taking = false;
  // Brings the rows' places up to date.
  list.getTotalSize();
  const after = held ? list.measurementsCache[index]?.start : undefined;
  if (before === undefined || after === undefined || before === after) return;
  // The window is drawn for where the view is about to be.
  tellOffset?.(el.scrollTop + after - before, false);
  await nextTick();
  const moved = held!.isConnected ? held!.getBoundingClientRect().top - at : after - before;
  if (Math.abs(moved) >= 0.5) el.scrollTop += moved;
}
watch(
  () => props.width,
  () => sized.clear(),
  { flush: "sync" },
);
watch(
  [() => props.scrollElement, () => props.width, () => props.keys.length, () => props.keys[0]],
  () => planGauge(SETTLE_MS),
  { flush: "post" },
);
// A scroll of its own, keeping the place or the bottom, ends the same way: the next turn follows at once.
watch(scrolling, moving => (moving ? stopGauge() : planGauge(0)));
onMounted(() => planGauge(SETTLE_MS));
onBeforeUnmount(stopGauge);
// A finger resting on the view is about to move it.
watch(
  () => props.scrollElement,
  (el, _, onCleanup) => {
    if (!el) return;
    const touched = new AbortController(),
      options = { passive: true, signal: touched.signal };
    el.addEventListener("touchstart", () => (touching = true), options);
    for (const type of ["touchend", "touchcancel"])
      el.addEventListener(
        type,
        event => {
          touching = (event as TouchEvent).touches.length > 0;
          if (!touching) planGauge(SETTLE_MS);
        },
        options,
      );
    onCleanup(() => touched.abort());
  },
  { immediate: true },
);

defineExpose({ virtualizer });
</script>

<template>
  <div
    ref="root"
    :class="['chat-rows', { 'is-scrolling': scrolling }]"
    :style="{ paddingTop: padding.top + 'px', paddingBottom: padding.bottom + 'px' }"
  >
    <div
      v-for="{ key, index, row } in visible"
      :key="key"
      :data-index="index"
      :ref="measure"
      class="chat-row"
      v-memo="[row, index, ...memo]"
    >
      <slot :row="row" :index="index" />
    </div>
    <div v-if="gauging.length" ref="gaugeBox" class="chat-gauge" aria-hidden="true">
      <div v-for="{ key, index, row } in gauging" :key="key" class="chat-gauge-row">
        <slot :row="row" :index="index" />
      </div>
    </div>
  </div>
</template>

<style scoped>
/* One row: its own margins stay inside it (flow-root), so its measured height
   is the room it takes; contained, laying it out stays inside it. */
.chat-row,
.chat-gauge-row {
  display: flow-root;
  contain: layout paint style;
}
.chat-rows {
  position: relative;
}
/* As wide as the rows, with no room of its own: what is in it is laid out, never drawn. */
.chat-gauge {
  position: absolute;
  inset: 0 0 auto;
  height: 0;
  overflow: hidden;
  contain: strict;
  visibility: hidden;
}
.chat-rows.is-scrolling {
  pointer-events: none;
}
</style>
