/**
 * Handing a super agent off to another client (docs/super-agent.md).
 *
 * A brain stays on its client. Handing it off starts a new super agent on
 * the chosen client and endpoint, which takes over the open requirements,
 * tickets and inbox with the recent conversation; this one stops, marked
 * handed off, and links to the new one. A turn in progress is waited for.
 */
import type { ProviderKind, Session } from "@tendly/protocol";
import { json, request, sessionPath } from "./api";
import type { HandoffChoice } from "./handoff";

export interface BrainHandoffStatus {
  handed_off_to: string | null;
  taken_over_from: string | null;
  pending: { provider: ProviderKind; endpoint_profile_id: string; model?: string | null } | null;
}

export type BrainHandoffResult =
  { handoff: "done"; session: Session } | { handoff: "queued"; to: { provider: ProviderKind }; message: string };

const path = (brain: string) => `/orchestrator/brains/${encodeURIComponent(brain)}/handoff`;

export function handoffBody(choice: HandoffChoice): { provider: ProviderKind; endpoint_profile_id: string } {
  if (!choice.profileId) throw new Error("A handoff needs an endpoint");
  return { provider: choice.provider, endpoint_profile_id: choice.profileId };
}

export function handBrainOff(brain: string, choice: HandoffChoice): Promise<BrainHandoffResult> {
  return request<BrainHandoffResult>(path(brain), json("POST", handoffBody(choice)));
}

export function loadBrainHandoff(brain: string): Promise<BrainHandoffStatus> {
  return request<BrainHandoffStatus>(path(brain));
}

/** A handoff still waiting for the turn is dropped as a restart is. */
export function cancelBrainHandoff(brain: string): Promise<unknown> {
  return request(`${sessionPath(brain)}/restart`, { method: "DELETE" });
}

/** Whether the brain may still be handed off: not already, and none waits. */
export function canHandOff(status: BrainHandoffStatus | undefined): boolean {
  return !status?.handed_off_to && !status?.pending;
}

/** The handed-off event a stopped brain's conversation ends with, if any. */
export function handedOffTo(events: readonly { type: string; to?: unknown }[]): string | undefined {
  for (let i = events.length - 1; i >= 0; i--) {
    const event = events[i];
    if (event?.type === "handed_off" && typeof event.to === "string") return event.to;
  }
  return undefined;
}
