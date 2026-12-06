<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "../i18n";
import Icon from "./Icon.vue";
import type { Ticket } from "./orchestrator";
import { formatTokens, type TicketTokens } from "./ticket-run";

const props = defineProps<{
  tickets: readonly Ticket[];
  tokens: Record<string, TicketTokens>;
  now: number;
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
</script>

<template>
  <details class="panel-summary" open>
    <summary>
      <Icon class="summary-arrow" name="chevron" :size="12" />
      <span class="summary-metrics">
        <span
          >{{ t("Active workers") }} <b>{{ active.length }}</b></span
        >
        <span :title="t('Reported worker tokens across all tickets. + indicates incomplete data.')"
          >{{ t("Total tokens") }} <b>{{ count(totals.cumulative) }}</b></span
        >
        <span :title="t('Reported worker tokens since local midnight. + indicates incomplete data.')"
          >{{ t("Today") }} <b>{{ count(totals.today) }}</b></span
        >
      </span>
    </summary>
    <ul v-if="active.length" :aria-label="t('Current tools')">
      <li v-for="ticket in active" :key="ticket.id">
        <span class="worker-title" :title="ticket.title">{{ ticket.key }} · {{ ticket.title }}</span>
        <strong class="worker-tool" :title="ticket.run?.tool || undefined">{{ ticket.run?.tool || "—" }}</strong>
      </li>
    </ul>
    <p v-else>{{ t("No active workers") }}</p>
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
  cursor: pointer;
  list-style: none;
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
  gap: 2px var(--space-3);
}
.summary-metrics > span {
  white-space: nowrap;
}
b {
  color: var(--ink);
  font-variant-numeric: tabular-nums;
}
ul,
p {
  margin: 0;
  padding: var(--space-2);
  border-top: 1px solid var(--line);
}
ul {
  display: grid;
  gap: var(--space-1);
  max-height: 8rem;
  overflow: auto;
  list-style: none;
}
li {
  display: grid;
  grid-template-columns: minmax(0, 1fr) fit-content(50%);
  gap: var(--space-2);
}
.worker-title,
.worker-tool {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.worker-tool {
  color: var(--ink);
  font-weight: 500;
}
</style>
