import { test } from "node:test";
import assert from "node:assert/strict";
import { batchPlan, reachable } from "./orchestrator-batch.ts";

const ticket = (key, extra = {}) => ({
  id: key,
  key,
  provider: "codex",
  stage: "running",
  session_id: `s-${key}`,
  ...extra,
});
const plan = (action, tickets) => batchPlan(action, tickets).map(step => [step.ticket.key, step.call ?? step.skip]);

test("send addresses the ticket even when its worker is busy", () => {
  const tickets = [
    ticket("A", { activity: "idle" }),
    ticket("B", { activity: "running" }),
    ticket("C", { session_id: null }),
  ];
  assert.deepEqual(plan("send", tickets), [
    ["A", "message"],
    ["B", "message"],
    ["C", "no_session"],
  ]);
});

test("steer lets the server decide whether the current worker supports steering", () => {
  const tickets = [ticket("A", { activity: "running" }), ticket("G", { provider: "gemini", activity: "running" })];
  assert.deepEqual(plan("steer", tickets), [
    ["A", "steer"],
    ["G", "steer"],
  ]);
});

test("interrupt stops only what is running, approvals included", () => {
  const tickets = [ticket("A", { activity: "waiting_for_approval" }), ticket("B", { activity: "idle" })];
  assert.deepEqual(plan("interrupt", tickets), [
    ["A", "interrupt"],
    ["B", "idle"],
  ]);
});

test("only a ticket with a live worker can be selected", () => {
  assert.equal(reachable(ticket("A")), true);
  assert.equal(reachable(ticket("A", { session_id: null })), false);
  assert.equal(reachable(ticket("A", { stage: "delivered" })), false);
});

test("working activity can receive queued messages, steer and interrupt", () => {
  const tickets = [ticket("A", { activity: "working" }), ticket("B", { activity: "idle" })];
  assert.deepEqual(plan("send", tickets), [
    ["A", "message"],
    ["B", "message"],
  ]);
  assert.deepEqual(
    plan("steer", tickets).map(row => row[1]),
    ["steer", "steer"],
  );
  assert.deepEqual(
    plan("interrupt", tickets).map(row => row[1]),
    ["interrupt", "idle"],
  );
});
