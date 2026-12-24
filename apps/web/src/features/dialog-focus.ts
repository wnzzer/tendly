const FIELDS = ["input", "textarea", "select"]
  .map(tag => `.dialog-content ${tag}:not([disabled]):not([readonly]):not([tabindex="-1"])`)
  .join(", ");
/** Inputs that are pressed, not typed into. */
const PRESSED = ["button", "checkbox", "color", "file", "hidden", "image", "radio", "range", "reset", "submit"];
const DANGER = ".dialog-content button:is(.danger, .danger-text, .git-danger-button)";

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
    first(".dialog-content button:not([disabled]):not(.danger):not(.danger-text):not(.git-danger-button)")
  );
}
