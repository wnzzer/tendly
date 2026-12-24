/** Hands the focus back to the dialog on top after what held it is gone: a
 * dialog hears Esc and Tab only from inside. `before` is where it was, if known.
 * False when no dialog is open. */
export function returnFocusToDialog(before?: HTMLElement | null): boolean {
  const open = Array.from(document.querySelectorAll<HTMLElement>(".modal-backdrop > .dialog")).filter(
    // Off screen while hidden (v-show).
    dialog => dialog.getClientRects().length,
  );
  const top = open[open.length - 1];
  if (!top) return false;
  if (before?.isConnected && top.contains(before)) before.focus({ preventScroll: true });
  // Disabled or hidden since, it does not take the focus, and says nothing.
  if (!before || document.activeElement !== before) top.focus({ preventScroll: true });
  return true;
}

const FIELDS = ["input", "textarea", "select"]
  .map(tag => `.dialog-content ${tag}:not([disabled]):not([readonly]):not([tabindex="-1"])`)
  .join(", ");
/** Inputs that are pressed, not typed into. */
const PRESSED = ["button", "checkbox", "color", "file", "hidden", "image", "radio", "range", "reset", "submit"];
const DANGER = ".dialog-content button:is(.danger, .danger-text)";

/** Where a dialog puts the focus as it opens: what asks for it, else the first
 * field, else the main button, else the way out. A dialog holding a dangerous
 * button offers no main button, so a stray Enter lands on Cancel (`data-cancel`)
 * or the close button. */
export function initialDialogFocus(box: ParentNode): HTMLElement | undefined {
  // Off screen (v-show, a closed section) cannot take the focus.
  const first = (selector: string, accept: (element: HTMLElement) => boolean = () => true) =>
    Array.from(box.querySelectorAll<HTMLElement>(selector)).find(
      element => element.offsetParent !== null && accept(element),
    );
  return (
    first("[autofocus]:not([disabled])") ??
    first(FIELDS, element => !PRESSED.includes((element as HTMLInputElement).type)) ??
    (box.querySelector(DANGER)
      ? undefined
      : first(".dialog-content :is(.primary-button, .small-button.primary):not([disabled])")) ??
    first(".dialog-content [data-cancel]:not([disabled])") ??
    first(".dialog-header button") ??
    first(".dialog-content button:not([disabled]):not(.danger):not(.danger-text)")
  );
}
