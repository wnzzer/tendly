import { nextTick } from "vue";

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

/** Hands the focus back to what opened a dialog, once that dialog is gone. An
 * item of a menu that closed on the click cannot take it: the button that shows
 * the menu does. One that has left the page since (the row of a ticket that was
 * accepted), or cannot take it, leaves it to what is around it: `around`,
 * from `surroundings`.
 * What has the focus by then on purpose keeps it. */
export function returnFocusToOpener(opener: HTMLElement | null | undefined, around: readonly HTMLElement[] = []) {
  const held = () => !!document.activeElement && document.activeElement !== document.body;
  if (held() || !opener) return;
  if (opener.isConnected) {
    opener.focus({ preventScroll: true });
    if (!held()) opener.closest("details")?.querySelector<HTMLElement>("summary")?.focus({ preventScroll: true });
  }
  if (!held() && returnFocusToDialog()) return;
  for (const place of around.filter(element => element.isConnected))
    for (const next of [
      ...(place.matches(ROW) ? [place.querySelector<HTMLElement>("[data-menu-focus]") ?? place] : []),
      ...place.querySelectorAll<HTMLElement>("button:not([disabled]), a[href], [tabindex='0']"),
    ]) {
      next.focus({ preventScroll: true });
      if (held()) return;
    }
}

/** A row of a list, as RowMore.vue knows it, or one of Git's. */
const ROW = "[data-menu-row], .git-row";
/** What `opener` is in or beside: its row, the rows next to that one, the
 * nearest first, then the boxes around it. Asked while it is still on the page. */
export function surroundings(opener: HTMLElement | null | undefined): HTMLElement[] {
  const around: HTMLElement[] = [];
  const row = opener?.closest<HTMLElement>(ROW);
  if (row) {
    const rows = [...(row.closest("dialog") ?? document).querySelectorAll<HTMLElement>(ROW)];
    const at = rows.indexOf(row);
    around.push(row);
    for (let step = 1; step < rows.length; step++)
      around.push(...[rows[at + step], rows[at - step]].filter(near => !!near));
  }
  for (let at = opener?.parentElement; at && at !== document.body; at = at.parentElement) around.push(at);
  return around;
}

/** What is asked over the page, and hands the focus back itself. */
const OVER = ".modal-backdrop, dialog, .context-menu-backdrop";
let letGo: (() => void) | undefined;
/** After a menu has handed the focus back to `opener`: should that go too, as
 * the row it deleted does once the server has answered, what is `around` it has
 * the focus. Until the person goes on to something else. */
export function followFocus(opener: HTMLElement | null | undefined, around: readonly HTMLElement[]) {
  letGo?.();
  const row = opener?.closest<HTMLElement>(ROW);
  if (!opener || !row) return;
  const elsewhere = (event: Event) => {
    const to = event.target as Element;
    if (!row.contains(to) && !to.closest?.(OVER)) letGo?.();
  };
  const gone = new MutationObserver(() => {
    if (opener.isConnected) return;
    letGo?.();
    // What took the row away may know better where the focus goes.
    void nextTick(() => returnFocusToOpener(opener, around));
  });
  gone.observe(document.body, { childList: true, subtree: true });
  document.addEventListener("focusin", elsewhere);
  document.addEventListener("pointerdown", elsewhere);
  letGo = () => {
    letGo = undefined;
    gone.disconnect();
    document.removeEventListener("focusin", elsewhere);
    document.removeEventListener("pointerdown", elsewhere);
  };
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
