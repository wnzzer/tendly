import test from "node:test";
import assert from "node:assert/strict";
import { sessionBadge } from "./session-badge.ts";

test("every status but stopped has a badge, and each says its own word", () => {
  assert.deepEqual(sessionBadge("starting"), { kind: "starting", labelKey: "starting" });
  assert.deepEqual(sessionBadge("running"), { kind: "running", labelKey: "running" });
  assert.deepEqual(sessionBadge("waiting"), { kind: "waiting", labelKey: "Needs you" });
  assert.deepEqual(sessionBadge("failed"), { kind: "failed", labelKey: "failed" });
  assert.equal(sessionBadge("stopped"), undefined);
});
