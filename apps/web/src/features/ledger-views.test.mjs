import assert from "node:assert/strict";
import test from "node:test";
import { CLOCK_EVERY, clockDue, reuseUnchanged } from "./ledger-views.ts";

const view = (id, stage = "running") => ({ requirement: { id }, tickets: [{ id: `${id}-t`, stage }] });

test("a poll that brings nothing new keeps the objects and asks for no change", () => {
  const texts = new WeakMap();
  const first = reuseUnchanged([], [view("a"), view("b")], texts);
  assert.equal(first.changed, true);
  const second = reuseUnchanged(first.views, [view("a"), view("b")], texts);
  assert.equal(second.changed, false);
  assert.equal(second.views[0], first.views[0]);
  assert.equal(second.views[1], first.views[1]);
});

test("only the requirement that changed is replaced", () => {
  const texts = new WeakMap();
  const { views } = reuseUnchanged([], [view("a"), view("b")], texts);
  const next = reuseUnchanged(views, [view("a"), view("b", "review")], texts);
  assert.equal(next.changed, true);
  assert.equal(next.views[0], views[0]);
  assert.notEqual(next.views[1], views[1]);
  assert.equal(next.views[1].tickets[0].stage, "review");
  // And the new one is what the next poll compares with.
  assert.equal(reuseUnchanged(next.views, [view("a"), view("b", "review")], texts).changed, false);
});

test("a new order, a removed or an added requirement is a change", () => {
  const texts = new WeakMap();
  const { views } = reuseUnchanged([], [view("a"), view("b")], texts);
  const swapped = reuseUnchanged(views, [view("b"), view("a")], texts);
  assert.equal(swapped.changed, true);
  assert.equal(swapped.views[0], views[1]);
  assert.equal(reuseUnchanged(views, [view("a")], texts).changed, true);
  assert.equal(reuseUnchanged(views, [view("a"), view("b"), view("c")], texts).changed, true);
});

test("a view put in from elsewhere (not seen by a poll) is replaced by the poll's", () => {
  const texts = new WeakMap();
  const { views } = reuseUnchanged([], [view("a")], texts);
  const placed = [view("a")];
  const next = reuseUnchanged(placed, [view("a")], texts);
  assert.equal(next.changed, true);
  assert.notEqual(next.views[0], views[0]);
});

test("the clock moves with new data, and otherwise only when it is due", () => {
  assert.equal(clockDue(1000, true, 1001), true);
  assert.equal(clockDue(1000, false, 1000 + CLOCK_EVERY - 1), false);
  assert.equal(clockDue(1000, false, 1000 + CLOCK_EVERY), true);
});
