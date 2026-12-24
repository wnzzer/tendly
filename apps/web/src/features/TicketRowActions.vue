<script setup lang="ts">
/**
 * The right end of a ticket row, in the drawer, on the requirement's page and
 * in the waiting list alike: [badge] [main action] [⋯]. The badge slot is for
 * the run's activity; the main action follows the ticket's state; the menu
 * holds the few others, cancelling last.
 */
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import Icon from "./Icon.vue";
import Spinner from "./Spinner.vue";
import { isPillAction, type RowAction, type RowActionId, type RowActions } from "./orchestrator";
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";

const props = defineProps<{
  ticketKey: string;
  actions: RowActions;
  disabled?: boolean;
  /**
   * A list row: only what the person must do (answer, accept, see a failure) stays out, as a
   * small pill; any other main action joins the top of the menu, since the row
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
const emit = defineEmits<{ act: [id: RowActionId] }>();
const { t } = useI18n();
const root = ref<HTMLElement>();
const toggle = ref<HTMLButtonElement>();
const menu = ref<HTMLElement>();
const opened = ref(false);
const PILL: Partial<Record<RowActionId, string>> = {
  answer: "edit",
  accept: "check",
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
const pillIcon = computed(() => (pill.value === APPROVAL ? "shield" : PILL[pill.value?.id ?? "open"]));
const main = computed(() => (props.quiet ? undefined : props.actions.primary));
const menuActions = computed(() => {
  const primary = props.actions.primary;
  const shown = pill.value?.id;
  const menu = props.actions.menu.filter(action => !props.quiet || action.id !== shown);
  if (!props.quiet || !primary || primary.id === shown) return menu;
  return [primary, ...menu.filter(action => action.id !== primary.id)];
});
const place = ref<Record<string, string>>({});

/** Fixed, so the drawer's scrolling area never clips it; it opens upward near the bottom edge. */
function position() {
  const anchor = toggle.value?.getBoundingClientRect();
  if (!anchor) return;
  const up = anchor.bottom > window.innerHeight * 0.6;
  place.value = {
    right: `${Math.max(8, window.innerWidth - anchor.right)}px`,
    ...(up ? { bottom: `${window.innerHeight - anchor.top + 4}px` } : { top: `${anchor.bottom + 4}px` }),
  };
}
async function show() {
  opened.value = !opened.value;
  if (!opened.value) return;
  position();
  await nextTick();
  menu.value?.querySelector<HTMLElement>("button")?.focus({ preventScroll: true });
}
function close(event: Event) {
  if (!opened.value) return;
  if (event instanceof KeyboardEvent) {
    if (event.key !== "Escape" || isComposingKey(event)) return;
    // Closes the menu only: a dialog around it keeps its own Escape for the next press.
    event.preventDefault();
    event.stopPropagation();
    opened.value = false;
    toggle.value?.focus();
  } else if (!root.value?.contains(event.target as Node)) opened.value = false;
}
watch(opened, on => {
  const method = on ? "addEventListener" : "removeEventListener";
  document[method]("pointerdown", close, true);
  document[method]("keydown", close, true);
  window[method]("scroll", position, true);
  window[method]("resize", position);
});
onBeforeUnmount(() => {
  document.removeEventListener("pointerdown", close, true);
  document.removeEventListener("keydown", close, true);
  window.removeEventListener("scroll", position, true);
  window.removeEventListener("resize", position);
});
function run(action: RowAction) {
  opened.value = false;
  emit("act", action.id);
}
</script>

<template>
  <span ref="root" :class="['tr-end', { quiet }]" @click.stop>
    <slot name="badge" />
    <span v-if="pending" class="tr-pending" role="status"><Spinner :size="11" />{{ t(pending) }}</span>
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
      <Icon v-if="pill.id !== 'conditions'" :name="pillIcon!" :size="12" />{{ t(pill.label) }}
    </button>
    <span v-if="menuActions.length" class="tr-more">
      <button
        ref="toggle"
        type="button"
        class="tr-more-btn"
        aria-haspopup="menu"
        :aria-expanded="opened"
        :aria-label="t('More actions for {key}', { key: ticketKey })"
        :title="t('More actions')"
        @click="show"
      >
        <Icon name="more" :size="14" />
      </button>
      <div v-if="opened" ref="menu" class="tr-menu" role="menu" :style="place">
        <button
          v-for="action in menuActions"
          :key="action.id"
          type="button"
          role="menuitem"
          :class="{ danger: action.danger }"
          :data-action="action.id"
          :disabled="disabled"
          @click="run(action)"
        >
          {{ t(action.label) }}
        </button>
      </div>
    </span>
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
.tr-more {
  position: relative;
  display: inline-flex;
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
.tr-menu {
  position: fixed;
  z-index: 40;
  display: grid;
  min-width: 190px;
  padding: var(--space-1);
  border-radius: var(--radius-md);
  background: var(--surface);
  box-shadow: var(--shadow-md);
}
.tr-menu > button {
  display: flex;
  align-items: center;
  min-height: 34px;
  padding: 0 var(--space-3);
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--ink);
  font: inherit;
  font-size: var(--text-sm);
  text-align: left;
  white-space: nowrap;
  cursor: pointer;
}
.tr-menu > button:hover:not(:disabled),
.tr-menu > button:focus-visible {
  background: var(--fill);
}
.tr-menu > button.danger {
  color: var(--danger-ink);
}
.tr-menu > button:disabled {
  color: var(--faint);
  cursor: default;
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
  .tr-menu > button {
    min-height: 40px;
  }
}
</style>
