import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";

let server, TicketToastHost;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  TicketToastHost = (await server.ssrLoadModule("/src/features/TicketToastHost.vue")).default;
  (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n().setLocale("en");
});
after(async () => {
  await server?.close();
});

async function toast(command) {
  const approval = {
    session_id: "worker",
    id: "1",
    title: "Approve native command",
    text: JSON.stringify({ command }),
    scope: { command },
    choices: ["accept", "decline"],
  };
  const update = {
    id: "worker:1",
    brainId: "brain",
    requirementId: "req",
    requirementTitle: "Work",
    ticketId: "t",
    key: "FIX",
    kind: "approval",
    approval,
  };
  const context = {};
  await renderToString(createSSRApp(TicketToastHost, { updates: [update] }), context);
  return Object.values(context.teleports).join("");
}

test("a toast allows only a command it shows whole, and opens the card for a cut one", async () => {
  const whole = await toast("git push origin feat/x");
  assert.match(whole, />\s*Allow\s*</);
  assert.doesNotMatch(whole, />\s*View\s*</);
  const cut = await toast(`echo ${"x".repeat(200)} && rm -rf build`);
  assert.doesNotMatch(cut, />\s*Allow\s*</);
  assert.match(cut, />\s*View\s*</);
});
