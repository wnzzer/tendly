/**
 * How a later look at the ledger tells that an action has happened although
 * its answer never came: one test per action, against the ticket as it was
 * when the person acted. What leaves no trace of its own (a message, an
 * interrupt) has none here, and is said to be unknown instead of guessed.
 */
import { conditionKey, type LedgerActionTarget } from "./ledger-actions";
import {
  reviewEndable,
  type RequirementView,
  type RiskTier,
  type Ticket,
  type TicketConfiguration,
} from "./orchestrator";

const onTicket =
  (id: string, holds: (ticket: Ticket) => boolean) =>
  (view: RequirementView): boolean => {
    const ticket = view.tickets.find(item => item.id === id);
    return !!ticket && holds(ticket);
  };
const about = (ticket: Ticket) => ({ id: ticket.id, requirementId: ticket.requirement_id });
const personsLeft = (ticket: Ticket) => ticket.acceptance.filter(item => item.kind === "person" && !item.met).length;

/** Bound to the report that was read, so a second one cannot accept something else. */
export const accepting = (before: Ticket): LedgerActionTarget => ({
  ...about(before),
  kind: "accept",
  repeatable: true,
  // Not every acceptance delivers: with checks still open it is the person's word that is kept.
  done: onTicket(
    before.id,
    now =>
      now.stage === "delivered" ||
      (!!now.review_report_confirmed && !before.review_report_confirmed) ||
      (personsLeft(before) > 0 && personsLeft(now) === 0),
  ),
});
export const settling = (before: Ticket): LedgerActionTarget => ({
  ...about(before),
  kind: "settle",
  repeatable: true,
  done: onTicket(before.id, now => now.stage === "delivered"),
});
/** One request for them all; when they are of several requirements, no one view can tell. */
export function endingReviews(tickets: readonly Ticket[]): LedgerActionTarget {
  const [first] = tickets;
  const ids = tickets.map(ticket => ticket.id);
  return {
    ...about(first),
    ids,
    kind: "end_review",
    repeatable: true,
    ...(tickets.every(ticket => ticket.requirement_id === first.requirement_id)
      ? { done: view => !view.tickets.some(ticket => ids.includes(ticket.id) && reviewEndable(ticket)) }
      : {}),
  };
}
export const ticking = (before: Ticket, index: number, checked: boolean): LedgerActionTarget => ({
  ...about(before),
  kind: "check",
  repeatable: true,
  done: onTicket(before.id, now => now.acceptance[index]?.met === checked),
});
export const tickingRequirement = (requirementId: string, index: number, checked: boolean): LedgerActionTarget => ({
  id: conditionKey(requirementId, index),
  requirementId,
  condition: index,
  kind: "check",
  repeatable: true,
  done: view => view.requirement.acceptance[index]?.met === checked,
});
export const approving = (id: string): LedgerActionTarget => ({
  id,
  requirementId: id,
  kind: "approve",
  repeatable: true,
  done: view => view.requirement.status !== "draft",
});
export const retrying = (before: Ticket): LedgerActionTarget => ({
  ...about(before),
  kind: "retry",
  repeatable: true,
  done: onTicket(before.id, now => now.stage !== before.stage || (!!before.start_error && !now.start_error)),
});
/** Asked twice it would replace the new worker too, so it is never offered again unseen. */
export const restarting = (before: Ticket): LedgerActionTarget => ({
  ...about(before),
  kind: "restart",
  done: onTicket(
    before.id,
    now =>
      now.session_id !== before.session_id ||
      (now.restarts?.length ?? 0) > (before.restarts?.length ?? 0) ||
      // Sent out anew to a machine it waits in the queue first.
      (before.stage !== "queued" && now.stage === "queued") ||
      now.machine !== before.machine,
  ),
});
/** Asked twice it finds the same message on its way, so it may be sent again. */
export const goingOn = (before: Ticket): LedgerActionTarget => ({
  ...about(before),
  kind: "continue",
  repeatable: true,
  done: onTicket(before.id, now => !!now.remote?.continuing),
});
export const configuring = (before: Ticket, to: TicketConfiguration): LedgerActionTarget => ({
  ...about(before),
  kind: "executor",
  repeatable: true,
  done: onTicket(
    before.id,
    now =>
      now.endpoint_id === to.endpointId &&
      (now.model ?? "") === to.model &&
      (now.effort ?? "") === to.effort &&
      (to.codex_fast === undefined || !!now.codex_fast === to.codex_fast),
  ),
});
export const adopting = (before: Ticket): LedgerActionTarget => ({
  ...about(before),
  kind: "adopt",
  repeatable: true,
  done: onTicket(before.id, now => now.stage !== before.stage || now.last_report?.id !== before.last_report?.id),
});
const checked = (items: RequirementView["requirement"]["acceptance"]) =>
  JSON.stringify(items.map(item => [item.status, item.checked_at]));
export const rechecking = (before: Ticket): LedgerActionTarget => ({
  ...about(before),
  kind: "recheck",
  repeatable: true,
  done: onTicket(before.id, now => checked(now.acceptance) !== checked(before.acceptance)),
});
export const recheckingRequirement = ({ requirement }: RequirementView): LedgerActionTarget => ({
  id: requirement.id,
  requirementId: requirement.id,
  kind: "recheck",
  repeatable: true,
  done: view => checked(view.requirement.acceptance) !== checked(requirement.acceptance),
});
/** Asked twice it would leave out the next endpoint as well. */
export const switchingReview = (before: Ticket): LedgerActionTarget => ({
  ...about(before),
  kind: "switch_review",
  done: onTicket(before.id, now => JSON.stringify(now.acceptance) !== JSON.stringify(before.acceptance)),
});
export const changingRisk = (before: Ticket, tier: RiskTier): LedgerActionTarget => ({
  ...about(before),
  kind: "check",
  repeatable: true,
  done: onTicket(before.id, now => now.risk?.tier === tier),
});
export const releasing = (requirementId: string, tickets: readonly string[]): LedgerActionTarget => ({
  id: requirementId,
  requirementId,
  kind: "accept",
  tickets,
  repeatable: true,
  done: view => tickets.every(id => view.tickets.find(ticket => ticket.id === id)?.stage === "delivered"),
});
export const cancelling = (before: Ticket): LedgerActionTarget => ({
  ...about(before),
  kind: "cancel",
  repeatable: true,
  done: onTicket(before.id, now => now.stage === "cancelled"),
});
export const cancellingRequirement = (id: string): LedgerActionTarget => ({
  id,
  requirementId: id,
  kind: "cancel",
  repeatable: true,
  done: view => view.requirement.status === "cancelled",
});
export const sending = (ticket: Ticket): LedgerActionTarget => ({ ...about(ticket), kind: "send" });
export const interrupting = (ticket: Ticket): LedgerActionTarget => ({ ...about(ticket), kind: "interrupt" });
