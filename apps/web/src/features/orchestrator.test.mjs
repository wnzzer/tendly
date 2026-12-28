import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  acceptanceDetail,
  acceptanceStatus,
  acceptanceHint,
  acceptanceSummary,
  settleQuestion,
  isPillAction,
  attention,
  attentionLine,
  fixable,
  stallDetail,
  conditionJudge,
  counts,
  hasAutoChecks,
  hasFailedChecks,
  idleStopLine,
  isAcceptanceRunning,
  latestReviewBudget,
  requirementSummary,
  reviewBudgetSummary,
  reviewDeferredText,
  segments,
  since,
  superAgentSessionIds,
  nativeChatActivity,
  nativeChatDetail,
  nativeChats,
  oneLine,
  ticketAttention,
  ticketAcceptanceActions,
  ticketRowActions,
  settleNotes,
  swapDefault,
  swapDestinations,
  requirementCancellable,
  requirementRowActions,
  ticketNote,
  waitingText,
  stageAtWork,
  ticketStatus,
  ticketStatusBrief,
  ticketStatusText,
  workerAsleep,
  ticketCheckout,
  ticketFileReference,
  ticketOrder,
  ticketActivityAt,
  ticketRank,
  finishedDay,
  finishedOrder,
  finishedSections,
  FINISHED_PAGE,
  requirementFinishedAt,
  unmetConditions,
} from "./orchestrator.ts";
import { zhCN } from "../i18n/index.ts";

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
  // Once answered (by the person, the brain or its automatic check) the worker goes on: nothing to do.
  const answered = {
    ...report("waiting", "Stuck", "Push?"),
    ask: { report_id: 1, options: [], answer: { by: "auto", text: "", at: "" } },
  };
  assert.equal(ticketAttention(ticket("A", "running", { last_report: answered })), undefined);
  const watching = { ...report("waiting", "Stuck", "Push?"), ask: { report_id: 1, options: ["Done"], answer: null } };
  assert.equal(ticketAttention(ticket("A", "running", { last_report: watching })).kind, "question");
  assert.equal(ticketAttention(ticket("A", "running", { activity: "waiting_for_approval" })).kind, "approval");
  assert.equal(ticketAttention(ticket("A", "running", { last_report: report("failed", "No") })).kind, "stuck");
  // A worker out of quota is held up, whatever it said last.
  assert.deepEqual(
    ticketAttention(
      ticket("A", "running", {
        last_report: report("progress", "Going"),
        stall: { kind: "quota", reason: "Gemini 额度用尽，3h51m 后重置", session_id: "w", since: "" },
      }),
    ),
    { kind: "stuck", text: "Gemini 额度用尽，3h51m 后重置" },
  );
  // Reminded and still silent: held up, and the row offers to adopt its last reply as the report.
  const silent = ticket("A", "running", {
    unreported: true,
    stall: { kind: "unreported", reason: "X 已空闲但未汇报", session_id: "w", since: "" },
  });
  assert.equal(ticketAttention(silent).kind, "stuck");
  assert.equal(ticketRowActions(silent, { session: true }).primary.id, "adopt");
  // A turn that ended without a report is not the person's to handle: Tendly reminds the worker.
  assert.equal(ticketAttention(ticket("A", "running", { unreported: true })), undefined);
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
  // All three wait for the person and none has a time: the server's order stands.
  assert.deepEqual(
    ticketOrder(views[0].tickets).map(item => item.key),
    ["A", "B", "C"],
  );
});

test("tickets sort by how much they need the person, then by their latest activity", () => {
  const at = minute => `2026-12-10T10:${String(minute).padStart(2, "0")}:00Z`;
  const tickets = [
    ticket("DONE", "delivered", { updated_at: at(59) }),
    ticket("CANCEL", "cancelled", { updated_at: at(58) }),
    ticket("Q-OLD", "queued", { updated_at: at(1) }),
    ticket("RUN", "running", { activity: "working", updated_at: at(10) }),
    ticket("Q-NEW", "queued", { updated_at: at(40) }),
    ticket("ASK", "running", { last_report: { ...report("waiting", "?", "Which?"), created_at: at(5) } }),
    ticket("READY", "review", { updated_at: at(20), last_report: report("ready", "Done") }),
    ticket("BLOCKED", "queued", { start_error: "no endpoint", updated_at: at(2) }),
    ticket("FIX", "draft", { kind: "fix", updated_at: at(3) }),
    ticket("RUN-NEW", "running", { activity: "working", run: { turn_started_at: at(50), tool: null } }),
  ];
  assert.deepEqual(
    tickets.map(item => [item.key, ticketRank(item)]),
    [
      ["DONE", "ended"],
      ["CANCEL", "ended"],
      ["Q-OLD", "queued"],
      ["RUN", "active"],
      ["Q-NEW", "queued"],
      ["ASK", "attention"],
      ["READY", "attention"],
      ["BLOCKED", "attention"],
      ["FIX", "attention"],
      ["RUN-NEW", "active"],
    ],
  );
  assert.deepEqual(
    ticketOrder(tickets).map(item => item.key),
    ["READY", "ASK", "FIX", "BLOCKED", "RUN-NEW", "RUN", "Q-NEW", "Q-OLD", "DONE", "CANCEL"],
  );
  assert.equal(ticketActivityAt(ticket("X", "queued")), 0, "no time at all reads as the oldest");
});

test("a delivered ticket still being reviewed or asking for approval is not over yet", () => {
  const approval = { id: "p1", title: "Run a command", tool: "Bash", created_at: "" };
  assert.equal(ticketRank(ticket("A", "delivered", { approvals: [approval] })), "attention");
  assert.equal(ticketRank(ticket("B", "delivered", { activity: "working" })), "active");
  assert.equal(ticketRank(ticket("C", "delivered")), "ended");
});

test("finished requirements list the most recently finished first", () => {
  const at = minute => `2026-12-10T10:${String(minute).padStart(2, "0")}:00Z`;
  const view = (id, status, updated, tickets = []) => ({
    requirement: { ...requirement(status, id), updated_at: updated },
    tickets,
    progress: progress({}, tickets.length),
  });
  // The server's order: priority, then the oldest first.
  const views = [
    view("old-done", "done", at(5), [ticket("A", "delivered", { updated_at: at(4) })]),
    view("cancelled", "cancelled", at(30)),
    // A later ticket update (a worker put to sleep) does not move a done requirement.
    view("new-done", "done", at(50), [ticket("B", "delivered", { updated_at: at(59) })]),
    // Still active, every ticket cancelled: it finished with its last ticket.
    view("all-cancelled", "active", at(1), [ticket("C", "cancelled", { updated_at: at(40) })]),
    view("unknown", "done", ""),
    view("mid-done", "done", at(20)),
  ];
  assert.deepEqual(
    views.map(item => requirementFinishedAt(item)),
    [at(5), at(30), at(50), at(40), null, at(20)].map(time => (time ? Date.parse(time) : 0)),
  );
  assert.deepEqual(
    finishedOrder(views).map(item => item.requirement.id),
    ["new-done", "all-cancelled", "cancelled", "mid-done", "old-done", "unknown"],
  );
});

test("the finished list shows a page at a time, under today, yesterday and earlier", () => {
  const now = new Date(2026, 11, 10, 15, 0).getTime();
  const local = (day, hour) => new Date(2026, 11, day, hour, 0).toISOString();
  assert.equal(finishedDay(new Date(2026, 11, 10, 0, 0).getTime(), now), "today");
  assert.equal(finishedDay(new Date(2026, 11, 9, 23, 59).getTime(), now), "yesterday");
  assert.equal(finishedDay(new Date(2026, 11, 9, 0, 0).getTime(), now), "yesterday");
  assert.equal(finishedDay(new Date(2026, 11, 8, 23, 59).getTime(), now), "earlier");
  assert.equal(finishedDay(0, now), "earlier", "no time at all is earlier");
  const view = (id, updated) => ({
    requirement: { ...requirement("done", id), updated_at: updated },
    tickets: [],
    progress: progress({}, 0),
  });
  const views = [
    view("d8", local(8, 9)),
    view("t1", local(10, 9)),
    view("y1", local(9, 20)),
    view("t2", local(10, 14)),
    view("d5", local(5, 9)),
    view("y2", local(9, 1)),
  ];
  const shape = ({ sections, hidden }) => [sections.map(s => [s.day, s.items.map(i => i.view.requirement.id)]), hidden];
  assert.deepEqual(shape(finishedSections(views, 4, now)), [
    [
      ["today", ["t2", "t1"]],
      ["yesterday", ["y1", "y2"]],
    ],
    2,
  ]);
  assert.deepEqual(shape(finishedSections(views, 10, now)), [
    [
      ["today", ["t2", "t1"]],
      ["yesterday", ["y1", "y2"]],
      ["earlier", ["d8", "d5"]],
    ],
    0,
  ]);
  assert.deepEqual(shape(finishedSections([], 8, now)), [[], 0]);
  // By default the first ten show, and "Show more" brings ten more.
  assert.equal(FINISHED_PAGE, 10);
  const many = Array.from({ length: 23 }, (_, n) => view(`m${n}`, local(1 + (n % 9), n % 24)));
  const first = finishedSections(many, undefined, now);
  assert.equal(first.sections.flatMap(s => s.items).length, 10);
  assert.equal(first.hidden, 13);
  assert.equal(finishedSections(many, FINISHED_PAGE * 2, now).hidden, 3);
  const listed = finishedSections(many, 100, now).sections.flatMap(s => s.items.map(i => i.at));
  assert.deepEqual(
    listed,
    [...listed].sort((a, b) => b - a),
    "the latest first, across the days",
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

const formatWith =
  (dict = {}) =>
  (key, values = {}) =>
    (dict[key] ?? key).replace(/\{(\w+)\}/g, (_, name) => String(values[name] ?? ""));

test("requirementSummary covers 0, 1, and multiple open requirements including drafts", () => {
  const tEn = formatWith();
  const tZh = formatWith(zhCN);

  // 0 open requirements
  const empty = requirementSummary([], tEn);
  assert.equal(empty.count, 0);
  assert.equal(empty.label, "No open requirements");
  assert.equal(empty.detail, "");
  assert.equal(empty.estimate, null);
  assert.deepEqual(empty.segments, []);
  assert.equal(requirementSummary([], tZh).label, "暂无进行中的需求");

  // 1 active requirement
  const singleActive = {
    requirement: { ...requirement("active", "r1"), title: "Onboarding flow" },
    tickets: [ticket("A", "delivered"), ticket("B", "running")],
    progress: { ...progress({ delivered: 1, running: 1 }, 2), estimate: 0.55 },
  };
  const oneActive = requirementSummary([singleActive], tEn);
  assert.equal(oneActive.count, 1);
  assert.equal(oneActive.active, 1);
  assert.equal(oneActive.draft, 0);
  assert.equal(oneActive.label, "Onboarding flow");
  assert.equal(oneActive.detail, "55%");
  assert.equal(oneActive.estimate, 0.55);
  assert.equal(oneActive.segments.length, 2);

  // 1 draft requirement
  const singleDraft = {
    requirement: { ...requirement("draft", "r2"), title: "Points discount" },
    tickets: [ticket("C", "draft")],
    progress: progress({ draft: 1 }, 1),
  };
  const oneDraft = requirementSummary([singleDraft], tZh);
  assert.equal(oneDraft.count, 1);
  assert.equal(oneDraft.active, 0);
  assert.equal(oneDraft.draft, 1);
  assert.equal(oneDraft.label, "Points discount");
  assert.equal(oneDraft.detail, "草稿");
  assert.equal(oneDraft.estimate, null);

  // Multiple requirements: 2 active + 1 draft
  const secondActive = {
    requirement: { ...requirement("active", "r3"), title: "IP library sync" },
    tickets: [ticket("D", "delivered"), ticket("E", "queued")],
    progress: { ...progress({ delivered: 1, queued: 1 }, 2), estimate: 0.45 },
  };
  const mixedEn = requirementSummary([singleActive, secondActive, singleDraft], tEn);
  assert.equal(mixedEn.count, 3);
  assert.equal(mixedEn.active, 2);
  assert.equal(mixedEn.draft, 1);
  assert.equal(mixedEn.label, "3 requirements · 2 in progress · 1 draft");
  assert.equal(mixedEn.detail, "50%");
  assert.equal(
    requirementSummary([singleActive, secondActive, singleDraft], tZh).label,
    "3 个需求 · 2 进行中 · 1 草稿",
  );

  // Multiple draft-only requirements
  const secondDraft = {
    requirement: { ...requirement("draft", "r4"), title: "Second draft" },
    tickets: [ticket("F", "draft")],
    progress: progress({ draft: 1 }, 1),
  };
  const draftsOnly = requirementSummary([singleDraft, secondDraft], tZh);
  assert.equal(draftsOnly.label, "2 个需求 · 2 草稿");
  assert.equal(draftsOnly.detail, "");
  assert.equal(draftsOnly.estimate, null);
});

test("work to accept shows the summary it was handed over with, not a later progress report", () => {
  const handed = ticket("A", "review", {
    delivery_report: report("ready", "Shipped the layout.\n\nAll five screenshots match."),
    last_report: report("progress", "Looking at a follow-up"),
  });
  assert.deepEqual(ticketAttention(handed), {
    kind: "ready",
    text: "Shipped the layout.\n\nAll five screenshots match.",
  });
  assert.equal(ticketNote(handed), "Shipped the layout. All five screenshots match.");
  // Older servers send no delivery report: the last one stands in.
  assert.equal(ticketAttention(ticket("B", "review", { last_report: report("ready", "Done") })).text, "Done");
});

test("a ticket sent back to work after handing over reads as running, not as waiting for review", () => {
  const back = ticket("A", "review", { activity: "working", delivery_report: report("ready", "Done") });
  assert.equal(ticketAttention(back), undefined);
  assert.deepEqual(ticketStatus(back), { tone: "run", label: "Running", waiting: false, running: true });
  const views = [{ requirement: requirement("active"), tickets: [back], progress: progress({ review: 1 }, 1) }];
  assert.equal(attention(views).length, 0);
});

test("a row tells a review short and keeps the sentence for the hover and the details", () => {
  const now = Date.parse("2026-12-06T12:00:00Z");
  const zh = (source, values = {}) =>
    (zhCN[source] ?? source).replace(/\{(\w+)\}/g, (whole, name) => values[name] ?? whole);
  const en = (source, values = {}) => source.replace(/\{(\w+)\}/g, (whole, name) => values[name] ?? whole);
  const round = { session_id: "v", verdict: "blocking", summary: "", issues: ["x"], at: "" };
  const reviewing = (minutes, rounds, extra = {}) =>
    ticket("A", "review", {
      acceptance: [
        {
          kind: "review",
          label: "Cross-review",
          met: false,
          status: "running",
          checked_at: new Date(now - minutes * 60000).toISOString(),
          review_retry: { rounds },
        },
      ],
      ...extra,
    });

  // Round 2, seven minutes in, the report already accepted: what the narrow column cut off.
  const accepted = reviewing(7, [round], { review_report_confirmed: true });
  assert.equal(ticketStatusText(accepted, zh, now), "已认可·等复审 · 复审中 · 第 2 轮 · 已 7 分钟");
  assert.deepEqual(ticketStatusBrief(accepted, zh, now), {
    text: "复审 2 · 7m",
    full: "已认可·等复审 · 复审中 · 第 2 轮 · 已 7 分钟",
    accepted: true,
    review: true,
  });
  // Not yet accepted: no mark; past the hour the time is still two units at most.
  const first = ticketStatusBrief(reviewing(65, []), en, now);
  assert.deepEqual(first, {
    text: "Review 1 · 1h 5m",
    full: "Reviewing · Round 1 · 65 min",
    accepted: false,
    review: true,
  });
  assert.equal(ticketStatusBrief(reviewing(0, []), en, now).text, "Review 1 · 0m");

  const blocked = ticket("B", "review", {
    acceptance: [
      {
        kind: "review",
        label: "Cross-review",
        met: false,
        status: "failed",
        review_retry: { rounds: [round, round], repair_stopped: "limit" },
      },
    ],
  });
  assert.equal(ticketStatus(blocked).label, "Review blocked");
  assert.deepEqual(ticketStatusBrief(blocked, zh, now), {
    text: "复审 2 阻塞",
    full: "复审第 2 轮仍阻塞",
    accepted: false,
    review: true,
  });

  // Every other state is the same word in the row as in the details.
  for (const other of [ticket("C", "queued"), ticket("D", "delivered"), ticket("E", "running", { session_id: "s" })]) {
    const brief = ticketStatusBrief(other, zh, now);
    assert.equal(brief.text, ticketStatusText(other, zh, now));
    assert.equal(brief.text, brief.full);
    assert.equal(brief.review, false);
  }
});

test("ticket status: only what the person must act on waits; quiet states stay quiet", () => {
  const status = (stage, extra) => {
    const { tone, label, waiting, running } = ticketStatus(ticket("A", stage, extra));
    return [tone, label, waiting, running];
  };
  assert.deepEqual(status("review", { activity: "idle" }), ["wait", "Waiting for your review", true, false]);
  assert.deepEqual(status("queued", { start_error: "no endpoint" }), ["danger", "Could not start", true, false]);
  assert.deepEqual(status("running", { last_report: report("waiting", "?", "Which?") }), [
    "ask",
    "Waiting for your answer",
    true,
    false,
  ]);
  assert.deepEqual(status("running", { last_report: report("blocked", "No key") }), ["danger", "Stuck", true, false]);
  assert.deepEqual(status("running", { stall: { kind: "exited", reason: "gone" } }), [
    "danger",
    "Stuck (worker exited)",
    true,
    false,
  ]);
  assert.deepEqual(status("running", { activity: "working" }), ["run", "Running", false, true]);
  // Between turns without a report: idle and quiet, not amber, not in "for you".
  assert.deepEqual(status("running", { unreported: true, activity: "idle" }), [
    "idle",
    "Idle, no report",
    false,
    false,
  ]);
  // Working again after a silent turn: running.
  assert.deepEqual(status("running", { unreported: true, activity: "working" }), ["run", "Running", false, true]);
  assert.deepEqual(status("queued"), ["idle", "Queued", false, false]);
  assert.deepEqual(status("delivered"), ["ok", "Delivered", false, false]);
});

test("post-delivery work is visible and interruptible without reopening the ticket", () => {
  for (const activity of ["starting", "working", "waiting_for_approval"]) {
    const delivered = ticket("A", "delivered", { activity, session_id: "worker" });
    assert.deepEqual(ticketStatus(delivered), {
      tone: "run",
      label: "Working after delivery",
      waiting: activity === "waiting_for_approval",
      running: true,
    });
    const actions = ticketRowActions(delivered, { session: true });
    assert.equal(
      actions.menu.some(action => action.id === "interrupt"),
      activity !== "starting",
    );
    assert.equal(actions.primary?.id ?? actions.menu[0]?.id, "open");
  }
  const idle = ticket("A", "delivered", { activity: "idle", session_id: "worker" });
  assert.equal(ticketStatus(idle).label, "Delivered");
  assert.deepEqual(
    ticketRowActions(idle, { session: true }).menu.map(action => action.id),
    ["open"],
  );
});

test("approval after delivery appears in attention and the waiting filter for a finished requirement", () => {
  const approvals = [{ title: "Confirm follow-up" }];
  const pending = ticket("A", "delivered", { activity: "idle", approvals });
  const idle = ticket("B", "delivered", { activity: "idle" });
  const view = {
    requirement: requirement("done"),
    tickets: [idle, pending],
    progress: progress({ delivered: 2 }, 2),
  };
  assert.deepEqual(
    attention([view]).map(item => [item.kind, item.ticket.key, item.text]),
    [["approval", "A", "Confirm follow-up"]],
  );
  assert.deepEqual(
    view.tickets.filter(ticket => ticketStatus(ticket).waiting),
    [pending],
  );
  assert.equal(counts(view).waiting, 1);
});

test("a summary folds to one line", () => {
  assert.equal(oneLine("  a\n\n b\tc  "), "a b c");
  assert.equal(oneLine(null), "");
  assert.equal(ticketNote(ticket("A", "queued", { start_error: "no\nendpoint" })), "no endpoint");
  assert.equal(ticketNote(ticket("A", "running", { last_report: report("progress", "Going\non") })), "Going on");
});

test("automatic failover waiting keeps its reason visible without asking the person to act", () => {
  const waiting = ticket("A", "running", {
    stall: { kind: "rate_limit", reason: "Primary was rate limited", pending_failover: true },
    blocked: "Backup is at its concurrency limit",
  });
  assert.equal(ticketStatus(waiting).label, "Waiting for a backup endpoint");
  assert.equal(ticketStatus(waiting).running, false);
  assert.equal(ticketAttention(waiting), undefined);
  assert.equal(ticketNote(waiting), "Primary was rate limited Backup is at its concurrency limit");
  assert.equal(ticketRowActions(waiting, { session: true }).primary, undefined);
});

test("the stage bar is lit only while a running ticket is at work", () => {
  const held = key =>
    ticket(key, "running", {
      stall: { kind: "rate_limit", reason: "Primary was rate limited", pending_failover: true },
    });
  assert.equal(stageAtWork([held("A"), held("B")]), false);
  // One goes on again.
  assert.equal(stageAtWork([held("A"), ticket("B", "running")]), true);
  // The last one stops, and other stages do not light the running one.
  assert.equal(stageAtWork([held("A"), ticket("B", "delivered"), ticket("C", "queued")]), false);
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

test("ticket acceptance routes row clicks to details while any condition is unmet", () => {
  for (const stage of ["draft", "queued", "running", "delivered", "cancelled"]) {
    assert.equal(ticketAcceptanceActions(ticket("A", stage)), undefined);
  }
  assert.equal(ticketAcceptanceActions(ticket("A", "review", { activity: "working" })), undefined);
  assert.deepEqual(ticketAcceptanceActions(ticket("A", "review")), { row: "accept", force: false });
  for (const [kind, status] of [
    ["command", "failed"],
    ["command", "running"],
    ["command", "pending"],
    ["person", "pending"],
  ]) {
    const acceptance = [{ kind, status, met: false }];
    assert.deepEqual(ticketAcceptanceActions(ticket("A", "review", { acceptance })), {
      row: "details",
      // The person's own confirmation is given by accepting: nothing to override.
      force: kind !== "person",
    });
  }
  const acceptance = [{ kind: "person", met: true }];
  assert.deepEqual(ticketAcceptanceActions(ticket("A", "review", { acceptance })), {
    row: "accept",
    force: false,
  });
});

test("work whose running checks are all that is left waits for nobody", () => {
  const check = (status, extra) => ({ label: "Tests", kind: "command", status, met: status === "passed", ...extra });
  const person = met => ({ label: "Read", kind: "person", met, status: met ? "passed" : "pending" });
  const review = (status, extra) => ({ label: "Cross-review", kind: "review", status, met: false, ...extra });
  const at = (acceptance, extra) => ticket("A", "review", { activity: "idle", session_id: "s", acceptance, ...extra });
  const settle = { action: "settle", confirm: false };
  const ids = item => {
    const { primary, menu } = ticketRowActions(item, { session: true });
    return [primary?.id, ...menu.map(action => action.id)];
  };

  for (const acceptance of [
    [check("running"), check("running"), check("running")],
    [check("passed"), check("running")],
    // The person has confirmed theirs already.
    [person(true), check("running")],
    // A review that is still to begin follows by itself.
    [check("running"), review("pending")],
  ]) {
    const item = at(acceptance, { settle });
    const view = { requirement: requirement("active"), tickets: [item], progress: progress({ review: 1 }, 1) };
    assert.equal(ticketAttention(item), undefined);
    assert.deepEqual(ticketStatus(item), { tone: "run", label: "Running checks", waiting: false, running: true });
    assert.deepEqual(attention([view]), []);
    assert.equal(counts(view).waiting, 0);
    // Nothing to press but what was behind the menu before.
    assert.deepEqual(ids(item), ["conditions", "settle", "recheck", "force", "message", "cancel"]);
    assert.equal(isPillAction(ticketRowActions(item, { session: true }).primary), false);
    assert.deepEqual(ticketAcceptanceActions(item), { row: "details", force: true });
  }

  for (const acceptance of [
    [person(false), check("running")],
    [check("failed"), check("running")],
    // Not running, as after a restart: accepting or rechecking is what starts it again.
    [check("pending")],
    [check("pending"), check("running")],
    [check("running"), review("failed")],
    [check("running"), review("pending", { output: "No verifier could review this: none" })],
    [check("running"), check("skipped")],
    [check("passed")],
    [],
  ]) {
    const item = at(acceptance);
    assert.equal(ticketAttention(item)?.kind, "ready", JSON.stringify(acceptance));
    assert.equal(ticketStatus(item).label, "Waiting for your review");
    assert.ok(ticketAcceptanceActions(item));
  }

  // A cross-review going on reads as before, and so does work sent back.
  assert.equal(ticketStatus(at([check("running"), review("running")])).label, "Under review");
  assert.equal(ticketStatus(at([check("running")], { activity: "working" })).label, "Running");
  assert.equal(ticketAttention(at([check("running")], { approvals: [{ title: "Run it" }] })).kind, "approval");
});

// The panel's native-chat number is the server's, shown beside the slots; the
// detail is what the count is made of, as the refusal names it too.
test("the native chat count is shown with what it is made of", () => {
  assert.equal(nativeChats({ slots: 4 }), null, "nothing until the server says");
  const load = { running: 4, limit: 32, activity: { working: 2, idle: 1, waiting_for_approval: 1 } };
  assert.deepEqual(nativeChats({ slots: 4, native_chats: load }), load);
  assert.equal(nativeChatDetail(load), "2 Working on a turn, 1 Idle between turns, 1 Waiting for approval");
  assert.equal(nativeChatDetail(load, nativeChatActivity).includes("Working on a turn"), true);
  assert.equal(nativeChatActivity("waiting_for_approval"), "Waiting for approval");
  // Every activity word is copy the UI translates, and no two keys are the
  // same string as another screen's label.
  for (const activity of ["starting", "working", "idle", "waiting_for_approval"]) {
    assert.ok(Object.hasOwn(zhCN, nativeChatActivity(activity)), activity);
  }
  assert.equal(nativeChatActivity("something_new"), "something new");
  assert.equal(nativeChatDetail({ running: 0, limit: 32 }), "");
});

// Helpers put to sleep once their work is over: the popover says how many sit
// idle and when the first goes, and a ticket's row says its worker is asleep.
test("idle helpers and their sleep are shown in words the UI translates", () => {
  assert.equal(idleStopLine(null), null);
  assert.equal(idleStopLine({ running: 3, limit: 32 }), null, "an older server says nothing");
  assert.deepEqual(idleStopLine({ running: 3, limit: 32, idle_stop: { minutes: 0, idle: 0 } }), {
    text: "Idle helpers are not put to sleep automatically",
  });
  assert.deepEqual(idleStopLine({ running: 3, limit: 32, idle_stop: { minutes: 15, idle: 0, next_secs: null } }), {
    text: "Finished workers and reviewers go to sleep after {minutes} min idle",
    values: { minutes: "15" },
  });
  assert.deepEqual(idleStopLine({ running: 3, limit: 32, idle_stop: { minutes: 15, idle: 2, next_secs: 61 } }), {
    text: "{count} idle · asleep in {minutes} min",
    values: { count: "2", minutes: "2" },
  });
  assert.deepEqual(idleStopLine({ running: 3, limit: 32, idle_stop: { minutes: 15, idle: 1, next_secs: 0 } }), {
    text: "{count} idle · going to sleep now",
    values: { count: "1" },
  });
  for (const key of [
    "Idle helpers are not put to sleep automatically",
    "Finished workers and reviewers go to sleep after {minutes} min idle",
    "{count} idle · asleep in {minutes} min",
    "{count} idle · going to sleep now",
    "Asleep",
  ]) {
    assert.ok(Object.hasOwn(zhCN, key), key);
  }

  const done = ticket("A", "delivered", { activity: "stopped", worker_stop_reason: "Stopped automatically" });
  const t = source => source;
  assert.equal(workerAsleep(done), true);
  assert.equal(ticketStatusText(done, t), "Delivered · Asleep");
  // Resumed: the row no longer says so, even before the server drops the note.
  assert.equal(workerAsleep({ ...done, activity: "idle" }), false);
  assert.equal(ticketStatusText({ ...done, activity: "idle" }, t), "Delivered");
  // Stopped by someone, not put to sleep: nothing to add.
  assert.equal(workerAsleep({ ...done, worker_stop_reason: null }), false);
});

const rowFor = (t, session = true) => {
  const { primary, menu } = ticketRowActions(t, { session });
  return { primary: primary?.id, menu: menu.map(action => action.id) };
};
const profile = (id, provider = "codex", usable = true) => ({ id, name: id, provider, usable });

test("each state's row offers one main action that follows it, and a short menu ending in cancel", () => {
  const quota = { below_reserve: true, message: "low" };
  const cases = [
    // [what it is, the ticket, main action, the rest of its menu]
    ["draft", ticket("A", "draft"), undefined, ["executor", "cancel"]],
    ["queued", ticket("A", "queued"), undefined, ["executor", "cancel"]],
    ["could not start", ticket("A", "queued", { start_error: "boom" }), "retry", ["swap", "cancel"]],
    ["endpoint unavailable", ticket("A", "queued", { blocked: "no key" }), "swap", ["retry", "cancel"]],
    ["base unavailable", ticket("A", "queued", { blocked: "bad base", base_error: "bad base" }), "retry", ["cancel"]],
    [
      "below the reserve, queued: it only waits",
      ticket("A", "queued", { quota_reserve: quota, waiting_for: { kind: "quota_reserve", reason: "low" } }),
      undefined,
      ["executor", "cancel"],
    ],
    [
      "below the reserve, running",
      ticket("A", "running", { quota_reserve: quota }),
      "swap",
      ["open", "message", "cancel"],
    ],
    ["running", ticket("A", "running", { activity: "working" }), "open", ["message", "interrupt", "swap", "cancel"]],
    [
      "idle, no report",
      ticket("A", "running", { unreported: true, activity: "idle" }),
      "message",
      ["open", "interrupt", "cancel"],
    ],
    [
      "stuck (worker exited)",
      ticket("A", "running", { stall: { kind: "exited", reason: "gone" } }),
      "restart",
      ["swap", "open", "message", "cancel"],
    ],
    [
      "stuck (quota)",
      ticket("A", "running", { stall: { kind: "quota", reason: "out of quota" } }),
      "swap",
      ["open", "message", "cancel"],
    ],
    [
      "waiting for an answer",
      ticket("A", "running", { last_report: report("waiting", "?", "Which one?") }),
      "answer",
      ["open", "cancel"],
    ],
    [
      "waits for approval",
      ticket("A", "running", { approvals: [{ id: "p", title: "Run" }] }),
      undefined,
      ["open", "cancel"],
    ],
    [
      "progress warning",
      ticket("A", "running", { watchdog_warning: "No progress", activity: "idle" }),
      "message",
      ["open", "interrupt", "cancel"],
    ],
    ["ready, conditions met", ticket("A", "review"), "accept", ["open", "cancel"]],
    [
      "ready, a condition unmet",
      ticket("A", "review", { acceptance: [{ kind: "command", status: "failed", met: false }] }),
      "conditions",
      ["recheck", "force", "message", "cancel"],
    ],
    [
      "ready, a person must confirm",
      ticket("A", "review", { acceptance: [{ kind: "person", met: false }] }),
      "accept",
      ["message", "cancel"],
    ],
    [
      "ready, a review still to come beside the person's own check",
      ticket("A", "review", {
        acceptance: [
          { kind: "person", met: false },
          { kind: "review", status: "pending", met: false },
        ],
      }),
      "conditions",
      ["force", "message", "cancel"],
    ],
    [
      "sent back to work",
      ticket("A", "review", { activity: "working" }),
      "open",
      ["message", "interrupt", "swap", "cancel"],
    ],
    ["delivered", ticket("A", "delivered"), undefined, ["open"]],
    ["cancelled", ticket("A", "cancelled"), undefined, ["open"]],
  ];
  for (const [name, t, main, menu] of cases) assert.deepEqual(rowFor(t), { primary: main, menu }, name);
});

test("a list row's pill is what the person must do: accepting, or seeing what failed", () => {
  const main = acceptance => ticketRowActions(ticket("A", "review", { acceptance }), { session: true }).primary;
  const person = { kind: "person", label: "Looks right", met: false };
  const failed = { kind: "command", label: "pnpm test", status: "failed", met: false };
  const pending = { kind: "review", label: "Cross-review", status: "pending", met: false };
  assert.deepEqual(main([]), { id: "accept", label: "Open to accept" });
  assert.deepEqual(main([person]), { id: "accept", label: "Open to accept" });
  assert.deepEqual(main([person, failed]), { id: "conditions", label: "See failure" });
  assert.deepEqual(main([person, pending]), { id: "conditions", label: "View conditions" });
  assert.deepEqual([[person], [failed], [pending]].map(main).map(isPillAction), [true, true, false]);
});

test("a list never accepts a ticket itself: accepting there opens its details", () => {
  const source = readFileSync(new URL("./OrchestratorPane.vue", import.meta.url), "utf8");
  const perform = source.slice(source.indexOf("function perform("), source.indexOf("function performRequirement("));
  assert.match(perform, /case "accept":\s+case "conditions":\s+showTicket\(ticket\.id\);\s+break;/);
  assert.doesNotMatch(perform, /handleAccept\(/);
});

test("what a ticket still lacks says whose turn it is, and only a failure is a failure", () => {
  const tZh = formatWith(zhCN);
  const person = { kind: "person", label: "看过截图", met: false };
  const failed = { kind: "command", label: "pnpm test", status: "failed", met: false };
  const review = { kind: "review", label: "Cross-review", status: "pending", met: false };
  const met = { kind: "file", label: "notes.md", status: "passed", met: true };
  const hint = (...conditions) => acceptanceHint(conditions, tZh);
  assert.deepEqual(hint(met), { failed: "", rest: "" });
  assert.deepEqual(hint(met, person), { failed: "", rest: "请你确认：看过截图" });
  assert.deepEqual(hint(failed, person), { failed: "检查失败「pnpm test」", rest: "另有 1 项待你确认" });
  assert.deepEqual(hint(review), { failed: "", rest: "还差：交叉审查" });
  assert.deepEqual(hint(review, person), { failed: "", rest: "还差：交叉审查 · 另有 1 项待你确认" });
  assert.deepEqual(hint({ ...failed, status: "running" }), { failed: "", rest: "正在检查验收：pnpm test" });
});

test("settling says what it passes over: failed checks first, three by name, and a review it ends", () => {
  const tZh = formatWith(zhCN);
  const ask = (...acceptance) => settleQuestion({ acceptance }, tZh);
  const named = (label, over) => ({ label, kind: "command", met: false, status: "pending", ...over });
  assert.deepEqual(ask(), { ask: "结算为已完成？", unmet: "", rest: "" });
  assert.deepEqual(ask(named("A", { met: true, status: "passed" })), {
    ask: "条件都已满足，结算为已完成？",
    unmet: "",
    rest: "",
  });
  const unmet = "这些条件还没满足，仍要结算为已完成？";
  const review = named("Cross-review", { kind: "review", status: "running" });
  assert.deepEqual(ask(review, named("A", { status: "failed" })), {
    ask: unmet,
    unmet: "A、交叉审查",
    rest: "仍在进行的复审会一起结束。",
  });
  assert.equal(ask({ ...review, status: "failed" }).rest, "", "one that has concluded is not going on");
  const person = named("E", { kind: "person" });
  const many = ask(named("A"), named("B", { met: true, status: "skipped" }), named("C"), named("D"), person);
  assert.deepEqual(many, { ask: unmet, unmet: "A、B、C", rest: "还有 2 个" });
});

test("a waiting row says the question or the reason itself, and names its state only when the text does not", () => {
  const tZh = formatWith(zhCN);
  const line = (kind, text, over = {}) => attentionLine({ kind, text, ticket: ticket("A", "running", over) }, tZh);
  const question = "积分最多抵扣多少？\n现有代码写的是 50%，需求里没有提到上限。";
  assert.deepEqual(line("question", question), {
    state: false,
    failed: "",
    text: "积分最多抵扣多少？ 现有代码写的是 50%，需求里没有提到上限。",
  });
  assert.equal(line("stuck", "额度已用完").state, false);
  assert.equal(line("stuck", "").state, true, "with no reason to read, the state is what is left to say");
  assert.equal(line("held", "额度已用完").state, true, "why a queued ticket waits needs its state");
  assert.deepEqual(line("watchdog", "20 分钟没有进展"), { state: true, failed: "", text: "" });
  assert.deepEqual(attentionLine({ kind: "plan", text: "4" }, tZh), { state: true, failed: "", text: "" });
});

test("a row to accept says what is still missing, a failed check apart, and else what was handed over", () => {
  const tZh = formatWith(zhCN);
  const person = { kind: "person", label: "看过截图", status: "pending", met: false };
  const failed = { kind: "command", label: "pnpm test", status: "failed", met: false };
  const line = acceptance =>
    attentionLine({ kind: "ready", text: "做完了", ticket: ticket("A", "review", { acceptance }) }, tZh);
  assert.deepEqual(line([failed, person]), {
    state: false,
    failed: "检查失败「pnpm test」",
    text: "另有 1 项待你确认",
  });
  assert.deepEqual(line([person]), { state: false, failed: "", text: "请你确认：看过截图" });
  assert.deepEqual(line([]), { state: false, failed: "", text: "做完了" });
});

test("the full words of a stalled worker are kept only when the one line leaves some out", () => {
  const stall = (reason, detail) => stallDetail({ stall: { kind: "failed", reason, detail } });
  const full = "API Error: 502 Bad Gateway\nupstream connect error";
  assert.equal(stall("A turn failed: API Error: 5…", full), full);
  assert.equal(stall("A turn failed: API Error: 502 Bad Gateway", "API Error: 502 Bad Gateway"), undefined);
  assert.equal(stall("额度用尽", null), undefined);
  assert.equal(stallDetail({ stall: null }), undefined);
});

test("only a failed check on work to accept is the worker's to fix", () => {
  const failed = { kind: "command", label: "pnpm test", status: "failed", met: false };
  const person = { kind: "person", label: "看过截图", status: "pending", met: false };
  const review = (acceptance, over = {}) => ticket("A", "review", { acceptance, session_id: "s", ...over });
  assert.equal(fixable(review([failed, person])), true);
  assert.equal(fixable(review([person])), false);
  assert.equal(fixable(review([failed], { session_id: null })), false, "nobody to ask");
  assert.equal(fixable(review([failed], { activity: "working" })), false, "already at it");
  assert.equal(fixable(ticket("A", "delivered", { acceptance: [failed], session_id: "s" })), false);
});

test("a ticket with no session offers no way to open it, and a cancelled one nothing at all", () => {
  assert.deepEqual(rowFor(ticket("A", "running", { activity: "working" }), false), {
    primary: undefined,
    menu: ["message", "interrupt", "swap", "cancel"],
  });
  assert.deepEqual(rowFor(ticket("A", "cancelled"), false), { primary: undefined, menu: [] });
  assert.deepEqual(rowFor(ticket("A", "review"), false), { primary: "accept", menu: ["cancel"] });
});

test("cancelling is always the last of a live ticket's menu, and a danger", () => {
  for (const stage of ["draft", "queued", "running", "review"]) {
    const { menu } = ticketRowActions(ticket("A", stage), { session: true });
    assert.deepEqual(menu.at(-1), { id: "cancel", label: "Cancel ticket", danger: true }, stage);
  }
});

test("a finished ticket offers settling in its ordinary menu, at every tier, and a delivered one ending its review", () => {
  const settle = (confirm, extra = {}) => ticket("A", "review", { settle: { action: "settle", confirm }, ...extra });
  const unmet = { acceptance: [{ kind: "review", status: "pending", met: false }] };
  // R1: right after the conditions, before accept anyway.
  assert.deepEqual(rowFor(settle(false, unmet)), {
    primary: "conditions",
    menu: ["settle", "force", "message", "cancel"],
  });
  // R3: never forced from its row, but settled from it like any other (with a reason, in the dialog).
  assert.deepEqual(rowFor(settle(true, { ...unmet, force_policy: "emergency_only" })), {
    primary: "conditions",
    menu: ["settle", "message", "cancel"],
  });
  // All met: accepting is the way, nothing extra.
  assert.deepEqual(rowFor(settle(false)), { primary: "accept", menu: ["open", "cancel"] });
  // Delivered, its review still retrying: ending it is the one thing left.
  const done = ticket("A", "delivered", { settle: { action: "end_review", confirm: false } });
  assert.deepEqual(rowFor(done), { primary: "end_review", menu: ["open"] });
  assert.deepEqual(rowFor(done, false), { primary: "end_review", menu: [] });
});

test("the details say who settled a ticket and who ended its review", () => {
  const ended = {
    kind: "review",
    met: true,
    review_retry: { ended: { by: "person", at: "2026-12-07T00:00:00Z" } },
  };
  const settled = ticket("A", "delivered", {
    forced: { tier: "R3", reason: "v0.1.152 published", settled_by: "person", at: "" },
    acceptance: [ended],
  });
  assert.deepEqual(settleNotes(settled), [
    { text: "Settled by you", reason: "v0.1.152 published" },
    { text: "Review ended by you" },
  ]);
  assert.deepEqual(settleNotes(ticket("A", "delivered", { forced: { tier: "R1", at: "" } })), []);
  for (const { text } of settleNotes(settled)) assert.ok(zhCN[text], text);
});

test("a move lists the endpoints that can take it and opens on the one it was on", () => {
  const all = [profile("a"), profile("b"), profile("c", "claude_code"), profile("x", "codex", false)];
  assert.deepEqual(
    swapDestinations(all, []).map(p => p.id),
    ["a", "b", "c"],
    "usable ones",
  );
  const running = swapDestinations(all, [{ endpoint_id: "a" }]);
  assert.deepEqual(
    running.map(p => p.id),
    ["b", "c"],
  );
  assert.equal(swapDefault({ endpoint_id: "b", provider: "codex" }, running), "b");
  // The ticket's own endpoint is on hold: its client's last one, else the first there is.
  assert.equal(swapDefault({ endpoint_id: "a", provider: "claude_code" }, running, "c"), "c");
  assert.equal(
    swapDefault({ endpoint_id: "a", provider: "codex" }, running, "c"),
    "b",
    "another client's is not its own",
  );
  assert.equal(swapDefault({ endpoint_id: "a", provider: "codex" }, []), "");
});

test("only a plan to approve or a requirement under way can be cancelled", () => {
  assert.deepEqual(
    ["draft", "active", "done", "cancelled"].map(status => requirementCancellable({ status })),
    [true, true, false, false],
  );
});

test("a full endpoint or slot is a place in the queue, not a failure", () => {
  const t = (source, values = {}) => source.replace(/\{(\w+)\}/g, (_, key) => values[key] ?? "");
  const waiting_for = {
    kind: "account_slots",
    endpoint: "claude code max",
    used: 3,
    limit: 3,
    reason: "claude code max: account concurrency is full (3/3)",
    position: 2,
  };
  const queued = ticket("A", "queued", { waiting_for, quota_reserve: { below_reserve: true, message: "low" } });
  // Nothing for the person to do, even below the reserve: it starts by itself.
  assert.equal(ticketAttention(queued), undefined);
  assert.deepEqual(ticketStatus(queued), { tone: "idle", label: "Queued", waiting: false, running: false });
  assert.equal(ticketStatusText(queued, t), "Queued · No. 2");
  assert.equal(waitingText(waiting_for, t), "Waiting for a free account slot for claude code max (3/3)");
  assert.equal(
    waitingText({ ...waiting_for, kind: "endpoint_slots" }, t),
    "Waiting for a free slot on claude code max (3/3)",
  );
  assert.equal(
    waitingText({ kind: "global_slots", used: 4, limit: 4, reason: "" }, t),
    "Waiting for a free worker slot (4/4)",
  );
  assert.equal(
    waitingText({ kind: "review_first", reason: "" }, t),
    "Free slots go to waiting reviews and repairs first",
  );
  assert.equal(
    waitingText({ kind: "quota_reserve", endpoint: "codex", reason: "" }, t),
    "Waiting for codex quota to reset",
  );
  // What needs fixing is still a failure, and shown as one.
  assert.equal(ticketAttention(ticket("B", "queued", { blocked: "Endpoint disabled" })).kind, "held");
});

test("integration deferral and review budget helpers format and translate all keys", () => {
  const t = (source, values = {}) =>
    source.replace(/\{(\w+)\}/g, (_, key) => (Object.hasOwn(values, key) ? String(values[key]) : `{${key}}`));
  const constituent = ticket("A", "delivered", {
    review_deferred_to: { id: "i-1", key: "I", title: "Integrate", stage: "queued" },
  });
  assert.equal(reviewDeferredText(constituent, t), "Will be reviewed in I");
  assert.equal(reviewDeferredText({ ...constituent, stage: "cancelled" }, t), "");

  const budgeted = ticket("I", "review", {
    integration: true,
    acceptance: [
      {
        kind: "review",
        label: "Cross-review",
        met: false,
        status: "running",
        review_retry: {
          budget: {
            tool_calls: 12,
            max_tool_calls: 30,
            duration_secs: 75,
            max_duration_secs: 300,
            warning_sent: false,
            limit_reached: false,
            timed_out: false,
          },
        },
      },
    ],
  });
  const budget = latestReviewBudget(budgeted);
  assert.equal(budget?.tool_calls, 12);
  assert.equal(reviewBudgetSummary(budget, t), "12/30 tools · 1m/5m");

  for (const key of [
    "Integration",
    "Integration ticket",
    "Unified cross-review for R0/R1 constituents",
    "Will be reviewed in {key}",
    "Review budget",
    "Review budget: {summary}",
    "Budget used: {summary}",
    "{tools}/{maxTools} tools · {elapsed}/{maxTime}",
    "Limited conclusion",
    "Uncovered areas",
    "Review tool-call limit",
    "Review duration limit",
  ]) {
    assert.ok(Object.hasOwn(zhCN, key), key);
  }
});

test("a finished requirement is one line that opens its tickets in place, a page at a time", async () => {
  const { sourceText } = await import("../source-text.mjs");
  const pane = sourceText(new URL("./OrchestratorPane.vue", import.meta.url)).replace(/\s+/g, " ");
  assert.match(
    pane,
    /<details v-if="closed\.length && filter === 'all'" class="grp closed">/,
    "the section stays folded",
  );
  assert.match(pane, /:aria-expanded="finishedOpen\.has\(item\.view\.requirement\.id\)" @click="toggleFinished\(/);
  assert.match(pane, /<div v-if="finishedOpen\.has\(item\.view\.requirement\.id\)" class="fin-tickets">/);
  assert.match(pane, /@click="finishedLimit \+= FINISHED_PAGE"/);
  assert.equal(zhCN["Show more ({count} left)"], "显示更多（剩余 {count}）");
  assert.equal(zhCN.Yesterday, "昨天");
});

test("a requirement offers the same moves on its row and on its page, by its state", () => {
  const ids = item => requirementRowActions(item).menu.map(action => action.id);
  assert.deepEqual(ids(requirement("draft")), ["cancel"]);
  assert.deepEqual(ids(requirement("done")), []);
  assert.deepEqual(ids({ ...requirement("active"), acceptance: [{ text: "Tests pass", kind: "command" }] }), [
    "recheck",
    "cancel",
  ]);
});
