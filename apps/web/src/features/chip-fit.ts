import { onBeforeUnmount, onMounted, type Ref } from "vue";

/**
 * What the composer's row of chips gives up, first to last, when it is too
 * narrow for all of them in full. What each step looks like is the
 * stylesheet's (ChatSessionPane, `[data-fit~="…"]`); this only says how many
 * are needed. The names of the model and the client go last, and each is
 * either readable or a mark alone, never a letter or two.
 */
export const FIT_STEPS = [
  "long", // a long ticket title or branch is shortened
  "usage", // the context's figures: its ring and share stay
  "effort", // from here on, one control at a time becomes its mark (this one keeps the bolt of a Fast that is on)
  "permission",
  "caret", // the arrows, and some of the room between controls
  "context", // where a message goes, or the branch
  "names", // the model and client are shortened, to what can still be read
  "endpoint",
  "ring", // the context's share, and the balance
  "model",
] as const;

/**
 * Finds the fewest steps, in order, after which `over()` -- by how many pixels
 * the content is too wide -- is not above 0; all of them if it always is.
 *
 * Trying a step lays the row out again, and a pane that is dragged wider asks
 * every frame. So it is kept how wide the row has to be for each step that did
 * not do, and until it is that wide the step is not tried again: `resized`
 * mostly only looks at the step taken. `content` starts afresh, for when what
 * the row holds has changed.
 */
export function chipFitter(apply: (steps: string) => void, over: () => number) {
  const needs: number[] = [];
  let taken = -1;
  const take = (count: number) => {
    if (count !== taken) apply(FIT_STEPS.slice(0, count).join(" "));
    taken = count;
  };
  function resized(width: number) {
    for (let count = 0; ; count++) {
      if (count < FIT_STEPS.length && needs[count]! > width) continue;
      take(count);
      if (count === FIT_STEPS.length) return;
      const more = over();
      if (more <= 0) return;
      // Sizes are read in whole pixels: it may do one pixel sooner.
      needs[count] = width + Math.max(1, more - 1);
    }
  }
  return {
    resized,
    content(width: number) {
      needs.length = 0;
      resized(width);
    },
  };
}

/** A row that has kept its width this long is measured afresh, whatever is remembered of it. */
const SETTLED = 200;

/**
 * Keeps `row`'s `data-fit` right for what its `strip` holds. How wide the
 * chips are depends on names, language and font, which a container query
 * cannot ask about. It runs before the frame is painted, so no step flashes.
 */
export function useChipFit(row: Ref<HTMLElement | undefined>, strip: Ref<HTMLElement | undefined>): void {
  let resize: ResizeObserver | undefined, content: MutationObserver | undefined;
  let settle: ReturnType<typeof setTimeout> | undefined;
  const fitter = chipFitter(
    steps => (row.value!.dataset.fit = steps),
    () => strip.value!.scrollWidth - strip.value!.clientWidth,
  );
  // The row's width says whether it is on screen: its neighbours can squeeze the strip itself to nothing.
  const width = () => (strip.value && row.value?.clientWidth) || 0;
  const fit = () => {
    if (width()) fitter.content(width());
  };
  const resized = () => {
    if (!width()) return;
    fitter.resized(width());
    clearTimeout(settle);
    settle = setTimeout(fit, SETTLED);
  };
  onMounted(() => {
    if (!row.value || typeof ResizeObserver === "undefined") return;
    // The row, not the strip: its width is the pane's, whatever step is chosen.
    resize = new ResizeObserver(resized);
    resize.observe(row.value);
    content = new MutationObserver(fit);
    content.observe(row.value, {
      subtree: true,
      childList: true,
      characterData: true,
      attributes: true,
      attributeFilter: ["class"],
    });
    document.fonts?.addEventListener("loadingdone", fit);
  });
  onBeforeUnmount(() => {
    clearTimeout(settle);
    resize?.disconnect();
    content?.disconnect();
    document.fonts?.removeEventListener("loadingdone", fit);
  });
}
