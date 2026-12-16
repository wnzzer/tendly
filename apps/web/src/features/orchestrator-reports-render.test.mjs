import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { readFileSync } from "node:fs";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";

let server, Reports, i18n;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  Reports = (await server.ssrLoadModule("/src/features/OrchestratorReports.vue")).default;
  i18n = (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n();
});
after(async () => {
  i18n?.setLocale("en");
  await server?.close();
});

const render = text => renderToString(createSSRApp(Reports, { text }));
const rows = html => (html.match(/class="orch-batch-row"/g) ?? []).length;
const R = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

test("the batch the server writes folds to its reports, each with its ticket, state and words", async () => {
  i18n.setLocale("zh-CN");
  const text = readFileSync(new URL("./orchestrator-chat.fixture.txt", import.meta.url), "utf8");
  const html = await render(text);
  assert.match(html, /4 条汇报/);
  assert.doesNotMatch(html, /0 条汇报/);
  assert.equal(rows(html), 4);
  assert.match(html, /<b[^>]*>FIX<\/b> 修复资产阶段 schema \(v2\) · <em[^>]*>就绪<\/em>/);
  assert.match(html, /这个 rwlb 地址是不是同一个实例？/, "a waiting report shows its question");
  assert.match(html, /开始核对。/, "recent progress is listed too");
});

test("a batch with only a delivered requirement is titled as an update and lists it", async () => {
  i18n.setLocale("zh-CN");
  const html = await render(
    [
      "Tendly: updates need your attention. Decide what follows; the person can see them.",
      "",
      `- Requirement "排查掉登录" (${R}): all tickets delivered and acceptance complete.`,
    ].join("\n"),
  );
  assert.match(html, /1 条更新/);
  assert.doesNotMatch(html, /条汇报/);
  assert.equal(rows(html), 1);
  assert.match(html, /Requirement &quot;排查掉登录&quot;: all tickets delivered/);
  assert.doesNotMatch(html, new RegExp(R), "the id is for the brain, not the person");
});
