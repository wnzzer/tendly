import type { ProviderKind } from "@tendly/protocol";
import { chosenSelection } from "./native-context-menu";

/**
 * What the app's menus are made of. A thing has one list of items, and its
 * right-click, its "⋯" and the Menu key all open that list. The order is the
 * same everywhere: open it, copy from it, change it, a line, then what
 * destroys something.
 */
export interface MenuItem {
  label: string;
  icon?: string;
  /** The client's own mark, in place of an icon. */
  provider?: ProviderKind;
  run?: () => unknown;
  /** Copies this and says so, instead of `run`. */
  copy?: string;
  /** Why it cannot be used now: shown under the label of the greyed item. */
  off?: string | false;
  /** Changes something, so it waits while another action on the same thing runs. */
  writes?: boolean;
  danger?: boolean;
  /** An option that is on or off, rather than something to do. */
  checked?: boolean;
  /** Asked in the menu itself before `run`: what will happen, and the button that does it. */
  confirm?: { text: string; label: string };
  /** More of the same kind, opened beside it; with `run` as well, a click does the usual one. */
  items?: (MenuEntry | false | undefined)[];
  /** The keys that do the same. */
  keys?: string;
  /** Said on hover, where the label is too short to. */
  title?: string;
  /** Names the item to tests and to `ask`. */
  id?: string;
}
export type MenuEntry = MenuItem | "-" | { heading: string };
export type MaybeEntry = MenuEntry | false | undefined;
export interface MenuSpec {
  x: number;
  y: number;
  /** Names the menu, and marks the row it belongs to. */
  key: string;
  label: string;
}

/** `entries` without what does not apply here, and without a line that would separate nothing. */
export function menuEntries(entries: MaybeEntry[]): MenuEntry[] {
  const kept = entries.filter(entry => !!entry) as MenuEntry[];
  return kept.filter((entry, index) => {
    if (entry !== "-") return true;
    return index > 0 && index < kept.length - 1 && kept[index + 1] !== "-";
  });
}

/** The keyboard's right-click: the Menu key, or Shift+F10. */
export const isMenuKey = (event: KeyboardEvent) =>
  event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey);

/**
 * Text being typed or selected in the row, and links, keep the system's own
 * menu. A selection somewhere else does not: it is not what was right-clicked.
 */
export function keepsSystemMenu(target: EventTarget | null, row: Node, selection: Selection | null): boolean {
  const element = target as Partial<Element> | null;
  if (element?.closest?.('input:not([type="checkbox"]), textarea, select, [contenteditable="true"], a[href]'))
    return true;
  return !!selection && !selection.isCollapsed && chosenSelection(selection) && selection.containsNode(row, true);
}

/**
 * Where the menu of `row` opens: at the pointer for a right-click, under the
 * "⋯" that was pressed, or by the row when the keyboard asked. `focus`, the
 * row or its main button, takes the focus first, so closing the menu leaves it
 * there. Nothing, when the system's menu is the one to show.
 */
export function openAt(
  event: MouseEvent | KeyboardEvent,
  focus?: HTMLElement | null,
): { x: number; y: number } | undefined {
  const target = event.currentTarget as HTMLElement;
  const selection = target.ownerDocument.getSelection();
  if (event.type === "contextmenu" && keepsSystemMenu(event.target, target, selection)) return undefined;
  // The word a Mac selects under a right-click would stay lit behind the menu.
  if (event.type === "contextmenu" && selection && !selection.isCollapsed && !chosenSelection(selection))
    selection.removeAllRanges();
  event.preventDefault();
  event.stopPropagation();
  (focus ?? target).focus({ preventScroll: true });
  if (event.type === "contextmenu" && "clientX" in event && (event.clientX || event.clientY))
    return { x: event.clientX, y: event.clientY };
  const box = target.getBoundingClientRect();
  return event.type === "click" ? { x: box.left, y: box.bottom + 4 } : { x: box.left + 24, y: box.top + 24 };
}
