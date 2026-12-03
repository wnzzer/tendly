import { test } from "node:test";
import assert from "node:assert/strict";
import {
  acceptanceDetail,
  acceptanceStatus,
  acceptanceSummary,
  attention,
  counts,
  hasAutoChecks,
  hasFailedChecks,
  isAcceptanceRunning,
  requirementSummary,
  segments,
  since,
  superAgentSessionIds,
  oneLine,
  ticketAttention,
  ticketNote,
  ticketStatus,
  ticketCheckout,
  ticketFileReference,
  ticketOrder,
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
