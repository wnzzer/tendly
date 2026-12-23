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
  "effort", // from here on, one control at a time becomes its mark
  "speed",
  "permission",
  "caret", // the arrows, and some of the room between controls
  "context", // where a message goes, or the branch
  "names", // the model and client are shortened, to what can still be read
  "endpoint",
  "ring", // the context's share, and the balance
  "model",
] as const;

/** The fewest steps, in order, after which `fits()` holds; all of them if it never does. */
export function fitSteps(apply: (steps: string) => void, fits: () => boolean): void {
  apply("");
  for (let count = 1; count <= FIT_STEPS.length && !fits(); count++) apply(FIT_STEPS.slice(0, count).join(" "));
}

/**
 * Keeps `row`'s `data-fit` right for what its `strip` holds. How wide the
 * chips are depends on names, language and font, which a container query
 * cannot ask about. It runs before the frame is painted, so no step flashes.
 */
export function useChipFit(row: Ref<HTMLElement | undefined>, strip: Ref<HTMLElement | undefined>): void {
  let resize: ResizeObserver | undefined, content: MutationObserver | undefined;
  const fit = () => {
    const host = row.value,
      box = strip.value;
    // The row's width says whether it is on screen: its neighbours can squeeze the strip itself to nothing.
    if (!host?.clientWidth || !box) return;
    fitSteps(
      steps => (host.dataset.fit = steps),
      () => box.scrollWidth <= box.clientWidth,
    );
  };
  onMounted(() => {
    if (!row.value || typeof ResizeObserver === "undefined") return;
    // The row, not the strip: its width is the pane's, whatever step is chosen.
    resize = new ResizeObserver(fit);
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
    resize?.disconnect();
    content?.disconnect();
    document.fonts?.removeEventListener("loadingdone", fit);
  });
}
