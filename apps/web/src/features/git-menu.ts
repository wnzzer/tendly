/**
 * What the Git views' menus are made of. A row has one list of items, and its
 * right-click, its "⋯" and the Menu key all open that list. The order is the
 * same everywhere: open it, copy from it, change it, a line, then what
 * destroys something.
 */
export interface GitMenuItem {
  label: string;
  icon: string;
  run: () => unknown;
  /** Why it cannot be used now: shown under the label of the greyed item. */
  off?: string | false;
  /** Changes the repository, so it waits while another Git action runs. */
  writes?: boolean;
  danger?: boolean;
}
export type GitMenuEntry = GitMenuItem | "-" | { heading: string };
export interface GitMenuSpec {
  x: number;
  y: number;
  /** Names the menu, and marks the row it belongs to. */
  key: string;
  label: string;
}

/** `entries` without what does not apply here, and without a line that would separate nothing. */
export function menuEntries(entries: (GitMenuEntry | false | undefined)[]): GitMenuEntry[] {
  const kept = entries.filter(entry => !!entry) as GitMenuEntry[];
  return kept.filter((entry, index) => {
    if (entry !== "-") return true;
    return index > 0 && index < kept.length - 1 && kept[index + 1] !== "-";
  });
}

/** The keyboard's right-click: the Menu key, or Shift+F10. */
export const isMenuKey = (event: KeyboardEvent) =>
  event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey);

/**
 * Text being typed or selected in the row keeps the system's own menu. A
 * selection somewhere else does not: it is not what was right-clicked.
 */
export function keepsSystemMenu(target: EventTarget | null, row: Node, selection: Selection | null): boolean {
  const element = target as Partial<Element> | null;
  if (element?.closest?.('input, textarea, select, [contenteditable="true"]')) return true;
  return !!selection && !selection.isCollapsed && selection.containsNode(row, true);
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
  if (event.type === "contextmenu" && keepsSystemMenu(event.target, target, target.ownerDocument.getSelection()))
    return undefined;
  event.preventDefault();
  event.stopPropagation();
  (focus ?? target).focus({ preventScroll: true });
  if (event.type === "contextmenu" && "clientX" in event && (event.clientX || event.clientY))
    return { x: event.clientX, y: event.clientY };
  const box = target.getBoundingClientRect();
  return event.type === "click" ? { x: box.left, y: box.bottom + 4 } : { x: box.left + 24, y: box.top + 24 };
}
