import { test } from "node:test";
import assert from "node:assert/strict";
import { contextReading } from "./context-reading.ts";
import { tipPosition } from "./tip-position.ts";

const t = (key, values = {}) => key.replace(/\{(\w+)\}/g, (_, name) => values[name]);

test("the tip's facts are the ones the label is written from", () => {
  const usage = { context_tokens: 143000, context_window: 200000, context_window_source: "endpoint" };
  const plain = contextReading(t, usage, 200000);
  assert.equal(plain.label, "Context 72% · 143k of 200k tokens (endpoint setting)");
  assert.deepEqual([plain.used, plain.window, plain.source, plain.note], ["143k", "200k", "endpoint setting", ""]);
  // Another window beside it: both in full, and said in the tip as in the label.
  const differs = contextReading(t, usage, 1000000);
  assert.equal(differs.note.replace(/\D/g, ""), "1000000");
  assert.ok(differs.label.endsWith(" · " + differs.note));
  assert.equal(differs.used.replace(/\D/g, ""), "143000");
  assert.match(contextReading(t, usage, 200000, 96000).note, /^Configured window/);
});

test("the tip always says where the limit came from", () => {
  const usage = { context_tokens: 1000, context_window: 200000 };
  assert.equal(contextReading(t, usage).source, "client");
  const assumed = contextReading(t, { ...usage, context_window_estimated: true });
  assert.equal(assumed.window, "~200k");
  assert.equal(assumed.source, "the client's own estimate");
  assert.equal(contextReading(t, { context_tokens: 1000 }), undefined);
});

test("a tip sits over its mark and stays inside the window", () => {
  const tip = { width: 200, height: 80 },
    view = { width: 1000, height: 700 };
  const mark = (left, top) => ({ left, top, width: 14, bottom: top + 14 });
  assert.deepEqual(tipPosition(mark(493, 600), tip, view), { left: 400, top: 512 });
  assert.equal(tipPosition(mark(980, 600), tip, view).left, 792);
  assert.equal(tipPosition(mark(2, 600), tip, view).left, 8);
  // No room above: below it.
  assert.equal(tipPosition(mark(493, 40), tip, view).top, 62);
});

test("a tip taller than either side of its mark is held to the roomier one", () => {
  const tip = { width: 200, height: 120 },
    view = { width: 1000, height: 150 };
  const mark = top => ({ left: 493, top, width: 14, bottom: top + 14 });
  // More room above: from the inset down to the mark.
  assert.deepEqual(tipPosition(mark(100), tip, view), { left: 400, top: 8, maxHeight: 84 });
  // More below: from under the mark to the inset.
  assert.deepEqual(tipPosition(mark(30), tip, view), { left: 400, top: 52, maxHeight: 90 });
});
