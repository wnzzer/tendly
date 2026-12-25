import { test } from "node:test";
import assert from "node:assert/strict";
import { stageLayers } from "./stage-layers.ts";

test("each stage ends where the next begins, and the light keeps to the running one", () => {
  const { layers, flow } = stageLayers([
    { stage: "delivered", share: 0.25 },
    { stage: "review", share: 0.25 },
    { stage: "running", share: 0.25 },
    { stage: "queued", share: 0.25 },
  ]);
  assert.deepEqual(
    layers.map(layer => layer.end),
    [0.25, 0.5, 0.75],
  );
  assert.deepEqual(flow, { start: 0.5, share: 0.25 });
});

test("nothing running leaves nothing to light", () => {
  assert.equal(stageLayers([{ stage: "review", share: 0.4 }]).flow.share, 0);
  assert.equal(stageLayers([]).flow.share, 0);
});
