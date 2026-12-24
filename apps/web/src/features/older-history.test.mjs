import { test } from "node:test";
import assert from "node:assert/strict";
import { effectScope, ref } from "vue";
import { anchorRow, useOlderHistory } from "./older-history.ts";

const items = [
  { key: "a", start: 0, end: 100 },
  { key: "b", start: 100, end: 250 },
  { key: 3, start: 250, end: 400 },
];

test("the row kept in place is the first one still in view, with how far below the top it sits", () => {
  assert.deepEqual(anchorRow(items, 0), { key: "a", offset: 0 });
  assert.deepEqual(
    anchorRow(items, 130),
    { key: "b", offset: -30 },
    "partly scrolled past, it is still the one in view",
  );
  assert.deepEqual(anchorRow(items, 100), { key: "b", offset: 0 }, "a row ending exactly at the top is out of view");
});

test("keys are compared as text, as the row keys are", () => {
  assert.equal(anchorRow(items, 300).key, "3");
});

test("with nothing in view there is nothing to keep", () => {
  assert.equal(anchorRow(items, 500), undefined);
  assert.equal(anchorRow([], 0), undefined);
});

/** A view holding events from 30 on, over a server with pages of ten; `scrollState` is a scroll under way. */
function openHistory(t, { searching = false, fail = 0, scrollTop = 5000 } = {}) {
  const fetched = globalThis.fetch,
    asked = [],
    failures = [],
    list = { scrollState: { index: 1 }, getVirtualItems: () => [] };
  globalThis.fetch = async url => {
    const before = Number(new URL(String(url), "http://x").searchParams.get("before"));
    asked.push(before);
    if (fail-- > 0) return new Response("{}", { status: 500 });
    const events = Array.from({ length: 10 }, (_, i) => ({ type: "exit", seq: before - 10 + i }));
    const older = before > 10 ? before - 10 : undefined;
    return new Response(JSON.stringify({ type: "page", events, older }), {
      headers: { "content-type": "application/json" },
    });
  };
  const scope = effectScope(),
    events = ref([]);
  const history = scope.run(() =>
    useOlderHistory({
      sessionId: () => "00000000-0000-4000-8000-000000000001",
      preview: () => false,
      mounted: () => true,
      generation: () => 1,
      events,
      viewport: ref({ scrollTop }),
      windowed: () => list,
      rowKeys: () => [],
      searching: () => searching,
      measured() {},
      failed: message => failures.push(message),
    }),
  );
  history.older.value = 30;
  t.after(() => {
    scope.stop();
    globalThis.fetch = fetched;
  });
  return { history, events, asked, failures, list };
}

test("scrolling up reads one page at a time and leaves a scroll under way alone", async t => {
  const { history, events, asked, list } = openHistory(t);
  await history.loadOlder();
  assert.deepEqual(asked, [30]);
  assert.equal(history.older.value, 20);
  assert.equal(events.value.length, 10);
  assert.deepEqual(list.scrollState, { index: 1 });
});

test("a page that failed while scrolling up is read when next asked for", async t => {
  const { history, asked, failures } = openHistory(t, { fail: 1 });
  await history.loadOlder();
  assert.equal(failures.length, 1);
  assert.equal(history.older.value, 30);
  await history.loadOlder();
  assert.deepEqual(asked, [30, 30]);
  assert.equal(history.older.value, 20);
});

test("a jump reads as far as it asks in one go, and a failure ends it", async t => {
  const jump = openHistory(t, { searching: true });
  assert.equal(await jump.history.loadOlder(cursor => cursor > 15), true);
  assert.deepEqual(jump.asked, [30, 20]);
  assert.deepEqual(
    jump.events.value.map(event => event.seq),
    Array.from({ length: 20 }, (_, i) => 10 + i),
  );
  assert.equal(jump.list.scrollState, null);
  const failed = openHistory(t, { searching: true, fail: 9, scrollTop: 0 });
  assert.equal(await failed.history.loadOlder(() => true), false);
  await new Promise(done => setTimeout(done, 50));
  assert.deepEqual(failed.asked, [30]);
});
