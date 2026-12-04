import test, { mock } from "node:test";
import assert from "node:assert/strict";
import {
  switchConfiguration,
  switchDirection,
  switchEndpointSelection,
  switchNotes,
  switchTargets,
} from "./brain-client-switch.ts";
import { PROFILE_CHOICE_REQUIRED, PROFILE_NONE } from "./profile-preferences.ts";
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

test("only coordinating clients are offered, never the one the brain is on", () => {
  const targets = switchTargets(coordinators, profiles, "claude_code", t);
  assert.deepEqual(
    targets.map(target => target.provider),
    ["codex", "gemini"],
    "Pi cannot coordinate and the current client is not a destination",
  );
});

test("each candidate says where it can start and why not", () => {
  const [codex, gemini] = switchTargets(coordinators, profiles, "claude_code", t);
  assert.equal(codex.blocked, "");
  assert.deepEqual(
    codex.endpoints.map(endpoint => [endpoint.profile.id, endpoint.usable, endpoint.reason]),
    [
      ["22222222-2222-4222-8222-222222222222", true, ""],
      ["33333333-3333-4333-8333-333333333333", false, "Signed out"],
    ],
  );
  // Not installed: still listed, with the reason, so an empty dialog is never a mystery.
  assert.equal(gemini.present, false);
  assert.equal(gemini.blocked, "Not installed on this host");
  assert.deepEqual(gemini.limits, []);
});

test("a candidate with no usable endpoint is blocked, naming the client", () => {
  const withoutUsable = profiles.filter(profile => profile.id !== "22222222-2222-4222-8222-222222222222");
  const codex = switchTargets(coordinators, withoutUsable, "claude_code", t).find(
    target => target.provider === "codex",
  );
  assert.equal(codex.blocked, "No usable endpoint for Codex");
});

test("the target's last used endpoint is preselected while it still works", () => {
  assert.equal(
    switchEndpointSelection("codex", profiles, "22222222-2222-4222-8222-222222222222"),
    "22222222-2222-4222-8222-222222222222",
  );
  // The remembered one is gone or unusable: choose explicitly, as when creating.
  assert.equal(
    switchEndpointSelection("codex", profiles, "33333333-3333-4333-8333-333333333333"),
    PROFILE_CHOICE_REQUIRED,
  );
  assert.equal(switchEndpointSelection("codex", profiles, null), PROFILE_CHOICE_REQUIRED);
  // A client with nothing usable points at its endpoint settings.
  assert.equal(
    switchEndpointSelection(
      "codex",
      profiles.filter(entry => entry.id === "33333333-3333-4333-8333-333333333333"),
      null,
    ),
    PROFILE_NONE,
  );
});

test("the confirmation says what changes and what does not", () => {
  const [codex] = switchTargets(coordinators, profiles, "claude_code", t);
  const notes = switchNotes(codex, t);
  assert.equal(notes.length, 5, "four promises and the client's own limit");
  assert.match(notes[0], /new native conversation starts in Codex/);
  assert.match(notes[0], /as text/, "the earlier conversation is carried as text");
  assert.match(notes[0], /tool calls/, "tool calls are not carried");
  assert.match(notes[1], /Tools, the permission mode, the model and the thinking depth follow Codex/);
  assert.match(notes[2], /Requirements, tickets, the record and queued reports stay/);
  assert.match(notes[2], /Running workers are not affected/);
  assert.match(notes[3], /balance and usage readings/);
  assert.equal(notes[4], "Codex has no shell as the brain");
  // A client that does nothing differently has nothing extra to say.
  const plain = switchNotes({ label: "Claude Code", limits: [] }, t);
  assert.equal(plain.length, 4);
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
  assert.equal(zh("Switch client"), "切换客户端");
  assert.equal(zh("Client changes…"), "客户端变更记录…");
  const [codex] = switchTargets(coordinators, profiles, "claude_code", zh);
  const notes = switchNotes(codex, zh);
  assert.match(notes[0], /Codex 会开一段新的原生对话/);
  assert.match(notes[0], /文本/);
  assert.match(notes[1], /工具、权限模式、模型和思考深度改用 Codex 的设置/);
  assert.match(notes[2], /需求、工单、记录和排队中的汇报都保留/);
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
