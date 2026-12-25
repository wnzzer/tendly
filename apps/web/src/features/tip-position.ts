import { chipPanelOffset } from "./chip-menu-position";
import { fitMenu } from "./menu-fit";

/**
 * Where a tip fixed to the window goes: centred over its anchor, slid back in
 * from either edge of the window, and under the anchor where there is no room
 * above it. Where neither side holds it, `maxHeight` is what it may take, to
 * be scrolled within.
 */
export function tipPosition(
  anchor: { left: number; top: number; width: number; bottom: number },
  tip: { width: number; height: number },
  viewport: { width: number; height: number },
  { gap = 8, inset = 8 } = {},
): { left: number; top: number; maxHeight?: number } {
  const centred = Math.max(inset, anchor.left + (anchor.width - tip.width) / 2);
  const { side, maxHeight } = fitMenu(anchor, { top: 0, bottom: viewport.height }, tip.height, "up", { gap, inset });
  const height = Math.min(tip.height, maxHeight);
  return {
    left: Math.round(centred + chipPanelOffset(centred, tip.width, viewport.width, inset)),
    top: Math.round(side === "up" ? anchor.top - gap - height : anchor.bottom + gap),
    ...(height < tip.height ? { maxHeight } : {}),
  };
}
