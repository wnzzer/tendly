import { test } from "node:test";
import assert from "node:assert/strict";
import { FIT_STEPS, fitSteps } from "./chip-fit.ts";

/** Runs the steps in a row that fits once `needed` of them are taken. */
function run(needed) {
  let steps;
  fitSteps(
    value => (steps = value),
    () => steps.split(" ").filter(Boolean).length >= needed,
  );
  return steps.split(" ").filter(Boolean);
}

test("a row with room gives up nothing", () => {
  assert.deepEqual(run(0), []);
});

test("a narrow row gives up only as many steps as it needs, in order", () => {
  assert.deepEqual(run(3), FIT_STEPS.slice(0, 3));
  assert.deepEqual(run(FIT_STEPS.length), [...FIT_STEPS]);
});

test("a row that never fits stops at the last step", () => {
  assert.deepEqual(run(Infinity), [...FIT_STEPS]);
});

test("the client and the model are the last names to go", () => {
  for (const step of ["usage", "effort", "speed", "permission", "context"])
    assert.ok(FIT_STEPS.indexOf(step) < FIT_STEPS.indexOf("names"), step);
  assert.ok(FIT_STEPS.indexOf("names") < FIT_STEPS.indexOf("endpoint"));
  assert.equal(FIT_STEPS.at(-1), "model");
});
