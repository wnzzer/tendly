import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  REPORT_STATE_LABEL,
  batchSummary,
  batchTitle,
  isConversation,
  parseReportBatch,
  plannedRequirement,
} from "./orchestrator-chat.ts";
import { toolRuns } from "./tool-runs.ts";

const B = "11111111-2222-3333-4444-555555555555";
const C = "66666666-7777-8888-9999-000000000000";

test("a batch of reports Tendly sent the brain is read back line by line", () => {
  const text = [
    "Tendly: your workers reported. Decide what follows; do not repeat these to the person, who sees them.",
    "",
    `- B 后端接口 (v2) (Codex, ticket ${B}) waiting: 签名校验差测试用的 sign`,
    "  Asks the person: 测试环境的 sign 用哪个 key？",
    `- C 前端组件 (Claude Code, ticket ${C}) ready: +120 −8, tests pass`,
  ].join("\n");
  const batch = parseReportBatch(text);
  assert.deepEqual(batch.notices, []);
  assert.deepEqual(batch.reports, [
    {
      key: "B",
      title: "后端接口 (v2)",
      client: "Codex",
      ticketId: B,
      state: "waiting",
      summary: "签名校验差测试用的 sign",
      question: "测试环境的 sign 用哪个 key？",
    },
    { key: "C", title: "前端组件", client: "Claude Code", ticketId: C, state: "ready", summary: "+120 −8, tests pass" },
  ]);
  assert.equal(batchSummary(batch), "B waiting · C ready");
  const label = state => ({ waiting: "等你回答", ready: "就绪" })[state] ?? state;
  assert.equal(batchSummary(batch, label), "B 等你回答 · C 就绪");
  assert.equal(parseReportBatch("Please look at the reports"), undefined);
});

test("a report batch keeps the worker's worktree when Tendly included it", () => {
  const text = [
    "Tendly: your workers reported. Decide what follows; do not repeat these to the person, who sees them.",
    "",
    `- B 后端接口 (Codex, ticket ${B}) ready: updated src/api.rs:12`,
    "  Worktree: /work/app.worktrees/tendly-api",
    `- C 结论 (Claude Code, ticket ${C}) ready: done`,
  ].join("\n");
  assert.deepEqual(parseReportBatch(text).reports, [
    {
      key: "B",
      title: "后端接口",
      client: "Codex",
      ticketId: B,
      state: "ready",
      summary: "updated src/api.rs:12",
      checkout: "/work/app.worktrees/tendly-api",
    },
    { key: "C", title: "结论", client: "Claude Code", ticketId: C, state: "ready", summary: "done" },
  ]);
});

// What crates/server/src/scheduler.rs (`reports_message_with_failures` and the
// wake around it) writes today: every report line names its report.
const REPORTED =
  "Tendly: your workers reported. Decide what follows; do not repeat these to the person, who sees them.";
const UPDATES = "Tendly: updates need your attention. Decide what follows; the person can see them.";
const R = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

test("a ready report that names its report number is read", () => {
  const text = [
    REPORTED,
    "",
    `- FIX 修复资产阶段 schema、补对比文档并提 MR (Claude Code, ticket ${B}) ready [report:2222]: 三项评审问题都已修完。全量测试 2348 passed。`,
    "  Worktree: /work/translate.worktrees/tendly-fix-schema-mr",
  ].join("\n");
  const batch = parseReportBatch(text);
  assert.deepEqual(batch, {
    reports: [
      {
        key: "FIX",
        title: "修复资产阶段 schema、补对比文档并提 MR",
        client: "Claude Code",
        ticketId: B,
        state: "ready",
        summary: "三项评审问题都已修完。全量测试 2348 passed。",
        reportId: "2222",
        checkout: "/work/translate.worktrees/tendly-fix-schema-mr",
      },
    ],
    notices: [],
  });
  assert.equal(batchTitle(batch), "1 reports");
  assert.equal(batchSummary(batch), "FIX ready");
});

test("a waiting report keeps its question, and the progress after it is read as context", () => {
  const text = [
    REPORTED,
    "",
    `- EXP 核对来源并生成台账导入 SQL (Claude Code, ticket ${C}) waiting [report:2225]: 核对没通过，按要求停下，没有生成 SQL。`,
    "  Asks the person: 这个 rwlb 地址是不是同一个实例（同一个库）？",
    "    Replies offered: 是同一个实例，继续生成 SQL / 不是同一个库，停止",
    "Recent progress (for context):",
    `- EXP 核对来源并生成台账导入 SQL (Claude Code, ticket:${C}) progress [report:2223]: 开始核对：读 tasker vector 配置。`,
    `- FIX 修复资产阶段 schema (Claude Code, ticket:${B}) progress [report:2224, previous worker]: 处理评审 2 条阻塞项。`,
  ].join("\n");
  const batch = parseReportBatch(text);
  assert.deepEqual(batch.notices, []);
  assert.deepEqual(
    batch.reports.map(r => [r.key, r.state, r.reportId, r.ticketId, !!r.context, !!r.superseded]),
    [
      ["EXP", "waiting", "2225", C, false, false],
      ["EXP", "progress", "2223", C, true, false],
      ["FIX", "progress", "2224", B, true, true],
    ],
  );
  assert.equal(batch.reports[0].question, "这个 rwlb 地址是不是同一个实例（同一个库）？");
  assert.equal(batch.reports[0].summary, "核对没通过，按要求停下，没有生成 SQL。");
  assert.equal(batch.reports[2].title, "修复资产阶段 schema");
  assert.equal(batchTitle(batch), "3 reports");
  assert.equal(batchSummary(batch), "EXP waiting · EXP progress · FIX progress");
});

test("a batch with only a delivered requirement is titled as an update, not as no reports", () => {
  const text = [
    UPDATES,
    "",
    `- Requirement "排查 openclaw 机器 Claude Code 频繁掉登录" (${R}): all tickets delivered and acceptance complete.`,
  ].join("\n");
  const batch = parseReportBatch(text);
  assert.deepEqual(batch, {
    reports: [],
    notices: [
      {
        text: 'Requirement "排查 openclaw 机器 Claude Code 频繁掉登录": all tickets delivered and acceptance complete.',
        requirementId: R,
      },
    ],
  });
  assert.equal(batchTitle(batch), "1 updates");
  const zh = (source, values) => ({ "{count} updates": `${values.count} 条更新` })[source] ?? source;
  assert.equal(batchTitle(batch, zh), "1 条更新");
  assert.match(batchSummary(batch), /all tickets delivered/);
});

test("updates with recent progress count both, and a failed check keeps its lines", () => {
  const text = [
    UPDATES,
    "",
    `- Requirement "Tendly 右侧面板" (${R}): all tickets delivered and acceptance complete.`,
    `- AP 工单审批 (Codex, ticket ${C}) acceptance check failed:`,
    "  Acceptance check failed — cargo test (exit 101):",
    "    test result: FAILED",
    `- AP 工单审批 (ticket ${C}): worker launch failed: no slot`,
    "Recent progress (for context):",
    `- TR trusted 放开 (Claude Code, ticket:${B}) progress [report:7]: 正在编译跑测试。`,
    "- …more; tendly_ticket list shows where each ticket is.",
  ].join("\n");
  const batch = parseReportBatch(text);
  assert.deepEqual(
    batch.reports.map(r => [r.key, r.state, r.context]),
    [["TR", "progress", true]],
  );
  assert.equal(batch.notices.length, 3);
  assert.equal(batch.notices[0].requirementId, R);
  assert.equal(batch.notices[1].ticketId, C);
  assert.equal(batch.notices[1].detail, "Acceptance check failed — cargo test (exit 101):\ntest result: FAILED");
  assert.equal(batch.notices[2].ticketId, C);
  assert.deepEqual(
    batch.notices.map(n => n.text),
    [
      'Requirement "Tendly 右侧面板": all tickets delivered and acceptance complete.',
      "AP 工单审批 (Codex) acceptance check failed:",
      "AP 工单审批: worker launch failed: no slot",
    ],
  );
  assert.equal(batchTitle(batch), "1 reports · 3 updates");
});

test("a batch whose lines cannot be read still shows what it says", () => {
  const batch = parseReportBatch(`${UPDATES}\n\nSomething new.`);
  assert.deepEqual(batch, { reports: [], notices: [{ text: "Something new." }] });
  assert.equal(batchTitle(parseReportBatch(REPORTED)), "Tendly notice");
});

test("the batch the server writes (its own test checks the same fixture) reads back whole", () => {
  // crates/server/src/scheduler.rs `the_brain_batch_reads_as_the_web_pane_parses_it`
  const text = readFileSync(new URL("./orchestrator-chat.fixture.txt", import.meta.url), "utf8");
  const batch = parseReportBatch(text);
  assert.deepEqual(batch, {
    reports: [
      {
        key: "FIX",
        title: "修复资产阶段 schema (v2)",
        client: "Claude Code",
        ticketId: "11111111-2222-3333-4444-555555555555",
        state: "ready",
        summary: "三项评审问题都已修完，全量测试 2348 passed。",
        reportId: "2222",
        checkout: "/work/app.worktrees/tendly-fix",
      },
      {
        key: "EXP",
        title: "核对来源并生成 SQL",
        client: "Claude Code",
        ticketId: "66666666-7777-8888-9999-000000000000",
        state: "waiting",
        summary: "核对没通过，没有生成 SQL。",
        reportId: "2225",
        question: "这个 rwlb 地址是不是同一个实例？",
      },
      {
        key: "EXP",
        title: "核对来源并生成 SQL",
        client: "Claude Code",
        ticketId: "66666666-7777-8888-9999-000000000000",
        state: "progress",
        summary: "开始核对。",
        reportId: "2223",
        context: true,
      },
      {
        key: "FIX",
        title: "修复资产阶段 schema (v2)",
        client: "Claude Code",
        ticketId: "11111111-2222-3333-4444-555555555555",
        state: "progress",
        summary: "处理评审阻塞项。",
        reportId: "2224",
        superseded: true,
        context: true,
      },
    ],
    notices: [],
  });
  assert.equal(batchTitle(batch), "4 reports");
});

test("a plan is found in the result of the brain's tendly_ticket call, under any client's prefix", () => {
  const text = `{\n  "requirement_id": "${B}",\n  "status": "draft"\n}`;
  assert.equal(plannedRequirement({ name: "mcp__tendly__tendly_ticket", text, status: "completed" }), B);
  assert.equal(plannedRequirement({ name: "tendly.tendly_ticket", text }), B);
  assert.equal(plannedRequirement({ name: "mcp__tendly__tendly_ticket", text, status: "failed" }), undefined);
  assert.equal(plannedRequirement({ name: "mcp__tendly__tendly_list", text }), undefined);
  assert.equal(plannedRequirement({ name: "mcp__tendly__tendly_ticket", text: '{"requirements":[]}' }), undefined);
});

test("only a plan's answer is a plan: other actions name a requirement too", () => {
  const claude = value =>
    plannedRequirement({
      name: "mcp__tendly__tendly_ticket",
      status: "completed",
      text: JSON.stringify(value, null, 2),
    });
  assert.equal(claude({ requirement_id: B, status: "draft", warnings: [], tickets: [], next: "A draft" }), B);
  // get, with fields and without; add; update; restart; settle; list.
  assert.equal(claude({ requirement_id: B, brain_session_id: B, ticket_id: B, task: "Do it" }), undefined);
  assert.equal(
    claude({ requirement: { id: B, status: "draft" }, tickets: [{ id: B, requirement_id: B, stage: "draft" }] }),
    undefined,
  );
  assert.equal(claude({ added: B, key: "B", stage: "draft", progress: {} }), undefined);
  assert.equal(claude({ updated: B, stage: "draft", warning: null }), undefined);
  assert.equal(claude({ restarted: B, key: "A", requirement_id: B, stage: "running" }), undefined);
  assert.equal(claude({ requirements: [{ id: B, tickets: [{ requirement_id: B }] }] }), undefined);
});

test("a plan is told apart by its arguments where the client shows them", () => {
  const plan = { action: "plan", title: 'Fix "it"', tickets: [{ key: "A", title: "Other", task: "a\nb" }] };
  const result = JSON.stringify({ requirement_id: B, status: "draft", tickets: [] }, null, 2);
  // Pi: the arguments, then the result.
  const pi = (args, text) =>
    plannedRequirement({ name: "tendly_ticket", status: "completed", text: `${JSON.stringify(args)}\n${text}` });
  assert.equal(pi(plan, result), B);
  assert.equal(pi({ action: "add", requirement_id: B, ticket: {} }, `{"added":"${B}"}`), undefined);
  // Codex: the arguments alone, so the plan is looked up by its title.
  const requirements = [
    { id: "old", title: 'Fix "it"', created_at: "2026-12-01T00:00:00Z" },
    { id: "new", title: 'Fix "it"', created_at: "2026-12-02T00:00:00Z" },
    { id: "other", title: "Other", created_at: "2026-12-03T00:00:00Z" },
  ];
  const codex = (text, status = "completed") =>
    plannedRequirement({ name: "tendly / tendly_ticket", status, text }, requirements);
  const args = JSON.stringify(plan);
  assert.equal(codex(args), "new");
  assert.equal(codex(`${args.slice(0, -20)}\n[truncated]`), "new");
  assert.equal(codex(args, "running"), undefined);
  assert.equal(codex(args, "failed"), undefined);
  assert.equal(codex(JSON.stringify({ ...plan, title: "Not there yet" })), undefined);
  assert.equal(codex(JSON.stringify({ action: "get", requirement_id: B })), undefined);
  assert.equal(codex(JSON.stringify({ action: "cancel", requirement_id: B })), undefined);
});

test("a run that holds a plan still folds: only a failed call stands apart", () => {
  const call = (id, status = "completed") => ({
    type: "tool",
    id,
    name: "mcp__tendly__tendly_ticket",
    status,
    text: id === "plan" ? `{"requirement_id":"${B}","status":"draft"}` : "{}",
  });
  const runs = toolRuns([call("list"), call("plan"), call("get"), call("bad", "failed")]);
  assert.deepEqual(
    runs.map(run => run.tools.map(tool => tool.id)),
    [["list", "plan", "get"], ["bad"]],
  );
  assert.deepEqual(runs[0].tools.map(tool => plannedRequirement(tool)).filter(Boolean), [B]);
  // The pane folds by count alone and keeps the plan's card beside the fold, not inside it.
  const pane = readFileSync(new URL("./ChatSessionPane.vue", import.meta.url), "utf8");
  assert.match(pane, /:is="item\.tools\.length > 1 \? 'details' : 'div'"/);
  assert.match(pane, /<\/component>\s*(?:<!--.*?-->\s*)?<OrchestratorPlan v-for="id in plannedIn\(item\)"/);
});

test("only the conversation keeps what the person and the brain said", () => {
  assert.equal(isConversation({ type: "message", role: "user", text: "Do the onboarding" }), true);
  assert.equal(isConversation({ type: "message", role: "user", text: "Tendly: your workers reported.\n" }), false);
  assert.equal(
    isConversation({ type: "message", role: "user", text: `${UPDATES}\n\n- Requirement "x": done.` }),
    false,
  );
  assert.equal(isConversation({ type: "message", role: "assistant", text: "Split it in four." }), true);
  assert.equal(isConversation({ type: "tool_run" }), false);
  assert.equal(isConversation({ type: "error" }), true);
});

test("every report state a worker can send has an on-screen name", () => {
  for (const state of ["progress", "waiting", "ready", "blocked", "failed", "no_action"])
    assert.ok(REPORT_STATE_LABEL[state], state);
});
