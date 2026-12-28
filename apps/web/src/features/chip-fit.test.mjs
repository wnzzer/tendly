import { test } from "node:test";
import assert from "node:assert/strict";
import { FIT_STEPS, chipFitter } from "./chip-fit.ts";

/** A row whose content is `widths[n]` wide once `n` steps are taken; `tried` is every step applied. */
function rowOf(widths) {
  const tried = [];
  let width = 0,
    steps = "";
  const taken = () => steps.split(" ").filter(Boolean);
  const fitter = chipFitter(
    value => tried.push((steps = value)),
    () => Math.max(0, widths[taken().length] - width),
  );
  const at = (call, to) => {
    fitter[call]((width = to));
    return taken();
  };
  return { tried, content: to => at("content", to), resized: to => at("resized", to) };
}
/** Each step gives up 40px of 600. */
const EVEN = Array.from({ length: FIT_STEPS.length + 1 }, (_, count) => 600 - count * 40);

test("a row with room gives up nothing", () => {
  assert.deepEqual(rowOf(EVEN).content(600), []);
});

test("a narrow row gives up only as many steps as it needs, in order", () => {
  assert.deepEqual(rowOf(EVEN).content(480), FIT_STEPS.slice(0, 3));
  assert.deepEqual(rowOf(EVEN).content(160), [...FIT_STEPS]);
});

test("a row that never fits stops at the last step", () => {
  assert.deepEqual(rowOf(EVEN).content(20), [...FIT_STEPS]);
});

test("dragged narrower and wider it takes what a fresh look would, and tries a step only when one may change", () => {
  const row = rowOf(EVEN);
  row.content(620);
  row.tried.length = 0;
  const widths = [];
  for (let width = 620; width > 120; width -= 3) widths.push(width);
  for (const width of [...widths, ...widths.toReversed()])
    assert.deepEqual(row.resized(width), rowOf(EVEN).content(width), `at ${width}px`);
  assert.ok(row.tried.length <= FIT_STEPS.length * 4, `${row.tried.length} tries over ${widths.length * 2} widths`);
});

test("other content is looked at afresh", () => {
  const widths = [...EVEN],
    row = rowOf(widths);
  assert.deepEqual(row.content(480), FIT_STEPS.slice(0, 3));
  widths.fill(100);
  assert.deepEqual(row.content(480), []);
});

test("the client and the model are the last names to go", () => {
  for (const step of ["usage", "effort", "speed", "permission", "context"])
    assert.ok(FIT_STEPS.indexOf(step) < FIT_STEPS.indexOf("names"), step);
  assert.ok(FIT_STEPS.indexOf("names") < FIT_STEPS.indexOf("endpoint"));
  assert.equal(FIT_STEPS.at(-1), "model");
});
