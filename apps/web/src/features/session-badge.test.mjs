import test from "node:test";
import assert from "node:assert/strict";
import { sessionBadge, sessionRowBadge } from "./session-badge.ts";

test("every status but stopped has a badge, and each says its own word", () => {
  assert.deepEqual(sessionBadge("starting"), { kind: "starting", labelKey: "starting", live: true });
  assert.deepEqual(sessionBadge("running"), { kind: "running", labelKey: "running", live: true });
  assert.deepEqual(sessionBadge("waiting"), { kind: "waiting", labelKey: "Needs you", live: false });
  assert.deepEqual(sessionBadge("failed"), { kind: "failed", labelKey: "failed", live: false });
  assert.equal(sessionBadge("stopped"), undefined);
});

test("reviewer sessions use the review StatusBadge when running and show stopped/asleep explicitly", () => {
  assert.deepEqual(sessionRowBadge("running", "reviewer"), { kind: "review", labelKey: "Under review", live: true });
  assert.deepEqual(sessionRowBadge("failed", "reviewer"), { kind: "failed", labelKey: "failed", live: false });
  assert.deepEqual(sessionRowBadge("waiting", "reviewer"), { kind: "waiting", labelKey: "Needs you", live: false });
  assert.deepEqual(sessionRowBadge("stopped", "reviewer", false), {
    kind: "stopped",
    labelKey: "stopped",
    live: false,
  });
  assert.deepEqual(sessionRowBadge("stopped", "reviewer", true), { kind: "stopped", labelKey: "Asleep", live: false });
  assert.equal(sessionRowBadge("stopped", "worker"), undefined);
});
