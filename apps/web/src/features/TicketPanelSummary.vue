<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";
import Icon from "./Icon.vue";
import StatusBadge from "./StatusBadge.vue";
import TicketSlotsPopover from "./TicketSlotsPopover.vue";
import {
  nativeChats,
  nativeChatsWarning,
  nativeChatsWarningText,
  schedulerReady,
  schedulerSettings,
  SLOT_WORK_TEXT,
  SLOTLESS_REASON_TEXT,
  workingWithoutSlot,
  type Ticket,
  slotsForOthersText,
} from "./orchestrator";
import { reviewSummaryCounts } from "./ticket-review";
import { formatTokens, type TicketTokens } from "./ticket-run";

/**
 * The head of the ticket panel, one quiet line: how many work of how many may,
 * tokens in all and today. The first is one number, the slots taken as the
 * server counts them (every super agent's workers, reviews and repairs); a
 * worker of this panel that is in a turn without a slot is not in it but said
 * beside it, "+1 no slot". While workers run, the tool each is calling (its
 * name only) follows on a line of its own. The count opens a small panel with
 * who holds the slots and what can be changed or is rarely needed: the limit,
 * each endpoint's own, and the native processes with a sentence on what they are.
 * The native processes come up on the line itself only when they matter --
 * near their limit, or when a start was just refused for it. What no one
 * reported is left out or shows "—"; nothing is estimated.
 *
 * It stays one row however narrow the panel is: what is least needed gives way
 * first (today's tokens, the slot cells, the token sum, then the words beside
 * the counts), and all of it stays in the hovers and the slots' panel. The
 * count itself never leaves; the warnings are the last to shorten.
 */
const props = defineProps<{
  tickets: readonly Ticket[];
  tokens: Record<string, TicketTokens>;
  now: number;
  profiles?: readonly EndpointProfile[];
  activeFilter?: string;
}>();
const emit = defineEmits<{
  filter: [value: "review_running" | "review_attention" | "review_waiting"];
}>();
const { t } = useI18n();
const reviews = computed(() => reviewSummaryCounts(props.tickets, props.now));

/** This panel's workers in a turn, for the tools they are in; the count on the line is the server's. */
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
/**
 * Who holds the slots (any super agent's tickets, as the server names them)
 * and which of this panel's workers in a turn hold none, with why. Without the
 * server's names nobody can be said to hold none.
 */
const holders = computed(() => (schedulerReady.value ? schedulerSettings.value.slots_in_use?.tickets : undefined));
const slotless = computed(() => (holders.value ? workingWithoutSlot(props.tickets, holders.value) : []));
const slotlessById = computed(() => new Map(slotless.value.map(entry => [entry.ticket.id, entry.reason])));
const slotlessLine = computed(() =>
  slotless.value.length
    ? t("Working without a slot: {workers}", {
        workers: slotless.value
          .map(({ ticket, reason }) =>
            t("{key} ({reason})", { key: ticket.key, reason: t(SLOTLESS_REASON_TEXT[reason]) }),
          )
          .join(t(", ")),
      })
    : "",
);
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
/** The count in full, for the hover and a screen reader: whatever the line drops for room is still in it. */
const slotLabel = computed(() =>
  [
    `${t("At work")} ${slots.value.used ?? "—"}/${slots.value.limit}`,
    slots.value.paused ? t("Paused") : slots.value.full ? t("Full") : "",
  ]
    .filter(Boolean)
    .join(" · "),
);
const ownTickets = computed(() => new Set(props.tickets.map(ticket => ticket.id)));
const slotTitle = computed(() =>
  [
    slotLabel.value,
    slotsForOthersText(t),
    holders.value?.length
      ? t("Holding a slot: {keys}", {
          keys: holders.value
            .map(holder =>
              t("{key} ({reason})", {
                key: holder.key,
                reason: [
                  t(SLOT_WORK_TEXT[holder.work ?? "worker"]),
                  ownTickets.value.has(holder.id) ? "" : t("another super agent"),
                ]
                  .filter(Boolean)
                  .join(" · "),
              }),
            )
            .join(t(", ")),
        })
      : "",
    slotlessLine.value,
    t("Workers and reviewers working at once; your own sessions do not count"),
    t("Super agents hold no slot; nor does a worker or reviewer that is idle or waits for you"),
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
    t("Reported tokens of workers and their reviewers across all tickets. + indicates incomplete data."),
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
const GIVES_WAY = ["today", "cells", "total", "slotlessWord", "workWord", "slotWord", "longWarnings"] as const;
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
    slotless.value.length,
    slots.value.used,
    slots.value.limit,
    slots.value.full,
    slots.value.paused,
    nativeWarning.value,
    native.value?.running,
    native.value?.limit,
    sums.value.total,
    sums.value.today,
    t("At work"),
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
  <div
    ref="root"
    class="panel-status"
    @keydown.esc="open && !isComposingKey($event) && ($event.stopPropagation(), close(true))"
  >
    <div ref="line" class="status-line" :data-tightness="tightness">
      <button
        ref="slotButton"
        type="button"
        :class="[
          'status-item',
          'slot-metric',
          { on: slots.used, full: slots.full, paused: slots.paused, wordless: gone.slotWord },
        ]"
        :title="slotTitle"
        :aria-label="slotLabel"
        aria-haspopup="dialog"
        :aria-expanded="open"
        data-slots
        @click="open = !open"
      >
        <i class="status-dot" aria-hidden="true" /><span v-if="!gone.workWord">{{ t("At work") }}</span
        ><b>{{ slots.used ?? "—" }}/{{ slots.limit }}</b
        ><span v-if="!gone.cells" class="slot-bar" aria-hidden="true"
          ><i v-for="(used, index) in slots.markers" :key="index" :class="{ used }" /></span
        ><template v-if="!gone.slotWord"
          ><em v-if="slots.paused" class="slot-flag">{{ t("Paused") }}</em
          ><em v-else-if="slots.full" class="slot-flag">{{ t("Full") }}</em></template
        ><Icon class="slot-caret" name="chevron" :size="10" />
      </button>
      <button
        v-if="slotless.length"
        type="button"
        class="status-item slotless-extra"
        :title="slotlessLine"
        :aria-label="`+${slotless.length} ${t('no slot')} · ${slotlessLine}`"
        aria-haspopup="dialog"
        :aria-expanded="open"
        data-slotless-extra
        @click="open = !open"
      >
        <span>+{{ slotless.length }}</span
        ><span v-if="!gone.slotlessWord">{{ t("no slot") }}</span>
      </button>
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
        :title="t('Reported tokens of workers and their reviewers since local midnight. + indicates incomplete data.')"
        >{{ t("Today") }} <b>{{ sums.today }}</b></span
      >
    </div>
    <div
      v-if="reviews.running || reviews.attention || reviews.waiting"
      class="review-line"
      role="group"
      :aria-label="t('Cross-review')"
    >
      <button
        v-if="reviews.running"
        type="button"
        :class="['review-filter', 'running', { active: activeFilter === 'review_running' }]"
        data-review-filter="review_running"
        :aria-pressed="activeFilter === 'review_running'"
        :title="t('Filter tickets under cross-review')"
        @click="emit('filter', 'review_running')"
      >
        <StatusBadge inline kind="review" live />
        <span>{{ t("{count} reviews in progress", { count: String(reviews.running) }) }}</span>
      </button>
      <button
        v-if="reviews.attention"
        type="button"
        :class="['review-filter', 'attention', { active: activeFilter === 'review_attention' }]"
        data-review-filter="review_attention"
        :aria-pressed="activeFilter === 'review_attention'"
        :title="t('Filter tickets needing review attention')"
        @click="emit('filter', 'review_attention')"
      >
        <StatusBadge inline kind="failed" />
        <span>{{ t("{count} reviews need attention", { count: String(reviews.attention) }) }}</span>
      </button>
      <button
        v-if="reviews.waiting"
        type="button"
        :class="['review-filter', 'waiting', { active: activeFilter === 'review_waiting' }]"
        data-review-filter="review_waiting"
        :aria-pressed="activeFilter === 'review_waiting'"
        :title="t('Filter tickets waiting for a review endpoint')"
        @click="emit('filter', 'review_waiting')"
      >
        <StatusBadge inline kind="waiting" />
        <span>{{ t("{count} waiting for review endpoint", { count: String(reviews.waiting) }) }}</span>
      </button>
    </div>
    <ul v-if="active.length" class="tools" :aria-label="t('Current tools')">
      <li v-for="ticket in active" :key="ticket.id" :title="ticket.title">
        <span class="worker-key">{{ ticket.key }}</span>
        <span class="worker-tool">{{ ticket.run?.tool || "—" }}</span>
        <small
          v-if="slotlessById.get(ticket.id)"
          class="worker-slotless"
          data-slotless
          :title="t(SLOTLESS_REASON_TEXT[slotlessById.get(ticket.id)!])"
          >{{ t("no slot") }}</small
        >
      </li>
    </ul>
    <TicketSlotsPopover
      v-if="open"
      class="slot-popover"
      :profiles="profiles"
      :tickets="tickets"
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
.slot-metric.on .status-dot {
  background: var(--focus);
  box-shadow: none;
  animation: dot-breathe 1.8s ease-out infinite;
}
.slot-metric.on b {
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
.slot-metric.wordless.full:not(.paused) b {
  color: var(--warn-ink);
}
/* Beside the count, not in it: quieter than what it stands next to. */
.slotless-extra {
  color: var(--faint);
  font-variant-numeric: tabular-nums;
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
.review-line {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  padding: 2px 0 4px;
}
.review-filter {
  --badge-ground: var(--surface);
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-height: 22px;
  padding: 0 8px 0 6px;
  border: 0;
  border-radius: var(--radius-full);
  background: var(--fill);
  color: var(--ink-soft);
  font: inherit;
  font-size: var(--text-xs);
  line-height: 16px;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
  cursor: pointer;
}
.review-filter.running {
  --badge-ground: var(--violet-soft);
  background: var(--violet-soft);
  color: var(--violet);
}
.review-filter.attention {
  --badge-ground: var(--danger-soft);
  box-shadow: inset 0 0 0 1px var(--danger-line);
  background: var(--danger-soft);
  color: var(--danger-ink);
  font-weight: 500;
}
.review-filter.waiting {
  --badge-ground: var(--warn-soft);
  box-shadow: inset 0 0 0 1px var(--warn-line);
  background: var(--warn-soft);
  color: var(--warn-ink);
}
.review-filter:hover {
  filter: brightness(0.96);
}
.review-filter.active {
  outline: 2px solid var(--focus);
  outline-offset: -1px;
  font-weight: 600;
}
.review-filter:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 1px;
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
/* A worker in a turn that holds no slot: said once, quietly: the count does not have it. */
.worker-slotless {
  flex: none;
  color: var(--faint);
  font-size: inherit;
}
.slot-popover {
  position: absolute;
  top: calc(100% + 2px);
  right: 0;
  left: 0;
  z-index: 6;
}
@media (prefers-reduced-motion: reduce) {
  .slot-metric.on .status-dot {
    animation: none;
  }
}
@media (pointer: coarse), (max-width: 600px) {
  .status-item {
    min-height: 32px;
  }
}
</style>
