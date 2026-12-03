import { test } from "node:test";
import assert from "node:assert/strict";
import {
  REPORT_STATE_LABEL,
  batchSummary,
  isConversation,
  parseReportBatch,
  plannedRequirement,
} from "./orchestrator-chat.ts";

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
  const reports = parseReportBatch(text);
  assert.deepEqual(reports, [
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
  assert.equal(batchSummary(reports), "B waiting · C ready");
  const label = state => ({ waiting: "等你回答", ready: "就绪" })[state] ?? state;
  assert.equal(batchSummary(reports, label), "B 等你回答 · C 就绪");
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
  assert.deepEqual(parseReportBatch(text), [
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

test("a plan is found in the result of the brain's tendly_ticket call, under any client's prefix", () => {
  const text = `{\n  "requirement_id": "${B}",\n  "status": "draft"\n}`;
  assert.equal(plannedRequirement({ name: "mcp__tendly__tendly_ticket", text, status: "completed" }), B);
  assert.equal(plannedRequirement({ name: "tendly.tendly_ticket", text }), B);
  assert.equal(plannedRequirement({ name: "mcp__tendly__tendly_ticket", text, status: "failed" }), undefined);
  assert.equal(plannedRequirement({ name: "mcp__tendly__tendly_list", text }), undefined);
  assert.equal(plannedRequirement({ name: "mcp__tendly__tendly_ticket", text: '{"requirements":[]}' }), undefined);
});

test("only the conversation keeps what the person and the brain said", () => {
  assert.equal(isConversation({ type: "message", role: "user", text: "Do the onboarding" }), true);
  assert.equal(isConversation({ type: "message", role: "user", text: "Tendly: your workers reported.\n" }), false);
  assert.equal(isConversation({ type: "message", role: "assistant", text: "Split it in four." }), true);
  assert.equal(isConversation({ type: "tool_run" }), false);
  assert.equal(isConversation({ type: "error" }), true);
});

test("every report state a worker can send has an on-screen name", () => {
  for (const state of ["progress", "waiting", "ready", "blocked", "failed", "no_action"])
    assert.ok(REPORT_STATE_LABEL[state], state);
});
