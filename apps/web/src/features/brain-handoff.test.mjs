import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import {
  canHandOff,
  cancelBrainHandoff,
  cancelBrainSwitch,
  switchBrain,
  handBrainOff,
  handedOffTo,
  handoffBody,
  loadBrainHandoff,
} from "./brain-handoff.ts";
import { handoffChoices } from "./handoff.ts";
import { zhCN } from "../i18n/index.ts";
import { markupOf } from "../source-text.mjs";

const t = (text, values = {}) => text.replace(/\{(\w+)\}/g, (_, key) => String(values[key] ?? ""));
const profile = (id, provider) => ({ id, provider, name: `${provider} ${id}`, environment: {} });

test("a super agent is offered every other client's endpoints, never its own", () => {
  const choices = handoffChoices(
    "codex",
    [profile("a", "codex"), profile("b", "claude_code"), profile("c", "gemini")],
    t,
  );
  assert.deepEqual(
    choices.map(choice => [choice.provider, choice.profileId]),
    [
      ["claude_code", "b"],
      ["gemini", "c"],
    ],
  );
  assert.deepEqual(handoffBody(choices[0]), { provider: "claude_code", endpoint_profile_id: "b" });
  assert.throws(() => handoffBody({ ...choices[0], profileId: null }));
});

test("a brain handed off, or with a handoff waiting, offers no other", () => {
  const status = overrides => ({ handed_off_to: null, taken_over_from: null, pending: null, ...overrides });
  assert.equal(canHandOff(status()), true);
  assert.equal(canHandOff(status({ taken_over_from: "x" })), true, "a successor may move on again");
  assert.equal(canHandOff(status({ handed_off_to: "n" })), false);
  assert.equal(canHandOff(status({ pending: { provider: "pi", endpoint_profile_id: "e" } })), false);
});

test("the conversation's last handed-off event names the successor", () => {
  assert.equal(handedOffTo([{ type: "message" }]), undefined);
  assert.equal(
    handedOffTo([{ type: "handed_off", to: "a" }, { type: "message" }, { type: "handed_off", to: "b" }]),
    "b",
  );
});

test("the endpoint menu offers an in-place switch and explicitly labels the separate new brain", () => {
  const menu = markupOf(new URL("./ChatEndpointChoices.vue", import.meta.url));
  assert.ok(menu.includes(`newBrainOnly ? "Hand off to a new super agent…" : "Switch to another client"`));
  const pane = markupOf(new URL("./ChatSessionPane.vue", import.meta.url));
  for (const needle of [
    "switchTarget && orchestrator",
    "confirmSwitch",
    "cancelPendingSwitch",
    "brainHandoff?.switch_pending",
    "brainHandoff?.handed_off_to",
    "brainHandoff?.pending",
    "openSuccessor",
    "cancelPendingHandoff",
    "handoffTarget && orchestrator",
  ])
    assert.ok(pane.includes(needle), needle);
  for (const key of [
    "Switch in this chat",
    "Switch after this turn",
    "Cancel switch",
    "Hand off to a new super agent…",
    "Starts a new super agent there that takes over the open work and inbox; this one stops, marked handed off.",
    "Hand this super agent off to {provider}?",
    "A new super agent on {provider} · {endpoint} takes over the open requirements, tickets and inbox, with the recent conversation. This one stops, marked handed off; a turn in progress is finished first.",
    "Hand off",
    "This super agent was handed off",
    "Its open requirements, tickets and inbox moved to the new super agent. This conversation is kept as it was.",
    "Open the new super agent",
    "Hands off to {provider} when this turn ends",
    "Cancel handoff",
  ])
    assert.ok(zhCN[key], key);
  assert.equal(zhCN["Super agent"], "超级 Agent");
  assert.equal(zhCN["Hand off to a new super agent…"], "新建超级 Agent 并交接…");
});

let calls, previousFetch;
beforeEach(() => {
  calls = [];
  previousFetch = globalThis.fetch;
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), method: init.method ?? "GET", body: init.body });
    if (init.method === "POST") return Response.json({ handoff: "done", session: { id: "new" } });
    return Response.json({ handed_off_to: "new", taken_over_from: null, pending: null });
  };
});
afterEach(() => {
  globalThis.fetch = previousFetch;
});

test("the pane hands off, reads and cancels on the brain's routes", async () => {
  const choice = { provider: "gemini", profileId: "e 1", name: "g", note: "" };
  assert.equal((await handBrainOff("b 1", choice)).session.id, "new");
  assert.equal((await loadBrainHandoff("b 1")).handed_off_to, "new");
  await cancelBrainHandoff("b 1");
  assert.deepEqual(
    calls.map(call => [call.method, new URL(call.url, "http://x").pathname]),
    [
      ["POST", "/api/orchestrator/brains/b%201/handoff"],
      ["GET", "/api/orchestrator/brains/b%201/handoff"],
      ["DELETE", "/api/sessions/b%201/restart"],
    ],
  );
  assert.deepEqual(JSON.parse(calls[0].body), { provider: "gemini", endpoint_profile_id: "e 1" });
});

test("switch confirms the viewed revision, never creates a session and cancels independently", async () => {
  const choice = { provider: "claude_code", profileId: "endpoint", name: "Claude", note: "" };
  assert.equal(canHandOff({ switch_pending: choice }), false);
  await switchBrain({ id: "brain 1", configuration_revision: 7 }, choice);
  await cancelBrainSwitch("brain 1");
  assert.deepEqual(
    calls.map(call => [call.method, new URL(call.url, "http://x").pathname]),
    [
      ["POST", "/api/orchestrator/brains/brain%201/switch"],
      ["DELETE", "/api/orchestrator/brains/brain%201/switch"],
    ],
  );
  assert.deepEqual(JSON.parse(calls[0].body), {
    provider: "claude_code",
    endpoint_profile_id: "endpoint",
    configuration_revision: 7,
    confirmed: true,
  });
  assert.throws(() => switchBrain({ id: "brain" }, { ...choice, profileId: null }));
});
