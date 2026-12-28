import {
  acceptanceStatus,
  checksUnderWay,
  isWorking,
  ticketAttention,
  workingAfterDelivery,
  type Ticket,
} from "./orchestrator";
import { remoteTrouble } from "./ticket-remote";

/**
 * The corner mark a ticket row puts on its worker's client icon: the ticket's
 * stage, in the same language as the session list's badge (`session-badge.ts`).
 *
 * Every kind differs in shape as well as colour, so it still reads without
 * telling teal from amber: a hollow ring (queued; with clock hands when it only waits for a free slot or
 * quota), a ring with a gap that turns
 * (starting), a solid dot (running), a hollow dot (idle between turns), a half
 * dot (a verifier is reviewing, or checks are running), "!" (needs you), "–" (blocked), "×" (could
 * not start), "✓" (delivered) and "⊘" (cancelled). Only the two kinds that say
 * something is moving -- `starting` and `running`, and `review` while its
 * verifier works -- are animated, and not at all under reduced motion.
 */
export type TicketBadgeKind =
  | "draft"
  | "queued"
  | "lined"
  | "starting"
  | "running"
  | "idle"
  | "review"
  | "waiting"
  | "blocked"
  | "failed"
  | "delivered"
  | "cancelled";

export interface TicketBadge {
  kind: TicketBadgeKind;
  /** English label to translate, said by the icon's title and aria-label. */
  labelKey: string;
  /** Whether the mark moves: something is under way right now. */
  live: boolean;
}

const LABEL: Record<TicketBadgeKind, string> = {
  draft: "Draft",
  queued: "Queued",
  lined: "Queued, waiting for a free slot",
  starting: "Worker starting",
  running: "Running",
  idle: "Worker idle",
  review: "Under cross-review",
  waiting: "Needs you",
  blocked: "Blocked",
  failed: "Could not start",
  delivered: "Delivered",
  cancelled: "Cancelled",
};

const badge = (kind: TicketBadgeKind, live = false): TicketBadge => ({ kind, labelKey: LABEL[kind], live });

const verifierWorking = (ticket: Ticket) =>
  ticket.verifier_activity === "working" || ticket.verifier_activity === "starting";

const reviewPending = (ticket: Ticket) =>
  !!ticket.acceptance?.some(
    condition => condition.kind === "review" && !condition.met && acceptanceStatus(condition) !== "failed",
  );

export function ticketBadge(ticket: Ticket): TicketBadge {
  if (ticket.stage === "cancelled") return badge("cancelled");
  if (ticket.stage === "draft") return badge("draft");
  if (workingAfterDelivery(ticket)) {
    if (ticketAttention(ticket)?.kind === "approval") return badge("waiting");
    return ticket.activity === "starting"
      ? badge("starting", true)
      : isWorking(ticket)
        ? badge("running", true)
        : badge("waiting");
  }
  if (ticket.stage === "delivered") return badge("delivered");
  switch (ticketAttention(ticket)?.kind) {
    case "start_failed":
      return badge("failed");
    case "held":
    case "stuck":
      return badge("blocked");
    case "ready":
      // Handed over: in review while a verifier on another client reads it or
      // is still to, else what is left is the person's.
      return verifierWorking(ticket) || reviewPending(ticket)
        ? badge("review", verifierWorking(ticket))
        : badge("waiting");
    case "watchdog":
      // A quiet worker is the watchdog's to name; the mark still says whether it is in a turn.
      return isWorking(ticket) ? badge("running", true) : badge("waiting");
    case undefined:
      break;
    default:
      return badge("waiting");
  }
  if (checksUnderWay(ticket)) return { ...badge("review", true), labelKey: "Running checks" };
  // Only waiting for a slot or quota: a ring with clock hands, neutral, nothing to do.
  if (ticket.stage === "queued") return badge(ticket.waiting_for ? "lined" : "queued");
  // On another machine: running for all anyone knows, and nothing moves that nobody sees.
  const trouble = remoteTrouble(ticket);
  if (trouble) return { ...badge("idle"), labelKey: trouble.label };
  if (ticket.activity === "starting") return badge("starting", true);
  if (isWorking(ticket)) return badge("running", true);
  // Running with a worker between turns, or one not started yet.
  return badge("idle");
}
