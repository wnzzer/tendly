import { computed, nextTick, onBeforeUnmount, ref, watch, type Ref } from "vue";
import type { Virtualizer } from "@tanstack/vue-virtual";
import type { DisplayItem } from "./tool-runs";
import type { ToolItem } from "./chat-model";
import { ApiError, request, sessionPath } from "./api";
import { isComposingKey } from "./ime";

type Translate = (text: string, values?: Record<string, string | number>) => string;

/** A message or call a search found, as the server reports it. */
export interface SearchHit {
  seq: number;
  kind: "message" | "tool";
  id: string;
  /** How many times it shows the words: the server's reading of it, then what the page showed once there. */
  count: number;
  snippet: string;
}
export interface SearchResult {
  hits: SearchHit[];
  more: boolean;
}

export function parseSearchResult(value: unknown): SearchResult {
  if (!value || typeof value !== "object") throw Error("Invalid search response.");
  const v = value as Record<string, unknown>;
  if (!Array.isArray(v.hits) || typeof v.more !== "boolean") throw Error("Invalid search response.");
  const hits = v.hits.map(hit => {
    const h = hit as Record<string, unknown>;
    if (
      !h ||
      typeof h !== "object" ||
      typeof h.seq !== "number" ||
      !Number.isSafeInteger(h.seq) ||
      (h.kind !== "message" && h.kind !== "tool") ||
      typeof h.id !== "string" ||
      (h.count !== undefined && !(Number.isSafeInteger(h.count) && (h.count as number) > 0)) ||
      typeof h.snippet !== "string"
    )
      throw Error("Invalid search response.");
    // A machine on an earlier version does not count within a message.
    return { seq: h.seq, kind: h.kind, id: h.id, count: h.count ?? 1, snippet: h.snippet } as SearchHit;
  });
  return { hits, more: v.more };
}

/**
 * The row a hit is shown in: a message is its own row; a call sits in a run
 * of calls, possibly nested inside a subagent's. `path` names the calls to
 * open, outermost first, for one shown folded inside others.
 */
export function rowForHit(rows: readonly DisplayItem[], hit: SearchHit): { index: number; path: string[] } | undefined {
  for (let index = 0; index < rows.length; index++) {
    const row = rows[index]!;
    if (hit.kind === "message" && row.type === "message" && row.id === hit.id) return { index, path: [] };
    if (hit.kind === "tool" && row.type === "tool_run") {
      for (const tool of row.tools) {
        const path = pathTo(tool, hit.id);
        if (path) return { index, path };
      }
    }
  }
  return undefined;
}
function pathTo(tool: ToolItem, id: string): string[] | undefined {
  if (tool.id === id) return [tool.id];
  for (const child of tool.children ?? []) {
    const path = pathTo(child, id);
    if (path) return [tool.id, ...path];
  }
  return undefined;
}

/** A place the words show: the `nth` one of hit number `hit`, counted from the newest, as the hits are. */
export interface SearchPlace {
  hit: number;
  nth: number;
}
/**
 * The next place to show: `1` towards older ones, up the page, `-1` towards
 * newer ones, through each place in a message before the next message, and
 * around at either end.
 */
export function stepPlace(
  hits: readonly { count: number }[],
  at: SearchPlace | undefined,
  direction: 1 | -1,
): SearchPlace | undefined {
  if (!hits.length) return undefined;
  const enter = (index: number): SearchPlace => {
    const hit = (index + hits.length) % hits.length;
    return { hit, nth: direction === 1 ? 0 : hits[hit]!.count - 1 };
  };
  if (!at) return enter(direction === 1 ? 0 : -1);
  const nth = at.nth + direction;
  return nth >= 0 && nth < (hits[at.hit]?.count ?? 0) ? { hit: at.hit, nth } : enter(at.hit + direction);
}
/** Which place that is of all of them, from 0; -1 for none. */
export function placeNumber(hits: readonly { count: number }[], at: SearchPlace | undefined): number {
  return at ? hits.slice(0, at.hit).reduce((sum, hit) => sum + hit.count, at.nth) : -1;
}

/** Where `query` appears in `text`, case aside for Latin letters, as [start, end) offsets. */
export function occurrences(text: string, query: string): Array<[number, number]> {
  const needle = query.trim().toLowerCase();
  if (!needle) return [];
  const haystack = text.toLowerCase(),
    found: Array<[number, number]> = [];
  // Lower-casing keeps lengths for the scripts searched here; offsets still line up.
  if (haystack.length !== text.length) return found;
  for (let at = haystack.indexOf(needle); at !== -1; at = haystack.indexOf(needle, at + needle.length))
    found.push([at, at + needle.length]);
  return found;
}

/**
 * Where `query` appears in text split over `pieces`, as a phrase over `code`
 * and **bold** is: the piece and offset each occurrence begins and ends at.
 */
export function occurrencesAcross(
  pieces: readonly string[],
  query: string,
): Array<{ start: [piece: number, offset: number]; end: [piece: number, offset: number] }> {
  const ends: number[] = [];
  let length = 0;
  for (const piece of pieces) ends.push((length += piece.length));
  const place = (at: number): [number, number] => {
    const piece = ends.findIndex(end => at < end);
    return [piece, at - (ends[piece]! - pieces[piece]!.length)];
  };
  return occurrences(pieces.join(""), query).map(([start, end]) => {
    // The end sits after the last character, in that character's own piece.
    const [piece, offset] = place(end - 1);
    return { start: place(start), end: [piece, offset + 1] };
  });
}

/** What the search box says beside the query: working, nothing, or which match of how many. */
export function searchCount(
  state: { busy: boolean; query: string; hits: number; index: number; more: boolean },
  t: Translate,
): string {
  if (state.busy) return "…";
  if (!state.query.trim()) return "";
  if (!state.hits) return t("No matches");
  return `${state.index + 1} / ${state.hits}${state.more ? "+" : ""}`;
}

export interface ConversationSearchOptions {
  sessionId: () => string;
  viewport: Ref<HTMLElement | undefined>;
  rows: () => readonly DisplayItem[];
  windowed: () => Virtualizer<HTMLElement, Element> | undefined;
  /** Whether the view holds the event `seq`, and how to read the page before it. */
  holds: (seq: number) => boolean;
  loadOlder: (further?: (cursor: number) => boolean) => Promise<boolean>;
  /** Where the conversation was last cleared: the view shows nothing from before it. */
  clearedAt: () => number | undefined;
  /** A match brought into view stops the view following new output. */
  stopFollowing: () => void;
  /** The person closed the search, and the focus has to go somewhere. */
  left?: () => void;
  t: Translate;
}

/** What starts a text of its own: words do not run from one of these into the next. */
const BLOCKS = "p, li, h1, h2, h3, h4, h5, h6, th, td, pre, blockquote, summary, strong, div";
/** In a message but not of it: a code block's language and copy button, words only a screen reader gets. */
const ASIDE = ".sr-only, .chat-code > small, .chat-code-copy";

/** Every place `query` shows in `elements`, in page order. */
function rangesIn(elements: Iterable<Element>, query: string): Range[] {
  const ranges: Range[] = [];
  for (const element of elements) {
    let block: Element | null | undefined,
      run: Array<{ node: Text; text: string; hidden: number }> = [];
    const flush = () => {
      const found = occurrencesAcross(
        run.map(piece => piece.text),
        query,
      );
      for (const { start, end } of found) {
        const range = new Range();
        range.setStart(run[start[0]]!.node, Math.max(0, start[1] - run[start[0]]!.hidden));
        range.setEnd(run[end[0]]!.node, Math.max(1, end[1] - run[end[0]]!.hidden));
        ranges.push(range);
      }
      run = [];
    };
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    for (let next = walker.nextNode(); next; next = walker.nextNode()) {
      const node = next as Text,
        parent = node.parentElement;
      if (!parent || parent.closest(ASIDE)) continue;
      // Bold words are part of their line, unless they are a card's own title.
      let within = parent.closest(BLOCKS);
      if (within?.tagName === "STRONG" && within !== element) within = within.parentElement!.closest(BLOCKS);
      if (within !== block) flush();
      block = within;
      // A file reference shows only the end of a long folder; its title has the whole path.
      let text = node.data;
      const title = parent.classList.contains("chat-file-dir") && text.startsWith("…") && parent.parentElement?.title;
      if (title) text = title.slice(0, title.lastIndexOf("/") + 1);
      run.push({ node, text, hidden: text.length - node.data.length });
    }
    flush();
  }
  return ranges;
}
/** The parts of a call's card that are its own words, not a nested call's or the state it is in. */
const partsOf = (card: Element) =>
  [...card.querySelectorAll("summary > strong, pre")].filter(part => part.closest("[data-tool-id]") === card);
const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
/** What the search box covers of the view, with a little room: a match closer to an edge is moved to the middle. */
const EDGE = 60;

/**
 * Search through the whole conversation (the server reads its full history):
 * each match is brought into view -- older pages read as far as it needs, the
 * calls it is folded inside opened -- and the words are highlighted where they
 * show, with the CSS highlight registry, so no row is changed to mark them.
 *
 * Every place the words show counts as a match, newest first. The server says
 * how many each message has; the page, once it shows one, says better, and a
 * message that turns out to show none is passed over and no longer counted.
 */
export function useConversationSearch(options: ConversationSearchOptions) {
  const { viewport, windowed, t } = options;
  const searchOpen = ref(false),
    searchQuery = ref(""),
    /** Tool calls are left out unless asked for: their output drowns what was said. */
    searchTools = ref(false),
    searchHits = ref<SearchHit[]>([]),
    searchMore = ref(false),
    searchPlace = ref<SearchPlace>(),
    searchBusy = ref(false),
    searchNotice = ref(""),
    searchInput = ref<HTMLInputElement>();
  let searchTimer: ReturnType<typeof setTimeout> | undefined,
    searchGeneration = 0,
    /** Only the latest jump moves the view: another one, other words or closing ends those before. */
    jump = 0;
  const count = computed(() =>
    searchCount(
      {
        busy: searchBusy.value,
        query: searchQuery.value,
        hits: searchHits.value.reduce((sum, hit) => sum + hit.count, 0),
        index: placeNumber(searchHits.value, searchPlace.value),
        more: searchMore.value,
      },
      t,
    ),
  );
  function openSearch() {
    // The words of the last search are still in the box: look for them again.
    if (!searchOpen.value && searchQuery.value.trim()) schedule();
    searchOpen.value = true;
    void nextTick(() => {
      searchInput.value?.focus();
      searchInput.value?.select();
    });
  }
  /** Ends what is under way and forgets what was found. */
  function reset() {
    clearTimeout(searchTimer);
    searchTimer = undefined;
    searchGeneration++;
    jump++;
    searchHits.value = [];
    searchMore.value = false;
    searchPlace.value = undefined;
    searchBusy.value = false;
    searchNotice.value = "";
  }
  function endSearch() {
    reset();
    searchOpen.value = false;
    searchTools.value = false;
    paintHighlights();
  }
  /** Closed by the person: the box they were typing in goes with it. */
  function closeSearch() {
    endSearch();
    options.left?.();
  }
  function schedule(delay = 250) {
    reset();
    searchBusy.value = !!searchQuery.value.trim();
    searchTimer = setTimeout(() => void runSearch(), delay);
  }
  watch(searchQuery, () => schedule());
  watch(searchTools, () => {
    if (searchOpen.value) schedule(0);
  });
  watch(options.sessionId, () => {
    if (searchOpen.value) endSearch();
  });
  async function runSearch() {
    clearTimeout(searchTimer);
    searchTimer = undefined;
    const own = ++searchGeneration,
      id = options.sessionId(),
      query = searchQuery.value.trim(),
      tools = searchTools.value;
    paintHighlights();
    if (!query) return;
    const live = () => own === searchGeneration && options.sessionId() === id,
      path = `${sessionPath(id)}/conversation/search?q=${encodeURIComponent(query)}`;
    try {
      const answer = await request<unknown>(tools ? `${path}&tools=true` : path).catch((cause: unknown) => {
        // A machine on an earlier version refuses `tools`, and finds the calls without it.
        if (tools && live() && cause instanceof ApiError && cause.status === 400) return request<unknown>(path);
        throw cause;
      });
      if (!live()) return;
      const result = parseSearchResult(answer);
      // A machine on an earlier version answers with the calls all the same.
      searchHits.value = tools ? result.hits : result.hits.filter(hit => hit.kind === "message");
      searchMore.value = result.more;
      searchBusy.value = false;
      dropCleared();
      await showPlace(stepPlace(searchHits.value, undefined, 1), 1);
    } catch {
      if (own === searchGeneration) {
        searchBusy.value = false;
        searchNotice.value = "Search failed.";
      }
    }
  }
  async function stepSearch(direction: 1 | -1) {
    if (searchBusy.value) return;
    await showPlace(stepPlace(searchHits.value, searchPlace.value, direction), direction);
  }
  function dropCleared() {
    const cleared = options.clearedAt();
    if (cleared !== undefined && searchHits.value.some(hit => hit.seq < cleared))
      searchHits.value = searchHits.value.filter(hit => hit.seq > cleared);
  }
  /** Brings a place into view, or the next one in `direction` that turns out to be there to show. */
  async function showPlace(place: SearchPlace | undefined, direction: 1 | -1) {
    const own = ++jump,
      live = () => own === jump;
    searchNotice.value = "";
    while (place) {
      searchPlace.value = place;
      const hit: SearchHit = searchHits.value[place.hit]!;
      if (!options.holds(hit.seq)) {
        searchNotice.value = "Loading earlier messages…";
        while (!options.holds(hit.seq)) {
          const further = await options.loadOlder(cursor => live() && cursor > hit.seq);
          if (!live()) return;
          // Nothing more came: the pane says why.
          if (!further && !options.holds(hit.seq)) {
            searchNotice.value = "";
            return;
          }
        }
        searchNotice.value = "";
        dropCleared();
      }
      const shown = searchHits.value.includes(hit) ? await reveal(hit, place.nth, live) : 0;
      if (!live()) return;
      if (shown === undefined) return void paintHighlights();
      if (shown) {
        hit.count = shown;
        searchPlace.value = { hit: place.hit, nth: Math.min(place.nth, shown - 1) };
        const words = paintHighlights();
        if (words) center(words);
        return;
      }
      const hits: SearchHit[] = searchHits.value.filter(other => other !== hit);
      searchHits.value = hits;
      // The older ones moved up into its place; the newer one is before it.
      if (!hits.length) place = undefined;
      else if (direction === 1) place = { hit: place.hit % hits.length, nth: 0 };
      else {
        const before: number = (Math.min(place.hit, hits.length) || hits.length) - 1;
        place = { hit: before, nth: hits[before]!.count - 1 };
      }
    }
    searchPlace.value = undefined;
    if (searchMore.value) searchNotice.value = "This match is not shown in the conversation.";
    paintHighlights();
  }
  /** The row a hit is in, if the page has it now: rows put in front move it. */
  function rowOf(hit: SearchHit) {
    const found = rowForHit(options.rows(), hit),
      row = found && viewport.value?.querySelector<HTMLElement>(`.chat-row[data-index="${found.index}"]`);
    return row ? { row, path: found.path } : undefined;
  }
  function rangesOf(hit: SearchHit): Range[] {
    const row = rowOf(hit)?.row;
    if (!row) return [];
    if (hit.kind === "message") return rangesIn(row.querySelectorAll(".chat-markdown, .orch-batch"), searchQuery.value);
    const card = row.querySelector(`[data-tool-id="${CSS.escape(hit.id)}"]`);
    return card ? rangesIn(partsOf(card), searchQuery.value) : [];
  }
  /** What a hit is folded inside: a run of calls, and each call down to its own. */
  const foldsOf = ({ row, path }: { row: HTMLElement; path: string[] }) =>
    [row.firstElementChild, ...path.map(id => row.querySelector(`[data-tool-id="${CSS.escape(id)}"]`))].filter(
      fold => fold instanceof HTMLDetailsElement,
    );
  /** Has the page show a hit, opened; how many places it shows, or undefined when its row never came. */
  async function reveal(hit: SearchHit, nth: number, live: () => boolean): Promise<number | undefined> {
    const found = rowForHit(options.rows(), hit);
    if (!found) return 0;
    options.stopFollowing();
    // Already laid out, as the next place in the same message is: only the words move.
    const here = rowOf(hit),
      ready = here && foldsOf(here).every(fold => fold.open) ? rangesOf(hit) : [];
    if (ready.at(-1 - nth)?.getBoundingClientRect().height) return ready.length;
    let index = found.index;
    windowed()?.scrollToIndex(index, { align: "center" });
    await nextTick();
    for (let frames = 0; frames < 2 || (frames < 12 && !rowOf(hit)); frames++) {
      await frame();
      if (!live()) return undefined;
      // Older rows put in front meanwhile moved it.
      const now = rowForHit(options.rows(), hit)?.index ?? index;
      if (now !== index) windowed()?.scrollToIndex((index = now), { align: "center" });
    }
    const at = rowOf(hit);
    if (!at) return undefined;
    for (const fold of foldsOf(at)) fold.open = true;
    windowed()?.scrollToIndex(Number(at.row.dataset.index), { align: "center" });
    // Let the row settle where the virtualizer put it: it keeps steering to the row for a few frames.
    for (let frames = 0; frames < 4; frames++) {
      await frame();
      if (!live()) return undefined;
    }
    return rangesOf(hit).length;
  }
  /**
   * Brings the words themselves to the middle, unless they are well in view: a
   * long reply is taller than the view. Through the virtualizer, so the row it
   * was steering to does not pull the view back.
   */
  function center(words: Range) {
    const el = viewport.value;
    if (!el) return;
    // Long output and wide tables scroll inside a box of their own.
    for (let box = words.startContainer.parentElement; box && box !== el; box = box.parentElement) {
      if (box.scrollHeight <= box.clientHeight + 1 && box.scrollWidth <= box.clientWidth + 1) continue;
      if (!/auto|scroll/.test(getComputedStyle(box).overflow)) continue;
      const at = words.getBoundingClientRect(),
        view = box.getBoundingClientRect();
      if (at.top < view.top || at.bottom > view.bottom) box.scrollTop += at.top - view.top - box.clientHeight / 2;
      if (at.left < view.left || at.right > view.right) box.scrollLeft += at.left - view.left - box.clientWidth / 2;
    }
    const at = words.getBoundingClientRect(),
      view = el.getBoundingClientRect();
    if (at.height && (at.top < view.top + EDGE || at.bottom > view.bottom - EDGE))
      windowed()?.scrollBy(at.top - view.top - (view.height - at.height) / 2);
  }
  /** Marks the matches in the rows shown; the current one stands out, and is returned. */
  function paintHighlights(): Range | undefined {
    const query = searchOpen.value ? searchQuery.value : "",
      el = viewport.value,
      place = searchPlace.value,
      hit = place && searchHits.value[place.hit];
    const all = el && query.trim() ? rangesIn(countedIn(el), query) : [],
      current = query.trim() && hit ? rangesOf(hit).at(-1 - place.nth) : undefined;
    const registry = (globalThis.CSS as unknown as { highlights?: Map<string, unknown> } | undefined)?.highlights;
    const HighlightType = (globalThis as unknown as { Highlight?: new (...ranges: Range[]) => { priority: number } })
      .Highlight;
    if (registry && HighlightType) {
      registry.delete("chat-search");
      registry.delete("chat-search-current");
      if (all.length) registry.set("chat-search", new HighlightType(...all));
      if (current) {
        const mark = new HighlightType(current);
        mark.priority = 1;
        registry.set("chat-search-current", mark);
      }
    }
    return current;
  }
  /** What is searched of the rows in the page: only what counts as a match is marked as one. */
  function countedIn(el: HTMLElement): Element[] {
    const parts = [...el.querySelectorAll(".chat-row .chat-markdown, .chat-row .orch-batch")];
    if (searchTools.value)
      for (const card of el.querySelectorAll(".chat-row [data-tool-id]")) parts.push(...partsOf(card));
    return parts;
  }
  // Rows coming into view while searching are marked too.
  function onRowsRange() {
    if (searchOpen.value && searchQuery.value.trim()) void nextTick(paintHighlights);
  }
  onBeforeUnmount(() => {
    if (searchOpen.value) endSearch();
    else reset();
  });
  function searchKeydown(event: KeyboardEvent) {
    if (isComposingKey(event)) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeSearch();
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      // Words just typed are searched for at once, rather than the last ones stepped through.
      if (searchTimer !== undefined) void runSearch();
      else void stepSearch(event.shiftKey ? -1 : 1);
    }
  }
  return {
    searchOpen,
    searchQuery,
    searchTools,
    searchHits,
    searchNotice,
    searchInput,
    searchCount: count,
    openSearch,
    closeSearch,
    stepSearch,
    onRowsRange,
    searchKeydown,
  };
}
