import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";
import { conversationView } from "./chat-model.ts";
import { endpointReason, endpointStatus, lastFailure, retryMessage } from "./turn-failure.ts";

let server, ChatFailure, i18n;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  ChatFailure = (await server.ssrLoadModule("/src/features/ChatFailure.vue")).default;
  i18n = (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n();
});
after(async () => {
  i18n?.setLocale("en");
  await server?.close();
});

const user = (text, over = {}) => ({ type: "message", id: `u:${text}`, role: "user", text, ...over });
const said = text => ({ type: "message", id: `a:${text}`, role: "assistant", text });
const tool = { type: "tool", id: "t", name: "Bash", status: "failed", text: "" };
const error = { type: "error", id: "e", text: "request failed: HTTP 502 Bad Gateway" };

test("the endpoint's status is read from the ways clients print it, and from nothing else", () => {
  assert.equal(endpointStatus("request failed: HTTP 502 Bad Gateway"), "502");
  assert.equal(endpointStatus("API Error: 529 overloaded"), "529");
  assert.equal(endpointStatus("unexpected status 401 Unauthorized"), "401");
  assert.equal(endpointStatus("the build used 502 files"), undefined);
  assert.equal(endpointStatus("HTTP 200"), undefined);
  const claude = "Claude Code could not complete the turn (HTTP 401). Check the key.";
  assert.equal(endpointStatus(claude), "401");
  assert.equal(endpointStatus("Failed to authenticate. API Error: 401 bad key"), "401");
  assert.equal(endpointStatus("exceeded retry limit, last status: 429 Too Many Requests"), "429");
  assert.equal(endpointStatus("Antigravity refused: transport error (ResourceExhausted, HTTP 429): quota"), "429");
  for (const other of [
    "MCP server docs: HTTP 404",
    "MCP server docs: API Error: 404",
    "MCP client for `docs` failed to start: unexpected status 404 Not Found",
    "Restart failed: Model list request failed (HTTP 404).",
    "Balance endpoint returned HTTP 403",
    "The tool said the page returned HTTP 500",
  ])
    assert.equal(endpointStatus(other), undefined, other);
});

test("a refused request says why in a few words; a failing endpoint, or no reason, only its status", () => {
  const said =
    'Claude Code could not complete the turn (HTTP 400). Check its settings. Claude Code said: API Error: 400 {"type":"error","error":{"type":"invalid_request_error","message":"model \\"x\\" does not exist"}}';
  for (const [text, reason] of [
    [said, 'model "x" does not exist'],
    ['API Error: 400 {"error":{"message":"at most 400 tokens"}}', "at most 400 tokens"],
    ['API Error: 400 {"error":{"message":"the model is not', "the model is not"],
    ['API Error: 400 {"error":"x"}', undefined],
    ["HTTP 400: request body is too large", "request body is too large"],
    [
      "unexpected status 401 Unauthorized: Missing bearer, url: https://example.invalid/v1",
      "Unauthorized: Missing bearer",
    ],
    ["Claude Code could not complete the turn (HTTP 404). Check the model name.", "Check the model name."],
    ["API Error: 400", undefined],
    ["request failed: HTTP 502 Bad Gateway", undefined],
    ["MCP server docs: HTTP 404 not found", undefined],
  ])
    assert.equal(endpointReason(text), reason, text);
  assert.equal(endpointReason(`HTTP 400: ${"x".repeat(500)}`).length, 160);
});

/** What a retry would send after these events, as the server stores them. */
const retried = (...events) => {
  const view = conversationView(
    events.flat().map((event, seq) => ({ seq, ...event })),
    true,
  );
  return retryMessage(view.items, view.turn, view.turnError);
};
const asks = (id, text = id) => [
  { type: "message", id, role: "user", text },
  { type: "turn", id, status: "running" },
];
const ends = (id, status) => ({ type: "turn", id, status });
const answer = id => ({ type: "message", id: `a-${id}`, role: "assistant", text: "ok" });
const says = message => ({ type: "error", message });
const failed = id => [...asks(id), says("request failed: HTTP 502 Bad Gateway"), ends(id, "failed")];
const answered = id => [...asks(id), answer(id), ends(id, "completed")];
const switched = { type: "configuration", id: "c", profile_name: "Other", text: "" };

test("an error said after a turn that completed never offers its message again", () => {
  for (const message of ["The model could not be changed.", "Restart failed: no such endpoint"])
    assert.equal(retried(answered("one"), says(message)), undefined, message);
  assert.equal(retried(asks("one"), ends("one", "completed"), says("Permission mode refused")), undefined);
  assert.equal(retried(answered("one"), switched, says("Restart failed: x")), undefined);
  assert.equal(retried(failed("one"), answered("two"), says("Restart failed: x")), undefined);
  // Refused while the turn ran, which then completed or was stopped.
  assert.equal(retried(asks("one"), says("Permission mode refused"), ends("one", "completed")), undefined);
  assert.equal(retried(asks("one"), says("Permission mode refused"), ends("one", "interrupted")), undefined);
});

test("a failed turn's message can go again, also once its endpoint was switched", () => {
  assert.equal(retried(failed("one")), "one");
  assert.equal(retried(failed("one"), switched), "one");
  assert.equal(retried(failed("one"), switched, { type: "ready" }), "one");
  assert.equal(retried(failed("one"), says("Permission mode refused")), "one", "a later error is not its own");
  assert.equal(retried(answered("one"), failed("two"), switched), "two");
  // The client never got it: no turn was started.
  assert.equal(
    retried(answered("one"), asks("two")[0], says("Message dispatch failed."), ends("two", "failed")),
    "two",
  );
  assert.equal(retried(failed("one"), asks("two")), undefined, "already going on");
  assert.equal(retried(failed("one"), { type: "cleared" }), undefined);
});

test("the error that offers it is the failed turn's own", () => {
  const events = [...failed("one"), says("Permission mode refused")].map((event, seq) => ({ seq, ...event }));
  assert.equal(conversationView(events, true).turnError, "error:2");
});

test("a failed turn can be asked again only while nothing ran in it", () => {
  const again = (items, turn = "failed") => retryMessage(items, turn, "e");
  assert.equal(again([user("one"), said("ok"), user("two"), error]), "two");
  assert.equal(again([user("one"), tool, said("ok"), user("two"), error]), "two", "an earlier turn");
  assert.equal(again([user("two"), tool, error]), undefined, "a tool ran");
  assert.equal(again([user("two"), { type: "approval", id: "p" }, error]), undefined);
  assert.equal(again([user("one"), user("more", { steered: true }), error]), undefined);
  assert.equal(again([user("two"), error], "running"), undefined, "already going on");
  assert.equal(again([error]), undefined, "nothing to send");
  assert.equal(again([user("one"), error, user("two")]), undefined, "another message since");
  assert.equal(retryMessage([user("two"), error], "failed", undefined), undefined, "not the turn's own error");
});

test("only the error the conversation ends on has something to do about it", () => {
  assert.equal(lastFailure([user("one"), error], "failed"), "e");
  assert.equal(lastFailure([user("one"), error, { type: "configuration", id: "c", text: "" }], "idle"), "e");
  assert.equal(lastFailure([user("one"), error, user("two")], "idle"), undefined);
});

test("an endpoint's error reads as a sentence with the original kept, any other as it was said", async () => {
  i18n.setLocale("zh-CN");
  const render = props => renderToString(createSSRApp(ChatFailure, props));
  const html = await render({ text: error.text, retry: true, endpoint: true });
  assert.match(html, /请求失败：端点返回 502/);
  assert.match(html, /原文<\/summary><pre[^>]*>request failed: HTTP 502 Bad Gateway<\/pre>/);
  assert.match(html, />重试</);
  assert.match(html, />换端点</);
  assert.match(await render({ text: "HTTP 400: body too large" }), /请求失败：端点返回 400（body too large）/);
  const plain = await render({ text: "the client went away" });
  assert.match(plain, /the client went away/);
  assert.doesNotMatch(plain, /<details|<button/);
});
