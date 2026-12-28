import { computed, nextTick, onScopeDispose, shallowRef, watch, type ComputedRef, type Directive } from "vue";
import { MOTION } from "./motion-time";

/** As long as `row-leave` plays (motion.css, --duration-normal). */
export const LEAVE_FOR = MOTION.normal;
/** What one operation deletes leaves together; with more rows than this, over all its lists, all of it just goes. */
export const LEAVE_MOST = 40;

export interface LeavingRow<T> {
  key: string;
  row: T;
  /** Already gone from the list: drawn for a moment more, and nothing can be done to it. */
  leaving: boolean;
}

const still = () =>
  typeof window === "undefined" || window.matchMedia?.("(prefers-reduced-motion: reduce)").matches === true;

/**
 * A list whose deleted rows fade and close up rather than vanish. A row leaves
 * only if it was being worked on (`busy`) when it went: one that a filter, a
 * sort or a poll took away goes at once, as it always did.
 *
 * The list itself is never held back: counts, buttons and the result are up to
 * date while a row leaves, and what is drawn of it is only a picture. Several
 * leave together, not one after another. Unlike a TransitionGroup nothing is
 * measured, neither these rows nor the ones that stay.
 */
export function useLeavingRows<T>(
  list: () => readonly T[],
  keyOf: (row: T) => string,
  busy: () => Iterable<string>,
  /** The rows the operation takes, where `busy` does not say: some are drawn twice. */
  count: () => number | undefined = () => undefined,
): ComputedRef<LeavingRow<T>[]> {
  const ghosts = shallowRef<readonly { key: string; row: T; after?: string }[]>([]);
  const timers = new Set<ReturnType<typeof setTimeout>>();
  const rows = computed(() => {
    const now = list().map(row => ({ key: keyOf(row), row, leaving: false }));
    if (!ghosts.value.length) return now;
    const present = new Set(now.map(entry => entry.key));
    for (const { key, row, after } of ghosts.value) {
      if (present.has(key)) continue;
      now.splice(after === undefined ? 0 : now.findIndex(entry => entry.key === after) + 1, 0, {
        key,
        row,
        leaving: true,
      });
    }
    return now;
  });
  watch(
    () => [list(), new Set(busy()), count()] as const,
    ([now], [was, worked, total]) => {
      if (!worked.size || (total ?? worked.size) > LEAVE_MOST) return;
      const present = new Set(now.map(keyOf));
      const gone: { key: string; row: T; after?: string }[] = [];
      was.forEach((row, index) => {
        const key = keyOf(row);
        if (present.has(key) || !worked.has(key)) return;
        // The one before it is still there, or leaves with it and is put back first.
        gone.push({ key, row, after: index ? keyOf(was[index - 1]!) : undefined });
      });
      if (!gone.length || still()) return;
      ghosts.value = [...ghosts.value.filter(ghost => !gone.some(entry => entry.key === ghost.key)), ...gone];
      const timer = setTimeout(() => {
        timers.delete(timer);
        ghosts.value = ghosts.value.filter(ghost => !gone.includes(ghost));
      }, LEAVE_FOR);
      timers.add(timer);
    },
  );
  onScopeDispose(() => timers.forEach(clearTimeout));
  return rows;
}

const FOCUSABLE = "[data-menu-focus], [data-ref], button:not(:disabled), input:not(:disabled), a[href]";
const focusTarget = (row: Element) =>
  row.matches("[tabindex]") ? (row as HTMLElement) : row.querySelector<HTMLElement>(FOCUSABLE);

/**
 * On a list's row while it leaves: it plays `row-leave`, takes no pointer, key
 * or focus, and if the focus was in it, the next row has it, else the one before.
 */
export const vLeaving: Directive<HTMLElement, boolean> = {
  updated(row, { value, oldValue }) {
    if (value === oldValue) return;
    row.inert = value;
    row.toggleAttribute("data-leaving", value);
    if (!value || !row.contains(document.activeElement)) return;
    // Once those that leave with it are marked too.
    void nextTick(() => {
      for (const side of ["nextElementSibling", "previousElementSibling"] as const)
        for (let other = row[side]; other; other = other[side]) {
          if (other.hasAttribute("data-leaving") || other.tagName !== row.tagName) continue;
          const target = focusTarget(other);
          if (target) return target.focus();
        }
    });
  },
};
