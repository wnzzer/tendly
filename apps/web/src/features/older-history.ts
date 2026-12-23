import { nextTick, onBeforeUnmount, ref, watch, type Ref } from "vue";
import type { Virtualizer } from "@tanstack/vue-virtual";
import { request, sessionPath } from "./api";
import { parseConversationPage, prependChatEvents, type ChatEvent } from "./chat-model";

/**
 * The history before what the view holds. A conversation opens on its latest
 * page; the pages before it are read as the view nears the top, and put in
 * front without moving what is being read.
 */

/** How close to the top, in pixels, the page before is read: it is there by the time it is scrolled to. */
export const OLDER_MARGIN = 1200;

/** The first row in view and how far it sits below the top, to keep it there when rows are put in front of it. */
export function anchorRow(
  items: readonly { key: unknown; start: number; end: number }[],
  scrollTop: number,
): { key: string; offset: number } | undefined {
  const anchor = items.find(item => item.end > scrollTop);
  return anchor ? { key: String(anchor.key), offset: anchor.start - scrollTop } : undefined;
}

export interface OlderHistoryOptions {
  sessionId: () => string;
  preview: () => boolean;
  mounted: () => boolean;
  /** Which read of the conversation the view is on; a page for an earlier one is dropped. */
  generation: () => number;
  events: Ref<ChatEvent[]>;
  viewport: Ref<HTMLElement | undefined>;
  windowed: () => Virtualizer<HTMLElement, Element> | undefined;
  rowKeys: () => readonly string[];
  /** Whether a search is moving the view: only then is its scroll to a row ended as rows are put in front. */
  searching: () => boolean;
  /** Called once rows were put in front, as what sits above the rows may have changed. */
  measured: () => void;
  failed: (message: string) => void;
}

export function useOlderHistory(options: OlderHistoryOptions) {
  const { events, viewport, windowed } = options;
  /** The cursor to the history before what the view holds, while there is any. */
  const older = ref<number | undefined>(),
    loadingOlder = ref(false),
    olderSentinel = ref<HTMLElement>();
  /** Whether the view holds the event `seq`: everything from the older cursor on is held. */
  const holds = (seq: number) => older.value === undefined || seq >= older.value;
  /** Reads the page before what the view holds, once at a time for everyone who asks. */
  let olderRead: Promise<boolean> | undefined;
  /**
   * Resolves to whether the view now reaches further back. `further`, asked
   * after each page with where it begins, has the pages before it read too and
   * put in front together, so a jump far back lays the conversation out once.
   */
  function loadOlder(further?: (cursor: number) => boolean): Promise<boolean> {
    olderRead ??= readOlder(further).finally(() => {
      olderRead = undefined;
    });
    return olderRead;
  }
  /** The page before what the view holds, keeping the row in view where it was. */
  async function readOlder(further?: (cursor: number) => boolean): Promise<boolean> {
    const id = options.sessionId(),
      own = options.generation(),
      before = older.value,
      el = viewport.value;
    if (before === undefined || options.preview() || !el) return false;
    const current = () => own === options.generation();
    loadingOlder.value = true;
    let cursor: number | undefined = before,
      failed = false;
    try {
      const pages: ChatEvent[][] = [];
      do {
        try {
          const page = parseConversationPage(
            await request<unknown>(`${sessionPath(id)}/conversation?before=${cursor}`),
          );
          pages.unshift(page.events);
          cursor = page.older;
        } catch {
          failed = true;
        }
        if (!current() || options.sessionId() !== id || !options.mounted()) return false;
      } while (!failed && cursor !== undefined && further?.(cursor));
      // What was read before a page failed is kept. A jump's pages that no longer
      // meet what the view holds, as it let go of its oldest meanwhile, are not.
      if (!pages.length) throw Error("No page was read.");
      if (further && older.value !== before) return false;
      const anchor = anchorRow(windowed()?.getVirtualItems() ?? [], el.scrollTop);
      events.value = prependChatEvents(pages.flat(), events.value);
      older.value = cursor;
      await nextTick();
      // A scroll to a row still being corrected names it by an index that is now another row's.
      const list = windowed() as unknown as { scrollState?: unknown } | undefined;
      if (options.searching() && list?.scrollState) list.scrollState = null;
      const index = anchor ? options.rowKeys().indexOf(anchor.key) : -1;
      if (anchor && index >= 0) {
        const start = windowed()?.getOffsetForIndex(index, "start")?.[0];
        if (start !== undefined) el.scrollTop = start - anchor.offset;
      }
      options.measured();
    } catch {
      failed = true;
    } finally {
      if (current()) {
        loadingOlder.value = false;
        if (failed) options.failed("Could not load earlier messages.");
      }
    }
    // A short page may leave the top still in reach.
    if (current() && older.value !== undefined && el.scrollTop < OLDER_MARGIN) queueMicrotask(() => void loadOlder());
    return cursor !== before;
  }
  let olderObserver: IntersectionObserver | undefined;
  watch(olderSentinel, sentinel => {
    olderObserver?.disconnect();
    olderObserver = undefined;
    if (!sentinel || !viewport.value || typeof IntersectionObserver !== "function") return;
    olderObserver = new IntersectionObserver(
      entries => {
        if (entries.some(entry => entry.isIntersecting)) void loadOlder();
      },
      { root: viewport.value, rootMargin: `${OLDER_MARGIN}px 0px 0px 0px` },
    );
    olderObserver.observe(sentinel);
  });
  onBeforeUnmount(() => olderObserver?.disconnect());
  return { older, loadingOlder, olderSentinel, holds, loadOlder };
}
