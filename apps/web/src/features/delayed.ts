import { onScopeDispose, readonly, ref, watch, type Ref } from "vue";

/** An answer that comes back within this shows no loading state at all. */
export const LOADING_DELAY = 200;

/** True once `on` has held for `delay` ms without a break; false as soon as it no longer does. */
export function useDelayed(on: () => boolean, delay = LOADING_DELAY): Readonly<Ref<boolean>> {
  const shown = ref(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const stop = () => {
    clearTimeout(timer);
    timer = undefined;
  };
  watch(
    on,
    now => {
      stop();
      if (!now) shown.value = false;
      // The server renders no timers.
      else if (typeof window !== "undefined")
        timer = setTimeout(() => {
          shown.value = true;
        }, delay);
    },
    { immediate: true, flush: "sync" },
  );
  onScopeDispose(stop);
  return readonly(shown);
}
