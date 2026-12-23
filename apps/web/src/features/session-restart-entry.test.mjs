import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";
import { markupOf } from "../source-text.mjs";
import { orchestratorPane, paneMenuSessionId, sessionPane } from "./pane-context.ts";

let server, Entry, i18n;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  Entry = (await server.ssrLoadModule("/src/features/SessionRestartEntry.vue")).default;
  i18n = await server.ssrLoadModule("/src/i18n/index.ts");
  i18n.useI18n().setLocale("zh-CN");
});
after(async () => {
  await server?.close();
});

const status = overrides => ({
  running: true,
  busy: false,
  pending: false,
  supported: true,
  reason: null,
  changes: [],
  ...overrides,
});
const render = props => renderToString(createSSRApp(Entry, props));

test("the super agent's pane has a session menu, on its brain", () => {
  assert.equal(paneMenuSessionId(orchestratorPane("brain-1")), "brain-1");
  assert.equal(paneMenuSessionId(orchestratorPane()), undefined, "no menu before there is a brain");
  const chat = sessionPane({ id: "s1", workspace_id: "w", provider: "codex", title: "Chat" });
  assert.equal(paneMenuSessionId(chat), "s1");
  const tabs = markupOf(new URL("../components/LayoutNode.vue", import.meta.url));
  assert.match(tabs, /v-if="paneMenuSessionId\(pane\) \|\| pane\.metadata\?\.remote_session_id"/);
  assert.match(
    markupOf(new URL("../App.vue", import.meta.url)),
    /v-if="mobile && focusedPane && paneMenuSessionId\(focusedPane\)"/,
  );
});

test("idle: one button restarts, and its tooltip says what that does", async () => {
  const html = await render({ status: status() });
  assert.match(html, /data-state="idle"/);
  assert.match(html, /title="会套用最新端点配置，对话会继续"/);
  assert.match(html, /重启/);
  assert.ok(!html.includes("<details"), "no choice to make");
});

test("mid-reply: after this turn, or now", async () => {
  const html = await render({ status: status(), busy: true });
  assert.match(html, /data-state="busy"/);
  assert.match(html, /本轮结束后重启/);
  assert.match(html, /立即重启（会打断当前回复）/);
});

test("waiting: says so and can be cancelled", async () => {
  const html = await render({ status: status({ pending: true }), busy: true });
  assert.match(html, /data-state="pending"/);
  assert.match(html, /等待重启/);
  assert.match(html, /取消重启/);
});

test("refused: greyed, still there, with the server's reason", async () => {
  const reason = "This session's endpoint no longer exists; switch it to another endpoint instead";
  const html = await render({ status: status({ supported: false, reason }) });
  assert.match(html, /data-state="unavailable"/);
  assert.match(html, /unavailable/);
  assert.match(html, /这个会话的端点已经不存在/);
  assert.match(html, /重启/);
  assert.ok(!html.includes("立即重启"));
});

test("the super agent keeps its tools and conversation: no ending, terminal or tools switch", () => {
  const source = markupOf(new URL("./ChatSessionPane.vue", import.meta.url));
  assert.match(source, /v-if="running && !orchestrator" class="chat-end-button"/);
  assert.match(source, /v-if="capabilities\.agentTools && !orchestrator"/);
  assert.match(source, /!isPreview\.value && \/\/[^&]*!orchestrator &&/);
  assert.match(source, /<SessionRestartEntry :status="restartStatus" :busy="restartBusy"/);
});
