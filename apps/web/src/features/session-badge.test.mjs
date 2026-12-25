import test from "node:test";
import assert from "node:assert/strict";
import { STATE_LABEL, drawsMark, sessionBadge, sessionState, unmarkedLabel } from "./session-badge.ts";

const chat = (status, activity, changes = {}) => ({
  provider: "claude_code",
  interaction_mode: "structured",
  status,
  activity,
  ...changes,
});
const kind = (session, role) => {
  const badge = sessionBadge(session, role);
  return badge && `${badge.kind}${badge.live ? "*" : ""}`;
};

test("only a turn under way breathes; a client left open after it wears no mark", () => {
  assert.equal(kind(chat("running", "working")), "running*");
  assert.equal(kind(chat("running", "idle")), undefined);
  assert.equal(sessionState(chat("running", "idle")), "idle");
  // Its record says running, but the server has no client for it.
  assert.equal(kind(chat("running", "stopped")), undefined);
  // A server that does not say: nothing is claimed.
  assert.equal(kind(chat("running", undefined)), undefined);
});

test("waiting for you comes before anything else a live session is doing", () => {
  assert.equal(kind(chat("waiting", "working")), "waiting");
  // Whichever of the two is heard first.
  assert.equal(kind(chat("running", "waiting_for_approval")), "waiting");
  assert.equal(sessionBadge(chat("waiting", "waiting_for_approval")).labelKey, "Needs you");
});

test("starting turns, failed is marked, stopped is not, and neither is mistaken for the other", () => {
  assert.equal(kind(chat("starting", "stopped")), "starting*");
  assert.equal(kind(chat("running", "starting")), "starting*");
  assert.equal(kind(chat("failed", "stopped")), "failed");
  assert.equal(kind(chat("stopped", "stopped")), undefined);
  // News of the stop may come before the client is quite gone.
  assert.equal(sessionState(chat("stopped", "working")), "stopped");
});

test("a terminal is open or it is not: it is never said to be working", () => {
  for (const session of [
    chat("running", undefined, { provider: "terminal", interaction_mode: "pty" }),
    chat("running", undefined, { interaction_mode: "pty" }),
  ]) {
    assert.equal(sessionState(session), "open");
    assert.equal(kind(session), undefined);
  }
  assert.equal(kind(chat("failed", undefined, { provider: "terminal" })), "failed");
});

test("a reviewer uses the review mark while it reads, and says stopped and asleep", () => {
  assert.deepEqual(sessionBadge(chat("running", "working"), "reviewer"), {
    kind: "review",
    labelKey: "Under review",
    live: true,
  });
  assert.equal(kind(chat("running", "idle"), "reviewer"), undefined);
  assert.equal(kind(chat("waiting", "waiting_for_approval"), "reviewer"), "waiting");
  assert.equal(sessionBadge(chat("stopped", "stopped"), "reviewer").labelKey, "stopped");
  assert.equal(sessionBadge(chat("stopped", "stopped", { stop_reason: "Idle" }), "reviewer").labelKey, "Asleep");
  assert.equal(kind(chat("stopped", "stopped"), "worker"), undefined);
});

test("a session without a mark is told apart by its word, and one with a mark has no second", () => {
  assert.equal(unmarkedLabel(chat("running", "idle")), "Idle");
  assert.equal(unmarkedLabel(chat("stopped", "stopped")), "stopped");
  assert.equal(unmarkedLabel(chat("running", undefined, { provider: "terminal" })), "Terminal open");
  for (const session of [chat("running", "working"), chat("waiting", "working"), chat("failed", "stopped")])
    assert.equal(unmarkedLabel(session), undefined);
  assert.equal(unmarkedLabel(chat("stopped", "stopped"), "reviewer"), undefined);
});

test("every state has a word, and a ticket's idle worker is as unmarked as its session", () => {
  assert.equal(new Set(Object.values(STATE_LABEL)).size, 7);
  assert.equal(drawsMark("idle"), false);
  for (const drawn of ["running", "review", "waiting", "failed", "delivered"]) assert.equal(drawsMark(drawn), true);
});
