/**
 * What the drawer's batch bar does to each selected ticket's session
 * Send queues a message for the ticket. Steer asks to reach the current
 * turn. Interrupt acts on the specific session displayed in the drawer.
 */
import { errorMessage, json, request, sessionPath } from "./api";
import { randomId } from "./random-id";
import type { RoutingReceipt, Ticket } from "./orchestrator";

export type BatchAction = "send" | "steer" | "interrupt";
export type BatchCall = "message" | "steer" | "interrupt";
export type BatchSkip = "idle" | "no_session";

export interface BatchStep {
  ticket: Ticket;
  call?: BatchCall;
  /** Why it was left out. */
  skip?: BatchSkip;
}

/**
 * Whether its worker is in a turn: working or held on an approval. The
 * server says "working"; "running" is what older gateways called it.
 */
export const busy = (ticket: Ticket) =>
  ticket.activity === "working" || ticket.activity === "running" || ticket.activity === "waiting_for_approval";

/** Selectable in the drawer: it has a worker to talk to. */
export const reachable = (ticket: Ticket) =>
  !!ticket.session_id && ticket.stage !== "delivered" && ticket.stage !== "cancelled";

export function batchPlan(action: BatchAction, tickets: readonly Ticket[]): BatchStep[] {
  return tickets.map(ticket => {
    if (!ticket.session_id) return { ticket, skip: "no_session" };
    if (action === "interrupt") return busy(ticket) ? { ticket, call: "interrupt" } : { ticket, skip: "idle" };
    return { ticket, call: action === "send" ? "message" : "steer" };
  });
}

export interface BatchOutcome extends BatchStep {
  error?: string;
  queued?: boolean;
  parked?: boolean;
}

/** Carries the plan out, each session on its own: one refusal does not stop the others. */
export async function runBatch(steps: readonly BatchStep[], content: string): Promise<BatchOutcome[]> {
  return Promise.all(
    steps.map(async step => {
      if (!step.call) return step;
      const path = `${sessionPath(step.ticket.session_id!)}/conversation/${step.call}`;
      const body =
        step.call === "interrupt"
          ? {}
          : { id: randomId(), content, target_ref: step.ticket.ref ?? { kind: "ticket", id: step.ticket.id } };
      try {
        const receipt = await request<RoutingReceipt>(path, json("POST", body));
        return {
          ...step,
          ...(receipt?.delivery === "queued" ? { queued: true } : {}),
          ...(receipt?.delivery === "parked" ? { parked: true } : {}),
          ...((receipt?.delivery === "closed" || receipt?.delivery === "uncertain") && receipt.reason
            ? { error: receipt.reason }
            : {}),
        };
      } catch (error) {
        return { ...step, error: errorMessage(error) };
      }
    }),
  );
}
