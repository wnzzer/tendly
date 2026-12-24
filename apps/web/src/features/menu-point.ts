/**
 * Where a row's menu opens: at the pointer for a right-click, under the "⋯"
 * that was pressed, or by the row itself when the keyboard asked. The row takes
 * the focus first, so closing the menu leaves it there.
 */
export function menuPoint(event: MouseEvent | KeyboardEvent, row?: HTMLElement | null): { x: number; y: number } {
  const target = event.currentTarget as HTMLElement;
  row?.focus({ preventScroll: true });
  if (event.type === "contextmenu" && "clientX" in event && (event.clientX || event.clientY))
    return { x: event.clientX, y: event.clientY };
  const box = target.getBoundingClientRect();
  return event.type === "click" ? { x: box.left, y: box.bottom + 4 } : { x: box.left + 24, y: box.top + 24 };
}
/** The keyboard's right-click: the Menu key, or Shift+F10. */
export const isMenuKey = (event: KeyboardEvent) =>
  event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey);
