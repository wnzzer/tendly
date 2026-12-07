import type { EndpointProfile, EndpointUnusableReason, ProviderKind } from "@tendly/protocol";

/**
 * Which endpoint a new session, super agent or endpoint switch starts on.
 *
 * There is no default endpoint. Every choice is explicit; the form only
 * preselects the endpoint this client last used (remembered by the server in
 * preferences, `last_endpoint_profile_id`) while it is still usable. With no
 * such endpoint nothing is preselected, and with no usable endpoint at all
 * the form points to the endpoint settings instead (docs/endpoint-profiles.md).
 */
export const PROFILE_CHOICE_REQUIRED = "__choose_profile__";
/** No usable endpoint for this client yet: one has to be added or fixed before a session can start. */
export const PROFILE_NONE = "__no_profile__";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** Whether the server says this endpoint can start a session now. A server that does not say counts it usable. */
export function profileUsable(profile: Pick<EndpointProfile, "usable">): boolean {
  return profile.usable !== false;
}

const REASONS: Record<EndpointUnusableReason, string> = {
  disabled: "Endpoint disabled",
  no_key: "No key saved",
  incomplete: "Not configured · needs a separate sign-in",
  signed_out: "Signed out",
  quota_exhausted: "Usage limit used up",
  balance_exhausted: "Balance used up",
  catalog_auth_rejected: "The model catalog rejected its credentials or account",
  turn_auth_rejected: "Recent turns were rejected for credentials or account access",
  model_unavailable: "Recent turns could not route to the selected model",
};

/**
 * Whether the person paused this endpoint: the list says so as `enabled`;
 * otherwise a pause counts until its `until` passes.
 */
export function endpointPaused(profile: Pick<EndpointProfile, "enabled" | "disabled">, now = Date.now()): boolean {
  if (profile.enabled !== undefined) return !profile.enabled;
  const pause = profile.disabled;
  return !!pause && (!pause.until || Date.parse(pause.until) > now);
}

/** Why an endpoint cannot be chosen, untranslated (an i18n key), or "" when it can. */
export function unusableReason(profile: Pick<EndpointProfile, "usable" | "reason">): string {
  if (profileUsable(profile)) return "";
  return (profile.reason && REASONS[profile.reason]) || "Unavailable";
}

/** A terminal needs no endpoint; an agent client always runs on a usable one of its own. */
export function isProfileSelectionValid(
  provider: ProviderKind,
  selection: string,
  profiles: EndpointProfile[],
): boolean {
  if (selection === "") return provider === "terminal";
  return (
    UUID.test(selection) &&
    profiles.some(profile => profile.id === selection && profile.provider === provider && profileUsable(profile))
  );
}

/**
 * What a form preselects: the endpoint this client last used, while it is
 * still usable; otherwise nothing (the person chooses), or PROFILE_NONE when
 * this client has no usable endpoint at all.
 */
export function preferredProfileSelection(
  provider: ProviderKind,
  profiles: EndpointProfile[],
  lastUsed?: string | null,
): string {
  if (provider === "terminal") return "";
  if (lastUsed && isProfileSelectionValid(provider, lastUsed, profiles)) return lastUsed;
  return profiles.some(profile => profile.provider === provider && profileUsable(profile))
    ? PROFILE_CHOICE_REQUIRED
    : PROFILE_NONE;
}
