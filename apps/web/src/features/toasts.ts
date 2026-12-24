import { reactive } from "vue";

/**
 * Short messages that say something happened. Confirmations go away by
 * themselves; an error stays until it is dismissed.
 *
 * One place for them, instead of a banner per view that stayed until dismissed.
 * A toast may carry one action -- Undo, View -- and pauses while the pointer
 * or focus is on it, so it never disappears from under a click.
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

export const toasts = reactive<Toast[]>([]);
let next = 0;
const timers = new Map<number, ReturnType<typeof setTimeout>>();
const LIMIT = 3;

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
    resumeToast(same.id);
    return same.id;
  }
  const toast: Toast = { id: ++next, message, tone, action: options.action, duration };
  toasts.push(toast);
  trim(toast.tone === "error");
  resumeToast(toast.id);
  return toast.id;
}

/** Errors and the rest are counted apart, so a confirmation never pushes out an unread error. */
function trim(errors: boolean) {
  const group = toasts.filter(item => (item.tone === "error") === errors);
  for (const item of group.slice(0, -LIMIT)) dismissToast(item.id);
}

export function dismissToast(id: number) {
  clearTimeout(timers.get(id));
  timers.delete(id);
  const index = toasts.findIndex(toast => toast.id === id);
  if (index >= 0) toasts.splice(index, 1);
}

export function pauseToast(id: number) {
  clearTimeout(timers.get(id));
  timers.delete(id);
}

export function resumeToast(id: number) {
  const toast = toasts.find(item => item.id === id);
  if (!toast || typeof setTimeout === "undefined") return;
  clearTimeout(timers.get(id));
  timers.delete(id);
  if (!toast.duration) return;
  timers.set(
    id,
    setTimeout(() => dismissToast(id), toast.duration),
  );
}

/** Restart the ones held by a pointer or focus, for when they are moved from under it. */
export function resumePausedToasts() {
  for (const toast of toasts) if (!timers.has(toast.id)) resumeToast(toast.id);
}
