import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";
import { endpointStatus, lastFailure, retryMessage } from "./turn-failure.ts";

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
});

test("a failed turn can be asked again only while nothing ran in it", () => {
  assert.equal(retryMessage([user("one"), said("ok"), user("two"), error], "failed"), "two");
  assert.equal(retryMessage([user("one"), tool, said("ok"), user("two"), error], "failed"), "two", "an earlier turn");
  assert.equal(retryMessage([user("two"), tool, error], "failed"), undefined, "a tool ran");
  assert.equal(retryMessage([user("two"), { type: "approval", id: "p" }, error], "failed"), undefined);
  assert.equal(retryMessage([user("one"), user("more", { steered: true }), error], "failed"), undefined);
  assert.equal(retryMessage([user("two"), error], "running"), undefined, "already going on");
  assert.equal(retryMessage([error], "failed"), undefined, "nothing to send");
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
  const plain = await render({ text: "the client went away" });
  assert.match(plain, /the client went away/);
  assert.doesNotMatch(plain, /<details|<button/);
});
