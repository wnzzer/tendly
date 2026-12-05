import test, { mock } from "node:test";
import assert from "node:assert/strict";
import { brainSwitchChoices, switchConfiguration, switchDirection } from "./brain-client-switch.ts";
import { translate } from "../i18n/index.ts";
import { switchBrainClient } from "./orchestrator.ts";

/** Stands in for useI18n().t: source text, with values filled in. */
const t = (text, values = {}) => text.replace(/\{(\w+)\}/g, (_, key) => String(values[key] ?? `{${key}}`));

const capabilities = (coordinate, limits = []) => ({
  steer: true,
  approvals: true,
  role_prompt: true,
  coordinate,
  limits,
});
const coordinators = [
  { provider: "claude_code", label: "Claude Code", present: true, capabilities: capabilities(true) },
  {
    provider: "codex",
    label: "Codex",
    present: true,
    capabilities: capabilities(true, ["Codex has no shell as the brain"]),
  },
  { provider: "pi", label: "Pi", present: true, capabilities: capabilities(false) },
  { provider: "gemini", label: "Gemini", present: false, capabilities: capabilities(true) },
];
const profiles = [
  { id: "11111111-1111-4111-8111-111111111111", name: "Claude work", provider: "claude_code", usable: true },
  { id: "22222222-2222-4222-8222-222222222222", name: "Codex work", provider: "codex", usable: true },
  {
    id: "33333333-3333-4333-8333-333333333333",
    name: "Codex blank",
    provider: "codex",
    usable: false,
    reason: "signed_out",
  },
  { id: "44444444-4444-4444-8444-444444444444", name: "Gemini work", provider: "gemini", usable: true },
  { id: "55555555-5555-4555-8555-555555555555", name: "Pi work", provider: "pi", usable: true },
];

test("only installed coordinating clients on usable endpoints are offered, never the current client", () => {
  const choices = brainSwitchChoices("claude_code", profiles, coordinators, t);
  assert.deepEqual(
    choices.map(choice => [choice.provider, choice.profileId]),
    [["codex", "22222222-2222-4222-8222-222222222222"]],
    "Pi cannot coordinate, Gemini is not installed, the blank Codex endpoint cannot start, the current client is not a destination",
  );
  // Nothing from the server's registry, nothing offered.
  assert.deepEqual(brainSwitchChoices("claude_code", profiles, [], t), []);
});

test("a record row names the move and the configuration it started with", () => {
  const record = {
    id: 3,
    session_id: "brain",
    from_provider: "claude_code",
    from_endpoint_id: "11111111-1111-4111-8111-111111111111",
    from_model: "opus",
    to_provider: "codex",
    to_endpoint_id: "22222222-2222-4222-8222-222222222222",
    to_model: "gpt-5.2",
    to_effort: "high",
    by: "person",
    reason: "quota",
    carried: true,
    result: "switched",
    at: "2026-12-01T10:00:00Z",
  };
  assert.equal(switchDirection(record, t), "Claude Code → Codex");
  assert.equal(switchConfiguration(record, profiles, t), "Codex work · gpt-5.2 · high");
  // An endpoint that is gone still leaves what was used.
  assert.equal(switchConfiguration(record, [], t), "Unnamed endpoint · gpt-5.2 · high");
});

test("the wording is Chinese in the Chinese interface and interpolates", () => {
  const zh = (text, values = {}) => translate(text, "zh-CN", values);
  assert.equal(zh("Client changes…"), "客户端变更记录…");
  assert.equal(zh("Move this super agent to {provider}?", { provider: "Codex" }), "把这个超级 agent 切到 Codex？");
  // Source text stays English where the dictionary has nothing.
  assert.equal(translate("Some untranslated line", "zh-CN"), "Some untranslated line");
});

test("the switch request is a confirmed PUT to the brain's own route", async () => {
  const calls = [];
  const restore = mock.method(globalThis, "fetch", async (url, init) => {
    calls.push({ url: String(url), init });
    return new Response(JSON.stringify({ session: { id: "brain" }, switch: {}, started: true }), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  });
  try {
    await switchBrainClient("brain-id", {
      provider: "codex",
      endpointId: "22222222-2222-4222-8222-222222222222",
      model: "  gpt-5.2 ",
      effort: "",
      reason: "  quota ",
    });
    assert.equal(calls.length, 1);
    assert.equal(calls[0].url, "/api/orchestrator/brains/brain-id/client");
    assert.equal(calls[0].init.method, "PUT");
    assert.deepEqual(JSON.parse(calls[0].init.body), {
      provider: "codex",
      endpoint_profile_id: "22222222-2222-4222-8222-222222222222",
      model: "gpt-5.2",
      reason: "quota",
      confirmed: true,
    });
    // Interrupting a running turn is never implied.
    await switchBrainClient("brain-id", { provider: "codex", endpointId: "x", interrupt: true });
    assert.equal(JSON.parse(calls[1].init.body).interrupt, true);
    assert.equal(JSON.parse(calls[1].init.body).confirmed, true);
  } finally {
    restore.mock.restore();
  }
});

test("a refused switch rejects with the server's reason, so the client stays", async () => {
  const restore = mock.method(
    globalThis,
    "fetch",
    async () =>
      new Response(JSON.stringify({ error: "The super agent is in the middle of a turn." }), {
        status: 409,
        headers: { "content-type": "application/json" },
      }),
  );
  try {
    await assert.rejects(
      switchBrainClient("brain-id", { provider: "codex", endpointId: "x" }),
      error => error.status === 409 && /middle of a turn/.test(error.message),
    );
  } finally {
    restore.mock.restore();
  }
});

test("a super agent switches from the ordinary endpoint menu, in place, never interrupting", async () => {
  const { markupOf } = await import("../source-text.mjs");
  const chat = markupOf(new URL("./ChatSessionPane.vue", import.meta.url));
  // Same entry and choice component as an ordinary session.
  assert.ok(chat.includes("brainSwitchChoices(props.session.provider"));
  assert.ok(chat.includes(':in-place="!!orchestrator"'));
  // The brain path calls the in-place API and never routes to a new session.
  const start = chat.indexOf("if (orchestrator) {if (brainSwitchBlocked");
  const brain = chat.slice(start, chat.indexOf("await runAction(async () => {const created", start));
  assert.ok(start > 0 && brain.length > 0);
  assert.ok(brain.includes("switchBrainClient(id,"));
  assert.ok(!brain.includes("openSession") && !brain.includes("interrupt"));
  // A busy turn or pending approval disables the confirm; nothing is interrupted for the person.
  assert.ok(chat.includes("const brainSwitchBlocked = computed(() => !!orchestrator && turnBusy.value)"));
  assert.ok(chat.includes(':disabled="actionBusy || brainSwitchBlocked"'));
  // The old separate dialog is gone.
  const pane = markupOf(new URL("./OrchestratorPane.vue", import.meta.url));
  assert.ok(!pane.includes("BrainClientSwitchDialog"));
});
