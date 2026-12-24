import { nextTick, type Directive } from "vue";
import { returnFocusToDialog } from "./dialog-focus";
import { isComposingKey } from "./ime";

/** Menus that take an Esc before anything under them. */
export const OPEN_MENUS =
  "details[open]:is(.chip-menu, .session-menu, .new-session-more, .dock-layout-menu, .dock-add-menu, .account-more, .chat-menu)";

/** The confirmation bars on screen, oldest first. */
const open: HTMLElement[] = [];
const triggers = new WeakMap<HTMLElement, HTMLElement | null>();
/** The button last clicked: Safari does not focus one, so the focus cannot tell. */
let pressed: HTMLElement | null = null;

function onClick(event: Event) {
  pressed = (event.target as Element | null)?.closest<HTMLElement>("button, input") ?? null;
}

/** Esc is the bar's Cancel (`data-cancel`), and nothing else: not the page's way
 * back. While the action runs Cancel is disabled, so the press does nothing. */
function onKey(event: KeyboardEvent) {
  if (event.key !== "Escape" || event.defaultPrevented || isComposingKey(event)) return;
  pressed = null;
  const target = event.target as Element;
  const inside = open.find(bar => bar.contains(target));
  const bar = inside ?? open[open.length - 1];
  if (!bar) return;
  // A field, a menu or a dialog over the bar uses its own Esc first.
  if (!inside && target.closest("input, textarea, select, [contenteditable='true']")) return;
  if (document.querySelector(".context-menu, " + OPEN_MENUS)) return;
  const covering = document.querySelectorAll(".modal-backdrop, .bottom-sheet");
  if (Array.from(covering).some(backdrop => !backdrop.contains(bar))) return;
  event.preventDefault();
  event.stopPropagation();
  bar.querySelector<HTMLElement>("[data-cancel]")?.click();
}

/** For a dialog whose Esc came up from outside the bar, from a field with no use
 * for it: the question in the dialog is cancelled before the dialog closes. */
export function cancelConfirmBarIn(dialog: HTMLElement): boolean {
  const bar = open.filter(shown => dialog.contains(shown)).pop();
  bar?.querySelector<HTMLElement>("[data-cancel]")?.click();
  return !!bar;
}

if (typeof window !== "undefined") {
  // Capture: ahead of the dialog or page the bar sits in.
  window.addEventListener("click", onClick, true);
  window.addEventListener("keydown", onKey, true);
}

/** A confirmation that opens in place: the focus starts on Cancel, Esc cancels,
 * and closing hands the focus back to the button that asked. */
export const vConfirmBar: Directive<HTMLElement> = {
  mounted(bar) {
    triggers.set(bar, pressed ?? (document.activeElement as HTMLElement | null));
    open.push(bar);
    bar.querySelector<HTMLElement>("[data-cancel]")?.focus();
  },
  unmounted(bar) {
    open.splice(open.indexOf(bar), 1);
    const trigger = triggers.get(bar);
    // After the patch, when the trigger is enabled again -- and only if the
    // focus went nowhere else in the meantime.
    void nextTick(() => {
      const now = document.activeElement;
      if (now && now !== document.body && !bar.contains(now)) return;
      // What asked may be gone with what it removed.
      if (trigger?.isConnected) trigger.focus();
      else returnFocusToDialog();
    });
  },
};
