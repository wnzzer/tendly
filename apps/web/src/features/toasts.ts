import { computed, reactive } from "vue";

/**
 * Short messages that say something happened. Confirmations go away by
 * themselves; an error stays until it is dismissed.
 *
 * One place for them, instead of a banner per view that stayed until dismissed.
 * A toast may carry one action -- Undo, View -- and the wait stops while the
 * pointer or focus is on any of them, so none disappears from under a click.
 */
export interface ToastAction {
  label: string;
  run: () => void;
}
export interface Toast {
  id: number;
  message: string;
  tone: "info" | "success" | "warn" | "error";
  action?: ToastAction;
  /** Milliseconds before it goes by itself; 0 stays until dismissed. */
  duration: number;
}

/** Every toast not yet over, the oldest first: those on show and those waiting for room. */
export const toasts = reactive<Toast[]>([]);
let next = 0;
const timers = new Map<number, ReturnType<typeof setTimeout>>();
const LIMIT = 3;

/** Errors and the rest are counted apart, so a confirmation never takes the room of an unread error. */
const groupOf = (toast: Toast) => toasts.filter(item => (item.tone === "error") === (toast.tone === "error"));

/** The ones on show: the first few of each kind. The others wait their turn, and their time starts then. */
export const shownToasts = computed(() => toasts.filter(toast => groupOf(toast).indexOf(toast) < LIMIT));

export function showToast(
  message: string,
  options: { tone?: Toast["tone"]; action?: ToastAction; duration?: number } = {},
): number {
  const tone = options.tone ?? "success";
  const duration = tone === "error" ? 0 : (options.duration ?? (options.action ? 8000 : 5000));
  // A failure that keeps recurring is one toast. Two with actions stay apart:
  // the same words may undo, or open, different things.
  const same = !options.action && toasts.find(item => !item.action && item.message === message && item.tone === tone);
  if (same) {
    same.duration = duration;
    stop(same.id);
    startWaits();
    return same.id;
  }
  const id = ++next;
  toasts.push({ id, message, tone, action: options.action, duration });
  makeRoom(toasts[toasts.length - 1]!);
  startWaits();
  return id;
}

/** The oldest on show gives way to a new one, unless it can still be acted on or is being read. */
function makeRoom(toast: Toast) {
  const group = groupOf(toast);
  if (group.length <= LIMIT || toastsHeld.value) return;
  const oldest = group.slice(0, LIMIT).find(item => !item.action);
  if (oldest) dismissToast(oldest.id);
}

export function dismissToast(id: number) {
  stop(id);
  const index = toasts.findIndex(toast => toast.id === id);
  if (index < 0) return;
  toasts.splice(index, 1);
  startWaits();
}

function stop(id: number) {
  clearTimeout(timers.get(id));
  timers.delete(id);
}
function startWaits() {
  if (toastsHeld.value) return;
  for (const { id, duration } of shownToasts.value)
    if (duration && !timers.has(id))
      timers.set(
        id,
        setTimeout(() => dismissToast(id), duration),
      );
}

const holds = reactive(new Set<"pointer" | "focus">());
/** The pointer or the focus is on the toasts: nothing there goes by itself. */
export const toastsHeld = computed(() => holds.size > 0);
/** Let go of, each one on show gets its whole time again. */
export function holdToasts(by: "pointer" | "focus", held: boolean) {
  if (held) holds.add(by);
  else holds.delete(by);
  if (toastsHeld.value) for (const id of [...timers.keys()]) stop(id);
  else startWaits();
}
