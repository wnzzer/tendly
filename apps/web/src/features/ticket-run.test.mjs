import test from "node:test";
import assert from "node:assert/strict";
import { elapsedText, formatTokens, ticketRun, ticketTokensText } from "./ticket-run.ts";

const ticket = changes => ({ stage: "running", session_id: "s1", activity: "working", ...changes });

test("token counts read at a glance and a missing one is never a number", () => {
  assert.equal(formatTokens(0), "0");
  assert.equal(formatTokens(842), "842");
  assert.equal(formatTokens(1234), "1.2k");
  assert.equal(formatTokens(12_400), "12k");
  assert.equal(formatTokens(999_700), "1M");
  assert.equal(formatTokens(2_450_000), "2.5M");
  assert.equal(formatTokens(Number.NaN), "—");
});

test("elapsed time is seconds, then minutes, then hours", () => {
  assert.equal(elapsedText(45_000), "45s");
  assert.equal(elapsedText(192_000), "3m 12s");
  assert.equal(elapsedText(3_900_000), "1h 05m");
  assert.equal(elapsedText(-5), "0s");
});

test("a worker's turn shows its start and the tool's name, and only for a ticket in flight", () => {
  const at = "2026-12-05T10:00:00Z";
  assert.deepEqual(ticketRun(ticket({ run: { turn_started_at: at, tool: "Bash" } })), {
    kind: "working",
    tool: "Bash",
    since: Date.parse(at),
  });
  assert.equal(ticketRun(ticket({ run: null }))?.since, undefined);
  assert.equal(ticketRun(ticket({ activity: "idle" }))?.kind, "idle");
  assert.equal(ticketRun(ticket({ activity: "waiting_for_approval" }))?.kind, "approval");
  assert.equal(ticketRun(ticket({ activity: "stopped" }))?.kind, "stopped");
  assert.equal(ticketRun(ticket({ stage: "queued" })), undefined);
  assert.equal(ticketRun(ticket({ stage: "delivered" })), undefined);
  assert.equal(ticketRun(ticket({ session_id: null })), undefined);
});

test("tokens: a sum, a floor when a worker was not measured, and a dash when none was", () => {
  const tokens = changes => ({
    available: true,
    input: 100,
    output: 20,
    cached: 0,
    total: 120,
    sessions: 1,
    measured_sessions: 1,
    unmeasured: [],
    ...changes,
  });
  assert.equal(ticketTokensText(undefined), undefined);
  assert.deepEqual(ticketTokensText(tokens()), { text: "120", partial: false, reason: undefined });
  const skipped = [{ session_id: "t", provider: "codex", reason: "terminal_session" }];
  assert.deepEqual(ticketTokensText(tokens({ unmeasured: skipped, sessions: 2 })), {
    text: "120",
    partial: true,
    reason: "terminal_session",
  });
  assert.deepEqual(
    ticketTokensText(tokens({ available: false, total: 0, measured_sessions: 0, unmeasured: skipped })),
    {
      text: "—",
      partial: false,
      reason: "terminal_session",
    },
  );
});
