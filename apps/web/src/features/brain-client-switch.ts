/**
 * What the "switch client" dialog offers and says
 * (docs/super-agent.md, "项目内切换客户端").
 *
 * A super agent can be moved to another client in place: the same session, the
 * same ledger, a new native context. Which clients are offered comes from the
 * server's coordinator list (`can_coordinate()`), never from a list here; which
 * endpoints are offered comes from the endpoint list with its usability
 * judgement. Everything in this file is pure so the wording and the choices
 * can be tested without a browser.
 */
import type { EndpointProfile, ProviderKind } from "@tendly/protocol";
import { providerLabel } from "./clients";
import { preferredProfileSelection, unusableReason } from "./profile-preferences";
import type { BrainClientSwitch, Coordinator } from "./orchestrator";

type Translate = (text: string, values?: Record<string, string | number>) => string;

/** An endpoint the target client could start on, and why not when it cannot. */
export interface SwitchEndpoint {
  profile: EndpointProfile;
  usable: boolean;
  /** Why it cannot be chosen (an i18n key), or "" when it can. */
  reason: string;
}

/** A client a super agent can be moved to, with where it can start. */
export interface SwitchTarget {
  provider: ProviderKind;
  label: string;
  present: boolean;
  endpoints: SwitchEndpoint[];
  /** Why the client cannot be chosen at all (an i18n key), or "". */
  blocked: string;
  /** What the client does differently as the brain (`Capabilities.limits`). */
  limits: readonly string[];
}

/**
 * The clients on offer: every coordinating client except the one the brain is
 * on now, each with its endpoints and the reasons it may not be usable. A
 * client that is not installed is listed as blocked rather than hidden, so an
 * empty dialog never looks like a bug.
 */
export function switchTargets(
  coordinators: readonly Coordinator[],
  profiles: readonly EndpointProfile[],
  current: ProviderKind,
  t: Translate,
): SwitchTarget[] {
  return coordinators
    .filter(client => client.capabilities?.coordinate !== false)
    .filter(client => client.provider !== current)
    .map(client => {
      const endpoints = profiles
        .filter(profile => profile.provider === client.provider)
        .map(profile => ({
          profile,
          usable: profile.usable !== false,
          reason: profile.usable === false ? t(unusableReason(profile)) : "",
        }));
      const blocked = !client.present
        ? t("Not installed on this host")
        : endpoints.some(endpoint => endpoint.usable)
          ? ""
          : t("No usable endpoint for {client}", { client: client.label || providerLabel(client.provider) });
      return {
        provider: client.provider,
        label: client.label || providerLabel(client.provider),
        present: client.present,
        endpoints,
        blocked,
        limits: client.capabilities?.limits ?? [],
      };
    });
}

/**
 * The endpoint the dialog preselects for a target: the one this client last
 * used while it is still usable, otherwise nothing (`PROFILE_CHOICE_REQUIRED`)
 * so the person chooses, exactly like creating a super agent.
 */
export function switchEndpointSelection(
  provider: ProviderKind,
  profiles: readonly EndpointProfile[],
  lastUsed?: string | null,
): string {
  return preferredProfileSelection(provider, [...profiles], lastUsed);
}

/**
 * What the confirmation dialog promises: a new native context, the earlier
 * conversation carried as text only, the client's own tools and permissions,
 * and a ledger nothing touches.
 */
export function switchNotes(target: Pick<SwitchTarget, "label" | "limits">, t: Translate): string[] {
  return [
    t(
      "A new native conversation starts in {client}. The conversation above goes to it as text (about 16k tokens); earlier tool calls, native sessions and permission decisions do not.",
      { client: target.label },
    ),
    t("Tools, the permission mode, the model and the thinking depth follow {client}'s own settings.", {
      client: target.label,
    }),
    t("Requirements, tickets, the record and queued reports stay. Running workers are not affected."),
    t("The new endpoint's balance and usage readings replace the current ones."),
    ...target.limits.map(limit => t(limit)),
  ];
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
