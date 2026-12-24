<script setup lang="ts">
/**
 * A requirement on its own page, in the ticket details' language: the title
 * and its progress at the top, the goal as text, one row per ticket (a click
 * opens its details), then the requirement's own conditions and what is left
 * on its critical path. Nothing of a ticket is unfolded here.
 */
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";
import { useModalDialog } from "./modal-layer";
import Icon from "./Icon.vue";
import RiskBadge from "./RiskBadge.vue";
import TicketReviewBadge from "./TicketReviewBadge.vue";
import TicketStateIcon from "./TicketStateIcon.vue";
import TicketRowActions from "./TicketRowActions.vue";
import {
  emergencyCandidates,
  riskEditable,
  RISK_SOURCE_LABEL,
  requirementCancellable,
  reviewDeferredText,
  segments,
  since,
  ticketAttention,
  ticketFallbacks,
  ticketNote,
  ticketOrder,
  ticketStatus,
  ticketStatusBrief,
  type RequirementView,
  type RowActionId,
  type RowActions,
  type Ticket,
} from "./orchestrator";
import { ticketExecutor } from "./ticket-executor";
import { reviewHidesRowWord, ticketReviewState } from "./ticket-review";

const props = defineProps<{
  view: RequirementView;
  profiles: readonly EndpointProfile[];
  busy: boolean;
  /** What is on its way for the requirement or one of its tickets, as words for the button. */
  pending?: (id: string) => string | undefined;
  now: number;
  /** The ticket it was opened for: its row is marked and scrolled to. */
  focusId?: string;
  canRecheck: boolean;
  /** What a queued ticket still waits on, across requirements. */
  after: (ticket: Ticket) => string;
  /** What a ticket's row offers: the same main action and menu as in the drawer. */
  rowActions: (ticket: Ticket) => RowActions;
}>();
const emit = defineEmits<{
  close: [];
  openTicket: [id: string];
  act: [ticket: Ticket, id: RowActionId];
  approve: [];
  recheck: [];
  cancel: [];
  editRisk: [ticket: Ticket];
  emergency: [];
}>();
const { t } = useI18n();
const dialog = ref<HTMLDialogElement>();
const body = ref<HTMLElement>();

const requirement = computed(() => props.view.requirement);
const riskOwner = computed(() => props.view.tickets.find(ticket => ticket.id === requirement.value.risk?.ticket_id));
const canRelease = computed(() => emergencyCandidates(props.view).length > 0);
const progress = computed(() => props.view.progress);
const bar = computed(() => segments(progress.value).filter(segment => segment.stage !== "queued"));
const showCancelled = ref(false);
const ordered = computed(() => ticketOrder(props.view.tickets));
const cancelled = computed(() => ordered.value.filter(ticket => ticket.stage === "cancelled").length);
const rows = computed(() => ordered.value.filter(ticket => showCancelled.value || ticket.stage !== "cancelled"));
/** The goal, when it says more than the title. */
const goal = computed(() => {
  const text = requirement.value.goal.trim();
  return text && text !== requirement.value.title.trim() ? text : "";
});
const goalOpen = ref(false);
const goalLong = computed(() => goal.value.split("\n").length > 4 || goal.value.length > 240);
/** The state as a word: only a finished or dropped requirement needs one beside its progress. */
const done = computed(() => requirement.value.status === "done");
const dropped = computed(() => requirement.value.status === "cancelled");

const who = (ticket: Ticket) => {
  const executor = ticketExecutor(ticket, props.profiles, t);
  const fallback = ticketFallbacks(ticket);
  return [
    executor.client,
    executor.model,
    reviewDeferredText(ticket, t),
    props.after(ticket),
    ticket.stall?.pending_failover ? ticketNote(ticket, t) : "",
    requirement.value.status === "draft" && fallback
      ? t("Fallback endpoints: {endpoints}", { endpoints: fallback })
      : "",
  ]
    .filter(Boolean)
    .join(" · ");
};
/** The tone a row's word takes: only what waits for the person, or broke, is colored. */
const loud = (ticket: Ticket) => ["wait", "ask", "danger"].includes(ticketStatus(ticket).tone);
const hidesRowWord = (ticket: Ticket) => {
  const review = ticketReviewState(ticket, t, props.now);
  return reviewHidesRowWord(review);
};

const properties = computed(() => {
  const path = progress.value.critical_path;
  return [
    [t("Still to go"), done.value || !path.length ? "" : [...path, t("delivered")].join(" → ")],
    [t("off the path"), progress.value.off_path.join("、")],
    [
      t("Acceptance"),
      progress.value.acceptance.total ? `${progress.value.acceptance.met}/${progress.value.acceptance.total}` : "",
    ],
  ].filter(([, value]) => value);
});
/** A draft plan or a running requirement can be dropped. */
const cancellable = computed(() => requirementCancellable(requirement.value));
const hasMenu = computed(() => props.canRecheck || cancellable.value);

// The "···" menu: closes on a pick, a pointer outside it or Escape.
const menuOpen = ref(false);
const menu = ref<HTMLElement>();
function outside(event: PointerEvent) {
  if (menuOpen.value && !menu.value?.contains(event.target as Node)) menuOpen.value = false;
}
function cancel() {
  if (menuOpen.value) menuOpen.value = false;
  else emit("close");
}
const scrolled = ref(false);

useModalDialog(dialog);
onMounted(() => {
  document.addEventListener("pointerdown", outside, true);
  if (props.focusId)
    void nextTick(() =>
      body.value?.querySelector(`[data-ticket="${props.focusId}"]`)?.scrollIntoView({ block: "nearest" }),
    );
});
onBeforeUnmount(() => document.removeEventListener("pointerdown", outside, true));
</script>

<template>
  <dialog
    ref="dialog"
    class="requirement-details"
    autofocus
    :aria-label="requirement.title"
    @cancel.prevent="cancel"
    @keydown.esc="menuOpen && !isComposingKey($event) && ($event.preventDefault(), (menuOpen = false))"
  >
    <header :class="['rq-head', { scrolled }]">
      <div class="rq-bar">
        <span class="rq-kind">{{ t("Requirement") }}</span>
        <span class="rq-tools">
          <span v-if="hasMenu" ref="menu" class="rq-menu">
            <button
              type="button"
              class="rq-icon"
              :title="t('More actions')"
              :aria-label="t('More actions')"
              aria-haspopup="menu"
              :aria-expanded="menuOpen"
              @click="menuOpen = !menuOpen"
            >
              <Icon name="more" :size="15" />
            </button>
            <div v-show="menuOpen" class="rq-menu-list" role="menu" @click="menuOpen = false">
              <button type="button" role="menuitem" :disabled="busy" @click="emit('recheck')">
                {{ t("Recheck") }}
              </button>
              <button
                v-if="cancellable"
                type="button"
                role="menuitem"
                class="danger"
                :disabled="busy"
                @click="emit('cancel')"
              >
                {{ t("Cancel requirement") }}
              </button>
            </div>
          </span>
          <button type="button" class="rq-icon" :aria-label="t('Close')" @click="emit('close')">
            <Icon name="close" :size="15" />
          </button>
        </span>
      </div>
      <h2>{{ requirement.title }}</h2>
      <div v-if="requirement.risk" class="rq-status">
        <strong>{{ requirement.risk.tier }}</strong>
        <span :title="requirement.risk.reason || undefined">
          {{ t(RISK_SOURCE_LABEL[requirement.risk.source]) }} · {{ requirement.risk.key }}
        </span>
        <button
          v-if="riskOwner && riskEditable(riskOwner)"
          type="button"
          class="small-button"
          :disabled="busy"
          @click="emit('editRisk', riskOwner)"
        >
          {{ t("Change risk tier") }}
        </button>
      </div>
      <div class="rq-status">
        <template v-if="requirement.status === 'draft'">
          <span class="rq-dot" />
          <span class="rq-word">{{ t("Draft") }}</span>
          <span class="rq-meta">{{ t("{count} tickets", { count: progress.tickets }) }}</span>
        </template>
        <template v-else>
          <span v-if="done" class="rq-dot ok" />
          <span v-if="requirement.partially_accepted" class="rq-word">{{
            t("Partially accepted (manual override)")
          }}</span>
          <span v-else-if="done" class="rq-word ok">{{ t("Done") }}</span>
          <span v-else-if="dropped" class="rq-word">{{ t("Cancelled") }}</span>
          <span v-else-if="progress.tickets" class="rq-seg" :title="t('estimated by stage')"
            ><i
              v-for="segment in bar"
              :key="segment.stage"
              :class="segment.stage"
              :style="{ width: `${segment.share * 100}%` }"
          /></span>
          <span class="rq-count">{{
            t("{done} of {total} tickets delivered", { done: progress.delivered, total: progress.tickets })
          }}</span>
          <span class="rq-meta">{{ t("Started {time} ago", { time: since(requirement.created_at, now) }) }}</span>
        </template>
        <span class="rq-primary">
          <button
            v-if="canRelease"
            type="button"
            class="small-button danger"
            :disabled="busy"
            @click="emit('emergency')"
          >
            {{ t("Emergency release") }}
          </button>
          <button
            v-if="requirement.status === 'draft'"
            type="button"
            class="small-button primary"
            :disabled="busy"
            @click="emit('approve')"
          >
            {{ t(pending?.(requirement.id) ?? "Approve start") }}
          </button>
        </span>
      </div>
    </header>

    <div ref="body" class="rq-body" @scroll.passive="scrolled = ($event.target as HTMLElement).scrollTop > 0">
      <slot name="summary" />
      <ul v-if="requirement.partially_accepted" class="rq-sec">
        <li v-for="override in requirement.overrides" :key="override.ticket_id">
          {{ override.key }} · {{ override.tier }} · {{ override.reason }}
        </li>
      </ul>
      <section v-if="goal" class="rq-sec">
        <p :class="['rq-text', { folded: goalLong && !goalOpen }]">{{ goal }}</p>
        <button v-if="goalLong" type="button" class="rq-more" :aria-expanded="goalOpen" @click="goalOpen = !goalOpen">
          {{ t(goalOpen ? "Collapse" : "Expand") }}<Icon class="rq-chevron" name="chevron" :size="11" />
        </button>
      </section>

      <section v-if="view.tickets.length" class="rq-sec">
        <h3>
          {{ t("Tickets") }}<span>{{ progress.delivered }}/{{ progress.tickets }}</span>
        </h3>
        <ul class="rq-list">
          <li
            v-for="ticket in rows"
            :key="ticket.id"
            :data-ticket="ticket.id"
            :class="['rq-row', { focus: ticket.id === focusId, faded: ticket.stage === 'cancelled' }]"
            role="button"
            tabindex="0"
            :title="ticket.title"
            @click="emit('openTicket', ticket.id)"
            @keydown.enter.self="emit('openTicket', ticket.id)"
            @keydown.space.self.prevent="emit('openTicket', ticket.id)"
          >
            <TicketStateIcon class="rq-state" :ticket="ticket" />
            <span class="rq-name"
              ><span class="rq-key">{{ ticket.key }}</span
              ><span class="rq-title">{{ ticket.title }}</span></span
            >
            <span class="rq-end">
              <TicketReviewBadge :ticket="ticket" :now="now" />
              <!-- A review reads short, as on the panel's rows; its sentence is the hover and the ticket's page. -->
              <span
                v-if="!hidesRowWord(ticket)"
                :class="['rq-word', { [ticketStatus(ticket).tone]: loud(ticket) }]"
                :title="ticketStatusBrief(ticket, t, now).review ? ticketStatusBrief(ticket, t, now).full : undefined"
                >{{ ticketStatusBrief(ticket, t, now).text }}</span
              >
              <RiskBadge :ticket="ticket" :editable="riskEditable(ticket)" @edit="emit('editRisk', ticket)" />
              <TicketRowActions
                quiet
                :approval="ticketAttention(ticket)?.kind === 'approval'"
                :hint="
                  ticketAttention(ticket)?.kind === 'approval'
                    ? t('Its worker waits for your approval; open its session to decide')
                    : ''
                "
                :ticket-key="ticket.key"
                :actions="rowActions(ticket)"
                :disabled="busy || !!pending?.(ticket.id)"
                :pending="pending?.(ticket.id)"
                @act="id => emit('act', ticket, id)"
              />
            </span>
            <span class="rq-who">{{ who(ticket) }}</span>
          </li>
        </ul>
        <button
          v-if="cancelled"
          type="button"
          class="rq-more"
          :aria-expanded="showCancelled"
          @click="showCancelled = !showCancelled"
        >
          {{ showCancelled ? t("Hide cancelled") : t("Show {count} cancelled", { count: cancelled }) }}
        </button>
      </section>

      <section v-if="requirement.acceptance.length" class="rq-sec">
        <h3>
          {{ t("Acceptance conditions")
          }}<span>{{ progress.requirement_acceptance.met }}/{{ progress.requirement_acceptance.total }}</span>
        </h3>
        <div class="rq-checklist"><slot name="acceptance" /></div>
      </section>

      <section v-if="properties.length" class="rq-sec">
        <h3>{{ t("Critical path") }}</h3>
        <dl class="rq-props">
          <template v-for="[label, value] in properties" :key="label">
            <dt>{{ label }}</dt>
            <dd>{{ value }}</dd>
          </template>
        </dl>
      </section>
    </div>
  </dialog>
</template>

<style scoped>
/* The same page as the ticket details: three sizes, two weights, space between sections. */
.requirement-details {
  --seg-delivered: var(--ok-ink);
  --seg-review: color-mix(in srgb, var(--ok) 50%, var(--surface));
  --seg-running: color-mix(in srgb, var(--accent) 70%, var(--surface));
  width: min(600px, calc(100vw - 24px));
  max-height: calc(100dvh - 48px);
  padding: 0;
  border: 0;
  border-radius: var(--radius-lg);
  background: var(--surface);
  box-shadow: var(--shadow-xl);
  color: var(--ink);
  font-size: var(--text-sm);
  line-height: 1.5;
}
.requirement-details:focus {
  outline: none;
}
.requirement-details[open] {
  display: flex;
  flex-direction: column;
}
.requirement-details::backdrop {
  background: rgb(0 0 0 / 32%);
}
.rq-head {
  display: grid;
  flex: none;
  gap: var(--space-2);
  padding: var(--space-4) var(--space-6) var(--space-5);
  border-bottom: 1px solid transparent;
  transition: border-color var(--duration-fast) var(--ease-out);
}
.rq-head.scrolled {
  border-bottom-color: var(--line);
}
.rq-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  min-height: 28px;
  margin-right: calc(-1 * var(--space-2));
}
.rq-kind {
  color: var(--muted);
  font-size: var(--text-xs);
}
.rq-tools {
  display: flex;
  align-items: center;
  gap: 2px;
}
.rq-icon {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  padding: 0;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--muted);
  cursor: pointer;
}
.rq-icon:hover,
.rq-icon[aria-expanded="true"] {
  background: var(--fill);
  color: var(--ink);
}
.rq-menu {
  position: relative;
}
.rq-menu-list {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 2;
  display: grid;
  min-width: 168px;
  padding: var(--space-1);
  border-radius: var(--radius-md);
  background: var(--surface);
  box-shadow: var(--shadow-md);
}
.rq-menu-list > button {
  min-height: 32px;
  padding: 0 var(--space-3);
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--ink);
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.rq-menu-list > button:hover:not(:disabled) {
  background: var(--fill);
}
.rq-menu-list > button.danger {
  color: var(--danger-ink);
}
h2 {
  margin: 0;
  font-size: var(--text-xl);
  font-weight: 600;
  line-height: 1.4;
  letter-spacing: -0.01em;
  overflow-wrap: anywhere;
}
.rq-status {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-2) var(--space-3);
  min-height: 34px;
  margin-top: var(--space-1);
}
/* A thin bar: delivered, then waiting for review, then running; the rest is empty track. */
.rq-seg {
  display: flex;
  flex: none;
  width: 96px;
  height: 4px;
  overflow: hidden;
  border-radius: var(--radius-full);
  background: var(--fill);
}
.rq-seg i {
  display: block;
  height: 100%;
}
.rq-seg .delivered {
  background: var(--seg-delivered);
}
.rq-seg .review {
  background: var(--seg-review);
}
.rq-seg .running {
  background: var(--seg-running);
}
.rq-count {
  font-variant-numeric: tabular-nums;
}
.rq-meta {
  color: var(--muted);
}
.rq-meta::before {
  content: "·";
  margin-right: var(--space-3);
  color: var(--faint);
}
.rq-primary {
  display: flex;
  margin-left: auto;
}
.rq-primary:empty {
  display: none;
}
.rq-body {
  display: grid;
  align-content: start;
  gap: var(--space-7);
  flex: 1;
  min-height: 0;
  overflow: hidden auto;
  padding: var(--space-2) var(--space-6) var(--space-7);
}
.rq-sec {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--space-3);
  min-width: 0;
}
h3 {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--space-2);
  margin: 0;
  color: var(--muted);
  font-size: var(--text-xs);
  font-weight: 600;
}
h3 span {
  color: var(--faint);
  font-weight: 400;
  font-variant-numeric: tabular-nums;
}
.rq-text {
  margin: 0;
  color: var(--ink-soft);
  line-height: 1.7;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.rq-text.folded {
  max-height: calc(1.7em * 4);
  overflow: hidden;
  mask-image: linear-gradient(to bottom, #000 55%, transparent);
}
.rq-more {
  display: flex;
  align-items: center;
  justify-self: start;
  gap: 2px;
  padding: 0;
  border: 0;
  background: transparent;
  color: var(--muted);
  font: inherit;
  font-size: var(--text-xs);
  cursor: pointer;
}
.rq-more:hover {
  color: var(--ink);
}
.rq-chevron {
  transition: transform var(--duration-fast) var(--ease-out);
}
.rq-more[aria-expanded="true"] .rq-chevron {
  transform: rotate(90deg);
}
/* One row per ticket: dot, key and title, the word for its state on the right, who runs it beneath. */
.rq-list {
  display: grid;
  margin: 0 calc(-1 * var(--space-2));
  padding: 0;
  list-style: none;
}
.rq-row {
  display: grid;
  grid-template-columns: 16px minmax(0, 1fr) auto;
  align-items: center;
  column-gap: var(--space-3);
  row-gap: 1px;
  min-height: 48px;
  padding: var(--space-2);
  border-radius: var(--radius-sm);
  cursor: pointer;
}
.rq-row:hover,
.rq-row.focus {
  --badge-ground: color-mix(in srgb, var(--fill), var(--surface));
  background: var(--fill);
}
.rq-row .rq-state {
  grid-row: 1;
}
@media (hover: hover) and (pointer: fine) {
  .rq-row:not(:hover):not(:focus-within):not(.focus) :deep(.tr-end.quiet .tr-more-btn:not([aria-expanded="true"])) {
    opacity: 0;
  }
}
.rq-row:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: -2px;
}
.rq-row.faded {
  opacity: 0.6;
}
.rq-name {
  display: flex;
  min-width: 0;
  white-space: nowrap;
}
.rq-title {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.rq-key {
  flex: none;
  margin-right: var(--space-2);
  color: var(--muted);
  font-variant-numeric: tabular-nums;
}
.rq-end {
  display: flex;
  gap: var(--space-2);
  grid-row: 1 / 3;
  grid-column: 3;
  align-items: center;
}
.rq-who {
  grid-column: 2;
  overflow: hidden;
  color: var(--muted);
  font-size: var(--text-xs);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.rq-word {
  color: var(--muted);
  font-size: var(--text-xs);
  white-space: nowrap;
}
.rq-status .rq-word {
  font-size: var(--text-sm);
  font-weight: 600;
}
.rq-word.wait {
  color: var(--warn-ink);
}
.rq-word.ask {
  color: var(--info-ink);
}
.rq-word.danger {
  color: var(--danger-ink);
}
.rq-word.ok {
  color: var(--ok-ink);
}
.rq-dot {
  flex: none;
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--faint);
}
.rq-dot.ok {
  background: var(--ok);
}
.rq-checklist {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--space-3);
}
/* One list: its labels share the widest one's width, at least the ticket details' 6em. */
.rq-props {
  display: grid;
  grid-template-columns: minmax(6em, max-content) minmax(0, 1fr);
  align-items: baseline;
  gap: var(--space-2) var(--space-4);
  margin: 0;
}
.rq-props dt {
  color: var(--muted);
}
.rq-props dd {
  min-width: 0;
  margin: 0;
  overflow-wrap: anywhere;
}
@media (max-width: 640px) {
  .requirement-details {
    width: 100vw;
    max-width: 100vw;
    height: 100dvh;
    max-height: 100dvh;
    margin: 0;
    border-radius: 0;
    box-shadow: none;
  }
  .rq-head {
    padding: max(var(--space-3), env(safe-area-inset-top)) var(--space-5) var(--space-4);
  }
  .rq-body {
    padding: var(--space-2) var(--space-5) max(var(--space-7), env(safe-area-inset-bottom));
  }
}
</style>
