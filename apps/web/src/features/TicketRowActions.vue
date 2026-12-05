<script setup lang="ts">
/**
 * The right end of a ticket row, in the drawer, on the requirement's page and
 * in the waiting list alike: [badge] [main action] [⋯]. The badge slot is for
 * the run's activity; the main action follows the ticket's state; the menu
 * holds the few others, cancelling last.
 */
import { nextTick, onBeforeUnmount, ref, watch } from "vue";
import Icon from "./Icon.vue";
import type { RowAction, RowActionId, RowActions } from "./orchestrator";
import { useI18n } from "../i18n";

const props = defineProps<{ ticketKey: string; actions: RowActions; disabled?: boolean }>();
const emit = defineEmits<{ act: [id: RowActionId] }>();
const { t } = useI18n();
const root = ref<HTMLElement>();
const toggle = ref<HTMLButtonElement>();
const menu = ref<HTMLElement>();
const opened = ref(false);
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
    if (event.key !== "Escape") return;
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
  <span ref="root" class="tr-end" @click.stop>
    <slot name="badge" />
    <button
      v-if="actions.primary"
      type="button"
      :class="['small-button', 'tr-main', { primary: actions.primary.id === 'accept' }]"
      :data-action="actions.primary.id"
      :disabled="disabled"
      @click="emit('act', actions.primary.id)"
    >
      {{ t(actions.primary.label) }}
    </button>
    <span v-if="actions.menu.length" class="tr-more">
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
          v-for="action in actions.menu"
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
  .tr-more-btn {
    width: 34px;
    height: 34px;
  }
  .tr-menu > button {
    min-height: 40px;
  }
}
</style>
