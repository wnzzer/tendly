<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import { useI18n } from "../i18n";
import Icon from "./Icon.vue";
import TicketSlotsPopover from "./TicketSlotsPopover.vue";
import {
  nativeChats,
  nativeChatsWarning,
  nativeChatsWarningText,
  schedulerReady,
  schedulerSettings,
  type Ticket,
} from "./orchestrator";
import { formatTokens, type TicketTokens } from "./ticket-run";

/**
 * The head of the ticket panel, one quiet line: workers in a turn, slots taken
 * of the limit, tokens in all and today. While workers run, the tool each is
 * calling (its name only) follows on a line of its own. The slots open a small
 * panel with what can be changed or is rarely needed: the limit, each
 * endpoint's own, and the native processes with a sentence on what they are.
 * The native processes come up on the line itself only when they matter --
 * near their limit, or when a start was just refused for it. What no one
 * reported is left out or shows "—"; nothing is estimated.
 *
 * It stays one row however narrow the panel is: what is least needed gives way
 * first (today's tokens, the slot cells, the token sum, then the words beside
 * the counts), and all of it stays in the hovers and the slots' panel. The
 * warnings are the last to shorten and never leave.
 */
const props = defineProps<{
  tickets: readonly Ticket[];
  tokens: Record<string, TicketTokens>;
  now: number;
  profiles?: readonly EndpointProfile[];
}>();
const { t } = useI18n();

const active = computed(() =>
  props.tickets.filter(ticket => ticket.session_id && ticket.activity === "working" && ticket.stage !== "cancelled"),
);
const totals = computed(() => {
  const midnight = new Date(props.now);
  midnight.setHours(0, 0, 0, 0);
  const cumulative = { sum: 0, known: false, partial: false };
  const today = { sum: 0, known: false, partial: false };
  for (const ticket of props.tickets) {
    if (!ticket.session_id && !ticket.restarts?.length) continue;
    const usage = props.tokens[ticket.id];
    const missing = !usage?.available || usage.unmeasured.length > 0;
    cumulative.partial ||= missing;
    today.partial ||= missing;
    if (usage?.available) {
      cumulative.sum += usage.total;
      cumulative.known = true;
    }
    const dated = usage?.today;
    if (!dated?.available || Date.parse(dated.since) !== midnight.getTime()) {
      today.partial = true;
      continue;
    }
    today.sum += dated.total;
    today.known = true;
    today.partial ||= dated.undated > 0;
  }
  return { cumulative, today };
});

function count(value: { sum: number; known: boolean; partial: boolean }) {
  return value.known ? `${formatTokens(value.sum)}${value.partial ? "+" : ""}` : "—";
}

/** Slots as the scheduler counts them, across every super agent; "—" until the server says. */
const slots = computed(() => {
  const settings = schedulerSettings.value;
  const used = schedulerReady.value ? settings.slots_in_use?.total : undefined;
  const limit = settings.slots;
  const markers = Math.min(limit, 8);
  return {
    used,
    limit,
    full: used !== undefined && used >= limit,
    paused: !!settings.paused,
    markers: Array.from(
      { length: markers },
      (_, index) => used !== undefined && index < Math.ceil((Math.min(used, limit) * markers) / limit),
    ),
  };
});
const lowDisk = computed(() => schedulerSettings.value.disk_readings?.some(reading => reading.low));
const native = computed(() => nativeChats(schedulerSettings.value));
/** Why the native processes are on the line at all; nothing while they are well under their limit. */
const nativeWarning = computed(() => nativeChatsWarning(native.value));
const nativeTitle = computed(() =>
  native.value && nativeWarning.value
    ? [
        `${t("Native chats")} ${native.value.running}/${native.value.limit}` +
          (nativeWarning.value === "refused" ? ` · ${t("start refused")}` : ""),
        t(nativeChatsWarningText(nativeWarning.value)),
      ].join("\n")
    : "",
);
const slotTitle = computed(() =>
  [
    `${t("Slots")} ${slots.value.used ?? "—"}/${slots.value.limit}`,
    t("Worker sessions running at once; your own sessions do not count"),
    slots.value.full ? t("All slots are taken: queued tickets wait for one") : "",
    slots.value.paused ? t("Dispatch paused") : "",
  ]
    .filter(Boolean)
    .join("\n"),
);

/** The slots' panel: open on a click, shut by Esc, a click elsewhere or following its link. */
const root = ref<HTMLElement>(),
  slotButton = ref<HTMLButtonElement>(),
  open = ref(false);
function close(focus = false) {
  if (!open.value) return;
  open.value = false;
  if (focus) slotButton.value?.focus();
}
function onOutside(event: PointerEvent) {
  if (open.value && !root.value?.contains(event.target as Node)) open.value = false;
}

/** The sums as the line and the slots' panel word them; undefined for one nobody reported. */
const sums = computed(() => ({
  total: totals.value.cumulative.known ? count(totals.value.cumulative) : undefined,
  today: totals.value.today.known ? count(totals.value.today) : undefined,
}));
const totalTitle = computed(() =>
  [
    t("Reported worker tokens across all tickets. + indicates incomplete data."),
    sums.value.today && `${t("Today")} ${sums.value.today}`,
  ]
    .filter(Boolean)
    .join("\n"),
);

/**
 * How much the line has given up to stay one row, least needed first; each
 * step keeps the ones before it. Nothing here is lost: the hovers and the
 * slots' panel say all of it.
 */
const GIVES_WAY = ["today", "cells", "total", "workersWord", "slotWord", "longWarnings"] as const;
const tightness = ref(0);
const gone = computed(
  () =>
    Object.fromEntries(GIVES_WAY.map((part, index) => [part, tightness.value > index])) as Record<
      (typeof GIVES_WAY)[number],
      boolean
    >,
);
const line = ref<HTMLElement>();
let fitting = 0;
function overflows(element: HTMLElement) {
  const last = element.lastElementChild;
  if (!last) return false;
  const edge = element.getBoundingClientRect().right - parseFloat(getComputedStyle(element).paddingRight);
  return last.getBoundingClientRect().right > edge + 0.5;
}
/** Start from everything and take away one part at a time until the row holds; all of it before the next paint. */
async function fit() {
  const element = line.value;
  if (!element?.clientWidth) return;
  const run = ++fitting;
  tightness.value = 0;
  await nextTick();
  while (run === fitting && tightness.value < GIVES_WAY.length && overflows(element)) {
    tightness.value++;
    await nextTick();
  }
}
/** What the line reads, so it is fitted again when a count grows a digit or a warning comes and goes. */
const reads = computed(() =>
  [
    active.value.length,
    slots.value.used,
    slots.value.limit,
    slots.value.full,
    slots.value.paused,
    lowDisk.value,
    nativeWarning.value,
    native.value?.running,
    native.value?.limit,
    sums.value.total,
    sums.value.today,
    t("Slots"),
  ].join("|"),
);
let resized: ResizeObserver | undefined;
onMounted(() => {
  document.addEventListener("pointerdown", onOutside);
  if (line.value && typeof ResizeObserver !== "undefined") {
    resized = new ResizeObserver(() => void fit());
    resized.observe(line.value);
  }
  // The web font is narrower or wider than its fallback: measure again once it is in.
  void document.fonts?.ready.then(fit);
  watch(reads, () => void fit(), { flush: "post" });
  void fit();
});
onBeforeUnmount(() => {
  document.removeEventListener("pointerdown", onOutside);
  resized?.disconnect();
});
</script>

<template>
  <div ref="root" class="panel-status" @keydown.esc="open && ($event.stopPropagation(), close(true))">
    <div ref="line" class="status-line" :data-tightness="tightness">
      <span
        :class="['status-item', 'workers', { on: active.length }]"
        :title="gone.workersWord ? `${active.length} ${t('Active workers')}` : undefined"
        ><i class="status-dot" aria-hidden="true" /><b>{{ active.length }}</b
        ><span v-if="!gone.workersWord">{{ t("Active workers") }}</span></span
      >
      <button
        ref="slotButton"
        type="button"
        :class="['status-item', 'slot-metric', { full: slots.full, paused: slots.paused }]"
        :title="slotTitle"
        aria-haspopup="dialog"
        :aria-expanded="open"
        data-slots
        @click="open = !open"
      >
        {{ t("Slots") }}
        <span v-if="!gone.cells" class="slot-bar" aria-hidden="true"
          ><i v-for="(used, index) in slots.markers" :key="index" :class="{ used }" /></span
        ><b>{{ slots.used ?? "—" }}/{{ slots.limit }}</b
        ><template v-if="!gone.slotWord"
          ><em v-if="slots.paused" class="slot-flag">{{ t("Paused") }}</em
          ><em v-else-if="slots.full" class="slot-flag">{{ t("Full") }}</em></template
        ><Icon class="slot-caret" name="chevron" :size="10" />
      </button>
      <span v-if="lowDisk" class="status-item disk-warning" :title="t('Low disk space')" data-disk-warning>{{
        t(gone.longWarnings ? "Low disk" : "Low disk space")
      }}</span>
      <button
        v-if="native && nativeWarning"
        type="button"
        :class="['status-item', 'native-warning', nativeWarning]"
        :title="nativeTitle"
        data-native-warning
        @click="open = true"
      >
        {{ t(gone.longWarnings ? "Native" : "Native chats") }} <b>{{ native.running }}/{{ native.limit }}</b
        ><template v-if="nativeWarning === 'refused' && !gone.longWarnings"> · {{ t("start refused") }}</template>
      </button>
      <span v-if="sums.total && !gone.total" class="status-item tokens" :title="totalTitle"
        ><b>{{ sums.total }}</b
        ><small>{{ t("tok") }}</small></span
      >
      <span
        v-if="sums.today && !gone.today"
        class="status-item tokens"
        :title="t('Reported worker tokens since local midnight. + indicates incomplete data.')"
        >{{ t("Today") }} <b>{{ sums.today }}</b></span
      >
    </div>
    <ul v-if="active.length" class="tools" :aria-label="t('Current tools')">
      <li v-for="ticket in active" :key="ticket.id" :title="ticket.title">
        <span class="worker-key">{{ ticket.key }}</span>
        <span class="worker-tool">{{ ticket.run?.tool || "—" }}</span>
      </li>
    </ul>
    <TicketSlotsPopover
      v-if="open"
      class="slot-popover"
      :profiles="profiles"
      :total="sums.total"
      :today="sums.today"
      @close="close()"
    />
  </div>
</template>

<style scoped>
/* No card: the line sits on the panel like its header does, in the small muted type of a ticket's state word. */
.panel-status {
  position: relative;
  flex: none;
  min-width: 0;
  margin: 0 var(--space-3) var(--space-2);
  padding: 0 var(--space-2);
  color: var(--muted);
  font-size: var(--text-xs);
  line-height: 1.5;
}
.disk-warning {
  color: var(--warn-ink);
}
/* One row, always: the script takes parts away until it holds, and what is still too long for it is clipped.
   Items part by a middle dot hung in the gap. */
.status-line {
  display: flex;
  align-items: center;
  gap: 0 var(--space-3);
  margin: 0 -5px;
  padding: 0 5px;
  overflow-x: clip;
}
.status-item {
  position: relative;
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 4px;
  min-height: 24px;
  white-space: nowrap;
}
.status-item + .status-item::before {
  content: "·";
  position: absolute;
  left: calc(var(--space-3) / -2);
  color: var(--faint);
  transform: translateX(-50%);
  pointer-events: none;
}
b {
  color: var(--ink-soft);
  font-weight: 500;
  font-variant-numeric: tabular-nums;
}
.status-dot {
  flex: none;
  box-sizing: border-box;
  width: 7px;
  height: 7px;
  margin-right: 2px;
  border-radius: 50%;
  box-shadow: inset 0 0 0 1.5px var(--faint);
}
.workers.on .status-dot {
  background: var(--focus);
  box-shadow: none;
  animation: status-pulse 1.6s ease-in-out infinite;
}
.workers.on b {
  color: var(--ink);
}
button.status-item {
  margin: 0 -5px;
  padding: 0 5px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  cursor: pointer;
}
/* The button's own inset must not move the dot that parts it from the item before. */
.status-item + button.status-item::before {
  left: calc(var(--space-3) / -2 + 5px);
}
@media (hover: hover) {
  button.status-item:hover {
    background: var(--fill);
    color: var(--ink);
  }
}
.slot-metric[aria-expanded="true"] {
  background: var(--fill);
  color: var(--ink);
}
button.status-item:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: -2px;
}
/* The slots: a short bar of cells, filled for each one taken; amber with a word when none is left. */
.slot-bar {
  display: inline-flex;
  gap: 2px;
}
.slot-bar i {
  width: 3px;
  height: 9px;
  border-radius: var(--radius-xs);
  background: var(--line-strong);
}
.slot-bar i.used {
  background: var(--focus);
}
.slot-metric.full .slot-bar i.used {
  background: var(--warn);
}
.slot-flag {
  color: var(--warn-ink);
  font-style: normal;
}
.slot-metric.paused .slot-flag {
  color: var(--muted);
}
/* With its word gone for room, the count itself says no slot is left. */
.status-line[data-tightness="5"] .slot-metric.full:not(.paused) b,
.status-line[data-tightness="6"] .slot-metric.full:not(.paused) b {
  color: var(--warn-ink);
}
.slot-caret {
  flex: none;
  color: var(--faint);
  transform: rotate(90deg);
}
.slot-metric[aria-expanded="true"] .slot-caret {
  transform: rotate(-90deg);
}
/* Only there when it matters, so it may be warm: the one colored thing on the line. */
.native-warning,
.native-warning b {
  color: var(--warn-ink);
}
.tokens small {
  margin-left: -2px;
  color: var(--faint);
  font-size: inherit;
}
.tokens b {
  color: var(--muted);
  font-weight: 400;
}
/* Who is in a turn and the tool each is in: names only, under the line and in step with its text. */
.tools {
  display: flex;
  flex-wrap: wrap;
  gap: 0 var(--space-3);
  max-height: 4.5em;
  margin: 0;
  padding: 0 0 2px 13px;
  overflow: auto;
  list-style: none;
}
.tools li {
  display: inline-flex;
  gap: 5px;
  min-width: 0;
  max-width: 100%;
  white-space: nowrap;
}
.worker-key {
  flex: none;
  color: var(--faint);
}
.worker-tool {
  min-width: 0;
  overflow: hidden;
  color: var(--ink-soft);
  text-overflow: ellipsis;
}
.slot-popover {
  position: absolute;
  top: calc(100% + 2px);
  right: 0;
  left: 0;
  z-index: 6;
}
@keyframes status-pulse {
  50% {
    opacity: 0.35;
  }
}
@media (prefers-reduced-motion: reduce) {
  .workers.on .status-dot {
    animation: none;
  }
}
@media (pointer: coarse), (max-width: 600px) {
  .status-item {
    min-height: 32px;
  }
}
</style>
