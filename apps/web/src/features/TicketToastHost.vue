<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "../i18n";
import PermissionRequest from "./PermissionRequest.vue";
import Icon from "./Icon.vue";
import { isTicketToastDismissSwipe, ticketBatchCopy, type TicketUpdate } from "./ticket-notifications";

const props = defineProps<{ updates: readonly TicketUpdate[]; target?: HTMLElement; mobile?: boolean }>();
const emit = defineEmits<{ dismiss: []; open: [update: TicketUpdate]; decided: [update: TicketUpdate] }>();
const { t } = useI18n();
const approval = computed(() => props.updates.find(update => update.approval));
const notice = computed(() => ticketBatchCopy(approval.value ? [approval.value] : props.updates, t));
/** The title is one line on a phone: what does not fit there cannot be read, so it is not allowed from here. */
const title = ref<HTMLElement>();
const overflows = ref(false);
const measure = () => {
  // Kept until the title changes: the one button that takes over leaves more room.
  if (title.value && title.value.scrollWidth > title.value.clientWidth) overflows.value = true;
};
const resized = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(measure);
watch(
  [title, () => notice.value.title],
  ([element], [before]) => {
    if (element !== before) {
      resized?.disconnect();
      if (element) resized?.observe(element);
    }
    overflows.value = false;
    measure();
  },
  { flush: "post" },
);
onBeforeUnmount(() => resized?.disconnect());
const clipped = computed(() => !!approval.value && (notice.value.clipped || overflows.value));
let swipeStart: { id: number; x: number; y: number } | undefined;
function startSwipe(event: TouchEvent) {
  const touch = event.touches.length === 1 ? event.touches[0] : undefined;
  swipeStart = props.mobile && touch ? { id: touch.identifier, x: touch.clientX, y: touch.clientY } : undefined;
}
function cancelSwipe() {
  swipeStart = undefined;
}
function finishSwipe(event: TouchEvent) {
  const start = swipeStart;
  cancelSwipe();
  if (!start) return;
  const touch = Array.from(event.changedTouches).find(item => item.identifier === start.id);
  if (touch && isTicketToastDismissSwipe(start, { x: touch.clientX, y: touch.clientY })) emit("dismiss");
}
</script>

<template>
  <Teleport :to="target ?? 'body'">
    <div class="ticket-toast-host" :class="{ pane: target, mobile }" role="region" :aria-label="t('Notifications')">
      <Transition name="ticket-toast-slide">
        <div
          v-if="updates.length"
          class="ticket-toast"
          :class="[notice.tone, { permission: approval }]"
          @touchstart.passive="startSwipe"
          @touchend.passive="finishSwipe"
          @touchcancel="cancelSwipe"
        >
          <Icon :name="notice.icon" :size="18" class="ticket-toast-icon" />
          <div class="ticket-toast-copy" role="status">
            <strong ref="title" :title="notice.title">{{ notice.title }}</strong>
            <span v-if="notice.subtitle" :title="notice.subtitle">{{ notice.subtitle }}</span>
          </div>
          <button
            type="button"
            v-if="!approval || clipped"
            class="ticket-toast-action"
            @click="emit('open', approval ?? updates[0]!)"
          >
            {{ notice.action }}
          </button>
          <button type="button" class="ticket-toast-close" :aria-label="t('Dismiss')" @click="emit('dismiss')">
            <Icon name="close" :size="14" />
          </button>
          <PermissionRequest
            v-if="approval?.approval && !clipped"
            :key="approval.id"
            class="ticket-toast-permission"
            :request="approval.approval"
            compact
            @decided="emit('decided', approval)"
          />
        </div>
      </Transition>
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
.ticket-toast.permission {
  flex-wrap: wrap;
}
.ticket-toast-permission {
  flex-basis: 100%;
  justify-content: end;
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
.ticket-toast-host:not(.mobile) .ticket-toast.permission strong {
  overflow-wrap: anywhere;
  white-space: normal;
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
  .ticket-toast-host:not(.mobile) .ticket-toast button {
    min-height: 44px;
  }
  .ticket-toast-host:not(.mobile) .ticket-toast-close {
    width: 44px;
  }
}
.ticket-toast-host.mobile {
  inset: env(safe-area-inset-top) var(--mobile-topbar-gutter) auto;
  display: grid;
  /* A long title gives way to the buttons rather than pushing them off the screen. */
  grid-template-columns: minmax(0, 1fr);
  align-items: center;
  width: auto;
  height: var(--mobile-topbar-height);
  overflow: clip;
}
.mobile .ticket-toast {
  box-sizing: border-box;
  height: 44px;
  padding-block: 0;
  line-height: 1.25;
  box-shadow: none;
  touch-action: pan-x;
}
.mobile .ticket-toast.permission {
  flex-wrap: nowrap;
}
.mobile .ticket-toast-permission {
  flex-basis: auto;
}
.mobile .ticket-toast button {
  min-height: 40px;
}
.mobile .ticket-toast-close {
  width: 40px;
}
.ticket-toast-host:not(.mobile) .ticket-toast-slide-enter-active,
.ticket-toast-host:not(.mobile) .ticket-toast-slide-leave-active {
  transition:
    opacity var(--duration-normal) var(--ease-out),
    transform var(--duration-normal) var(--ease-out);
}
.ticket-toast-host:not(.mobile) .ticket-toast-slide-enter-from,
.ticket-toast-host:not(.mobile) .ticket-toast-slide-leave-to {
  opacity: 0;
  transform: translateY(calc(-1 * var(--space-2)));
}
.mobile .ticket-toast-slide-enter-active,
.mobile .ticket-toast-slide-leave-active {
  transition: transform var(--duration-normal) var(--ease-out);
}
.mobile .ticket-toast-slide-enter-from,
.mobile .ticket-toast-slide-leave-to {
  transform: translateY(calc(-100% - var(--space-1)));
}
@media (prefers-reduced-motion: reduce) {
  .ticket-toast-host .ticket-toast-slide-enter-active,
  .ticket-toast-host .ticket-toast-slide-leave-active {
    transition: none;
  }
}
</style>
