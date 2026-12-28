<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, onUpdated, reactive, ref, watch } from "vue";
import { dismissToast, holdToasts, shownToasts, type Toast } from "./toasts";
import { ticketToastCopy, type TicketUpdate } from "./ticket-notifications";
import { modalDialogs } from "./modal-layer";
import { returnFocusToDialog } from "./dialog-focus";
import { useToastPlace } from "./toast-place";
import TicketToast from "./TicketToast.vue";
import Icon from "./Icon.vue";
import { useI18n } from "../i18n";

/** Everything that pops up to say something: one stack, in the order it came, the newest at the foot. */
const props = defineProps<{ updates: readonly TicketUpdate[]; mobile?: boolean }>();
const emit = defineEmits<{ dismiss: []; open: [update: TicketUpdate]; decided: [update: TicketUpdate] }>();
const { t } = useI18n();
const ICONS: Record<Toast["tone"], string> = { success: "check", info: "info", warn: "shield", error: "close" };

/** The tickets' toast is one, however much is new on them. It keeps the place it came to: after this toast. */
const ticketAfter = ref(0);
const news = computed(() => props.updates.length > 0);
watch(news, on => on && (ticketAfter.value = shownToasts.value.at(-1)?.id ?? 0), { immediate: true });
const stack = computed<(Toast | "ticket")[]>(() => {
  const shown = shownToasts.value;
  if (!news.value) return shown;
  const before = shown.filter(toast => toast.id <= ticketAfter.value);
  return [...before, "ticket", ...shown.slice(before.length)];
});

// Over a modal dialog the toasts live inside it. There the host is also a
// popover: the top layer places it on the window, whatever the dialog clips.
const host = ref<HTMLElement>();
const dialog = computed(() => modalDialogs.value.at(-1));
const { place, follow } = useToastPlace(host, () => stack.value.length > 0);
const box = computed(() => {
  // Until it is measured the style sheet gives it a width: a title is cut to it.
  if (!place.value) return;
  const { left, top, width, height } = place.value;
  return { left: `${left}px`, top: `${top}px`, width: `${width}px`, height: `${height}px` };
});
let within: HTMLDialogElement | undefined;
// After this component's own patch: only then has the host moved.
function settle() {
  const element = host.value;
  // A dialog opened since the last render is only in the next one.
  const ready = element?.isConnected && element.hasAttribute("popover") && element.showPopover;
  if (dialog.value && ready && !element.matches(":popover-open")) element.showPopover();
  if (dialog.value !== within) {
    within = dialog.value;
    letGo();
  }
  // The button that had the focus went, and its toast stayed (the next approval).
  if (focused && !focused.isConnected) {
    if (!document.activeElement || document.activeElement === document.body) giveBack();
    letGo();
  }
  follow();
  // Not all of them fit: the newest is the one to see.
  if (element && place.value?.tight) element.scrollTop = element.scrollHeight;
}
onMounted(settle);
onUpdated(settle);
onBeforeUnmount(letGo);

// A toast goes away with the button that was pressed. The focus goes back to
// where it was first, or it would drop to the page.
let before: HTMLElement | null = null;
let focused: HTMLElement | null = null;
function onFocusIn(event: FocusEvent) {
  const from = event.relatedTarget as HTMLElement | null;
  if (!host.value?.contains(from)) before = from;
  focused = event.target as HTMLElement;
  holdToasts("focus", true);
}
function onFocusOut(event: FocusEvent) {
  if (host.value?.contains(event.relatedTarget as Node | null)) return;
  if ((event.target as HTMLElement).isConnected) focused = null;
  holdToasts("focus", false);
}
function giveBack() {
  if (!returnFocusToDialog(before) && before?.isConnected) before.focus({ preventScroll: true });
}
function letGo() {
  focused = null;
  holdToasts("focus", false);
  holdToasts("pointer", false);
}
/** One that goes by itself, or was answered, with the focus still on it. */
function leaving(element: Element) {
  if (element.contains(document.activeElement)) giveBack();
}
/** What was under the pointer is gone, and says nothing of it. */
function left() {
  if (!host.value?.matches(":hover")) holdToasts("pointer", false);
}
function dismiss(toast: Toast) {
  giveBack();
  dismissToast(toast.id);
}
function act(toast: Toast) {
  dismiss(toast);
  toast.action?.run();
}
function openTicket(update: TicketUpdate) {
  giveBack();
  emit("open", update);
}
function dismissTicket() {
  giveBack();
  emit("dismiss");
}

// Said once, by a region that is there before the words are: the toasts
// themselves move into dialogs and out, and would be read again each time.
const said = reactive<{ id: number; text: string; urgent: boolean; read: boolean }[]>([]);
let line = 0;
function say(text: string, urgent = false) {
  const id = ++line;
  said.push({ id, text, urgent, read: false });
  setTimeout(() => {
    const index = said.findIndex(item => item.id === id);
    if (index >= 0) said.splice(index, 1);
  }, 1000);
}
const known = new Set<number>();
watch(
  shownToasts,
  list => {
    for (const { id, message, tone } of list) if (!known.has(id)) say(message, tone === "error");
    known.clear();
    for (const { id } of list) known.add(id);
  },
  { immediate: true },
);
const ticketWords = computed(() => {
  if (!news.value) return "";
  const { title, subtitle } = ticketToastCopy(props.updates, t);
  return [title, subtitle].filter(Boolean).join(" · ");
});
watch(ticketWords, words => words && say(words), { immediate: true });
watch(dialog, () => {
  for (const item of said.filter(item => item.read)) said.splice(said.indexOf(item), 1);
});
watch(
  () => said.length,
  () => {
    for (const item of said) item.read = true;
  },
  { flush: "post" },
);
</script>

<template>
  <Teleport :to="dialog ?? 'body'">
    <div
      ref="host"
      :class="['toast-host', { tight: place?.tight }]"
      :style="box"
      role="region"
      :popover="dialog ? 'manual' : undefined"
      :aria-label="t('Notifications')"
      @pointerenter="holdToasts('pointer', true)"
      @pointerleave="holdToasts('pointer', false)"
      @focusin="onFocusIn"
      @focusout="onFocusOut"
    >
      <div class="sr-only" role="status" aria-atomic="false">
        <p v-for="item in said.filter(item => !item.urgent)" :key="item.id">{{ item.text }}</p>
      </div>
      <div class="sr-only" role="alert" aria-atomic="false">
        <p v-for="item in said.filter(item => item.urgent)" :key="item.id">{{ item.text }}</p>
      </div>
      <TransitionGroup name="toast" @before-leave="leaving" @after-leave="left">
        <template v-for="toast in stack" :key="toast === 'ticket' ? toast : toast.id">
          <TicketToast
            v-if="toast === 'ticket'"
            data-toast
            :updates="updates"
            :mobile="mobile"
            @open="openTicket"
            @dismiss="dismissTicket"
            @decided="emit('decided', $event)"
          />
          <div v-else data-toast :class="['toast', toast.tone]">
            <Icon :name="ICONS[toast.tone]" :size="15" class="toast-icon" />
            <span class="toast-message">{{ toast.message }}</span>
            <button v-if="toast.action" type="button" class="toast-action" @click="act(toast)">
              {{ toast.action.label }}
            </button>
            <button type="button" class="toast-close" :aria-label="t('Dismiss')" @click="dismiss(toast)">
              <Icon name="close" :size="13" />
            </button>
          </div>
        </template>
      </TransitionGroup>
    </div>
  </Teleport>
</template>

<style scoped>
/* The free room above the input (toast-place.ts): the toasts sit at its foot,
   and the rest of it lets every click through. */
.toast-host {
  position: fixed;
  /* Undoes the browser's popover box, worn while a dialog is open. */
  inset: auto;
  width: min(520px, calc(100vw - 16px));
  margin: 0;
  padding: 0;
  border: 0;
  overflow: visible;
  background: none;
  /* Over every sheet and panel, the branch switcher's (1201) included. */
  z-index: 1300;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-2);
  pointer-events: none;
}
.toast-host.tight {
  overflow-y: auto;
  overscroll-behavior: contain;
  scrollbar-width: none;
  /* There is more above. */
  mask-image: linear-gradient(transparent, #000 16px);
}
/* Pushes the toasts down, and unlike justify-content leaves the first within reach of scrolling. */
.toast-host::before {
  content: "";
  margin-block: auto calc(-1 * var(--space-2));
}
.toast {
  --tone: var(--ok);
  flex: none;
  box-sizing: border-box;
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
/* Gone already: what it still covers takes the clicks. */
.toast-leave-active {
  pointer-events: none;
}
.toast-enter-from,
.toast-leave-to {
  opacity: 0;
  transform: translateY(8px);
}
@media (prefers-reduced-motion: reduce) {
  .toast-enter-active,
  .toast-leave-active {
    transition: none;
  }
}
</style>
