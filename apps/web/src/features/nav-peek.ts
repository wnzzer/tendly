/** What a row of items that scrolls sideways is set to, in pixels. */
export interface NavPeek {
  gap: number;
  /** Room kept after the last item. */
  end: number;
  scroll: number;
}

/**
 * A row that does not fit in `room` says so by an item it cuts in half. Where
 * it starts, at the left end, only the gaps can see to that; for an item
 * further on (`current`) it scrolls to where that one is whole and half of the
 * next shows; for the last one, half of one at the left does.
 */
export function navPeek(widths: readonly number[], room: number, current: number, least = 2): NavPeek {
  const rest = { gap: least, end: 0, scroll: 0 };
  const lefts = (gap: number) => {
    let at = 0;
    return widths.map(width => {
      const left = at;
      at += width + gap;
      return left;
    });
  };
  const total = (gap: number) => widths.reduce((sum, width) => sum + width + gap, -gap);
  if (!widths.length || total(least) <= room) return rest;
  const cutAt = (gap: number) => lefts(gap).findIndex((left, index) => left < room && left + widths[index]! > room);
  let gap = least,
    off = 1;
  // The closest gap that cuts one in half; no gap does for every width, and then the one that comes nearest.
  for (let more = least; more <= least + 40 && off > 0.15; more += 0.5) {
    const cut = cutAt(more);
    if (cut < 0) continue;
    const from = Math.abs((room - lefts(more)[cut]!) / widths[cut]! - 0.5);
    if (from < off) [gap, off] = [more, from];
  }
  const left = lefts(gap),
    middle = (index: number) => left[index]! + widths[index]! / 2,
    most = Math.max(0, total(gap) - room);
  if (current < cutAt(gap)) return { gap, end: 0, scroll: 0 };
  if (current < widths.length - 1)
    // Never past the start of the one in use, should it be nearly as wide as the row.
    return { gap, end: 0, scroll: Math.max(0, Math.min(left[current]!, middle(current + 1) - room)) };
  const cut = widths.findIndex((_, index) => index < current && middle(index) >= most);
  const scroll = cut < 0 ? most : middle(cut);
  return { gap, end: scroll - most, scroll };
}
