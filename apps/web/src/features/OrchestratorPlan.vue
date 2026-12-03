<script setup lang="ts">
/**
 * The plan a brain's `tendly_ticket` call made, as a table of its tickets,
 * read from the ledger. Until a ticket starts, who runs it can be changed
 * here, before or after approving. `compact`: one ticket a row, for the drawer.
 */
import { computed, inject } from "vue";
import { ORCHESTRATOR_CHAT } from "./orchestrator-chat";
import { InlineFileText } from "./MarkdownContent";
import TicketExecutor from "./TicketExecutor.vue";
import { ticketBranches } from "./orchestrator";
import { useI18n } from "../i18n";

const props = defineProps<{ requirementId: string; compact?: boolean }>();
const chat = inject(ORCHESTRATOR_CHAT, undefined);
const { t } = useI18n();
const view = computed(() => chat?.views.value.find(item => item.requirement.id === props.requirementId));
const profiles = computed(() => chat?.profiles.value ?? []);
const openFile = (ticketId: string) =>
  chat ? (reference: { path: string; line?: number }) => chat.openTicketFile(ticketId, reference) : undefined;
</script>

<template>
  <div v-if="view && view.tickets.length" :class="['orch-plan', { compact }]">
    <div v-if="!compact" class="orch-plan-head">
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
      <thead v-if="!compact">
        <tr>
          <th>{{ t("Ticket") }}</th>
          <th>{{ t("Executor") }}</th>
          <th>{{ t("Depends on") }}</th>
          <th>{{ t("Worktree") }}</th>
        </tr>
      </thead>
      <tbody>
        <tr
          v-for="ticket in view.tickets.filter(ticket => !compact || chat?.matchesWorkspace(ticket))"
          :key="ticket.id"
        >
          <td class="ticket">
            <b>{{ ticket.key }}</b>
            {{ " " }}
            <InlineFileText :text="ticket.title" :open-file="openFile(ticket.id)" />
            <span v-if="chat?.workspaceLabel(ticket.workspace_id)" class="orch-workspace-label">{{
              chat.workspaceLabel(ticket.workspace_id)
            }}</span>
            <small v-if="ticketBranches(ticket, t)" class="ticket-branches">{{ ticketBranches(ticket, t) }}</small>
            <small v-if="compact && ticket.depends_on_keys.length">
              · {{ t("after {keys}", { keys: ticket.depends_on_keys.join(", ") }) }}</small
            >
          </td>
          <td>
            <button type="button" class="text-button" @click="chat?.showTicket(ticket.id)">
              <TicketExecutor :ticket="ticket" :profiles="profiles" />
            </button>
          </td>
          <template v-if="!compact">
            <td>{{ ticket.depends_on_keys.join(", ") || "—" }}</td>
            <td>{{ ticket.isolated ? t("Own") : t("Shared") }}</td>
          </template>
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
.orch-plan.compact {
  margin: 2px 6px 8px 18px;
  border: 0;
  background: transparent;
  font-size: var(--text-xs);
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
  table-layout: auto;
}
th,
td {
  padding: 6px 12px;
  text-align: left;
  white-space: nowrap;
}
.ticket-branches {
  display: block;
}

td.ticket {
  white-space: normal;
}
/* In the drawer a planned ticket reads like any other row: its title, then who runs it. */
.compact tbody tr {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 1px;
  padding: 5px 4px;
}
.compact td {
  padding: 0;
  white-space: normal;
}
.compact td.ticket {
  color: var(--ink);
  font-size: var(--text-sm);
}
.compact td .text-button {
  color: var(--faint);
}
.compact tbody tr + tr td {
  border-top: 0;
}
td .text-button {
  color: inherit;
  font-weight: inherit;
  text-align: left;
  white-space: normal;
}
td small {
  color: var(--faint);
}
th {
  color: var(--faint);
  font-weight: 400;
  font-size: var(--text-xs);
}
tbody tr + tr td {
  border-top: 1px solid var(--line-soft, var(--line));
}
td {
  color: var(--ink-soft);
}
</style>
