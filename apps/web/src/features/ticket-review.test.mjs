import { test } from "node:test";
import assert from "node:assert/strict";
import { reviewHidesRowWord, reviewSummaryCounts, ticketReviewState } from "./ticket-review.ts";
import { translate, zhCN } from "../i18n/index.ts";

const now = Date.parse("2026-12-07T14:00:00Z");
const ago = minutes => new Date(now - minutes * 60_000).toISOString();
const tEn = (key, values) => translate(key, "en", values);
const tZh = (key, values) => translate(key, "zh-CN", values);

const review = (extra = {}) => ({
  label: "Cross-review",
  kind: "review",
  met: false,
  status: "pending",
  ...extra,
});

const ticket = (stage, extra = {}) => ({
  id: "t1",
  key: "T-1",
  title: "Work",
  provider: "claude_code",
  stage,
  activity: "idle",
  acceptance: [],
  ...extra,
});

test("tickets without review conditions or still before review have no review badge", () => {
  assert.equal(ticketReviewState(ticket("review"), tEn, now), undefined);
  assert.equal(ticketReviewState(ticket("draft", { acceptance: [review()] }), tEn, now), undefined);
  assert.equal(ticketReviewState(ticket("queued", { acceptance: [review()] }), tEn, now), undefined);
  assert.equal(ticketReviewState(ticket("running", { acceptance: [review()] }), tEn, now), undefined);
  assert.equal(
    ticketReviewState(ticket("cancelled", { acceptance: [review({ status: "failed" })] }), tEn, now),
    undefined,
  );
});

test("running reviews use the breathing review StatusBadge and include reviewer/budget details in the tooltip", () => {
  const running = ticket("review", {
    verifier_activity: "working",
    review_report_confirmed: true,
    reviewer: { session_id: "rv-1", provider: "codex", endpoint: "Codex 团队", model: "gpt-5.2-codex" },
    acceptance: [
      review({
        status: "running",
        checked_at: ago(4),
        review_retry: {
          round: { id: "r1", reviewer: "rv-1" },
          rounds: [{ session_id: "rv-0", verdict: "blocking", summary: "fix", at: ago(10) }],
          repair_attempts: 1,
          budget: { tool_calls: 8, max_tool_calls: 30, duration_secs: 60, max_duration_secs: 300 },
        },
      }),
    ],
  });
  const state = ticketReviewState(running, tZh, now);
  assert.equal(state?.kind, "running");
  assert.equal(state?.badgeKind, "review");
  assert.equal(state?.live, true);
  assert.equal(state?.label, "复审 2 · 4m");
  assert.match(state?.tip ?? "", /Codex 团队/);
  assert.match(state?.tip ?? "", /8\/30 次工具/);

  const stoppedVerifier = ticketReviewState({ ...running, verifier_activity: "stopped" }, tEn, now);
  assert.equal(stoppedVerifier?.live, false);
});

test("failed, blocked and timed-out reviews classify as failed with exact reasons in the tooltip", () => {
  const timedOut = ticket("review", {
    acceptance: [
      review({
        status: "failed",
        output: "Review timed out without a verdict (18/30 tools, 300s/300s). Recheck to try again.",
        review_retry: {
          budget: { tool_calls: 18, max_tool_calls: 30, duration_secs: 300, max_duration_secs: 300, timed_out: true },
        },
      }),
    ],
  });
  const timedOutState = ticketReviewState(timedOut, tZh, now);
  assert.equal(timedOutState?.kind, "failed");
  assert.equal(timedOutState?.badgeKind, "failed");
  assert.equal(timedOutState?.timedOut, true);
  assert.equal(timedOutState?.label, "复审超时");
  assert.match(timedOutState?.tip ?? "", /Review timed out without a verdict/);

  const turnFailed = ticket("review", {
    acceptance: [
      review({
        status: "pending",
        output: "No verifier could review this: Reviewer turn failed on Codex 团队: HTTP 400 Bad Request",
        review_retry: {
          last_failure: {
            kind: "turn",
            endpoint: "ep1",
            endpoint_name: "Codex 团队",
            session: "rv1",
            error: "request failed: HTTP 400 Bad Request",
            at: ago(1),
          },
        },
      }),
    ],
  });
  const turnState = ticketReviewState(turnFailed, tZh, now);
  assert.equal(turnState?.kind, "failed");
  assert.equal(turnState?.label, "复审失败");
  assert.match(turnState?.tip ?? "", /Codex 团队/);
  assert.match(turnState?.tip ?? "", /HTTP 400/);

  const retryPaused = ticket("review", {
    acceptance: [
      review({
        status: "pending",
        output: "No verifier could review this: the automatic retry limit was reached. Recheck to try again.",
        review_retry: {
          last_failure: { kind: "quota", endpoint: "ep1", endpoint_name: "哈基米 pro", error: "quota", at: ago(1) },
        },
      }),
    ],
  });
  assert.equal(ticketReviewState(retryPaused, tEn, now)?.kind, "failed");

  const blocked = ticket("review", {
    acceptance: [
      review({
        status: "failed",
        verifier: { session_id: "rv1", verdict: "blocking", summary: "missing test", at: ago(2) },
        review_retry: { repair_stopped: "Repair loop stopped after 2 attempts" },
      }),
    ],
  });
  const blockedState = ticketReviewState(blocked, tZh, now);
  assert.equal(blockedState?.kind, "failed");
  assert.equal(blockedState?.label, "复审阻塞");
  assert.match(blockedState?.tip ?? "", /missing test/);
});

test("waiting for reviewer endpoint/quota and passed/ended reviews classify accurately", () => {
  const quotaWait = ticket("review", {
    acceptance: [
      review({
        status: "pending",
        output: "No verifier could review this: 哈基米 pro: quota exhausted",
        review_retry: {
          requested: true,
          last_failure: {
            kind: "quota",
            endpoint: "ep1",
            endpoint_name: "哈基米 pro",
            error: "quota exhausted",
            at: ago(1),
          },
        },
      }),
    ],
  });
  const waitState = ticketReviewState(quotaWait, tZh, now);
  assert.equal(waitState?.kind, "waiting");
  assert.equal(waitState?.badgeKind, "waiting");
  assert.equal(waitState?.label, "等复审端点");
  assert.match(waitState?.tip ?? "", /哈基米 pro/);

  const passed = ticket("delivered", {
    acceptance: [
      review({
        met: true,
        status: "passed",
        verifier: { session_id: "rv1", verdict: "pass", summary: "Looks solid", at: ago(3) },
      }),
    ],
  });
  const passedState = ticketReviewState(passed, tZh, now);
  assert.equal(passedState?.kind, "passed");
  assert.equal(passedState?.badgeKind, "delivered");
  assert.equal(passedState?.label, "复审通过");
  assert.equal(passedState?.tip, "Looks solid");

  const ended = ticket("delivered", {
    acceptance: [
      review({
        met: true,
        manual: true,
        review_retry: { post_delivery: false, ended: { by: "person", at: ago(1) } },
      }),
    ],
  });
  const endedState = ticketReviewState(ended, tZh, now);
  assert.equal(endedState?.kind, "passed");
  assert.equal(endedState?.ended, true);
  assert.equal(endedState?.label, "复审已结束");
});

test("delivered tickets with post-delivery open reviews remain visible in review counts, while finished overrides do not", () => {
  const postRunning = ticket("delivered", {
    id: "d1",
    acceptance: [review({ met: true, status: "running", checked_at: ago(2), review_retry: { post_delivery: true } })],
    settle: { action: "end_review", confirm: false },
  });
  const postFailed = ticket("delivered", {
    id: "d2",
    acceptance: [
      review({
        met: true,
        status: "failed",
        output: "Review timed out without a verdict",
        review_retry: {
          post_delivery: true,
          budget: { tool_calls: 30, max_tool_calls: 30, duration_secs: 300, max_duration_secs: 300, timed_out: true },
        },
      }),
    ],
    settle: { action: "end_review", confirm: false },
  });
  const overriddenDone = ticket("delivered", {
    id: "d3",
    acceptance: [review({ met: false, status: "failed", output: "old failure" })],
    forced: { tier: "R1", reason: "ok", at: ago(5) },
  });
  const reviewWaiting = ticket("review", {
    id: "r1",
    acceptance: [review({ status: "pending", output: "Waiting for a reviewer: no eligible endpoint" })],
  });

  assert.equal(ticketReviewState(postRunning, tEn, now)?.postDelivery, true);
  assert.equal(ticketReviewState(postFailed, tEn, now)?.kind, "failed");
  assert.equal(ticketReviewState(postFailed, tEn, now)?.postDelivery, true);

  assert.deepEqual(reviewSummaryCounts([postRunning, postFailed, overriddenDone, reviewWaiting], now), {
    running: 1,
    attention: 1,
    waiting: 1,
  });

  for (const key of [
    "Review timed out",
    "Review passed",
    "Review ended",
    "Waiting for review endpoint",
    "Delivered · review in progress",
    "{count} reviews in progress",
    "{count} reviews need attention",
    "{count} waiting for review endpoint",
    "Filter tickets under cross-review",
    "Filter tickets needing review attention",
    "Filter tickets waiting for a review endpoint",
    "Review needs attention",
    "No matching tickets",
    "Reviewing",
  ]) {
    assert.ok(Object.hasOwn(zhCN, key), `missing zhCN key: ${key}`);
  }
});

test("a row's state word stands down whenever its review badge says running, failed or waiting", () => {
  for (const kind of ["running", "failed", "waiting"]) assert.equal(reviewHidesRowWord({ kind }), true, kind);
  assert.equal(reviewHidesRowWord({ kind: "passed" }), false);
  assert.equal(reviewHidesRowWord(undefined), false);
  // As the rows compute it: a failed review with no repair stopped is still failed.
  const failed = ticketReviewState(ticket("delivered", { acceptance: [review({ status: "failed" })] }), tEn, now);
  if (failed) assert.equal(reviewHidesRowWord(failed), failed.kind !== "passed");
});

test("a review or repair that queues for a slot says so and is no failure", () => {
  const waiting_for = { kind: "endpoint_slots", endpoint: "Claude", used: 1, limit: 1, reason: "" };
  const waiting = condition => ticket("review", { waiting_for, acceptance: [condition] });
  const queued = waiting(review({ review_retry: { requested: true } }));
  const state = ticketReviewState(queued, tEn, now);
  assert.equal(state?.kind, "waiting");
  assert.equal(state?.label, "Review queued for a slot");
  assert.match(state?.tip ?? "", /Waiting for a free slot on Claude \(1\/1\)/);
  assert.equal(ticketReviewState(queued, tZh, now)?.label, "复审等槽位");
  const blocked = waiting(review({ status: "failed", review_retry: { rounds: [] } }));
  assert.equal(ticketReviewState(blocked, tEn, now)?.label, "Repair queued for a slot");
});
