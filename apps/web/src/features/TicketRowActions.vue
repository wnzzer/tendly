<script setup lang="ts">
/**
 * The right end of a ticket row, in the drawer, on the requirement's page and
 * in the waiting list alike: [badge] [main action] [⋯]. The badge slot is for
 * the run's activity; the main action follows the ticket's state; the menu,
 * which a right-click on the row opens too, holds them all, cancelling last.
 */
import { computed } from "vue";
import Icon from "./Icon.vue";
import Spinner from "./Spinner.vue";
import { isPillAction, type RowAction, type RowActionId, type RowActions } from "./orchestrator";
import { useI18n } from "../i18n";
import { NO_ANSWER } from "./ledger-actions";
import RowMore from "./RowMore.vue";
import type { MaybeEntry, MenuItem } from "./row-menu";

const props = defineProps<{
  ticketKey: string;
  /** What it is called: with it the menu also opens the thing's own page (`details`). */
  title?: string;
  /** Its name to copy, on its own page. */
  copy?: string;
  /** Of a requirement, whose `ticketKey` is its title. */
  requirement?: boolean;
  actions: RowActions;
  /** Held back. That alone turns nothing and claims no other action: `pending` does. */
  disabled?: boolean;
  /**
   * A list row: only what the person must do (answer, accept, see a failure) stays out, as a
   * small pill; any other main action is in the menu alone, since the row
   * itself opens the ticket.
   */
  quiet?: boolean;
  /** Said by the pill's tooltip: what happens next. */
  hint?: string;
  /**
   * Its worker waits on an approval the row does not show inline: a quiet row
   * then offers opening the session, where the approval is, as a pill.
   */
  approval?: boolean;
  /** What is on its way for this ticket ("Accepting…"), said in place of its action. */
  pending?: string;
}>();
const emit = defineEmits<{ act: [id: RowActionId]; details: [] }>();
const { t } = useI18n();
const PILL: Partial<Record<RowActionId, string>> = {
  answer: "edit",
  restart: "refresh",
  end_review: "stop",
};
const APPROVAL: RowAction = { id: "open", label: "Approve…" };
const pill = computed(() => {
  if (!props.quiet) return undefined;
  const primary = props.actions.primary;
  if (primary && isPillAction(primary)) return primary;
  const opens = primary?.id === "open" || props.actions.menu.some(action => action.id === "open");
  return props.approval && opens ? APPROVAL : undefined;
});
/** None for the pills that only open the details. */
const pillIcon = computed(() => (pill.value === APPROVAL ? "shield" : pill.value && PILL[pill.value.id]));
const main = computed(() => (props.quiet ? undefined : props.actions.primary));
const ICON: Record<RowActionId, string> = {
  retry: "play",
  restart: "refresh",
  decide: "info",
  swap: "sync",
  executor: "account",
  open: "layout",
  message: "edit",
  answer: "edit",
  // No tick: that is the mark of what has been accepted.
  accept: "arrow",
  conditions: "info",
  force: "shield",
  recheck: "refresh",
  adopt: "file",
  settle: "check",
  end_review: "stop",
  interrupt: "stop",
  mention: "ticket",
  cancel: "close",
};
/** These only show something, so they work while an action on the ticket is under way. */
const SHOWS: readonly RowActionId[] = ["open", "decide", "conditions", "mention"];
const item = (action: RowAction): MenuItem => ({
  id: action.id,
  label: t(action.label),
  icon: ICON[action.id],
  danger: action.danger,
  writes: !SHOWS.includes(action.id),
  run: () => emit("act", action.id),
});
/** Its page, the state's main action and its session; then copying; then the rest, what stops it last. */
function menuItems(): MaybeEntry[] {
  const { primary, menu } = props.actions;
  const actions = [...(primary ? [primary] : []), ...menu.filter(action => action.id !== primary?.id)];
  const first = (action: RowAction) => !action.danger && (action === primary || action.id === "open");
  return [
    props.title !== undefined && {
      id: "details",
      label: t(props.requirement ? "Open requirement" : "Open ticket"),
      icon: props.requirement ? "info" : "ticket",
      run: () => emit("details"),
    },
    ...actions.filter(first).map(item),
    !!props.title &&
      !props.requirement && { id: "copy-key", label: t("Copy ticket key"), icon: "clipboard", copy: props.ticketKey },
    !!(props.title ?? props.copy) && {
      id: "copy-title",
      label: t("Copy title"),
      icon: "clipboard",
      copy: props.title ?? props.copy,
    },
    ...actions.filter(action => !action.danger && !first(action)).map(item),
    "-",
    ...actions.filter(action => action.danger).map(item),
  ];
}
const hasMenu = computed(() => !!(props.title ?? props.copy) || !!props.actions.primary || !!props.actions.menu.length);
</script>

<template>
  <span :class="['tr-end', { quiet }]" @click.stop>
    <slot name="badge" />
    <span v-if="pending" class="tr-pending" role="status"
      ><Spinner v-if="pending !== NO_ANSWER" :size="11" />{{ t(pending) }}</span
    >
    <button
      v-else-if="main"
      type="button"
      :class="['small-button', 'tr-main', { primary: main.id === 'accept' }]"
      :data-action="main.id"
      :disabled="disabled"
      @click="emit('act', main.id)"
    >
      {{ t(main.label) }}
    </button>
    <button
      v-if="pill && !pending"
      type="button"
      :class="['tr-pill', pill === APPROVAL ? 'approval' : pill.id]"
      :data-action="pill.id"
      :disabled="disabled"
      :title="hint || t(pill.label)"
      @click="emit('act', pill.id)"
    >
      <Icon v-if="pillIcon" :name="pillIcon" :size="12" />{{ t(pill.label) }}
    </button>
    <RowMore
      v-if="hasMenu"
      class="tr-more-btn"
      :items="menuItems"
      :label="title && !requirement ? `${ticketKey} ${title}` : ticketKey"
      :button-label="t('More actions for {key}', { key: ticketKey })"
      :busy="disabled"
      :busy-note="pending ? undefined : ''"
      :size="14"
    />
  </span>
</template>

<style scoped>
.tr-end {
  display: flex;
  flex: none;
  align-items: center;
  gap: 4px;
  margin-right: var(--space-1);
}
.tr-main {
  min-height: 24px;
  padding: 0 10px;
  border-color: var(--line-strong);
  background: var(--surface);
  color: var(--ink);
  font-size: var(--text-xs);
  font-weight: 400;
  white-space: nowrap;
}
.tr-main:hover:not(:disabled) {
  background: var(--fill);
}
.tr-main.primary {
  border-color: var(--accent);
}
.tr-pending {
  display: inline-flex;
  align-items: center;
  gap: var(--space-1);
  padding: 0 8px;
  color: var(--muted);
  font-size: var(--text-xs);
  white-space: nowrap;
}
.tr-pill {
  --icon-color: currentColor;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  min-height: 22px;
  padding: 0 8px 0 6px;
  border: 0;
  border-radius: var(--radius-full);
  box-shadow: inset 0 0 0 1px var(--accent-line, transparent);
  background: var(--accent-soft);
  color: var(--accent-ink);
  font: inherit;
  font-size: var(--text-xs);
  font-weight: 500;
  white-space: nowrap;
  cursor: pointer;
}
/* Accepting is a step, not an alarm: outlined, so a list of them stays calm. */
.tr-pill.accept {
  padding: 0 8px;
  box-shadow: inset 0 0 0 1px var(--line-strong);
  background: var(--elevated);
  color: var(--ink);
}
.tr-pill.conditions {
  padding: 0 8px;
  box-shadow: inset 0 0 0 1px var(--danger-line);
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.tr-pill.answer {
  box-shadow: inset 0 0 0 1px var(--info-line);
  background: var(--info-soft);
  color: var(--info-ink);
}
.tr-pill.approval {
  box-shadow: inset 0 0 0 1px var(--warn-line);
  background: var(--warn-soft);
  color: var(--warn-ink);
}
.tr-pill.end_review {
  box-shadow: inset 0 0 0 1px var(--line-strong);
  background: var(--surface);
  color: var(--ink-soft);
}
.tr-pill:hover:not(:disabled) {
  filter: brightness(0.95);
}
.tr-pill:focus-visible,
.tr-more-btn:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 1px;
}
.tr-pill:disabled {
  opacity: 0.5;
  cursor: default;
}
.tr-more-btn {
  display: inline-grid;
  place-items: center;
  width: 26px;
  height: 26px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--muted);
  cursor: pointer;
}
.tr-more-btn:hover,
.tr-more-btn[aria-expanded="true"] {
  background: var(--fill);
  color: var(--ink);
}
@media (pointer: coarse), (max-width: 600px) {
  .tr-main {
    min-height: 34px;
  }
  .tr-pill {
    min-height: 30px;
    padding: 0 10px 0 8px;
  }
  .tr-more-btn {
    width: 34px;
    height: 34px;
  }
}
@media (max-width: 760px) {
  .tr-main {
    min-height: 40px;
  }
  .tr-more-btn {
    width: 40px;
    height: 40px;
  }
}
</style>
