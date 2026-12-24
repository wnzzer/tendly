import { onScopeDispose, shallowRef, watch, type ShallowRef } from "vue";

/** More at once is a list arriving, not something being added to one. */
const FEW = 3;
/** Long enough for the row to have come in. */
const FRESH_FOR = 400;

/**
 * Which rows have just been added to a list, so that they alone come in with
 * `.reveal`. What is there first is not new, nor is a row seen before, nor a
 * whole batch. Cheaper than a TransitionGroup, which measures every row on
 * every update; pass the whole list's keys, not the filtered ones, or a filter
 * being cleared reads as rows being added.
 */
export function useFreshKeys(keys: () => readonly string[]): Readonly<ShallowRef<ReadonlySet<string>>> {
  const fresh = shallowRef<ReadonlySet<string>>(new Set());
  let known: Set<string> | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  watch(
    keys,
    now => {
      if (!known) {
        if (now.length) known = new Set(now);
        return;
      }
      const added = now.filter(key => !known!.has(key));
      if (!added.length) return;
      for (const key of added) known.add(key);
      if (added.length > FEW) return;
      fresh.value = new Set(added);
      clearTimeout(timer);
      timer = setTimeout(() => {
        fresh.value = new Set();
      }, FRESH_FOR);
    },
    { immediate: true },
  );
  onScopeDispose(() => clearTimeout(timer));
  return fresh;
}
