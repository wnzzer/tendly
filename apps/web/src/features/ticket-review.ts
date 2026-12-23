import { providerLabel } from "./clients";
import {
  isWorking,
  oneLine,
  reviewBudgetSummary,
  reviewEndable,
  reviewFailure,
  reviewFailureReason,
  reviewWaiting,
  waitingText,
  type Acceptance,
  type Ticket,
  type Verdict,
} from "./orchestrator";
import type { StatusKind } from "./status-indicator";
import { formatDuration } from "./system-format";

export type ReviewVisKind = "running" | "failed" | "waiting" | "passed";

export interface TicketReviewState {
  kind: ReviewVisKind;
  /** Shared StatusBadge visual kind (`status-indicator.ts`). */
  badgeKind: StatusKind;
  /** True only while a verifier turn is actively running. */
  live: boolean;
  /** Concise label shown on a ticket row. */
  label: string;
  /** Detailed reason or context for the tooltip. */
  tip: string;
  /** Whether a review timed out without submitting a verdict. */
  timedOut?: boolean;
  /** Whether the review is still open after the ticket was delivered. */
  postDelivery?: boolean;
  /** Whether the review was ended manually rather than passed by a verifier. */
  ended?: boolean;
}

export interface ReviewCounts {
  running: number;
  attention: number;
  waiting: number;
}

type Translate = (source: string, values?: Record<string, string>) => string;

const VERDICT_LABEL: Record<Verdict, string> = {
  pass: "Verifier: no blocking issues",
  blocking: "Verifier: blocking issues",
  environment: "Verifier: environment problem",
  real_failure: "Verifier: real failure",
};

const KIND_PRIORITY: Record<ReviewVisKind, number> = {
  failed: 0,
  running: 1,
  waiting: 2,
  passed: 3,
};

function clip(text: string, limit = 200): string {
  return text.length > limit ? `${text.slice(0, limit - 1)}…` : text;
}

function classifyCondition(
  ticket: Pick<
    Ticket,
    | "stage"
    | "waiting_for"
    | "activity"
    | "verifier_activity"
    | "verifier_stop_reason"
    | "reviewer"
    | "review_report_confirmed"
  >,
  condition: Acceptance,
  t: Translate,
  now: number,
): TicketReviewState | undefined {
  const retry = condition.review_retry;
  const slotWait = reviewWaiting(ticket);
  const postDelivery = ticket.stage === "delivered" && !!retry?.post_delivery;

  // 1. Running review (before delivery, or post-delivery).
  if (condition.status === "running" && (ticket.stage === "review" || postDelivery)) {
    const round = (retry?.rounds?.length ?? 0) + 1;
    const checkedAt = condition.checked_at ? Date.parse(condition.checked_at) : NaN;
    const minutes = Number.isFinite(checkedAt) ? Math.max(0, Math.floor((now - checkedAt) / 60000)) : undefined;
    const live = ticket.verifier_activity !== "stopped" && ticket.verifier_activity !== "idle";
    const label =
      minutes !== undefined
        ? t("Review {round} · {elapsed}", { round: String(round), elapsed: formatDuration(minutes * 60) })
        : t("Under review");
    const reviewer = ticket.reviewer
      ? [providerLabel(ticket.reviewer.provider), ticket.reviewer.endpoint, ticket.reviewer.model]
          .filter(Boolean)
          .join(" · ")
      : "";
    const budget = retry?.budget;
    const tip = [
      postDelivery ? t("Delivered · review in progress") : "",
      minutes !== undefined
        ? t("Reviewing · Round {round} · {minutes} min", { round: String(round), minutes: String(minutes) })
        : t("Under review"),
      reviewer,
      retry?.repair_attempts ? t("Repair {round}", { round: String(retry.repair_attempts) }) : "",
      budget ? t("Review budget: {summary}", { summary: reviewBudgetSummary(budget, t) }) : "",
      ticket.verifier_activity === "stopped" && ticket.verifier_stop_reason ? ticket.verifier_stop_reason : "",
    ]
      .filter(Boolean)
      .join(" · ");
    return { kind: "running", badgeKind: "review", live, label, tip, postDelivery };
  }

  // Queued for a slot: neither a failure nor a missing endpoint.
  if (slotWait && condition.kind === "review" && (!condition.met || postDelivery)) {
    const tip = [postDelivery ? t("Delivered") : "", waitingText(slotWait, t)].filter(Boolean).join(" · ");
    const label =
      condition.status === "failed" && !retry?.requested
        ? t("Repair queued for a slot")
        : t("Review queued for a slot");
    return { kind: "waiting", badgeKind: "waiting", live: false, label, tip, postDelivery };
  }

  // 2. Open / unmet review (or post-delivery retry/failure).
  if (!condition.met || postDelivery) {
    const budget = retry?.budget ?? retry?.rounds?.at(-1)?.budget ?? condition.verifier?.budget ?? null;
    const output = oneLine(condition.output);
    const timedOut = !!budget?.timed_out || /Review timed out without a verdict/i.test(output);
    const retryLimitReached = /automatic retry limit was reached/i.test(output);
    const failure = reviewFailure(condition);
    const isQuotaWait = failure?.kind === "quota" || failure?.kind === "rate_limit";
    const isWaitingOutput = /^(?:No verifier could review this:|Waiting for a reviewer:)/i.test(output);

    const failureHeadline = failure
      ? (() => {
          const reason = reviewFailureReason(failure);
          const text = t(reason.key, reason.params);
          return failure.endpoint_name
            ? t("Review failed on {endpoint}: {reason}", { endpoint: failure.endpoint_name, reason: text })
            : t("Review failed: {reason}", { reason: text });
        })()
      : "";

    const isFailed =
      timedOut ||
      condition.status === "failed" ||
      retryLimitReached ||
      !!retry?.repair_stopped ||
      (!!failure && !isQuotaWait);

    if (isFailed) {
      const label = timedOut ? t("Review timed out") : retry?.repair_stopped ? t("Review blocked") : t("Review failed");
      const verdictLine =
        condition.verifier && condition.verifier.verdict !== "pass"
          ? [t(VERDICT_LABEL[condition.verifier.verdict]), condition.verifier.summary].filter(Boolean).join(" · ")
          : "";
      const detail = timedOut
        ? [t("Timed out without verdict"), budget ? reviewBudgetSummary(budget, t) : "", output]
        : failure
          ? [failureHeadline, oneLine(failure.error) !== failureHeadline ? oneLine(failure.error) : ""]
          : verdictLine
            ? [verdictLine, retry?.repair_stopped ?? ""]
            : [output, retry?.repair_stopped ?? ""];
      const tip = clip([postDelivery ? t("Delivered") : "", ...detail].filter(Boolean).join(" · ") || label);
      return { kind: "failed", badgeKind: "failed", live: false, label, tip, timedOut, postDelivery };
    }

    const isWaiting =
      condition.status === "skipped" ||
      isQuotaWait ||
      isWaitingOutput ||
      !!retry?.requested ||
      postDelivery ||
      (ticket.stage === "review" && !isWorking(ticket));

    if (isWaiting) {
      const label = t("Waiting for review endpoint");
      const detail =
        (isQuotaWait && [failureHeadline, oneLine(failure?.error)]) || (output ? [output] : [t("Waiting for review")]);
      const tip = clip([postDelivery ? t("Delivered") : "", ...detail].filter(Boolean).join(" · "));
      return { kind: "waiting", badgeKind: "waiting", live: false, label, tip, postDelivery };
    }

    return undefined;
  }

  // 3. Passed or manually ended review.
  if (retry?.ended) {
    const tip = t(retry.ended.by === "brain" ? "Review ended by the brain" : "Review ended by you");
    return { kind: "passed", badgeKind: "stopped", live: false, label: t("Review ended"), tip, ended: true };
  }

  const tip = clip(
    oneLine(condition.verifier?.summary) || oneLine(condition.output) || t("Verifier: no blocking issues"),
  );
  return { kind: "passed", badgeKind: "delivered", live: false, label: t("Review passed"), tip };
}

/**
 * Whether a row's own state word stands down for the review badge beside it.
 * Running, failed and waiting reviews are said by the badge; the word would
 * repeat it or contradict it. Shared by every list row that shows both.
 */
export function reviewHidesRowWord(review: Pick<TicketReviewState, "kind"> | undefined): boolean {
  return review?.kind === "running" || review?.kind === "failed" || review?.kind === "waiting";
}

/**
 * Summarize a ticket's cross-review status for first-level UI (ticket rows and
 * the summary bar). Returns undefined before the ticket reaches review, or
 * when the ticket has no cross-review condition.
 */
export function ticketReviewState(
  ticket: Pick<
    Ticket,
    | "stage"
    | "activity"
    | "acceptance"
    | "verifier_activity"
    | "verifier_stop_reason"
    | "reviewer"
    | "review_report_confirmed"
    | "settle"
  >,
  t: Translate,
  now = Date.now(),
): TicketReviewState | undefined {
  if (ticket.stage !== "review" && ticket.stage !== "delivered") return undefined;
  const reviews = ticket.acceptance.filter(condition => condition.kind === "review");
  if (!reviews.length) return undefined;
  let best: TicketReviewState | undefined;
  for (const condition of reviews) {
    const candidate = classifyCondition(ticket, condition, t, now);
    if (!candidate) continue;
    if (!best || KIND_PRIORITY[candidate.kind] < KIND_PRIORITY[best.kind]) best = candidate;
  }
  return best;
}

const identity: Translate = source => source;

/**
 * Count open cross-reviews across tickets for the summary bar: how many are in
 * progress, how many failed/timed out (need attention), and how many are
 * waiting for a reviewer endpoint. Delivered tickets only count when a
 * post-delivery review is still open (`post_delivery` or `end_review`).
 */
export function reviewSummaryCounts(tickets: readonly Ticket[], now = Date.now()): ReviewCounts {
  let running = 0;
  let attention = 0;
  let waiting = 0;
  for (const ticket of tickets) {
    const state = ticketReviewState(ticket, identity, now);
    if (!state) continue;
    if (ticket.stage === "delivered" && !state.postDelivery && !reviewEndable(ticket)) continue;
    if (state.kind === "running") running++;
    else if (state.kind === "failed") attention++;
    else if (state.kind === "waiting") waiting++;
  }
  return { running, attention, waiting };
}
