/**
 * What a super agent's client switch offers and says
 * (docs/super-agent.md, "项目内切换客户端").
 *
 * A super agent moves to another client in place from the same endpoint menu
 * an ordinary session uses (ChatEndpointChoices). Which clients are offered
 * comes from the server's coordinator list (`can_coordinate()`), never from a
 * list here. Pure, so the choices and the record wording are testable.
 */
import type { EndpointProfile, ProviderKind } from "@tendly/protocol";
import { providerLabel } from "./clients";
import { handoffChoices, type HandoffChoice } from "./handoff";
import { profileUsable } from "./profile-preferences";
import type { BrainClientSwitch, Coordinator } from "./orchestrator";

type Translate = (text: string, values?: Record<string, string | number>) => string;

/**
 * The clients and endpoints the endpoint menu offers a super agent: every
 * other client the server lets coordinate and that is installed, on each of
 * its endpoints that can start. The same-client endpoints are the ordinary
 * menu's own rows.
 */
export function brainSwitchChoices(
  current: ProviderKind,
  profiles: readonly EndpointProfile[],
  coordinators: readonly Coordinator[],
  t: Translate,
): HandoffChoice[] {
  const allowed = new Set(
    coordinators
      .filter(client => client.present && client.capabilities?.coordinate !== false)
      .map(client => client.provider),
  );
  return handoffChoices(
    current,
    profiles.filter(profile => allowed.has(profile.provider) && profileUsable(profile)),
    t,
  );
}

/** "Claude Code → Codex", for a record row. */
export function switchDirection(record: BrainClientSwitch, t: Translate): string {
  return t("{from} → {to}", {
    from: providerLabel(record.from_provider),
    to: providerLabel(record.to_provider),
  });
}

/** The endpoint, model and depth the new client started with, as one line. */
export function switchConfiguration(
  record: BrainClientSwitch,
  profiles: readonly EndpointProfile[],
  t: Translate,
): string {
  const profile = profiles.find(entry => entry.id === record.to_endpoint_id);
  const model = record.to_model ?? profile?.model ?? "";
  const effort = record.to_effort ?? profile?.effort ?? "";
  return [profile?.name ?? t("Unnamed endpoint"), model, effort].filter(part => !!part).join(" · ");
}
