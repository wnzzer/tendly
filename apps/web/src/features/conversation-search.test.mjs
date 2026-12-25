import { test } from "node:test";
import assert from "node:assert/strict";
import { effectScope, nextTick, ref, watch } from "vue";
import {
  occurrences,
  occurrencesAcross,
  parseSearchResult,
  placeNumber,
  rowForHit,
  searchCount,
  stepPlace,
  useConversationSearch,
} from "./conversation-search.ts";

test("a search answer is read strictly", () => {
  assert.deepEqual(
    parseSearchResult({ hits: [{ seq: 3, kind: "tool", id: "t", count: 2, snippet: "x" }], more: false }),
    {
      hits: [{ seq: 3, kind: "tool", id: "t", count: 2, snippet: "x" }],
      more: false,
    },
  );
  // A machine on an earlier version says nothing of how often.
  assert.equal(
    parseSearchResult({ hits: [{ seq: 3, kind: "tool", id: "t", snippet: "x" }], more: false }).hits[0].count,
    1,
  );
  for (const bad of [
    null,
    { hits: [] },
    { hits: [{ seq: "x", kind: "tool", id: "t", snippet: "" }], more: false },
    { hits: [{ seq: 1, kind: "tool", id: "t", count: 0, snippet: "" }], more: false },
    { hits: [{ seq: 1, kind: "approval", id: "a", snippet: "" }], more: false },
  ])
    assert.throws(() => parseSearchResult(bad), /Invalid search/);
});

test("a hit is found in its row, and a call folded inside others names what to open", () => {
  const rows = [
    { type: "message", id: "m", role: "user", text: "hi" },
    {
      type: "tool_run",
      id: "a",
      tools: [
        {
          type: "tool",
          id: "a",
          name: "Agent",
          status: "completed",
          text: "",
          children: [
            {
              type: "tool",
              id: "b",
              name: "Bash",
              status: "completed",
              text: "",
              children: [{ type: "tool", id: "c", name: "Read", status: "completed", text: "" }],
            },
          ],
        },
      ],
    },
  ];
  assert.deepEqual(rowForHit(rows, { seq: 1, kind: "message", id: "m", snippet: "" }), { index: 0, path: [] });
  assert.deepEqual(rowForHit(rows, { seq: 2, kind: "tool", id: "c", snippet: "" }), {
    index: 1,
    path: ["a", "b", "c"],
  });
  assert.equal(rowForHit(rows, { seq: 3, kind: "tool", id: "gone", snippet: "" }), undefined);
});

test("stepping goes through each place in a message, then on, and around", () => {
  const hits = [{ count: 1 }, { count: 3 }, { count: 2 }];
  const walk = direction => {
    const seen = [];
    let at;
    for (let i = 0; i < 7; i++) seen.push(placeNumber(hits, (at = stepPlace(hits, at, direction))));
    return seen;
  };
  assert.deepEqual(walk(1), [0, 1, 2, 3, 4, 5, 0]);
  assert.deepEqual(walk(-1), [5, 4, 3, 2, 1, 0, 5]);
  assert.equal(stepPlace([], undefined, 1), undefined);
  assert.equal(placeNumber(hits, undefined), -1);
});

test("a phrase is found across the pieces its Markdown splits it into", () => {
  assert.deepEqual(occurrencesAcross(["see cross ", "node", " word"], "Cross node word"), [
    { start: [0, 4], end: [2, 5] },
  ]);
  assert.deepEqual(occurrencesAcross(["重试", "间隔", "设置"], "间隔"), [{ start: [1, 0], end: [1, 2] }]);
  assert.deepEqual(occurrencesAcross(["", "ab", "", "ab"], "ab"), [
    { start: [1, 0], end: [1, 2] },
    { start: [3, 0], end: [3, 2] },
  ]);
  assert.deepEqual(occurrencesAcross([], "ab"), []);
});

test("occurrences are found without regard to case, each once", () => {
  assert.deepEqual(occurrences("Retry, then retry again", "retry"), [
    [0, 5],
    [12, 17],
  ]);
  assert.deepEqual(occurrences("aaaa", "aa"), [
    [0, 2],
    [2, 4],
  ]);
  assert.deepEqual(occurrences("重试间隔", "试间"), [[1, 3]]);
  assert.deepEqual(occurrences("anything", "  "), []);
});

test("the search box says which match of how many, and when there are none", () => {
  const t = text => `«${text}»`;
  const state = { busy: false, query: "retry", hits: 12, index: 2, more: false };
  assert.equal(searchCount(state, t), "3 / 12");
  assert.equal(searchCount({ ...state, more: true }, t), "3 / 12+", "the server stopped counting");
  assert.equal(searchCount({ ...state, index: -1 }, t), "0 / 12");
  assert.equal(searchCount({ ...state, hits: 0 }, t), "«No matches»");
  assert.equal(searchCount({ ...state, query: "  " }, t), "", "nothing asked, nothing said");
  assert.equal(searchCount({ ...state, busy: true }, t), "…");
});

/** A search box over messages m1 (newest) to m3, whose history is read when the test says so. */
async function openBox(t, { hits, cleared, answer } = {}) {
  const frames = globalThis.requestAnimationFrame,
    fetched = globalThis.fetch;
  globalThis.requestAnimationFrame = done => setTimeout(done, 0);
  const asked = [];
  globalThis.fetch = async url => {
    asked.push(String(url));
    const own = await answer?.(String(url));
    if (own) return own;
    return new Response(JSON.stringify({ hits, more: false }), { headers: { "content-type": "application/json" } });
  };
  const reads = [],
    scrolled = [];
  let from = 100;
  const scope = effectScope();
  const search = scope.run(() =>
    useConversationSearch({
      sessionId: () => "00000000-0000-4000-8000-000000000001",
      viewport: ref({ querySelector: () => null, querySelectorAll: () => [] }),
      rows: () => ["m3", "m2", "m1"].map(id => ({ type: "message", id, role: "user", text: "" })),
      windowed: () => ({ scrollToIndex: index => scrolled.push(index), scrollBy() {} }),
      holds: seq => seq >= from,
      loadOlder: further =>
        new Promise(done =>
          reads.push({ further, finish: to => (to === undefined ? done(false) : done(((from = to), true))) }),
        ),
      clearedAt: () => cleared,
      stopFollowing() {},
      t: text => text,
    }),
  );
  t.after(() => {
    scope.stop();
    globalThis.requestAnimationFrame = frames;
    globalThis.fetch = fetched;
  });
  const settle = () => new Promise(done => setTimeout(done, 80));
  search.openSearch();
  search.searchQuery.value = "word";
  await nextTick();
  search.searchKeydown({ key: "Enter", preventDefault() {} });
  await settle();
  return { search, reads, scrolled, asked, settle };
}
const HITS = [
  { seq: 120, kind: "message", id: "m1", count: 1, snippet: "" },
  { seq: 50, kind: "message", id: "m2", count: 1, snippet: "" },
  { seq: 10, kind: "message", id: "m3", count: 1, snippet: "" },
];

test("only the last of several quick jumps moves the view", async t => {
  const { search, reads, scrolled, settle } = await openBox(t, { hits: HITS });
  assert.deepEqual(scrolled, [2], "the newest match first");
  void search.stepSearch(1);
  void search.stepSearch(1);
  assert.equal(search.searchCount.value, "3 / 3");
  assert.equal(search.searchNotice.value, "Loading earlier messages…");
  assert.equal(reads[0].further(80), false, "a jump that was passed by reads no more pages");
  assert.equal(reads[1].further(80), true);
  reads[1].finish(1);
  await settle();
  reads[0].finish(1);
  await settle();
  assert.deepEqual(scrolled, [2, 0]);
  assert.equal(search.searchNotice.value, "");
});

test("a jump ends when history cannot be read, when the words change and when the box closes", async t => {
  const { search, reads, scrolled, asked, settle } = await openBox(t, { hits: HITS });
  void search.stepSearch(1);
  reads[0].finish(undefined);
  await settle();
  assert.equal(reads.length, 1, "a page that failed is not asked for again and again");
  assert.equal(search.searchNotice.value, "");
  void search.stepSearch(1);
  search.searchQuery.value = "words";
  await nextTick();
  assert.equal(reads[1].further(80), false);
  assert.equal(search.searchCount.value, "…");
  search.closeSearch();
  reads[1].finish(1);
  await settle();
  assert.deepEqual(scrolled, [2]);
  assert.equal(asked.length, 1, "closed before it asked");
  search.openSearch();
  search.searchKeydown({ key: "Enter", preventDefault() {} });
  await settle();
  assert.equal(asked.length, 2, "opened again, the words left in it are looked for again");
});

test("calls are asked for only when wanted, and what was cleared away is not counted", async t => {
  const tool = { seq: 130, kind: "tool", id: "t", count: 4, snippet: "" };
  const { search, asked, settle } = await openBox(t, { hits: [tool, ...HITS], cleared: 40 });
  assert.equal(search.searchCount.value, "1 / 2", "neither the call nor the match before the clearing");
  assert.doesNotMatch(asked[0], /tools/);
  search.searchTools.value = true;
  await settle();
  assert.match(asked[1], /&tools=true$/);
});

const TOOL = { seq: 130, kind: "tool", id: "t", snippet: "" };
const answered = (body, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

test("a machine on an earlier version, which refuses `tools`, is asked again without it", async t => {
  const { search, asked, settle } = await openBox(t, {
    hits: [TOOL, ...HITS],
    answer: url => (url.includes("tools") ? answered({ error: "unknown field `tools`" }, 400) : undefined),
  });
  assert.equal(search.searchHits.value.length, 3, "without the calls until they are asked for");
  // What is found is kept as it came: the jump passes over a call this page has no row for.
  const found = [];
  const stop = watch(search.searchHits, hits => found.push(hits.map(hit => hit.kind)), { flush: "sync" });
  search.searchTools.value = true;
  await settle();
  stop();
  assert.equal(asked.length, 3);
  assert.match(asked[1], /&tools=true$/);
  assert.equal(asked[2], asked[0]);
  assert.ok(
    found.some(kinds => kinds.includes("tool")),
    "the calls it found are kept",
  );
  assert.equal(search.searchNotice.value, "");
  assert.equal(search.searchCount.value, "1 / 3");
});

test("any other failure of a search for calls is said, not tried again", async t => {
  let fail;
  const { search, asked, settle } = await openBox(t, {
    hits: HITS,
    answer: url => (url.includes("tools") ? fail() : undefined),
  });
  const offline = () => {
    throw new TypeError("fetch failed");
  };
  for (const how of [401, 404, 500, 503, offline]) {
    fail = typeof how === "number" ? () => answered({ error: "no" }, how) : how;
    const before = asked.length;
    search.searchTools.value = true;
    await settle();
    assert.equal(asked.length, before + 1, String(how));
    assert.equal(search.searchNotice.value, "Search failed.", String(how));
    search.searchTools.value = false;
    await settle();
  }
  // Refused without `tools` as well: once more, and no further.
  const before = asked.length;
  globalThis.fetch = async url => (asked.push(String(url)), answered({ error: "bad" }, 400));
  search.searchTools.value = true;
  await settle();
  assert.equal(asked.length, before + 2);
  assert.equal(search.searchNotice.value, "Search failed.");
});

test("a second try that comes late does not replace what newer words found", async t => {
  let late;
  const { search, asked, settle } = await openBox(t, {
    hits: HITS,
    answer: url => {
      if (url.includes("tools")) return answered({ error: "unknown field" }, 400);
      if (url.includes("q=slow")) return new Promise(done => (late = done));
    },
  });
  search.searchTools.value = true;
  search.searchQuery.value = "slow";
  await nextTick();
  search.searchKeydown({ key: "Enter", preventDefault() {} });
  await settle();
  assert.ok(late, "the second try is under way");
  search.searchQuery.value = "newer";
  await nextTick();
  search.searchKeydown({ key: "Enter", preventDefault() {} });
  await settle();
  assert.match(asked.at(-1), /q=newer$/);
  const found = search.searchHits.value;
  assert.equal(found.length, 3);
  late(answered({ hits: [{ ...HITS[0], id: "old" }], more: true }));
  await settle();
  assert.equal(search.searchHits.value, found);
  assert.equal(search.searchCount.value, "1 / 3", "nor its count, which would end in a plus");
  assert.equal(search.searchNotice.value, "");
});
