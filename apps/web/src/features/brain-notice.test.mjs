import { test } from "node:test";
import assert from "node:assert/strict";
import { expectationLines, noticeOpen, riskLines, setNoticeOpen } from "./brain-notice.ts";
import { AGENT_CLIENTS, clientInfo } from "./clients.ts";
import { translate, zhCN } from "../i18n/index.ts";
import { markupOf } from "../source-text.mjs";

const texts = lines => lines.map(line => line.text);
const PERMANENT = [
  "Its own tools cannot be removed, only declined",
  "Some tools never ask, so Tendly cannot decline them: reading files in its own folder, list_resources, read_resource and manage_task.",
];
const starts = (lines, prefix) => lines.some(line => line.text.startsWith(prefix));

test("the permanent limits are always said, whatever was read", () => {
  for (const exposure of [undefined, null, { status: "unavailable" }, { status: "detected", source: "tendly" }]) {
    const lines = riskLines(exposure);
    assert.ok(starts(lines, PERMANENT[0]), JSON.stringify(exposure));
    assert.ok(texts(lines).includes(PERMANENT[1]));
  }
});

test("what was read from the person's own settings is said as counts and names", () => {
  const lines = riskLines({
    status: "detected",
    source: "own",
    allow_rules: 23,
    allow_kinds: { mcp: 1, command: 21, write_file: 1 },
    mcp_servers: ["mcp-db", "playwright"],
    disabled_mcp_servers: ["old"],
  });
  const rules = lines.find(line => line.text.startsWith("Your Antigravity settings allow {count} rules"));
  assert.deepEqual(rules.values, { count: 23, kinds: "command × 21, mcp × 1, write_file × 1" });
  const servers = lines.find(line => line.text.startsWith("Your global MCP servers come with it"));
  assert.deepEqual(servers.values, { names: "mcp-db, playwright" });
  // Nothing general where the specific is known.
  assert.ok(!starts(lines, "Commands your own Antigravity settings allow"));
  assert.ok(!starts(lines, "Tendly could not read"));

  const none = riskLines({ status: "detected", source: "own", allow_rules: 0, allow_kinds: {}, mcp_servers: [] });
  assert.ok(
    texts(none).includes("Your Antigravity settings allow nothing without asking: every other tool asks first."),
  );
  assert.ok(texts(none).includes("You have no global MCP servers switched on."));
});

test("a configuration Tendly keeps carries none of the person's", () => {
  const lines = riskLines({ status: "detected", source: "tendly", allow_rules: 0 });
  assert.ok(starts(lines, "This endpoint runs in a configuration Tendly keeps"));
  assert.ok(!starts(lines, "Your global"));
});

test("settings that could not be read fall back to the general warning, and say so", () => {
  for (const exposure of [null, { status: "unavailable" }]) {
    const lines = riskLines(exposure);
    assert.ok(starts(lines, "Commands your own Antigravity settings allow (permissions.allow)"));
    assert.ok(starts(lines, "Your global Antigravity MCP servers come with it"));
    assert.ok(starts(lines, "Tendly could not read your Antigravity settings"));
  }
  // Still being read: the general warning, without claiming it failed.
  const loading = riskLines(undefined);
  assert.ok(starts(loading, "Commands your own Antigravity settings allow"));
  assert.ok(!starts(loading, "Tendly could not read"));
});

test("the expectation says it is unproven, suggests a small trial, and only what the trial showed", () => {
  const lines = texts(expectationLines());
  assert.ok(lines[0].includes("has not been proven over time"));
  assert.ok(lines[0].includes("Try it on a small requirement first"));
  assert.ok(lines.some(line => line.includes("(ls)")));
  assert.ok(lines.some(line => line.includes("1.5–5 seconds")));
  assert.ok(lines.some(line => line.includes("after context compaction")));
});

test("every line reads in Chinese with its values", () => {
  const all = [
    ...riskLines(undefined),
    ...riskLines(null),
    ...riskLines({ status: "detected", source: "tendly" }),
    ...riskLines({
      status: "detected",
      source: "own",
      allow_rules: 2,
      allow_kinds: { command: 2 },
      mcp_servers: ["a"],
    }),
    ...riskLines({ status: "detected", source: "own", allow_rules: 0, mcp_servers: [] }),
    ...expectationLines(),
  ];
  for (const line of all) {
    assert.ok(Object.hasOwn(zhCN, line.text), line.text);
    assert.ok(!/\{\w+\}/.test(translate(line.text, "zh-CN", line.values ?? {})), line.text);
  }
  for (const label of [
    "{client} as the super agent",
    "{client} as the super agent: its tools are declined, not removed. Show the notice.",
    "Limited tool gate",
    "Permission risk",
    "What to expect",
    "Got it",
  ])
    assert.ok(Object.hasOwn(zhCN, label), label);
});

test("Got it folds the notice; a running brain's choice is kept, the new super agent form's is not", () => {
  const data = new Map();
  const previous = globalThis.localStorage;
  globalThis.localStorage = {
    getItem: key => data.get(key) ?? null,
    setItem: (key, value) => data.set(key, value),
    removeItem: key => data.delete(key),
  };
  try {
    assert.equal(noticeOpen("brain-1", true).value, true);
    setNoticeOpen("brain-1", true, false);
    assert.equal(noticeOpen("brain-1", true).value, false);
    assert.equal(data.get("tendly.brain-notice.dismissed.brain-1"), "1");
    // Opened again from its marker.
    setNoticeOpen("brain-1", true, true);
    assert.equal(data.has("tendly.brain-notice.dismissed.brain-1"), false);
    // A brain dismissed before this page loaded starts folded.
    data.set("tendly.brain-notice.dismissed.brain-2", "1");
    assert.equal(noticeOpen("brain-2", true).value, false);

    assert.equal(noticeOpen("form", false).value, true);
    setNoticeOpen("form", false, false);
    assert.equal(noticeOpen("form", false).value, false);
    assert.equal(data.size, 1);
  } finally {
    globalThis.localStorage = previous;
  }
});

test("the super agent can be any client that coordinates; only Antigravity's carries the notice", () => {
  assert.deepEqual(
    AGENT_CLIENTS.filter(id => clientInfo(id).coordinates),
    ["claude_code", "codex", "gemini"],
  );
  assert.deepEqual(
    AGENT_CLIENTS.filter(id => clientInfo(id).brainGate),
    ["gemini"],
  );
});

test("the pane offers coordinating clients from the registry and shows the notice at choice and while it runs", () => {
  const pane = markupOf(new URL("./OrchestratorPane.vue", import.meta.url));
  assert.ok(pane.includes("const brainClients = coordinatingClients;"));
  assert.ok(!pane.includes('["claude_code", "codex"]'));
  // Beside the choice, with the endpoint the brain would use.
  assert.ok(pane.includes('<BrainNotice v-if="setupGated"'));
  // A marker in the brain's header that stays, and the panel below it.
  assert.ok(pane.includes('<BrainNotice v-if="brainGated" layout="marker"'));
  assert.ok(pane.includes('<BrainNotice v-if="brainGated" class="orch-brain-notice" layout="panel"'));
  // Switching client is the ordinary composer's: the agy risk notice shows in its confirmation.
  const chat = markupOf(new URL("./ChatSessionPane.vue", import.meta.url));
  assert.ok(chat.includes('v-if="brainSwitchGated"'));
  assert.ok(chat.includes(':endpoint-id="handoffTarget.profileId ?? undefined"'));
  const notice = markupOf(new URL("./BrainNotice.vue", import.meta.url));
  assert.ok(notice.includes("v-if=\"layout !== 'panel'\""), "the marker is drawn whether or not the panel is open");
});
