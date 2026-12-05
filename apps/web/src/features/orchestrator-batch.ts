/**
 * What the drawer's batch bar does to each selected ticket's session
 * (docs/super-agent.md): send waits for an idle worker, steer reaches a
 * running turn (or, for a client that cannot steer, its next one), interrupt
 * stops a running turn. A ticket the action cannot reach is skipped and says
 * why, never sent to in some other way.
 */
import { errorMessage, json, request, sessionPath } from "./api";
import { randomId } from "./random-id";
import { agentClient } from "./clients";
import type { Ticket } from "./orchestrator";

export type BatchAction = "send" | "steer" | "interrupt";
export type BatchCall = "message" | "steer" | "interrupt";
export type BatchSkip = "busy" | "idle" | "no_session";

export interface BatchStep {
  ticket: Ticket;
  call?: BatchCall;
  /** Why it was left out. */
  skip?: BatchSkip;
  /** Steered to a client that cannot steer: it waits for the next turn. */
  queued?: boolean;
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
    if (action === "send") return busy(ticket) ? { ticket, skip: "busy" } : { ticket, call: "message" };
    const queued = busy(ticket) && agentClient(ticket.provider)?.steers === false;
    return queued ? { ticket, call: "steer", queued } : { ticket, call: "steer" };
  });
}

export interface BatchOutcome extends BatchStep {
  error?: string;
}

/** Carries the plan out, each session on its own: one refusal does not stop the others. */
export async function runBatch(steps: readonly BatchStep[], content: string): Promise<BatchOutcome[]> {
  return Promise.all(
    steps.map(async step => {
      if (!step.call) return step;
      const path = `${sessionPath(step.ticket.session_id!)}/conversation/${step.call}`;
      const body = step.call === "interrupt" ? {} : { id: randomId(), content };
      try {
        await request(path, json("POST", body));
        return step;
      } catch (error) {
        return { ...step, error: errorMessage(error) };
      }
    }),
  );
}
