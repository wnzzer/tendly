import test from "node:test";
import assert from "node:assert/strict";
import { ticketBadge } from "./ticket-badge.ts";

const ticket = changes => ({
  id: "t1",
  key: "A",
  title: "Work",
  provider: "claude_code",
  stage: "running",
  session_id: "s1",
  activity: "idle",
  ...changes,
});
const kind = changes => {
  const badge = ticketBadge(ticket(changes));
  return `${badge.kind}${badge.live ? "*" : ""}`;
};

test("each stage has its own mark, and only what is under way moves", () => {
  assert.equal(kind({ stage: "draft", session_id: null }), "draft");
  assert.equal(kind({ stage: "queued", session_id: null }), "queued");
  // Only waiting for a slot: neutral, with clock hands, never the failure mark.
  assert.equal(
    kind({ stage: "queued", session_id: null, waiting_for: { kind: "endpoint_slots", reason: "full" } }),
    "lined",
  );
  assert.equal(kind({ activity: "starting" }), "starting*");
  assert.equal(kind({ activity: "working" }), "running*");
  assert.equal(kind({ activity: "idle" }), "idle");
  assert.equal(kind({ stage: "delivered", activity: "stopped" }), "delivered");
  assert.equal(kind({ stage: "cancelled", activity: "working" }), "cancelled");
});

test("what needs the person, or stops the work, outranks the stage", () => {
  assert.equal(kind({ last_report: { state: "waiting", summary: "?", question: "Which?" } }), "waiting");
  assert.equal(kind({ activity: "waiting_for_approval" }), "waiting");
  assert.equal(kind({ stage: "queued", session_id: null, start_error: "no binary" }), "failed");
  assert.equal(kind({ stage: "queued", session_id: null, blocked: "base" }), "blocked");
  assert.equal(kind({ stall: { reason: "quiet" } }), "blocked");
  assert.equal(kind({ last_report: { state: "failed", summary: "x" } }), "blocked");
});

test("a handed-over ticket reads as in review while a review is due, and as the person's once it is not", () => {
  const review = status => ({ acceptance: [{ kind: "review", status, met: false }] });
  assert.equal(kind({ stage: "review", activity: "idle" }), "waiting");
  assert.equal(kind({ stage: "review", activity: "idle", ...review("pending") }), "review");
  assert.equal(kind({ stage: "review", activity: "idle", ...review("failed") }), "waiting");
  assert.equal(kind({ stage: "review", activity: "idle", verifier_activity: "working" }), "review*");
  // Only running checks left: under way, nobody's to act on.
  const check = status => ({ acceptance: [{ kind: "command", status, met: false }] });
  assert.equal(kind({ stage: "review", activity: "idle", ...check("running") }), "review*");
  assert.equal(kind({ stage: "review", activity: "idle", ...check("pending") }), "waiting");
  // Sent back to work by the brain: it is running again, not in review.
  assert.equal(kind({ stage: "review", activity: "working" }), "running*");
});

test("work after delivery is shown as running, or as waiting on an approval", () => {
  assert.equal(kind({ stage: "delivered", activity: "working" }), "running*");
  assert.equal(kind({ stage: "delivered", activity: "waiting_for_approval" }), "waiting");
});

test("every mark carries a label to say aloud", () => {
  for (const changes of [{}, { stage: "queued" }, { stage: "delivered" }, { stage: "cancelled" }]) {
    assert.ok(ticketBadge(ticket(changes)).labelKey);
  }
});
