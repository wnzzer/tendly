import { test } from "node:test";
import assert from "node:assert/strict";
import { fitMenu, parseCap, revealItem } from "./menu-fit.ts";

const window600 = { top: 0, bottom: 600 };

test("a menu that fits opens on the side it prefers", () => {
  const placed = fitMenu({ top: 100, bottom: 130 }, window600, 200, "down");
  assert.equal(placed.side, "down");
  assert.equal(placed.maxHeight, 600 - 8 - 130 - 6);
});

test("a menu too tall for the room below opens above when above has more room", () => {
  const placed = fitMenu({ top: 500, bottom: 530 }, window600, 400, "down");
  assert.equal(placed.side, "up");
  assert.equal(placed.maxHeight, 500 - 6 - 8);
});

test("a composer chip near the top of a short window opens below instead of off the top", () => {
  // The chip sits 120px from the top: 106px above, 450px below.
  const placed = fitMenu({ top: 120, bottom: 148 }, window600, 380, "up", { gap: 8 });
  assert.equal(placed.side, "down");
  assert.equal(placed.maxHeight, 600 - 8 - 148 - 8);
});

test("a list taller than either side keeps its side when that side is the larger, and is capped at the room", () => {
  const placed = fitMenu({ top: 400, bottom: 430 }, window600, 5000, "up");
  assert.equal(placed.side, "up");
  assert.equal(placed.maxHeight, 386);
  assert.ok(placed.maxHeight < 5000, "the rest scrolls");
});

test("the room is measured within a clipping container, not the whole window", () => {
  const dialogBody = { top: 200, bottom: 420 };
  const placed = fitMenu({ top: 300, bottom: 330 }, dialogBody, 260, "down");
  assert.equal(placed.side, "up");
  assert.equal(placed.maxHeight, 300 - 6 - 200 - 8);
});

test("no room is never negative", () => {
  const placed = fitMenu({ top: -50, bottom: 700 }, window600, 100, "down");
  assert.deepEqual(placed.room, { down: 0, up: 0 });
  assert.equal(placed.maxHeight, 0);
});

test("a stylesheet cap reads as pixels, and none as no cap", () => {
  assert.equal(parseCap("340px"), 340);
  assert.equal(parseCap("none"), Infinity);
  assert.equal(parseCap(""), Infinity);
  assert.equal(parseCap(undefined), Infinity);
});

function fakeList(scrollTop, height, rowTop, rowHeight) {
  const row = {
    getBoundingClientRect: () => ({ top: rowTop - list.scrollTop, bottom: rowTop - list.scrollTop + rowHeight }),
  };
  const list = {
    scrollTop,
    clientTop: 0,
    clientHeight: height,
    getBoundingClientRect: () => ({ top: 0, bottom: height }),
    contains: node => node === row,
  };
  return { list, row };
}

test("a chosen row below the visible part is scrolled just into view", () => {
  const { list, row } = fakeList(0, 200, 900, 30);
  revealItem(list, row);
  assert.equal(list.scrollTop, 730);
});

test("a chosen row above the visible part is scrolled to the top edge", () => {
  const { list, row } = fakeList(500, 200, 120, 30);
  revealItem(list, row);
  assert.equal(list.scrollTop, 120);
});

test("a visible row, or none, leaves the list where it is", () => {
  const { list, row } = fakeList(100, 200, 150, 30);
  revealItem(list, row);
  assert.equal(list.scrollTop, 100);
  revealItem(list, null);
  assert.equal(list.scrollTop, 100);
});
