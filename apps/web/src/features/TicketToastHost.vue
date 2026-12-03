<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "../i18n";
import Icon from "./Icon.vue";
import { ticketBatchCopy, type TicketUpdate } from "./ticket-notifications";

const props = defineProps<{ updates: readonly TicketUpdate[]; target?: HTMLElement }>();
const emit = defineEmits<{ dismiss: []; open: [update: TicketUpdate] }>();
const { t } = useI18n();
const notice = computed(() => ticketBatchCopy(props.updates, t));
</script>

<template>
  <Teleport :to="target ?? 'body'">
    <div class="ticket-toast-host" :class="{ pane: target }" role="region" :aria-label="t('Notifications')">
      <div v-if="updates.length" class="ticket-toast" :class="notice.tone">
        <Icon :name="notice.icon" :size="18" class="ticket-toast-icon" />
        <div class="ticket-toast-copy" role="status">
          <strong :title="notice.title">{{ notice.title }}</strong>
          <span v-if="notice.subtitle" :title="notice.subtitle">{{ notice.subtitle }}</span>
        </div>
        <button type="button" class="ticket-toast-action" @click="emit('open', updates[0]!)">
          {{ notice.action }}
        </button>
        <button type="button" class="ticket-toast-close" :aria-label="t('Dismiss')" @click="emit('dismiss')">
          <Icon name="close" :size="14" />
        </button>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.ticket-toast-host {
  position: fixed;
  inset-inline-end: var(--space-3);
  inset-block-start: calc(var(--topbar-height) + env(safe-area-inset-top) + var(--space-2));
  z-index: 200;
  width: min(320px, calc(100% - var(--space-3) * 2));
  pointer-events: none;
}
.ticket-toast-host.pane {
  position: absolute;
  inset-block-start: var(--space-2);
  z-index: 6;
}
.ticket-toast {
  --toast-tone: var(--info-ink);
  display: flex;
  align-items: center;
  gap: var(--space-2);
  padding: var(--space-2);
  border: 1px solid var(--line-strong);
  border-radius: var(--radius-lg);
  background: var(--surface);
  color: var(--ink);
  box-shadow: var(--shadow-lg);
  font-size: var(--text-sm);
  pointer-events: auto;
}
.ticket-toast.wait {
  --toast-tone: var(--info-ink);
}
.ticket-toast.warn {
  --toast-tone: var(--warn-ink);
}
.ticket-toast.danger {
  --toast-tone: var(--danger-ink);
}
.ticket-toast.ok {
  --toast-tone: var(--ok-ink);
}
.ticket-toast-icon {
  --icon-color: var(--toast-tone);
  margin-inline-start: var(--space-1);
}
.ticket-toast-copy {
  flex: 1;
  min-width: 0;
}
.ticket-toast-copy > * {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ticket-toast-copy span {
  color: var(--muted);
  font-size: var(--text-xs);
}
.ticket-toast button {
  flex: none;
  min-height: 30px;
  border: 0;
  border-radius: var(--radius-sm);
  cursor: pointer;
}
.ticket-toast-action {
  padding-inline: var(--space-2);
  background: var(--sunken);
  color: var(--ink);
  font-weight: 600;
}
.ticket-toast-close {
  display: grid;
  width: 28px;
  place-items: center;
  background: transparent;
  color: var(--muted);
}
.ticket-toast button:hover {
  background: var(--sunken);
}
@media (pointer: coarse) {
  .ticket-toast button {
    min-height: 44px;
  }
  .ticket-toast-close {
    width: 44px;
  }
}
</style>
