/**
 * Keeping a menu's last item reachable.
 *
 * A menu that opens near the bottom of the window, or holds more choices than
 * the window is tall, used to run off the edge with nothing to scroll: its
 * height was capped at a guess (or not at all), not at the room it actually
 * had. Every menu sizes itself here instead, from the space between its anchor
 * and the edge of what is visible, and opens the other way when that side has
 * more room. Its own content then scrolls -- wheel, trackpad and keys alike --
 * and the chosen item is brought into view as it opens.
 */
import type { Directive } from "vue";

export type MenuSide = "down" | "up";
export interface Span {
  top: number;
  bottom: number;
}

/**
 * Which side of its anchor a menu opens on, and how tall it may be there.
 * It keeps the side it prefers while the content fits there, or while that
 * side has at least as much room as the other; it never claims more than the
 * room it has, so the last item can always be scrolled to.
 */
export function fitMenu(
  anchor: Span,
  bounds: Span,
  natural: number,
  prefer: MenuSide = "down",
  { gap = 6, inset = 8 } = {},
) {
  const room = {
    down: Math.max(0, Math.floor(bounds.bottom - inset - anchor.bottom - gap)),
    up: Math.max(0, Math.floor(anchor.top - gap - bounds.top - inset)),
  };
  const other: MenuSide = prefer === "down" ? "up" : "down";
  const side = natural <= room[prefer] || room[prefer] >= room[other] ? prefer : other;
  return { side, maxHeight: room[side], room };
}

/** A stylesheet's own cap on a menu (`min(340px, 66vh)`), as pixels; none is no cap. */
export function parseCap(value: string | null | undefined) {
  const pixels = Number.parseFloat(value ?? "");
  return Number.isFinite(pixels) && pixels > 0 ? pixels : Infinity;
}

/** The part of the window a positioned element can show: the window itself,
 * narrowed by every ancestor of its containing block that clips. A fixed
 * element escapes them all; an absolute one is cut by them. */
export function visibleSpan(element: HTMLElement): Span {
  let top = 0,
    bottom = window.visualViewport?.height ?? window.innerHeight;
  if (getComputedStyle(element).position === "fixed") return { top, bottom };
  for (
    let node = element.offsetParent;
    node && node !== document.body && node !== document.documentElement;
    node = node.parentElement
  ) {
    const style = getComputedStyle(node);
    if (style.overflowY !== "visible" || style.overflowX !== "visible") {
      const box = node.getBoundingClientRect();
      top = Math.max(top, box.top);
      bottom = Math.min(bottom, box.bottom);
    }
    if (style.position === "fixed") break;
  }
  return { top, bottom: Math.max(top, bottom) };
}

/** Scrolls `container` just enough to show `item`, and nothing around it:
 * scrollIntoView would scroll the page and the dialog under the menu as well. */
export function revealItem(container: HTMLElement, item: Element | null | undefined) {
  if (!item || !container.contains(item)) return;
  const box = container.getBoundingClientRect(),
    row = item.getBoundingClientRect();
  const top = box.top + container.clientTop,
    bottom = top + container.clientHeight;
  if (row.top < top) container.scrollTop -= top - row.top;
  else if (row.bottom > bottom) container.scrollTop += Math.min(row.bottom - bottom, row.top - top);
}

/** What a menu marks as chosen, in the ways this app's menus mark it. */
export const SELECTED_ITEM =
  '[aria-selected="true"], [aria-checked="true"], [aria-current="true"], .selected, .is-selected, .current, .highlighted, .active';

/** Below this, a clipping container's room is too little to be worth keeping to. */
const MIN_ROOM = 140;

export interface MenuFitOptions {
  /** What the menu hangs from; by default its <details>' summary, or the element just before it. */
  anchor?: (menu: HTMLElement) => Element | null | undefined;
  /** The side it opens on by stylesheet; by default read from where it first appears. */
  side?: MenuSide;
  gap?: number;
}
interface FitState {
  prefer?: MenuSide;
  frame?: number;
  cleanup: () => void;
  options: MenuFitOptions;
  revealed: boolean;
}
const states = new WeakMap<HTMLElement, FitState>();

function anchorOf(menu: HTMLElement, options: MenuFitOptions) {
  if (options.anchor) return options.anchor(menu) ?? null;
  const details = menu.parentElement?.closest("details");
  return details?.querySelector(":scope > summary") ?? menu.previousElementSibling ?? menu.parentElement;
}

/** Sizes, and if need be flips, one absolutely or fixed placed menu. */
export function fitElement(menu: HTMLElement, options: MenuFitOptions = {}) {
  const state = states.get(menu);
  if (!menu.isConnected || !menu.getClientRects().length) {
    if (state) state.revealed = false;
    return;
  }
  const anchor = anchorOf(menu, options);
  if (!anchor) return;
  const style = getComputedStyle(menu);
  // A phone turns some menus into a bottom sheet with rules of its own (styles.css).
  if (style.position !== "absolute" && style.position !== "fixed") return;
  const saved = menu.style.maxHeight;
  menu.style.maxHeight = "";
  const cap = parseCap(getComputedStyle(menu).maxHeight);
  menu.style.maxHeight = saved;
  const at = anchor.getBoundingClientRect();
  if (state && !state.prefer) {
    const box = menu.getBoundingClientRect();
    state.prefer = options.side ?? (box.top + box.height / 2 < at.top ? "up" : "down");
  }
  const prefer = state?.prefer ?? options.side ?? "down";
  const gap = options.gap ?? 6;
  let { side, maxHeight } = fitMenu(at, visibleSpan(menu), menu.scrollHeight, prefer, { gap });
  // A container too short to show a few rows of it (a small dialog) is scrolled
  // instead: the menu then takes the window's room, as a fixed one would.
  if (maxHeight < Math.min(cap, menu.scrollHeight, MIN_ROOM))
    ({ side, maxHeight } = fitMenu(
      at,
      { top: 0, bottom: window.visualViewport?.height ?? window.innerHeight },
      menu.scrollHeight,
      prefer,
      { gap },
    ));
  menu.style.maxHeight = `${Math.min(cap, maxHeight)}px`;
  menu.style.overflowY = "auto";
  menu.style.overscrollBehavior = "contain";
  if (side === prefer) {
    menu.style.top = "";
    menu.style.bottom = "";
  } else {
    // Measured from what the menu is placed against: its offset parent, or the window.
    const parent = style.position === "absolute" ? (menu.offsetParent as HTMLElement | null) : null;
    const frame = parent ? parent.getBoundingClientRect() : { top: 0 };
    const frameTop = frame.top + (parent?.clientTop ?? 0) - (parent?.scrollTop ?? 0);
    const frameBottom = parent ? frameTop + parent.clientHeight : window.innerHeight;
    if (side === "down") {
      menu.style.top = `${at.bottom + gap - frameTop}px`;
      menu.style.bottom = "auto";
    } else {
      menu.style.bottom = `${frameBottom - (at.top - gap)}px`;
      menu.style.top = "auto";
    }
  }
  if (state && !state.revealed) {
    state.revealed = true;
    revealItem(menu, menu.querySelector(SELECTED_ITEM));
  }
}

/**
 * `v-menu-fit` on a menu's panel: sized and flipped whenever it opens, its
 * content changes, or the window moves under it. A value may name the side it
 * opens on or pass MenuFitOptions.
 */
export const vMenuFit: Directive<HTMLElement, MenuFitOptions | MenuSide | undefined> = {
  mounted(menu, binding) {
    const options = typeof binding.value === "string" ? { side: binding.value } : (binding.value ?? {});
    const schedule = () => {
      const state = states.get(menu);
      if (!state || state.frame !== undefined) return;
      state.frame = requestAnimationFrame(() => {
        state.frame = undefined;
        fitElement(menu, state.options);
      });
    };
    // Its own scrolling moves nothing it is placed by.
    const scrolled = (event: Event) => {
      if (!(event.target instanceof Node && menu.contains(event.target))) schedule();
    };
    const details = menu.parentElement?.closest("details");
    const toggled = () => {
      const state = states.get(menu);
      if (state && !details?.open) {
        state.revealed = false;
        state.prefer = undefined;
        menu.style.top = "";
        menu.style.bottom = "";
      }
      schedule();
    };
    const mutations = new MutationObserver(schedule);
    mutations.observe(menu, { childList: true, subtree: true, characterData: true });
    window.addEventListener("resize", schedule);
    window.addEventListener("scroll", scrolled, true);
    details?.addEventListener("toggle", toggled);
    states.set(menu, {
      options,
      revealed: false,
      cleanup: () => {
        mutations.disconnect();
        window.removeEventListener("resize", schedule);
        window.removeEventListener("scroll", scrolled, true);
        details?.removeEventListener("toggle", toggled);
      },
    });
    fitElement(menu, options);
  },
  updated(menu, binding) {
    const state = states.get(menu);
    if (state) state.options = typeof binding.value === "string" ? { side: binding.value } : (binding.value ?? {});
  },
  beforeUnmount(menu) {
    const state = states.get(menu);
    if (state?.frame !== undefined) cancelAnimationFrame(state.frame);
    state?.cleanup();
    states.delete(menu);
  },
};
