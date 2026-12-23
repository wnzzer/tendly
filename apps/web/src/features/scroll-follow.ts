/**
 * Whether a conversation keeps following its newest output after a scroll.
 *
 * Where the view is cannot say. Following writes the scroll position every
 * frame, and the browser reports each write a frame later: a report of our own
 * move to the bottom often lands just after the wheel that turned away from
 * it. Read as "near the bottom, so follow", it undid the person's scroll. Only
 * a move the person made changes anything: up stops following at once, however
 * small; down, to near the bottom, resumes it.
 */
export function followsAfterScroll(state: {
  following: boolean;
  /** How far the view moved since it was last seen or set, in pixels; down is positive. */
  moved: number;
  byPerson: boolean;
  /** Where the person was last heading, when their input says: a dragged scrollbar does not. */
  heading: Heading | undefined;
  gap: number;
}): boolean {
  const { following, moved, byPerson, heading, gap } = state;
  if (!byPerson) return following;
  // At the very end after a move up, the content shrank under the view.
  if (following) return !(moved < -1 && heading !== "down" && gap > 1);
  return moved > 0 && heading !== "up" && gap < NEAR_BOTTOM;
}

export type Heading = "up" | "down";

/** How close to the bottom, in pixels, coming back down follows again. */
const NEAR_BOTTOM = 90;

/** Which way a key scrolls the focused view, if it does. */
export function keyHeading(event: {
  key: string;
  shiftKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
}): Heading | undefined {
  const { key } = event;
  // On a Mac, Command and Option with an arrow scroll to an end or by a page.
  if (event.ctrlKey || ((event.metaKey || event.altKey) && !key.startsWith("Arrow"))) return undefined;
  if (key === " ") return event.shiftKey ? "up" : "down";
  if (key === "ArrowUp" || key === "PageUp" || key === "Home") return "up";
  if (key === "ArrowDown" || key === "PageDown" || key === "End") return "down";
  return undefined;
}

/** How long after a person's wheel, touch, key or pointer, or a scroll of theirs, a move counts as theirs. */
export const PERSON_WINDOW_MS = 600;
