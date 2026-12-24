/**
 * Right-click in Tendly's own chrome -- headers, the sidebar, the status
 * bar, buttons, empty canvas -- belongs to Tendly, not to the browser's
 * page menu ("Back", "Reload", "Save as…"), which only ever does something
 * wrong there. Places with a menu of their own open it and stop here.
 *
 * The browser's menu stays wherever it does real work: text being typed or
 * selected, links and images, and the terminal, which draws its own.
 */
const NATIVE_TARGETS =
  'input, textarea, select, [contenteditable=""], [contenteditable="true"], a[href], img, video, .xterm, .wterm, .terminal-host, .chat-markdown';

/** Text nodes have no closest(); ask their parent element. */
function elementOf(target: EventTarget | null) {
  const node = target as (Partial<Element> & { parentElement?: Element | null }) | null;
  return typeof node?.closest === "function" ? (node as Element) : (node?.parentElement ?? null);
}

export function keepsNativeMenu(target: EventTarget | null, selection = "") {
  if (selection.trim()) return true;
  const element = elementOf(target);
  return !element || !!element.closest(NATIVE_TARGETS);
}

/** What was selected as the right button went down; `undefined` after any other press or key. */
let selectedBefore: string | undefined;
/**
 * Whether the person selected this text. A right-click on a Mac selects the
 * word under the pointer by itself, just before it asks for the menu: that is
 * not a selection to keep the system's menu for.
 */
export function chosenSelection(selection: Pick<Selection, "toString">): boolean {
  return selectedBefore === undefined || selectedBefore === String(selection);
}

/** Shift+F10 and the Menu key right-click whatever has the focus; a Mac does not do it by itself. */
export function requestMenu(event: KeyboardEvent, doc: Document = document) {
  if (event.defaultPrevented || !(event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey))) return;
  const target = doc.activeElement as HTMLElement | null;
  if (!target || target === doc.body || keepsNativeMenu(target)) return;
  const box = target.getBoundingClientRect();
  const asked = new MouseEvent("contextmenu", {
    bubbles: true,
    cancelable: true,
    clientX: box.left + Math.min(24, box.width / 2),
    clientY: box.top + Math.min(24, box.height / 2),
  });
  target.dispatchEvent(asked);
  if (asked.defaultPrevented) event.preventDefault();
}

export function installContextMenuPolicy(doc: Document = document) {
  // Bubble phase, last: a component that opened its own menu has already
  // called preventDefault, and one that chose to leave it alone is respected.
  const listener = (event: MouseEvent) => {
    if (event.defaultPrevented || keepsNativeMenu(event.target, String(doc.getSelection?.() ?? ""))) return;
    event.preventDefault();
  };
  const pressed = (event: PointerEvent) => {
    selectedBefore = event.button === 2 || event.ctrlKey ? String(doc.getSelection?.() ?? "") : undefined;
  };
  const typed = () => (selectedBefore = undefined);
  const keyed = (event: KeyboardEvent) => requestMenu(event, doc);
  doc.addEventListener("contextmenu", listener);
  doc.addEventListener("pointerdown", pressed, true);
  doc.addEventListener("keydown", typed, true);
  doc.addEventListener("keydown", keyed);
  return () => {
    doc.removeEventListener("contextmenu", listener);
    doc.removeEventListener("pointerdown", pressed, true);
    doc.removeEventListener("keydown", typed, true);
    doc.removeEventListener("keydown", keyed);
  };
}
