<script setup lang="ts">
import { computed, onMounted, onUpdated, ref } from "vue";
import { dismissToast, pauseToast, resumePausedToasts, resumeToast, toasts, type Toast } from "./toasts";
import { modalDialogs } from "./modal-layer";
import { returnFocusToDialog } from "./dialog-focus";
import Icon from "./Icon.vue";
import { useI18n } from "../i18n";

const { t } = useI18n();
const ICONS: Record<Toast["tone"], string> = { success: "check", info: "info", warn: "shield", error: "close" };

// Over a modal dialog the toasts live inside it. There the host is also a
// popover: the top layer places it on the window, whatever the dialog clips.
const host = ref<HTMLElement>();
const dialog = computed(() => modalDialogs.value.at(-1));
let within: HTMLDialogElement | undefined;
// After this component's own patch: only then has the host moved.
function follow() {
  const element = host.value;
  if (dialog.value && element?.isConnected && element.showPopover && !element.matches(":popover-open"))
    element.showPopover();
  if (dialog.value === within) return;
  within = dialog.value;
  resumePausedToasts();
}
onMounted(follow);
onUpdated(follow);
// A toast goes away with the button that was pressed. Over a dialog the focus
// returns there first, or it would drop to the page and Esc would not close it.
let before: HTMLElement | null = null;
function onFocus(event: FocusEvent, id: number) {
  const from = event.relatedTarget as HTMLElement | null;
  if (!host.value?.contains(from)) before = from;
  pauseToast(id);
}
function dismiss(toast: Toast) {
  returnFocusToDialog(before);
  dismissToast(toast.id);
}
function act(toast: Toast) {
  dismiss(toast);
  toast.action?.run();
}
</script>

<template>
  <Teleport :to="dialog ?? 'body'">
    <div
      ref="host"
      class="toast-host"
      role="region"
      :popover="dialog ? 'manual' : undefined"
      :aria-label="t('Notifications')"
    >
      <TransitionGroup name="toast">
        <div
          v-for="toast in toasts"
          :key="toast.id"
          :class="['toast', toast.tone]"
          :role="toast.tone === 'error' ? 'alert' : 'status'"
          @mouseenter="pauseToast(toast.id)"
          @mouseleave="resumeToast(toast.id)"
          @focusin="onFocus($event, toast.id)"
          @focusout="resumeToast(toast.id)"
        >
          <Icon :name="ICONS[toast.tone]" :size="15" class="toast-icon" />
          <span class="toast-message">{{ toast.message }}</span>
          <button v-if="toast.action" type="button" class="toast-action" @click="act(toast)">
            {{ toast.action.label }}
          </button>
          <button type="button" class="toast-close" :aria-label="t('Dismiss')" @click="dismiss(toast)">
            <Icon name="close" :size="13" />
          </button>
        </div>
      </TransitionGroup>
    </div>
  </Teleport>
</template>

<style scoped>
.toast-host {
  position: fixed;
  /* Undoes the browser's popover box, worn while a dialog is open. */
  inset: auto;
  margin: 0;
  padding: 0;
  border: 0;
  overflow: visible;
  background: none;
  height: auto;
  left: 50%;
  bottom: calc(36px + env(safe-area-inset-bottom));
  z-index: 200;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-2);
  transform: translateX(-50%);
  pointer-events: none;
  width: min(520px, calc(100vw - 24px));
}
.toast {
  --tone: var(--ok);
  pointer-events: auto;
  display: flex;
  align-items: center;
  gap: var(--space-3);
  max-width: 100%;
  padding: 10px 10px 10px 14px;
  border-radius: var(--radius-lg);
  background: var(--ink);
  color: var(--surface);
  box-shadow: var(--shadow-lg);
  font-size: var(--text-md);
}
.toast.info {
  --tone: var(--info);
}
.toast.warn {
  --tone: var(--warn);
}
.toast.error {
  --tone: var(--danger);
}
.toast-icon {
  --icon-color: var(--tone);
  flex: none;
}
.toast-message {
  flex: 1;
  min-width: 0;
  line-height: 1.45;
}
.toast-action {
  flex: none;
  min-height: 30px;
  padding: 0 12px;
  border: 0;
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--surface) 14%, transparent);
  color: var(--surface);
  font-weight: 600;
  font-size: var(--text-sm);
  cursor: pointer;
}
.toast-action:hover {
  background: color-mix(in srgb, var(--surface) 24%, transparent);
}
.toast-close {
  flex: none;
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  color: color-mix(in srgb, var(--surface) 70%, transparent);
  cursor: pointer;
}
.toast-close:hover {
  color: var(--surface);
}
.toast-enter-active,
.toast-leave-active {
  transition:
    opacity var(--duration-normal),
    transform var(--duration-normal) var(--ease-out);
}
.toast-enter-from,
.toast-leave-to {
  opacity: 0;
  transform: translateY(8px);
}
@media (max-width: 760px) {
  .toast-host {
    bottom: calc(80px + env(safe-area-inset-bottom));
  }
  /* A dialog is a sheet at the bottom here: the toasts go above it, off its question and buttons. */
  :global(body:has(> .modal-backdrop:not([style*="display: none"])) .toast-host) {
    top: calc(12px + env(safe-area-inset-top));
    bottom: auto;
  }
}
@media (prefers-reduced-motion: reduce) {
  .toast-enter-active,
  .toast-leave-active {
    transition: none;
  }
}
</style>
