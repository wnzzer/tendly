import { test } from "node:test";
import assert from "node:assert/strict";
import { endpointLimits, stepSlots } from "./orchestrator.ts";

test("the worker stepper respects both bounds and can reduce a legacy limit", () => {
  assert.equal(stepSlots(1, -1), 1);
  assert.equal(stepSlots(16, 1), 16);
  assert.equal(stepSlots(32, -1), 16);
  assert.equal(stepSlots(4, 1), 5);
});

test("setting an endpoint to unlimited removes just that endpoint's cap", () => {
  const settings = { slots: 4, paused: true, per_endpoint: { low: 1, other: 2 } };
  assert.deepEqual(endpointLimits(settings, "low", null), { other: 2 });
  assert.deepEqual(endpointLimits(settings, "low", 3), { low: 3, other: 2 });
  assert.deepEqual(settings.per_endpoint, { low: 1, other: 2 });
});
