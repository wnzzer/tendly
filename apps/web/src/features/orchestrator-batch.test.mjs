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
const plan = (action, tickets) =>
  batchPlan(action, tickets).map(step => [step.ticket.key, step.call ?? step.skip, step.queued ?? false]);

test("send reaches idle workers only, and says which were busy", () => {
  const tickets = [
    ticket("A", { activity: "idle" }),
    ticket("B", { activity: "running" }),
    ticket("C", { session_id: null }),
  ];
  assert.deepEqual(plan("send", tickets), [
    ["A", "message", false],
    ["B", "busy", false],
    ["C", "no_session", false],
  ]);
});

test("steer reaches a running turn, Antigravity's too (agy joins the prompt to it)", () => {
  const tickets = [ticket("A", { activity: "running" }), ticket("G", { provider: "gemini", activity: "running" })];
  assert.deepEqual(plan("steer", tickets), [
    ["A", "steer", false],
    ["G", "steer", false],
  ]);
});

test("interrupt stops only what is running, approvals included", () => {
  const tickets = [ticket("A", { activity: "waiting_for_approval" }), ticket("B", { activity: "idle" })];
  assert.deepEqual(plan("interrupt", tickets), [
    ["A", "interrupt", false],
    ["B", "idle", false],
  ]);
});

test("only a ticket with a live worker can be selected", () => {
  assert.equal(reachable(ticket("A")), true);
  assert.equal(reachable(ticket("A", { session_id: null })), false);
  assert.equal(reachable(ticket("A", { stage: "delivered" })), false);
});

test("a worker the server calls working is in a turn: send waits, steer and interrupt reach it", () => {
  const tickets = [ticket("A", { activity: "working" }), ticket("B", { activity: "idle" })];
  assert.deepEqual(plan("send", tickets), [
    ["A", "busy", false],
    ["B", "message", false],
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
