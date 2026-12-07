import { test } from "node:test";
import assert from "node:assert/strict";
import {
  PROFILE_CHOICE_REQUIRED,
  PROFILE_NONE,
  endpointPaused,
  isProfileSelectionValid,
  preferredProfileSelection,
  profileUsable,
  unusableReason,
} from "./profile-preferences.ts";

const CLAUDE = "561f95d2-7fa3-4be2-bb81-d2ce0a80a851";
const CLAUDE_OTHER = "97cbb3a8-6bf3-41bb-b46b-9957ce773292";
const CODEX = "d46aa367-9b50-414c-b91f-5d65ee498513";
const BLANK = "5a4e1046-0f54-43ca-a82a-cea0d540d19b";
const DELETED = "af7b448c-e998-415d-bc53-576523f330a1";
const profile = (id, provider = "claude_code", usable = true, reason = null) => ({
  id,
  provider,
  name: "Account label",
  endpoint_url: null,
  model: null,
  permission_mode: "native",
  secret_ref: null,
  created_at: "now",
  usable,
  reason,
});

test("there is no default: nothing is preselected without a usable last-used endpoint", () => {
  // Even a sole usable endpoint is chosen, not assumed.
  assert.equal(preferredProfileSelection("claude_code", [profile(CLAUDE)]), PROFILE_CHOICE_REQUIRED);
  assert.equal(
    preferredProfileSelection("claude_code", [profile(CLAUDE), profile(CLAUDE_OTHER)]),
    PROFILE_CHOICE_REQUIRED,
  );
  assert.equal(preferredProfileSelection("terminal", [profile(CLAUDE)]), "");
});

test("the endpoint this client last used is preselected while it is still usable", () => {
  const profiles = [profile(CLAUDE), profile(CLAUDE_OTHER), profile(CODEX, "codex")];
  assert.equal(preferredProfileSelection("claude_code", profiles, CLAUDE_OTHER), CLAUDE_OTHER);
  // Another client's, a deleted one, or one that is no longer usable is not.
  assert.equal(preferredProfileSelection("claude_code", profiles, CODEX), PROFILE_CHOICE_REQUIRED);
  assert.equal(preferredProfileSelection("claude_code", profiles, DELETED), PROFILE_CHOICE_REQUIRED);
  const spent = [profile(CLAUDE, "claude_code", false, "quota_exhausted"), profile(CLAUDE_OTHER)];
  assert.equal(preferredProfileSelection("claude_code", spent, CLAUDE), PROFILE_CHOICE_REQUIRED);
});

test("with no usable endpoint for a client the form asks for one to be set up", () => {
  assert.equal(preferredProfileSelection("claude_code", []), PROFILE_NONE);
  assert.equal(preferredProfileSelection("claude_code", [profile(CODEX, "codex")]), PROFILE_NONE);
  assert.equal(
    preferredProfileSelection("claude_code", [profile(BLANK, "claude_code", false, "incomplete")], BLANK),
    PROFILE_NONE,
  );
});

test("an unusable endpoint cannot be chosen, and says why", () => {
  const blank = profile(BLANK, "claude_code", false, "incomplete");
  const profiles = [profile(CLAUDE), blank, profile(CODEX, "codex")];
  assert.equal(isProfileSelectionValid("claude_code", BLANK, profiles), false);
  assert.equal(isProfileSelectionValid("claude_code", CLAUDE, profiles), true);
  assert.equal(isProfileSelectionValid("claude_code", CODEX, profiles), false);
  assert.equal(isProfileSelectionValid("claude_code", PROFILE_CHOICE_REQUIRED, profiles), false);
  assert.equal(isProfileSelectionValid("claude_code", "", profiles), false);
  assert.equal(isProfileSelectionValid("terminal", "", []), true);
  assert.equal(profileUsable(blank), false);
  assert.equal(unusableReason(blank), "Not configured · needs a separate sign-in");
  assert.equal(unusableReason(profile(CLAUDE, "claude_code", false, "no_key")), "No key saved");
  assert.equal(unusableReason(profile(CLAUDE, "claude_code", false, "signed_out")), "Signed out");
  assert.equal(unusableReason(profile(CLAUDE, "claude_code", false, "balance_exhausted")), "Balance used up");
  assert.equal(unusableReason(profile(CLAUDE)), "");
  // An older server that does not say counts as usable.
  assert.equal(profileUsable({}), true);
});

test("a paused endpoint says so, and a pause past its end no longer counts", () => {
  const now = Date.parse("2026-12-07T12:00:00Z");
  assert.equal(unusableReason(profile(CLAUDE, "claude_code", false, "disabled")), "Endpoint disabled");
  assert.equal(endpointPaused({ enabled: false }), true);
  assert.equal(
    endpointPaused({ enabled: true, disabled: { at: "2026-12-07T00:00:00Z" } }),
    false,
    "the list's word wins",
  );
  assert.equal(endpointPaused({ disabled: { at: "2026-12-07T00:00:00Z" } }, now), true);
  assert.equal(endpointPaused({ disabled: { at: "x", until: "2026-12-07T13:00:00Z" } }, now), true);
  assert.equal(endpointPaused({ disabled: { at: "x", until: "2026-12-07T11:00:00Z" } }, now), false);
  assert.equal(endpointPaused({}), false);
});
