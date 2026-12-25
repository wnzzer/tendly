import type { DisplayItem } from "./tool-runs";

/**
 * How tall a row will be before it has been measured. VirtualRows.vue measures
 * the rows out of view while nothing else goes on; this stands in until then,
 * and for a view scrolled at once. Rough on purpose, but close: what it is off
 * by is what the scroll position is corrected by.
 */
export function estimateRowHeight(item: DisplayItem, width: number): number {
  if (item.type === "tool_run") return item.tools.length ? 40 : 0;
  if (item.type !== "message") return 64;
  const text = item.text,
    user = item.role === "user";
  // About 7.5px a letter at the body size; a user's bubble is narrower and padded.
  const chars = Math.max(20, Math.floor(((user ? width * 0.8 : Math.min(width, 768)) - (user ? 34 : 0)) / 7.5));
  let height = user ? 32 : 65,
    fence = false,
    table = false,
    blank = false;
  for (const line of text.split("\n")) {
    if (line.trimStart().startsWith("```")) {
      // The block's head and margins, then the padding under its last line.
      height += fence ? 14 : 44;
      fence = !fence;
      blank = false;
      continue;
    }
    if (fence) {
      height += 23.8;
      continue;
    }
    if (!line.trim()) {
      // Blocks are one margin apart, however many lines are left between them.
      if (!blank) height += 11;
      blank = true;
      table = false;
      continue;
    }
    blank = false;
    if (/^\s*\|/.test(line)) {
      // The line under a table's head is not a row of it.
      if (!/^[\s|:-]+$/.test(line)) height += table ? 40 : 44;
      table = true;
      continue;
    }
    if (/^#{1,6}\s/.test(line)) {
      height += 36;
      continue;
    }
    height += 24 * Math.max(1, Math.ceil(lettersWide(line) / chars));
  }
  return Math.round(height);
}
/** How many letters wide a line is: one of Chinese, Japanese or Korean is almost two. */
function lettersWide(line: string): number {
  let wide = 0;
  for (let index = 0; index < line.length; index++) if (line.charCodeAt(index) >= 0x2e80) wide++;
  return line.length + wide * 0.87;
}

/** A plan's card (OrchestratorPlan.vue): its head and a row a ticket; nothing without tickets. */
export function estimatePlanHeight(tickets: number): number {
  return tickets ? 130 + 63 * tickets : 0;
}

/**
 * The heights rows were measured at, by session, row and width: a tab that
 * comes back, or a view rebuilt, lays its rows out at their real size at once.
 * Bounded; the oldest are let go first.
 */
export function createRowHeights(limit = 20000) {
  const heights = new Map<string, number>();
  const key = (session: string, row: string, width: number) => `${session}\u0000${row}\u0000${Math.round(width / 40)}`;
  return {
    get(session: string, row: string, width: number) {
      return heights.get(key(session, row, width));
    },
    remember(session: string, row: string, width: number, height: number) {
      if (!(height > 0)) return;
      const k = key(session, row, width);
      heights.delete(k);
      heights.set(k, height);
      while (heights.size > limit) heights.delete(heights.keys().next().value!);
    },
    get size() {
      return heights.size;
    },
  };
}

export const rowHeights = createRowHeights();
