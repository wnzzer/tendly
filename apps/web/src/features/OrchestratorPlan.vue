<script setup lang="ts">
/**
 * The plan a brain's `tendly_ticket` call made, as a card: what is wanted,
 * the button that starts it, and its tickets in the drawer's row skeleton,
 * read from the ledger. A row opens its ticket, where who runs it can be
 * changed until it starts. `compact`: inside the drawer's group, whose head
 * already carries the title and the button.
 */
import { computed, inject } from "vue";
import { ORCHESTRATOR_CHAT } from "./orchestrator-chat";
import { InlineFileText } from "./MarkdownContent";
import ActionButton from "./ActionButton.vue";
import RiskBadge from "./RiskBadge.vue";
import TicketRowActions from "./TicketRowActions.vue";
import {
  reviewDeferredText,
  riskEditable,
  ticketStatus,
  ticketStatusText,
  type RowActions,
  type Ticket,
} from "./orchestrator";
import { ticketExecutor } from "./ticket-executor";
import { NO_ANSWER } from "./ledger-actions";
import { useI18n } from "../i18n";

const props = defineProps<{ requirementId: string; compact?: boolean }>();
const chat = inject(ORCHESTRATOR_CHAT, undefined);
const { t } = useI18n();
const view = computed(() => chat?.views.value.find(item => item.requirement.id === props.requirementId));
const profiles = computed(() => chat?.profiles.value ?? []);
const tickets = computed(
  () => view.value?.tickets.filter(ticket => !props.compact || chat?.matchesWorkspace(ticket)) ?? [],
);
/** What is wanted, when it says more than the title does. */
const goal = computed(() => {
  const requirement = view.value?.requirement;
  return requirement && requirement.goal.trim() !== requirement.title.trim() ? requirement.goal.trim() : "";
});
/** What is on its way for this plan ("Approving…"). */
const approving = computed(() => chat?.pendingLabel?.(props.requirementId));
const executorLine = (ticket: Ticket) =>
  [...Object.values(ticketExecutor(ticket, profiles.value, t)), chat?.workspaceLabel(ticket.workspace_id)]
    .filter(Boolean)
    .join(" · ");
/** In the drawer a row is one line: who runs it and what it waits for are its hover. */
const rowTip = (ticket: Ticket) =>
  [
    executorLine(ticket),
    reviewDeferredText(ticket, t),
    ticket.depends_on_keys.length ? t("after {keys}", { keys: ticket.depends_on_keys.join(", ") }) : "",
  ]
    .filter(Boolean)
    .join("\n");
/** All in the menu: the card itself asks for one thing only, starting the plan. */
function menuOf(ticket: Ticket): RowActions {
  const { primary, menu } = chat?.rowActions?.(ticket) ?? { menu: [] };
  return { menu: primary ? [primary, ...menu] : menu };
}
const openFile = (ticketId: string) =>
  chat ? (reference: { path: string; line?: number }) => chat.openTicketFile(ticketId, reference) : undefined;
/** A row opens its ticket; a file named in its title opens the file instead. */
function open(event: Event, ticketId: string) {
  if (event.target instanceof Element && event.target.closest("button, a")) return;
  chat?.showTicket(ticketId);
}
</script>

<template>
  <div v-if="view && view.tickets.length" :class="['orch-plan', { compact }]">
    <div v-if="!compact || goal" class="orch-plan-head">
      <div class="plan-what">
        <b v-if="!compact" class="plan-title">{{ view.requirement.title }}</b>
        <p v-if="goal" class="plan-goal" :title="goal">{{ goal }}</p>
        <small v-if="!compact"
          ><template v-if="view.requirement.status === 'draft'">{{ t("Draft") }} · </template
          >{{ t("{count} tickets", { count: view.tickets.length }) }}</small
        >
      </div>
      <ActionButton
        v-if="!compact && view.requirement.status === 'draft'"
        class="small-button primary"
        :busy="!!approving && approving !== NO_ANSWER"
        :busy-label="approving && t(approving)"
        :disabled="!!approving"
        @click="chat?.approve(view.requirement.id)"
      >
        {{ t("Approve start") }}
      </ActionButton>
    </div>
    <ul class="plan-rows">
      <li v-for="ticket in tickets" :key="ticket.id" data-menu-row>
        <div
          role="button"
          tabindex="0"
          class="plan-row"
          data-menu-focus
          :title="compact ? rowTip(ticket) : undefined"
          @click="open($event, ticket.id)"
          @keydown.enter.self="chat?.showTicket(ticket.id)"
          @keydown.space.self.prevent="chat?.showTicket(ticket.id)"
        >
          <span :class="['dt', ticketStatus(ticket).tone]" />
          <span class="nm" :title="ticket.title">
            <RiskBadge :ticket="ticket" :editable="riskEditable(ticket)" show-zero @edit="chat?.editRisk?.(ticket)" />
            <span v-if="ticket.integration" class="plan-tag">{{ t("Integration") }}</span>
            <span class="plan-key">{{ ticket.key }}</span>
            <InlineFileText :text="ticket.title" :open-file="openFile(ticket.id)" />
          </span>
          <span class="sub"
            ><span :class="['st', ticketStatus(ticket).tone]">{{ ticketStatusText(ticket, t) }}</span> ·
            {{ executorLine(ticket)
            }}<template v-if="reviewDeferredText(ticket, t)"> · {{ reviewDeferredText(ticket, t) }}</template></span
          >
          <span v-if="ticket.depends_on_keys.length" class="sub hint">{{
            t("after {keys}", { keys: ticket.depends_on_keys.join(", ") })
          }}</span>
        </div>
        <TicketRowActions
          v-if="chat?.rowActions"
          quiet
          :ticket-key="ticket.key"
          :title="ticket.title"
          :actions="menuOf(ticket)"
          :disabled="!!chat.pendingLabel?.(ticket.id)"
          :pending="chat.pendingLabel?.(ticket.id)"
          @details="chat.showTicket(ticket.id)"
          @act="id => chat?.perform?.(ticket, id)"
        />
      </li>
    </ul>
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
/* In the drawer the group is the card: no second frame inside it. */
.orch-plan.compact {
  margin: 0 0 var(--space-1);
  border: 0;
  border-radius: 0;
  background: transparent;
}
.orch-plan-head {
  display: flex;
  align-items: flex-start;
  gap: var(--space-3);
  padding: var(--space-3) var(--space-3) var(--space-2) var(--space-4);
  border-bottom: 1px solid var(--line);
}
.compact .orch-plan-head {
  padding: 0 6px var(--space-1) 27px;
  border-bottom: 0;
}
.plan-what {
  display: grid;
  flex: 1;
  grid-template-columns: minmax(0, 1fr);
  gap: 2px;
  min-width: 0;
}
.plan-title {
  font-size: var(--text-md);
  overflow-wrap: anywhere;
}
.plan-goal {
  display: -webkit-box;
  margin: 0;
  overflow: hidden;
  color: var(--ink-soft);
  line-height: 1.55;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 3;
  line-clamp: 3;
}
.compact .plan-goal {
  color: var(--muted);
  font-size: var(--text-xs);
}
.plan-what small {
  color: var(--faint);
  font-size: var(--text-xs);
}
.orch-plan-head .small-button {
  flex: none;
}
.plan-rows {
  margin: 0;
  padding: var(--space-1) var(--space-2);
  list-style: none;
}
.compact .plan-rows {
  padding: 0 0 0 20px;
}
.plan-rows > li {
  display: flex;
  align-items: center;
  border-radius: var(--radius-sm);
}
@media (hover: hover) and (pointer: fine) {
  .plan-rows > li:not(:hover):not(:focus-within) :deep(.tr-more-btn:not([aria-expanded="true"])) {
    opacity: 0;
  }
}
/* The drawer's ticket row: state dot and title, who runs it, then what it waits on. */
.plan-row {
  display: grid;
  flex: 1;
  min-width: 0;
  grid-template-columns: 10px minmax(0, 1fr);
  align-items: baseline;
  gap: 1px 7px;
  padding: 5px 6px;
  border-radius: var(--radius-sm);
  cursor: pointer;
}
.orch-plan:not(.compact) .plan-row:hover {
  background: var(--accent-soft);
}
.nm {
  overflow: hidden;
  color: var(--ink);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.plan-key {
  margin-inline: 6px;
  color: var(--muted);
  font-variant-numeric: tabular-nums;
}
.plan-tag {
  margin-left: 4px;
  padding: 0 4px;
  border: 1px solid var(--line);
  border-radius: var(--radius-xs);
  color: var(--accent-ink);
  font-size: var(--text-xs);
  font-weight: 600;
}
.sub {
  grid-column: 2;
  overflow: hidden;
  color: var(--faint);
  font-size: var(--text-xs);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.sub.hint {
  color: var(--ink-soft);
}
.dt {
  align-self: center;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--faint);
}
.dt.ok {
  background: var(--ok);
}
.dt.run {
  background: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-soft);
}
.dt.wait {
  background: var(--warn);
}
.dt.ask {
  background: var(--info);
}
.dt.danger {
  background: var(--danger);
}
.st.wait {
  color: var(--warn-ink);
}
.st.ask {
  color: var(--info-ink);
}
.st.run {
  color: var(--accent-ink);
}
.st.ok {
  color: var(--ok-ink);
}
.st.danger {
  color: var(--danger-ink);
}
.nm :deep(.chat-file-ref) {
  padding: 0 4px;
  line-height: 1.25;
}
/* In the drawer a planned ticket is one line, like any other row; who runs it is on hover. */
.compact .plan-rows {
  padding: 0;
}
.compact .orch-plan-head,
.compact .sub {
  display: none;
}
.compact .plan-row {
  grid-template-columns: 8px minmax(0, 1fr);
  align-items: center;
  column-gap: 10px;
  min-height: 32px;
  padding: 0 var(--space-2);
}
@media (hover: hover) {
  .compact .plan-row:hover {
    background: var(--fill);
  }
}
.compact .dt {
  width: 8px;
  height: 8px;
}
.compact .plan-key {
  color: var(--faint);
}
@media (max-width: 760px) {
  .plan-row,
  .compact .plan-row {
    min-height: 40px;
    align-items: center;
  }
  /* Room around the risk level for a finger: the line clips what reaches out of it. */
  .plan-row > .nm:has(.risk-badge) {
    margin-left: -9px;
    padding-left: 9px;
    line-height: 40px;
  }
}
</style>
