import { test } from "node:test";
import assert from "node:assert/strict";
import {
  acceptanceDetail,
  acceptanceStatus,
  acceptanceSummary,
  attention,
  conditionJudge,
  counts,
  hasAutoChecks,
  hasFailedChecks,
  isAcceptanceRunning,
  segments,
  since,
  superAgentSessionIds,
  ticketAttention,
  ticketCheckout,
  ticketFileReference,
  ticketOrder,
  unmetConditions,
} from "./orchestrator.ts";

const requirement = (status, id = "r1") => ({
  id,
  brain_session_id: "b",
  title: `Req ${id}`,
  goal: "",
  priority: 0,
  status,
  acceptance: [],
  created_at: "",
  updated_at: "",
});
const ticket = (key, stage, extra = {}) => ({
  id: key,
  requirement_id: "r1",
  key,
  title: key,
  task: "",
  deliverable: "code",
  stage,
  provider: "codex",
  endpoint_id: null,
  model: null,
  isolated: true,
  scope: [],
  depends_on: [],
  depends_on_keys: [],
  acceptance: [],
  session_id: null,
  created_by: "brain",
  created_at: "",
  updated_at: "",
  start_error: null,
  ...extra,
});
const report = (state, summary, question) => ({ id: 1, state, summary, question, created_at: "" });
const progress = (stages, tickets) => ({
  tickets,
  delivered: stages.delivered ?? 0,
  stages,
  estimate: 0,
  critical_path: [],
  off_path: [],
  acceptance: { met: 0, total: 0 },
  requirement_acceptance: { met: 0, total: 0 },
});

test("what a ticket needs from the person follows its stage and its last report", () => {
  assert.equal(ticketAttention(ticket("A", "queued", { start_error: "no endpoint" })).kind, "start_failed");
  assert.equal(ticketAttention(ticket("A", "queued")), undefined);
  assert.deepEqual(ticketAttention(ticket("A", "review", { last_report: report("ready", "Done") })), {
    kind: "ready",
    text: "Done",
  });
  assert.deepEqual(ticketAttention(ticket("A", "running", { last_report: report("waiting", "Stuck", "Which key?") })), {
    kind: "question",
    text: "Which key?",
  });
  assert.equal(ticketAttention(ticket("A", "running", { activity: "waiting_for_approval" })).kind, "approval");
  assert.equal(ticketAttention(ticket("A", "running", { last_report: report("failed", "No") })).kind, "stuck");
  assert.equal(ticketAttention(ticket("A", "running", { unreported: true })).kind, "unreported");
  assert.equal(ticketAttention(ticket("A", "running", { last_report: report("progress", "Going") })), undefined);
  assert.equal(ticketAttention(ticket("A", "delivered", { unreported: true })), undefined);
});

test("the attention bar puts failures and questions before plans and finished work", () => {
  const views = [
    {
      requirement: requirement("active"),
      tickets: [
        ticket("A", "review", { last_report: report("ready", "Done") }),
        ticket("B", "running", { last_report: report("waiting", "?", "Which?") }),
        ticket("C", "queued", { start_error: "no endpoint" }),
      ],
      progress: progress({ review: 1, running: 1, queued: 1 }, 3),
    },
    { requirement: requirement("draft", "r2"), tickets: [ticket("D", "draft")], progress: progress({ draft: 1 }, 1) },
    { requirement: requirement("done", "r3"), tickets: [], progress: progress({}, 0) },
  ];
  assert.deepEqual(
    attention(views).map(item => [item.kind, item.ticket?.key ?? item.requirement.id]),
    [
      ["start_failed", "C"],
      ["question", "B"],
      ["plan", "r2"],
      ["ready", "A"],
    ],
  );
  assert.deepEqual(counts(views[0]), { running: 1, waiting: 3 });
  assert.deepEqual(counts(views[1]), { running: 0, waiting: 1 });
  assert.deepEqual(
    ticketOrder(views[0].tickets).map(item => item.key),
    ["C", "B", "A"],
  );
});

test("the bar shows each stage's share, drafts with the queued", () => {
  assert.deepEqual(segments(progress({ delivered: 1, running: 1, draft: 2 }, 4)), [
    { stage: "delivered", count: 1, share: 0.25 },
    { stage: "running", count: 1, share: 0.25 },
    { stage: "queued", count: 2, share: 0.5 },
  ]);
  assert.deepEqual(segments(progress({}, 0)), []);
});

test("since is short enough for a column", () => {
  const now = Date.parse("2026-12-02T10:00:00Z");
  assert.equal(since("2026-12-02T09:59:30Z", now), "30s");
  assert.equal(since("2026-12-02T09:57:00Z", now), "3m");
  assert.equal(since("2026-12-02T07:00:00Z", now), "3h");
  assert.equal(since("2026-11-30T10:00:00Z", now), "2d");
  assert.equal(since(null, now), "");
});

test("the super agent's own sessions are its brains and their workers", () => {
  const brain = (id, workers) => ({
    session: { id },
    running: 0,
    waiting: 0,
    requirements: [],
    worker_session_ids: workers,
  });
  assert.deepEqual(superAgentSessionIds([brain("b1", ["w1", "w2"]), brain("b2", [])]), ["b1", "w1", "w2", "b2"]);
});

test("relative file paths in worker reports and tickets resolve against the worker's worktree", () => {
  const sessions = [
    { id: "w1", checkout_path: "/work/app.worktrees/ticket-a" },
    { id: "w2", checkout_path: null },
  ];
  assert.equal(
    ticketCheckout(ticket("A", "running", { session_id: "w1" }), sessions, undefined, "/work/app.worktrees/brain"),
    "/work/app.worktrees/ticket-a",
  );
  // A non-isolated worker runs in the workspace directory, not the brain's worktree.
  assert.equal(
    ticketCheckout(ticket("B", "running", { session_id: "w2" }), sessions, undefined, "/work/app.worktrees/brain"),
    null,
  );
  // An archived or not-yet-polled worker still carries its worktree from the ledger view.
  assert.equal(
    ticketCheckout(
      ticket("C", "review", { session_id: "w3", checkout_path: "/work/app.worktrees/ticket-c" }),
      sessions,
      undefined,
      null,
    ),
    "/work/app.worktrees/ticket-c",
  );
  // A historical report batch keeps the worktree even if the ticket is no longer in views.
  assert.equal(ticketCheckout(undefined, sessions, "/work/app.worktrees/old", null), "/work/app.worktrees/old");
  // Before a ticket has a worker, fall back to the brain's checkout.
  assert.equal(
    ticketCheckout(ticket("D", "draft"), sessions, undefined, "/work/app.worktrees/brain"),
    "/work/app.worktrees/brain",
  );
  assert.deepEqual(
    ticketFileReference({ path: "src/main.rs", line: 42 }, ticket("A", "review", { session_id: "w1" }), sessions, {
      fallbackCheckout: null,
      fallbackSession: "brain",
    }),
    {
      path: "src/main.rs",
      line: 42,
      checkout: "/work/app.worktrees/ticket-a",
      session: "w1",
    },
  );
  assert.deepEqual(
    ticketFileReference({ path: "docs/story.md" }, undefined, sessions, {
      reportCheckout: "/work/app.worktrees/story",
      fallbackCheckout: null,
      fallbackSession: "brain",
    }),
    {
      path: "docs/story.md",
      checkout: "/work/app.worktrees/story",
      session: "brain",
    },
  );
});

test("acceptance status classifies pending, running, passed, failed and legacy met rows", () => {
  assert.equal(acceptanceStatus({ label: "Tests", kind: "command", run: "cargo test", met: false }), "pending");
  assert.equal(
    acceptanceStatus({ label: "Tests", kind: "command", run: "cargo test", met: false, status: "running" }),
    "running",
  );
  assert.equal(
    acceptanceStatus({ label: "Tests", kind: "command", run: "cargo test", met: false, status: "failed" }),
    "failed",
  );
  assert.equal(acceptanceStatus({ label: "Legacy", kind: "person", met: true }), "passed");
  assert.equal(
    acceptanceStatus({ label: "Override", kind: "command", run: "false", met: true, status: "failed", manual: true }),
    "passed",
  );
  assert.equal(
    acceptanceStatus({ label: "Rerun", kind: "command", run: "cargo test", met: true, status: "running" }),
    "running",
  );
});

test("acceptance summary, unmet list, auto checks and detail helpers classify mixed conditions", () => {
  const conditions = [
    {
      label: "Tests pass",
      kind: "command",
      run: "cargo test",
      met: false,
      status: "failed",
      output: "assertion failed",
    },
    { label: "Docs exist", kind: "file", path: "docs/api.md", met: true, status: "passed" },
    { label: "Lint", kind: "command", run: "cargo clippy", met: false, status: "running" },
    { label: "Peer review", kind: "review", met: false, status: "pending" },
    { label: "Sign off", kind: "person", met: true, status: "passed" },
  ];
  assert.equal(hasAutoChecks(conditions), true);
  assert.equal(hasAutoChecks([{ label: "Sign off", kind: "person", met: false }]), false);
  assert.equal(isAcceptanceRunning(conditions), true);
  assert.equal(hasFailedChecks(conditions), true);
  assert.deepEqual(
    unmetConditions(conditions).map(entry => [entry.index, entry.condition.label, entry.status]),
    [
      [0, "Tests pass", "failed"],
      [2, "Lint", "running"],
      [3, "Peer review", "pending"],
    ],
  );
  const summary = acceptanceSummary(conditions);
  assert.equal(summary.met, 2);
  assert.equal(summary.total, 5);
  assert.equal(summary.failed, 1);
  assert.equal(summary.running, 1);
  assert.equal(summary.pending, 1);
  assert.equal(summary.blocking.length, 3);
  assert.equal(acceptanceDetail(conditions[0]), "cargo test");
  assert.equal(acceptanceDetail(conditions[1]), "docs/api.md");
  assert.equal(acceptanceDetail(conditions[3]), "");
});

test("each condition says who decided it, and a wrapped command shows what ran", () => {
  const verified = { label: "Review", kind: "review", met: true, status: "passed", judged_by: "verifier" };
  assert.equal(conditionJudge(verified), "verifier");
  assert.equal(conditionJudge({ label: "Review", kind: "review", met: false }), null);
  // Rows from before the server named the judge.
  assert.equal(conditionJudge({ label: "Tests", kind: "command", run: "x", met: true, status: "passed" }), "tendly");
  assert.equal(conditionJudge({ label: "Tests", kind: "command", run: "x", met: false, status: "failed" }), "tendly");
  assert.equal(conditionJudge({ label: "Tests", kind: "command", run: "x", met: false, status: "running" }), null);
  assert.equal(conditionJudge({ label: "Tests", kind: "command", run: "x", met: true, manual: true }), "person");
  assert.equal(conditionJudge({ label: "Signoff", kind: "person", met: true }), "person");
  const wrapped = { label: "Tests", kind: "command", run: "pnpm test", run_as: "corepack pnpm test", met: true };
  assert.equal(acceptanceDetail(wrapped), "corepack pnpm test");
});
