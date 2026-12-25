import { test } from "node:test";
import assert from "node:assert/strict";
import { placeToasts } from "./toast-place.ts";

const box = (left, top, right, bottom) => ({ left, top, right, bottom });
const window = box(0, 0, 1000, 800);
const foot = place => place.top + place.height;

test("the toasts sit right above the input of their pane, no wider than it", () => {
  const pane = box(600, 40, 1000, 780);
  const place = placeToasts([{ region: pane, keep: [box(610, 680, 990, 780)] }], window, 50);
  assert.equal(foot(place), 672);
  assert.deepEqual([place.left, place.width, place.tight], [608, 384, false]);
});

test("the lowest room that holds them all is taken, whatever is beside it is not in the way", () => {
  const keep = [box(0, 700, 1000, 800), box(0, 500, 1000, 640), box(0, 100, 100, 480)];
  assert.equal(foot(placeToasts([{ region: window, keep }], window, 40)), 692);
  assert.equal(foot(placeToasts([{ region: window, keep }], window, 100)), 492);
});

test("a small pane lets them out over the others, still off every input", () => {
  const pane = box(0, 600, 1000, 800);
  const keep = [box(0, 680, 1000, 800), box(0, 500, 1000, 590)];
  const place = placeToasts(
    [
      { region: pane, keep },
      { region: window, keep },
    ],
    window,
    200,
  );
  assert.equal(foot(place), 492);
});

test("with no room for all they scroll in the largest there is; with none, they are at the top", () => {
  const keep = [box(0, 200, 1000, 800)];
  const some = placeToasts([{ region: window, keep }], window, 400);
  assert.deepEqual([some.top, foot(some), some.tight], [8, 192, true]);
  const none = placeToasts([{ region: window, keep: [window] }], window, 100);
  assert.deepEqual([none.top, foot(none), none.tight], [8, 108, false]);
});

test("a narrow pane at the edge does not push them off the window", () => {
  const place = placeToasts([{ region: box(850, 0, 1000, 800), keep: [] }], window, 50);
  assert.deepEqual([place.left, place.width], [712, 280]);
});
