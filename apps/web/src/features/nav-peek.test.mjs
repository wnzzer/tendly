import assert from "node:assert/strict";
import test from "node:test";
import { navPeek } from "./nav-peek.ts";

/** What part of each item is on show. */
function shown(widths, room, { gap, scroll }) {
  let left = -scroll;
  return widths.map(width => {
    const part = Math.max(0, Math.min(left + width, room) - Math.max(left, 0)) / width;
    left += width + gap;
    return part;
  });
}
const half = part => part >= 0.2 && part <= 0.8;

test("a row that fits is left alone", () => {
  assert.deepEqual(navPeek([100, 100], 202, 1), { gap: 2, end: 0, scroll: 0 });
  assert.deepEqual(navPeek([], 300, -1), { gap: 2, end: 0, scroll: 0 });
});

test("the item in use is whole, and half of another says there is more", () => {
  const rows = [
    [74, 102, 102, 102, 74, 74, 102, 74, 74],
    [116, 122, 150, 152, 84, 92, 134, 104, 96],
    Array(9).fill(100),
  ];
  for (const widths of rows)
    for (const room of [272, 296, 320, 366, 406, 500])
      for (let current = 0; current < widths.length; current++) {
        const peek = navPeek(widths, room, current),
          parts = shown(widths, room, peek),
          says = `${widths} in ${room}, item ${current}: ${parts.map(part => part.toFixed(2))}`;
        assert.ok(parts[current] > 0.999, says);
        const last = parts.findLastIndex(part => part > 0);
        assert.ok(
          half(last === widths.length - 1 && parts[last] > 0.999 ? parts.find(part => part > 0) : parts[last]),
          says,
        );
        // It can scroll that far.
        const total = widths.reduce((sum, width) => sum + width + peek.gap, -peek.gap) + peek.end;
        assert.ok(peek.scroll >= 0 && peek.scroll <= total - room + 0.001, says);
        assert.ok(peek.end >= 0, says);
      }
});
