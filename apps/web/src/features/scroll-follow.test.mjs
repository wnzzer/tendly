import { test } from "node:test";
import assert from "node:assert/strict";
import { followsAfterScroll, keyHeading } from "./scroll-follow.ts";

const after = state =>
  followsAfterScroll({ following: true, moved: 0, byPerson: true, heading: undefined, gap: 0, ...state });

test("a person scrolling up stops following at once, however little they moved", () => {
  assert.equal(after({ moved: -25, heading: "up", gap: 25 }), false);
  // A dragged scrollbar: only the move says which way.
  assert.equal(after({ moved: -25, gap: 25 }), false);
});

test("a late report of the view's own move to the bottom does not resume following", () => {
  assert.equal(after({ following: false, moved: 0, heading: "up", gap: 0 }), false);
  assert.equal(after({ following: false, moved: 24, heading: "up", gap: 0 }), false);
  assert.equal(after({ following: false, moved: 24, byPerson: false, gap: 0 }), false);
});

test("coming back near the bottom follows again", () => {
  assert.equal(after({ following: false, moved: 60, heading: "down", gap: 40 }), true);
  assert.equal(after({ following: false, moved: 60, gap: 40 }), true);
  assert.equal(after({ following: false, moved: 60, heading: "down", gap: 400 }), false);
});

test("a move up nobody asked for changes nothing", () => {
  assert.equal(after({ moved: -80, byPerson: false }), true);
  assert.equal(after({ following: false, moved: -80, byPerson: false, gap: 20 }), false);
  // Content below shrank under a click (a tool call closed): the view is still at its end.
  assert.equal(after({ moved: -80, gap: 0 }), true);
});

test("keys that scroll say which way", () => {
  const key = (name, held = {}) =>
    keyHeading({ key: name, shiftKey: false, ctrlKey: false, metaKey: false, altKey: false, ...held });
  assert.equal(key("PageUp"), "up");
  assert.equal(key(" ", { shiftKey: true }), "up");
  assert.equal(key(" "), "down");
  assert.equal(key("ArrowUp", { metaKey: true }), "up");
  assert.equal(key("End"), "down");
  assert.equal(key("c", { metaKey: true }), undefined);
  assert.equal(key("a"), undefined);
});
