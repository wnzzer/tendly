import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import {
  cancelRestart,
  loadRestartStatus,
  movesRestartStatus,
  parseRestartStatus,
  requestRestart,
  restartBanner,
  restartChangeLabels,
  restartOffered,
  RESTART_CHANGE_LABELS,
} from "./session-restart.ts";
import { conversationView, isChatEvent } from "./chat-model.ts";
import { zhCN } from "../i18n/index.ts";
import { markupOf } from "../source-text.mjs";

const status = overrides => ({
  running: true,
  busy: false,
  pending: false,
  supported: true,
  reason: null,
  changes: [],
  ...overrides,
});

test("the header asks for a restart only when a running client is behind its endpoint", () => {
  assert.equal(restartBanner(undefined), undefined);
  assert.equal(restartBanner(status()), undefined, "nothing changed");
  assert.equal(restartBanner(status({ changes: ["environment"] })), "changed");
  assert.equal(restartBanner(status({ changes: ["context_window"], busy: true })), "changed");
  // A stopped client starts on whatever it is given next; no nag.
  assert.equal(restartBanner(status({ running: false, changes: ["environment"] })), undefined);
  // One that cannot be continued is not offered a restart.
  assert.equal(
    restartBanner(status({ supported: false, reason: "no native session", changes: ["environment"] })),
    undefined,
  );
  // A restart already waiting for the turn says so instead.
  assert.equal(restartBanner(status({ pending: true, changes: ["environment"] })), "pending");
});

test("the menu offers a restart for a session a new client can continue", () => {
  assert.equal(restartOffered(undefined), false);
  assert.equal(restartOffered(status()), true);
  assert.equal(restartOffered(status({ running: false })), true);
  assert.equal(restartOffered(status({ supported: false })), false);
  assert.equal(restartOffered(status({ pending: true })), false);
});

test("a malformed status is no status", () => {
  assert.deepEqual(parseRestartStatus(status({ changes: ["proxy"] })), status({ changes: ["proxy"] }));
  assert.equal(parseRestartStatus(null), undefined);
  assert.equal(parseRestartStatus({ ...status(), changes: "environment" }), undefined);
  assert.equal(parseRestartStatus({ ...status(), busy: "no" }), undefined);
});

test("every change and every restart string has Chinese copy", () => {
  assert.deepEqual(restartChangeLabels(["environment", "context_window", "proxy", "endpoint", "new_thing"]), [
    "environment variables",
    "context window",
    "proxy",
    "endpoint address or key",
    "new thing",
  ]);
  for (const label of Object.values(RESTART_CHANGE_LABELS)) assert.ok(zhCN[label], label);
  for (const key of [
    "Restart (apply latest endpoint settings)",
    "Restart after this turn (apply latest endpoint settings)",
    "Restart now (interrupts this turn)",
    "Endpoint settings changed; they take effect after a restart",
    "Restart after this turn",
    "Restart",
    "Restarts on the latest endpoint settings when this turn ends",
    "Cancel restart",
    "Restarted on the latest endpoint settings",
    "The agent restarted its session on the latest endpoint settings",
    "Restarted by the agent that started it, on the latest endpoint settings",
    "Changed: {changes}",
    "The conversation continues.",
    ", ",
  ])
    assert.ok(zhCN[key], key);
  assert.equal(zhCN["Endpoint settings changed; they take effect after a restart"], "端点配置已变更，重启后生效");
});

test("a restart is a divider in the conversation, which keeps its history", () => {
  const restarted = { type: "restarted", by: "self", changes: ["environment"], seq: 3 };
  assert.ok(isChatEvent(restarted));
  assert.ok(isChatEvent({ type: "restarted" }));
  assert.equal(isChatEvent({ type: "restarted", by: "someone" }), false);
  assert.equal(isChatEvent({ type: "restarted", changes: [1] }), false);
  const view = conversationView([
    { type: "message", id: "m1", role: "user", text: "hello", seq: 1 },
    { type: "exit", seq: 2 },
    restarted,
    { type: "ready", seq: 4 },
  ]);
  const kinds = view.items.map(item => item.type);
  assert.deepEqual(kinds, ["message", "restarted"]);
  assert.deepEqual(view.items[1], { type: "restarted", id: "restarted:3", by: "self", changes: ["environment"] });
});

test("the session pane shows the banner, the menu items and the divider", () => {
  const source = markupOf(new URL("./ChatSessionPane.vue", import.meta.url));
  for (const needle of [
    "restartBannerKind === 'changed'",
    "restartBannerKind === 'pending'",
    "restartOffered(restartStatus)",
    "restartSession(true)",
    "item.type === 'restarted'",
  ])
    assert.ok(source.includes(needle), needle);
});

let calls, previousFetch;
beforeEach(() => {
  calls = [];
  previousFetch = globalThis.fetch;
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), method: init.method ?? "GET", body: init.body });
    return Response.json(init.method === "POST" ? { restart: "queued" } : status({ changes: ["environment"] }));
  };
});
afterEach(() => {
  globalThis.fetch = previousFetch;
});

test("the pane reads, asks for and cancels a restart on the session's route", async () => {
  assert.deepEqual((await loadRestartStatus("s 1")).changes, ["environment"]);
  assert.equal((await requestRestart("s 1", true)).restart, "queued");
  await cancelRestart("s 1");
  assert.deepEqual(
    calls.map(call => [call.method, new URL(call.url, "http://x").pathname]),
    [
      ["GET", "/api/sessions/s%201/restart"],
      ["POST", "/api/sessions/s%201/restart"],
      ["DELETE", "/api/sessions/s%201/restart"],
    ],
  );
  assert.deepEqual(JSON.parse(calls[1].body), { immediate: true });
});

test("every turn event moves the restart status, a turn starting as well as one ending", () => {
  for (const status of ["running", "completed", "interrupted", "failed"])
    assert.equal(movesRestartStatus({ type: "turn", status }), true, status);
  for (const type of ["restarted", "ready", "exit"]) assert.equal(movesRestartStatus({ type }), true, type);
  assert.equal(movesRestartStatus({ type: "message" }), false);
  assert.equal(movesRestartStatus({}), false);
});
