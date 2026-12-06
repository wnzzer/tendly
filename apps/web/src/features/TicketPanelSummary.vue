<script setup lang="ts">
import { computed, ref } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import { useI18n } from "../i18n";
import Icon from "./Icon.vue";
import SlotStepper from "./SlotStepper.vue";
import {
  nativeChatActivity,
  nativeChatDetail,
  nativeChats,
  schedulerReady,
  schedulerSettings,
  type Ticket,
} from "./orchestrator";
import { formatTokens, type TicketTokens } from "./ticket-run";

/**
 * The head of the ticket panel: what is moving now and what it costs. Folded,
 * one line -- workers in a turn, slots taken of the limit, native processes,
 * tokens in all and today. Open, the tool each worker is calling (its name
 * only), the slot limit to change, each endpoint's own limit and what the
 * native processes are doing. What no one reported shows "—"; nothing is
 * estimated.
 */
const props = defineProps<{
  tickets: readonly Ticket[];
  tokens: Record<string, TicketTokens>;
  now: number;
  profiles?: readonly EndpointProfile[];
}>();
const { t } = useI18n();

/** Open or folded as the person last left it; first seen, open on a wide screen and folded on a phone. */
const OPEN_KEY = "tendly.panel-summary-open";
function initiallyOpen() {
  try {
    const kept = localStorage.getItem(OPEN_KEY);
    if (kept) return kept === "1";
    return !window.matchMedia("(max-width: 600px)").matches;
  } catch {
    return true;
  }
}
const opened = ref(typeof window === "undefined" ? true : initiallyOpen());
function toggled(event: Event) {
  // A <details> rendered open fires "toggle" too; only a change the person made is kept.
  const open = (event.target as HTMLDetailsElement).open;
  if (open === opened.value) return;
  opened.value = open;
  try {
    localStorage.setItem(OPEN_KEY, opened.value ? "1" : "0");
  } catch {
    /* Private browsing: it opens as it would the first time. */
  }
}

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
const endpointName = (id: string) => props.profiles?.find(profile => profile.id === id)?.name ?? id.slice(0, 8);
/** Each endpoint with a limit of its own, and how many of its workers run now. */
const endpoints = computed(() => {
  const settings = schedulerSettings.value;
  return Object.entries(settings.per_endpoint ?? {})
    .map(([id, limit]) => ({
      id,
      name: endpointName(id),
      limit,
      used: settings.slots_in_use ? (settings.slots_in_use.by_endpoint[id] ?? 0) : undefined,
    }))
    .sort((a, b) => a.name.localeCompare(b.name));
});
const lowDisk = computed(() => schedulerSettings.value.disk_readings?.some(reading => reading.low));
const native = computed(() => nativeChats(schedulerSettings.value));
const nativeDetail = computed(() =>
  native.value ? nativeChatDetail(native.value, activity => t(nativeChatActivity(activity))) : "",
);
const slotTitle = computed(() =>
  [
    t("Worker sessions running at once; your own sessions do not count"),
    slots.value.full ? t("All slots are taken: queued tickets wait for one") : "",
    slots.value.paused ? t("Dispatch paused") : "",
  ]
    .filter(Boolean)
    .join("\n"),
);
</script>

<template>
  <details class="panel-summary" :open="opened" @toggle="toggled">
    <summary>
      <Icon class="summary-arrow" name="chevron" :size="12" />
      <span class="summary-metrics">
        <span
          >{{ t("Active workers") }} <b>{{ active.length }}</b></span
        >
        <span :class="['slot-metric', { full: slots.full, paused: slots.paused }]" :title="slotTitle" data-slots
          >{{ t("Slots") }}
          <span class="slot-bar" aria-hidden="true"
            ><i v-for="(used, index) in slots.markers" :key="index" :class="{ used }" /></span
          ><b>{{ slots.used ?? "—" }}/{{ slots.limit }}</b
          ><em v-if="slots.paused" class="slot-flag">{{ t("Paused") }}</em
          ><em v-else-if="slots.full" class="slot-flag">{{ t("Full") }}</em></span
        >
        <span v-if="lowDisk" class="disk-warning">{{ t("Low disk space") }}</span>
        <span v-if="native" :title="t('Native chat processes Tendly supervises, of the most it can run at once')"
          >{{ t("Native chats") }} <b>{{ native.running }}/{{ native.limit }}</b></span
        >
        <span :title="t('Reported worker tokens across all tickets. + indicates incomplete data.')"
          >{{ t("Total tokens") }} <b>{{ count(totals.cumulative) }}</b></span
        >
        <span :title="t('Reported worker tokens since local midnight. + indicates incomplete data.')"
          >{{ t("Today") }} <b>{{ count(totals.today) }}</b></span
        >
      </span>
    </summary>
    <ul v-if="active.length" class="tools" :aria-label="t('Current tools')">
      <li v-for="ticket in active" :key="ticket.id">
        <span class="worker-title" :title="ticket.title"
          ><span class="worker-key">{{ ticket.key }}</span> {{ ticket.title }}</span
        >
        <strong class="worker-tool" :title="ticket.run?.tool || undefined">{{ ticket.run?.tool || "—" }}</strong>
      </li>
    </ul>
    <p v-else class="tools">{{ t("No active workers") }}</p>
    <div class="slots">
      <div class="slot-line">
        <span>{{ t("Running at once") }}</span>
        <SlotStepper />
        <RouterLink class="slot-more" to="/settings/preferences#super-agent">
          {{ t("More options") }} <Icon name="chevron" :size="12" />
        </RouterLink>
      </div>
      <ul v-if="endpoints.length" class="endpoint-list" :aria-label="t('Limits per endpoint')">
        <li v-for="endpoint in endpoints" :key="endpoint.id" :class="{ full: (endpoint.used ?? 0) >= endpoint.limit }">
          <span class="endpoint-name" :title="endpoint.name">{{ endpoint.name }}</span>
          <b>{{ endpoint.used ?? "—" }}/{{ endpoint.limit }}</b>
        </li>
      </ul>
      <p v-if="native" class="native-line">
        {{ t("Native chats") }} <b>{{ native.running }}/{{ native.limit }}</b
        ><template v-if="nativeDetail"> · {{ nativeDetail }}</template>
      </p>
    </div>
  </details>
</template>

<style scoped>
.panel-summary {
  flex: none;
  min-width: 0;
  margin: 0 var(--space-3) var(--space-2);
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--fill);
  color: var(--muted);
  font-size: var(--text-xs);
  line-height: 1.5;
}
summary {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  padding: var(--space-2);
  border-radius: var(--radius-md);
  cursor: pointer;
  list-style: none;
}
.disk-warning {
  color: var(--warn-ink);
}
summary:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: -2px;
}
summary::-webkit-details-marker {
  display: none;
}
.summary-arrow {
  flex: none;
}
details[open] .summary-arrow {
  transform: rotate(90deg);
}
.summary-metrics {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px var(--space-3);
}
.summary-metrics > span {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  white-space: nowrap;
}
b {
  color: var(--ink);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}
/* The slots: a short bar of cells, filled for each one taken; amber with a word when none is left. */
.slot-bar {
  display: inline-flex;
  gap: 2px;
}
.slot-bar i {
  width: 4px;
  height: 10px;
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
  padding: 0 5px;
  border-radius: var(--radius-full);
  background: var(--warn-soft);
  color: var(--warn-ink);
  font-style: normal;
  font-weight: 500;
}
.slot-metric.paused .slot-flag {
  background: var(--sunken);
  color: var(--muted);
}
.tools,
.slots {
  margin: 0;
  padding: var(--space-2);
  border-top: 1px solid var(--line);
}
ul.tools {
  display: grid;
  gap: var(--space-1);
  max-height: 8rem;
  overflow: auto;
  list-style: none;
}
.tools li,
.endpoint-list li {
  display: grid;
  grid-template-columns: minmax(0, 1fr) fit-content(50%);
  gap: var(--space-2);
}
.worker-title,
.worker-tool,
.endpoint-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.worker-key {
  color: var(--faint);
}
.worker-tool {
  color: var(--ink);
  font-weight: 500;
}
.slots {
  display: grid;
  gap: var(--space-2);
}
.slot-line {
  display: flex;
  align-items: center;
  gap: var(--space-2);
}
.slot-line :deep(.slot-stepper button) {
  min-width: 28px;
  min-height: 26px;
}
.slot-more {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  margin-left: auto;
  color: var(--muted);
  text-decoration: none;
}
.slot-more:hover {
  color: var(--ink);
}
.endpoint-list {
  display: grid;
  gap: 2px;
  margin: 0;
  padding: 0;
  list-style: none;
}
.endpoint-list li.full b {
  color: var(--warn-ink);
}
.native-line {
  margin: 0;
}
@media (pointer: coarse), (max-width: 600px) {
  summary {
    min-height: 40px;
  }
  .slot-line :deep(.slot-stepper button) {
    min-width: 36px;
    min-height: 34px;
  }
}
</style>
