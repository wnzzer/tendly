/**
 * Who runs a ticket, as the drawer and the ticket details name it: client,
 * endpoint, model and thinking depth, each already in the person's language.
 */
import type { EndpointProfile } from "@tendly/protocol";
import { providerLabel } from "./clients";
import type { Ticket } from "./orchestrator";
import { machineName } from "./ticket-remote";
import { effortLabel } from "./reasoning-effort";

export interface TicketExecutorParts {
  client: string;
  endpoint: string;
  model: string;
  effort: string;
}

export function ticketExecutor(
  ticket: Ticket,
  profiles: readonly EndpointProfile[],
  t: (source: string, values?: Record<string, string>) => string,
): TicketExecutorParts {
  const profile = profiles.find(profile => profile.id === ticket.endpoint_id);
  const effort = ticket.effort_ignored
    ? ticket.effective_effort
    : (ticket.effective_effort ?? ticket.effort ?? profile?.effort);
  return {
    client: providerLabel(ticket.provider),
    endpoint: ticket.machine
      ? t("Endpoint on {machine}", { machine: machineName(ticket, t) })
      : (profile?.name ?? t(ticket.endpoint_id ? "Unknown endpoint" : "No endpoint chosen")),
    model: ticket.effective_model ?? ticket.model ?? profile?.model ?? t("Endpoint model"),
    effort: effort ? effortLabel(effort) : t("Client default"),
  };
}
