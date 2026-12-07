import test from "node:test";
import assert from "node:assert/strict";
import { sessionBadge } from "./session-badge.ts";

test("every status but stopped has a badge, and each says its own word", () => {
  assert.deepEqual(sessionBadge("starting"), { kind: "starting", labelKey: "starting", live: true });
  assert.deepEqual(sessionBadge("running"), { kind: "running", labelKey: "running", live: true });
  assert.deepEqual(sessionBadge("waiting"), { kind: "waiting", labelKey: "Needs you", live: false });
  assert.deepEqual(sessionBadge("failed"), { kind: "failed", labelKey: "failed", live: false });
  assert.equal(sessionBadge("stopped"), undefined);
});
