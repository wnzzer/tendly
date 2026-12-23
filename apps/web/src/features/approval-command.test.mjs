import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";

let server, ChatApprovalDock, PermissionRequest, i18n;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  ChatApprovalDock = (await server.ssrLoadModule("/src/features/ChatApprovalDock.vue")).default;
  PermissionRequest = (await server.ssrLoadModule("/src/features/PermissionRequest.vue")).default;
  i18n = (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n();
  i18n.setLocale("zh-CN");
});
after(async () => {
  i18n?.setLocale("en");
  await server?.close();
});

const command = `echo ${"a".repeat(620)}; rm -rf ./everything`;
const request = text => ({
  type: "approval",
  session_id: "s",
  id: "p",
  title: "Allow Bash?",
  text,
  choices: ["accept", "decline"],
  questions: [],
  scope: { access: "execute", command: `${command.slice(0, 599)}…` },
});
const dock = item =>
  renderToString(
    createSSRApp(ChatApprovalDock, {
      session: { id: "s", provider: "claude_code" },
      pending: [item],
      index: 0,
      answers: { incomplete: () => false },
      busy: "",
      connected: true,
      preview: false,
      openFile: () => {},
    }),
  );
const row = item => renderToString(createSSRApp(PermissionRequest, { request: item }));

test("the end of a long command is above the buttons, not folded away", async () => {
  for (const render of [dock, row]) {
    const html = await render(request(JSON.stringify({ input: { command } })));
    assert.match(html.slice(0, html.indexOf("<details")), /rm -rf \.\/everything/);
    assert.doesNotMatch(html, /命令未显示完整/);
    assert.doesNotMatch(html, /<details[^>]* open/);
  }
});

test("a command that is not held whole says so, with the details open", async () => {
  for (const render of [dock, row]) {
    const html = await render(request(JSON.stringify({ tool: "Run" })));
    assert.match(html, /命令未显示完整/);
    assert.match(html, /<details[^>]* open/);
  }
});
