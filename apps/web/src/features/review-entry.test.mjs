import { test } from "node:test";
import assert from "node:assert/strict";
import {
  reviewFailure,
  reviewFailureReason,
  reviewSessionId,
  superAgentSessionIds,
  ticketSessionMarks,
} from "./orchestrator.ts";
import { translate } from "../i18n/index.ts";
import { markupOf } from "../source-text.mjs";

const failure = (kind, extra = {}) => ({
  kind,
  endpoint: "e1",
  endpoint_name: "Codex 自建",
  session: "rv1",
  error: "",
  at: "2026-12-07T01:00:00Z",
  ...extra,
});
const review = (status, retry, extra = {}) => ({
  label: "Cross-review",
  kind: "review",
  met: false,
  status,
  review_retry: retry,
  ...extra,
});

test("a review under way opens the session its round named, not one read from the text", () => {
  const running = review(
    "running",
    { round: { id: "r", reviewer: "rv-now" } },
    { output: "Under review by the verifier (rv-in-text)." },
  );
  assert.equal(reviewSessionId(running), "rv-now");
  assert.equal(reviewFailure(running), undefined);
});

test("a failed review opens the reviewer that failed, and says it failed", () => {
  const failed = review("pending", { last_failure: failure("exited") });
  assert.equal(reviewSessionId(failed), "rv1");
  assert.equal(reviewFailure(failed)?.endpoint_name, "Codex 自建");
  // The reviewer was gone: there is nothing to open.
  assert.equal(reviewSessionId(review("pending", { last_failure: failure("gone", { session: null }) })), undefined);
});

test("there is no entry for a review that passed, was set by hand, or is not a review", () => {
  const retry = { round: { id: "r", reviewer: "rv" }, last_failure: failure("turn") };
  assert.equal(reviewSessionId({ ...review("running", retry), met: true }), undefined);
  assert.equal(reviewFailure({ ...review("pending", retry), met: true }), undefined);
  assert.equal(reviewSessionId({ ...review("running", retry), kind: "command" }), undefined);
  assert.equal(reviewSessionId(review("pending", undefined)), undefined);
});

test("the reason is a few plain words: client stopped, HTTP status, reviewer gone", () => {
  const reason = f => {
    const { key, params } = reviewFailureReason(f);
    return translate(key, "zh-CN", params);
  };
  assert.equal(reason(failure("exited")), "客户端停止");
  assert.equal(reason(failure("gone", { endpoint: null })), "复审员消失");
  assert.equal(reason(failure("turn", { error: "request failed: HTTP 400 Bad Request" })), "HTTP 400");
  assert.equal(reason(failure("launch", { error: "status code: 503" })), "HTTP 503");
  assert.equal(reason(failure("turn", { error: "boom" })), "这一轮失败");
  assert.equal(reason(failure("quota")), "额度用完");
});

test("the sidebar toggle covers a ticket's reviewer and verifier sessions, marked apart from the worker", () => {
  const brain = {
    session: { id: "b1" },
    running: 0,
    waiting: 0,
    requirements: [],
    worker_session_ids: ["w1"],
    ticket_sessions: [
      { session_id: "w1", ticket_key: "A-1", role: "worker" },
      { session_id: "rv1", ticket_key: "A-1", role: "reviewer" },
      { session_id: "vf1", ticket_key: "A-1", role: "verifier" },
    ],
  };
  assert.deepEqual(superAgentSessionIds([brain]), ["b1", "w1", "w1", "rv1", "vf1"]);
  const marks = ticketSessionMarks([brain]);
  assert.equal(marks.get("rv1")?.role, "reviewer");
  assert.equal(marks.get("w1")?.role, "worker");
  assert.equal(marks.get("b1"), undefined);
  // An older server sends none: nothing is marked and nothing extra is hidden.
  assert.deepEqual(superAgentSessionIds([{ ...brain, ticket_sessions: undefined }]), ["b1", "w1"]);
});

test("the condition row offers the session and the retry only where they apply", () => {
  const row = markupOf(new URL("./AcceptanceCondition.vue", import.meta.url));
  assert.match(row, /v-if="reviewSession"[^>]*@click="emit\('openVerifier', reviewSession\)"/);
  assert.match(row, /v-if="failure && canSwitchEndpoint"/);
  const sidebar = markupOf(new URL("./SidebarSessionRow.vue", import.meta.url));
  assert.match(sidebar, /session-ticket-mark/);
});
