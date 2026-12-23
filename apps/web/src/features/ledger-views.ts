/**
 * The ticket panel polls its ledger every few seconds. Most polls bring what
 * it already has: those keep the objects (and so the rendering) it has, and a
 * requirement that changed is the only one replaced.
 */
export interface Keyed {
  requirement: { id: string };
}

/**
 * `next` with each view equal to one in `prior` (by its JSON text, kept in
 * `texts`) replaced by that one; `changed` is false when the list is the
 * same objects in the same order, so nothing need be assigned.
 */
export function reuseUnchanged<View extends Keyed>(
  prior: readonly View[],
  next: readonly View[],
  texts: WeakMap<object, string>,
): { views: View[]; changed: boolean } {
  const byId = new Map(prior.map(view => [view.requirement.id, view]));
  let changed = next.length !== prior.length;
  const views = next.map((view, index) => {
    const text = JSON.stringify(view);
    const old = byId.get(view.requirement.id);
    if (old && texts.get(old) === text) {
      changed ||= prior[index] !== old;
      return old;
    }
    changed = true;
    texts.set(view, text);
    return view;
  });
  return { views, changed };
}

/** The panel's times count minutes: while nothing else changes they may be this far behind. */
export const CLOCK_EVERY = 15_000;

/** Whether the panel's clock, last set to `shown`, is to be set again: with new data at once, else now and then. */
export const clockDue = (shown: number, changed: boolean, now = Date.now()) => changed || now - shown >= CLOCK_EVERY;
