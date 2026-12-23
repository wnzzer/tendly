import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";

let server, Dialog;
const firstId = "11111111-2222-4333-8444-555555555555";
const secondId = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const workspace = { id: "fixture", name: "Fixture", root_path: "/fixture", created_at: "2026-01-01T00:00:00Z" };
const profile = id => ({
  id,
  name: "Imported Claude",
  provider: "claude_code",
  endpoint_url: null,
  model: null,
  permission_mode: "native",
  secret_ref: null,
  native_config: { source_id: "claude-default", config_dir: "/fixture/claude", config_env: null },
  created_at: workspace.created_at,
});

before(async () => {
  // Compile the actual SFC and its template. No listening HTTP/HMR server,
  // browser context, user credentials, network fetches or native client starts.
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  Dialog = (await server.ssrLoadModule("/src/features/CreateSessionDialog.vue")).default;
});
after(async () => {
  await server?.close();
});
async function render(profiles, initialProvider = "claude_code") {
  const context = {};
  const output = await renderToString(createSSRApp(Dialog, { workspace, profiles, initialProvider }), context);
  return output + Object.values(context.teleports ?? {}).join("");
}
const checked = html =>
  html.match(/<input\b[^>]*type="radio"[^>]*value="[0-9a-f-]{36}"[^>]*>/g)?.filter(tag => /\bchecked\b/.test(tag)) ??
  [];
const createButton = html => html.match(/<button\b[^>]*class="primary-button"[^>]*>/g)?.at(-1);

test("there is no default endpoint: even a sole usable profile waits for an explicit choice", async () => {
  const html = await render([profile(firstId)]);
  assert.equal(checked(html).length, 0);
  assert.ok(html.includes("endpoint-picker-hint"));
  assert.ok(/\bdisabled\b/.test(createButton(html)));
  assert.ok(!html.includes("session-model-options"));
});
test("an unusable endpoint is greyed out with why and cannot be picked", async () => {
  const html = await render([
    { ...profile(firstId), usable: false, reason: "incomplete" },
    { ...profile(secondId), name: "Working" },
  ]);
  const blank = html.match(new RegExp(`<input\\b[^>]*value="${firstId}"[^>]*>`))?.[0];
  assert.ok(blank && /\bdisabled\b/.test(blank), blank);
  const working = html.match(new RegExp(`<input\\b[^>]*value="${secondId}"[^>]*>`))?.[0];
  assert.ok(working && !/\bdisabled\b/.test(working), working);
  assert.ok(html.includes("未完成配置 · 需单独登录"), "the reason, in the page language");
  assert.ok(/\bdisabled\b/.test(createButton(html)));
});
test("unusable endpoints fold into one line that gives a shared reason once", async () => {
  const blank = { usable: false, reason: "incomplete" };
  const ids = [firstId, "11111111-2222-4333-8444-666666666666", "11111111-2222-4333-8444-777777777777"];
  const html = await render([
    ...ids.map(id => ({ ...profile(id), ...blank })),
    { ...profile(secondId), name: "Working" },
  ]);
  const fold = html.match(/<details\b[^>]*endpoint-picker-fold[\s\S]*?<\/details>/)?.[0];
  assert.ok(fold && !/^<details\b[^>]*\bopen\b/.test(fold), "folded at first");
  assert.match(fold.match(/<summary[\s\S]*?<\/summary>/)[0], /3 个暂不可用 · 未完成配置 · 需单独登录/);
  for (const id of ids) assert.ok(fold.includes(id));
  assert.ok(!fold.includes(secondId), "the one that works is outside");
  const mixed = await render([
    { ...profile(ids[0]), ...blank },
    { ...profile(ids[1]), usable: false, reason: "no_key" },
    profile(secondId),
  ]);
  assert.match(mixed, /2 个暂不可用<\/span>/, "different reasons are left to the rows");
});
test("with nothing usable the endpoints are listed outright, beside the way to the settings", async () => {
  const html = await render([{ ...profile(firstId), usable: false, reason: "incomplete" }]);
  assert.ok(!html.includes("endpoint-picker-fold"));
  assert.ok(html.includes(firstId) && html.includes("endpoint-picker-none"));
});
test("a Claude import is not offered to Codex; with none, Codex points to the endpoint settings", async () => {
  const html = await render([profile(firstId)], "codex");
  assert.ok(!html.includes(firstId));
  assert.ok(html.includes("endpoint-picker-none"));
  assert.ok(/\bdisabled\b/.test(createButton(html)));
});
