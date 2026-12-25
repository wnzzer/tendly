import { onBeforeUnmount, onMounted, shallowRef, type Ref } from "vue";

/**
 * Where the toasts go: in the pane in use, just above its input, and clear of
 * whatever is answered or pressed there. Nothing has to say where it is: what
 * to keep clear of is found on the page by the class it already has.
 */
export interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}
/** The room given to the toasts; they sit at its foot. `tight` when they do not all fit and scroll. */
export interface Place {
  left: number;
  top: number;
  width: number;
  height: number;
  tight: boolean;
}

const GAP = 8;
const WIDTH = 520;
const NARROWEST = 280;
/** Less room than this does not hold one toast. */
const LEAST = 60;

/** Where to look, the best first: `region` to stay in, `keep` to stay off. */
export interface Try {
  region: Box;
  keep: readonly Box[];
}

function gaps({ region, keep }: Try, left: number, right: number): [top: number, bottom: number][] {
  const free: [number, number][] = [];
  let from = region.top + GAP;
  const until = region.bottom - GAP;
  for (const box of keep.filter(box => box.left < right && box.right > left).sort((a, b) => a.top - b.top)) {
    if (box.top - GAP > from) free.push([from, Math.min(box.top - GAP, until)]);
    from = Math.max(from, box.bottom + GAP);
  }
  if (until > from) free.push([from, until]);
  return free.filter(([top, bottom]) => bottom > top);
}

/** The lowest room that holds `need`, in the first of `tries` that has one; else the largest there is. */
export function placeToasts(tries: readonly Try[], viewport: Box, need: number): Place {
  const { region } = tries[0]!;
  const room = viewport.right - viewport.left - 2 * GAP;
  const width = Math.min(room, Math.max(NARROWEST, Math.min(WIDTH, region.right - region.left - 2 * GAP)));
  const middle = (region.left + region.right - width) / 2;
  const left = Math.max(viewport.left + GAP, Math.min(middle, viewport.right - GAP - width));
  const place = ([top, bottom]: [number, number], tight: boolean) => ({
    left: Math.round(left),
    top: Math.round(top),
    width: Math.round(width),
    height: Math.round(bottom - top),
    tight,
  });
  const found = tries.map(item => gaps(item, left, left + width));
  for (const free of found) {
    const fits = free.filter(([top, bottom]) => bottom - top >= need).pop();
    if (fits) return place(fits, false);
  }
  for (const free of found) {
    const [largest] = [...free].sort((a, b) => b[1] - b[0] - (a[1] - a[0]));
    if (largest && largest[1] - largest[0] >= LEAST) return place(largest, true);
  }
  // Nowhere at all: at the top, where a page has its title.
  return place([viewport.top + GAP, viewport.top + GAP + need], false);
}

/** Fields that are typed into, with their send button; they reach down to the foot of their pane. */
const INPUTS = ".chat-composer, .chat-composer-wrap.has-dock, .commit-form";
/** What waits for an answer, and what is open to choose from. */
const ANSWERS =
  "[role=alertdialog], .confirmation-bar, .chat-approval-dock, .orch-permission, .orch-bar, .chat-delivery-toast, .chat-latest, .sessions-bulk";
const MENUS = "[role=menu], .chip-menu-panel, .chat-commands, .chat-candidates, .ws-branch-panel, .palette";
/** Dialogs and sheets, but for a sheet on its way out. */
const DIALOGS = ".modal-backdrop > .dialog, .bottom-sheet:not(.sheet-rise-leave-active), dialog:modal";
const CONTROLS = "button, a[href], input, select, textarea, summary, [contenteditable=true], [role=alertdialog]";

/** A closed `<details>` keeps the boxes of what it hides: only `checkVisibility` tells. */
const shown = (element: Element) => element.getClientRects().length > 0 && element.checkVisibility();
/** Not the toasts' own buttons: in a dialog they would keep clear of themselves, and never come to rest. */
const all = (selector: string, within: ParentNode = document) =>
  Array.from(within.querySelectorAll<HTMLElement>(selector)).filter(
    element => shown(element) && !element.closest(".toast-host"),
  );
function boxOf(element: Element): Box {
  const { left, top, right, bottom } = element.getBoundingClientRect();
  return { left, top, right, bottom };
}
/** Where a dialog comes to rest: it is measured while it still rises. */
function restOf(element: HTMLElement): Box {
  const { offsetLeft: left, offsetTop: top, offsetWidth, offsetHeight } = element;
  return { left, top, right: left + offsetWidth, bottom: top + offsetHeight };
}

/** What can be seen: less than the page under a phone's keyboard. */
function visible(): Box {
  const view = window.visualViewport;
  const left = view?.offsetLeft ?? 0,
    top = view?.offsetTop ?? 0;
  return {
    left,
    top,
    right: left + (view?.width ?? window.innerWidth),
    bottom: top + (view?.height ?? window.innerHeight),
  };
}
const inside = (box: Box, view: Box): Box => ({
  left: Math.max(box.left, view.left),
  top: Math.max(box.top, view.top),
  right: Math.min(box.right, view.right),
  bottom: Math.min(box.bottom, view.bottom),
});

/** The page as it is now, and the elements that decide it. */
function look(viewport: Box): { tries: Try[]; watch: Element[] } {
  const menus = all(MENUS);
  const dialogs = all(DIALOGS);
  if (dialogs.length) {
    const controls = dialogs.flatMap(dialog => all(CONTROLS, dialog));
    const over = menus.map(boxOf);
    return {
      tries: [
        { region: viewport, keep: [...dialogs.map(restOf), ...over] },
        // A dialog as tall as the window: on it, but off everything that can be pressed.
        { region: viewport, keep: [...controls.map(boxOf), ...over] },
      ],
      watch: [...dialogs, ...menus],
    };
  }
  const page = all(".page-shell:not(.is-embedded)").pop();
  const pane = page ?? all(".dock-pane.is-selected, .dock-compact-content")[0] ?? all(".main-workspace")[0];
  // Under a page the canvas is still there, and out of sight.
  const canvas = page && all(".dock-canvas-stage")[0];
  const seen = (selector: string) => all(selector).filter(element => !canvas?.contains(element));
  const inputs = seen(INPUTS),
    answers = seen(ANSWERS);
  const region = pane ? inside(boxOf(pane), viewport) : viewport;
  const keep = [
    ...inputs.map(element => {
      const box = boxOf(element);
      return pane?.contains(element) ? { ...box, bottom: Math.max(box.bottom, region.bottom) } : box;
    }),
    ...[...answers, ...menus].map(boxOf),
  ];
  return {
    tries: [
      { region, keep },
      { region: viewport, keep },
    ],
    watch: [...(pane ? [pane] : []), ...inputs, ...answers, ...menus],
  };
}

/** Keeps `place` right while `host` has toasts. Call `follow` after each change to them. */
export function useToastPlace(host: Ref<HTMLElement | undefined>, busy: () => boolean) {
  const place = shallowRef<Place>();
  let frame = 0,
    following = false,
    watched: Element[] = [],
    sizes: ResizeObserver | undefined,
    changes: MutationObserver | undefined;

  function measure() {
    const element = host.value;
    if (!element) return;
    const items = Array.from(element.querySelectorAll<HTMLElement>("[data-toast]"));
    // One on its way out still takes its room until it is gone.
    const need = items.reduce((sum, item) => sum + item.offsetHeight, GAP * Math.max(0, items.length - 1));
    const viewport = visible();
    const { tries, watch } = look(viewport);
    const next = placeToasts(tries, viewport, need);
    const now = place.value;
    if (!now || (Object.keys(next) as (keyof Place)[]).some(key => next[key] !== now[key])) place.value = next;
    const targets = [...watch, ...items];
    if (targets.length !== watched.length || targets.some((target, index) => target !== watched[index])) {
      sizes?.disconnect();
      watched = targets;
      for (const target of targets) sizes?.observe(target);
    }
  }
  function soon() {
    frame ||= requestAnimationFrame(() => {
      frame = 0;
      if (following) measure();
    });
  }
  const events = (change: "addEventListener" | "removeEventListener") => {
    window[change]("resize", soon);
    window.visualViewport?.[change]("resize", soon);
    window.visualViewport?.[change]("scroll", soon);
    // What slid or scrolled into place says nothing else.
    document[change]("transitionend", soon, true);
    document[change]("animationend", soon, true);
    document[change]("scroll", soon, { capture: true, passive: true } as AddEventListenerOptions);
  };
  function stop() {
    if (!following) return;
    following = false;
    cancelAnimationFrame(frame);
    frame = 0;
    sizes?.disconnect();
    changes?.disconnect();
    watched = [];
    events("removeEventListener");
  }
  function follow() {
    if (!busy()) return stop();
    if (!following) {
      following = true;
      sizes = new ResizeObserver(soon);
      changes = new MutationObserver(soon);
      changes.observe(document.body, {
        subtree: true,
        childList: true,
        attributes: true,
        attributeFilter: ["class", "style", "open", "hidden"],
      });
      events("addEventListener");
    }
    measure();
  }
  onMounted(follow);
  onBeforeUnmount(stop);
  return { place, follow };
}
