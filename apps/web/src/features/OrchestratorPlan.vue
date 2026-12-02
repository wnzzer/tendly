<script setup lang="ts">
/** The plan a brain's `tendly_ticket` call made, as a table of its tickets, read from the ledger. */
import { computed, inject } from "vue";
import { ORCHESTRATOR_CHAT } from "./orchestrator-chat";
import { providerLabel } from "./clients";
import { useI18n } from "../i18n";

const props = defineProps<{ requirementId: string }>();
const chat = inject(ORCHESTRATOR_CHAT, undefined);
const { t } = useI18n();
const view = computed(() => chat?.views.value.find(item => item.requirement.id === props.requirementId));
</script>

<template>
  <div v-if="view && view.tickets.length" class="orch-plan">
    <div class="orch-plan-head">
      <b>{{ view.requirement.title }}</b><small>{{ t("{count} tickets", { count: view.tickets.length }) }}</small>
      <button
        v-if="view.requirement.status === 'draft'"
        type="button"
        class="primary"
        :disabled="chat?.busy.value === `approve:${view.requirement.id}`"
        @click="chat?.approve(view.requirement.id)"
      >
        {{ t("Approve start") }}
      </button>
    </div>
    <table>
      <thead>
        <tr>
          <th>{{ t("Ticket") }}</th>
          <th>{{ t("Executor") }}</th>
          <th>{{ t("Endpoint") }}</th>
          <th>{{ t("Depends on") }}</th>
          <th>{{ t("Worktree") }}</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="ticket in view.tickets" :key="ticket.id">
          <td>
            <b>{{ ticket.key }}</b> {{ ticket.title }}
          </td>
          <td>{{ providerLabel(ticket.provider) }}</td>
          <td>{{ ticket.endpoint_id ?? t("Default") }}</td>
          <td>{{ ticket.depends_on_keys.join(", ") || "—" }}</td>
          <td>{{ ticket.isolated ? t("Own") : t("Shared") }}</td>
        </tr>
      </tbody>
    </table>
  </div>
</template>

<style scoped>
.orch-plan {
  margin: 8px 0;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--surface);
  overflow: hidden;
  font-size: var(--text-sm);
}
.orch-plan-head {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  border-bottom: 1px solid var(--line);
}
.orch-plan-head small {
  color: var(--faint);
}
.orch-plan-head button {
  margin-left: auto;
  border: 0;
  border-radius: var(--radius-sm);
  background: var(--accent);
  color: var(--on-accent);
  font: inherit;
  font-weight: 600;
  padding: 4px 12px;
  cursor: pointer;
}
.orch-plan-head button:disabled {
  opacity: 0.6;
}
table {
  width: 100%;
  border-collapse: collapse;
}
th,
td {
  padding: 6px 12px;
  text-align: left;
  white-space: nowrap;
}
td:first-child {
  white-space: normal;
}
th {
  color: var(--faint);
  font-weight: 500;
  font-size: var(--text-xs);
}
tbody tr + tr td {
  border-top: 1px solid var(--line-soft, var(--line));
}
td {
  color: var(--ink-soft);
}
</style>
