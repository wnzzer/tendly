import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";

let server, TicketDetails, TicketInline;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  TicketDetails = (await server.ssrLoadModule("/src/features/TicketDetails.vue")).default;
  TicketInline = (await server.ssrLoadModule("/src/features/TicketInline.vue")).default;
  (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n().setLocale("en");
});
after(async () => {
  await server?.close();
});

const baseTicket = {
  id: "t-1",
  requirement_id: "r-1",
  key: "REL152",
  title: "Release 0.1.152",
  task: "Push tag",
  deliverable: "release",
  stage: "running",
  provider: "codex",
  endpoint_id: "ep-1",
  depends_on: [],
  depends_on_keys: [],
  isolated: true,
  scope: [],
  acceptance: [],
  session_id: "s-1",
  activity: "stopped",
  created_at: "2026-12-07T00:00:00Z",
  updated_at: "2026-12-07T00:00:00Z",
};

const profiles = [
  {
    id: "ep-1",
    name: "Codex main",
    provider: "codex",
    usable: true,
  },
];

test("TicketDetails shows a primary Restart button when the worker exited and keeps swap in the menu", async () => {
  const html = await renderToString(
    createSSRApp(TicketDetails, {
      ticket: {
        ...baseTicket,
        stall: { kind: "exited", reason: "Codex main 进程已退出", session_id: "s-1", since: "2026-12-07T00:00:00Z" },
      },
      profiles,
      destinations: profiles,
      restarting: false,
      busy: false,
      error: "",
      now: Date.parse("2026-12-07T00:05:00Z"),
    }),
  );
  assert.match(html, /Stuck \(worker exited\)/);
  assert.match(html, /<button type="button" class="small-button primary"[^>]*>Restart<\/button>/);
  assert.match(html, /role="menuitem"[^>]*>Continue on another endpoint<\/button>/);
});

test("TicketDetails gives the reason of an endpoint switch in the page's language, with an unknown one's original", async () => {
  const { setLocale } = (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n();
  const move = (reason, at) => ({ by: "automatic", to_endpoint_id: "ep-1", reason, at });
  setLocale("zh-CN");
  try {
    const html = await renderToString(
      createSSRApp(TicketDetails, {
        ticket: {
          ...baseTicket,
          restarts: [
            move("The worker session is no longer running.", "2026-12-07T00:01:00Z"),
            move("upstream closed the stream", "2026-12-07T00:02:00Z"),
          ],
        },
        profiles,
        destinations: profiles,
        restarting: false,
        busy: false,
        error: "",
        now: Date.parse("2026-12-07T00:05:00Z"),
      }),
    );
    assert.match(html, /Codex main[^<]*Worker 会话已不在运行。/);
    assert.doesNotMatch(html, /The worker session is no longer running/);
    assert.match(html, /Codex main[^<]*详见原文/);
    assert.match(html, /<pre[^>]*>upstream closed the stream<\/pre>/);
  } finally {
    setLocale("en");
  }
});

test("TicketInline warns and offers Restart and deliver when replying on a waiting ticket whose worker exited", async () => {
  const stoppedHtml = await renderToString(
    createSSRApp(TicketInline, {
      ticket: baseTicket,
      kind: "answer",
      destinations: profiles,
      initial: "ep-1",
      steer: false,
      workerStopped: true,
      parked: false,
      busy: false,
      error: "",
    }),
  );
  assert.match(stoppedHtml, /The worker session is no longer running; restarting will deliver your reply/);
  assert.match(stoppedHtml, />Restart and deliver</);
  assert.doesNotMatch(stoppedHtml, />Send answer</);

  const parkedHtml = await renderToString(
    createSSRApp(TicketInline, {
      ticket: baseTicket,
      kind: "answer",
      destinations: profiles,
      initial: "ep-1",
      steer: false,
      workerStopped: true,
      parked: true,
      busy: false,
      error: "The worker session is no longer running; your reply was parked and not delivered yet.",
    }),
  );
  assert.match(parkedHtml, /role="alert"[^>]*>The worker session is no longer running; your reply was parked/);
  assert.match(parkedHtml, />Restart and deliver</);
});

const details = (ticket, profile = profiles[0]) =>
  renderToString(
    createSSRApp(TicketDetails, {
      ticket: { ...baseTicket, ...ticket },
      profiles: [profile],
      destinations: [profile],
      restarting: false,
      busy: false,
      error: "",
      now: Date.parse("2026-12-07T00:05:00Z"),
    }),
  );

test("TicketDetails keeps all the client said behind a clipped reason", async () => {
  const html = await details({
    stall: {
      kind: "failed",
      reason: "Codex main turn failed: API Error: 5…",
      detail: "API Error: 502 Bad Gateway\nupstream connect error",
      session_id: "s-1",
      since: "2026-12-07T00:00:00Z",
    },
  });
  assert.match(html, /API Error: 5…/);
  assert.match(html, /Original message<\/summary><pre[^>]*>API Error: 502 Bad Gateway\nupstream connect error<\/pre>/);
});

test("TicketDetails says what is wrong with the endpoint in one line that names it", async () => {
  const html = await details(
    { quota_reserve: { unknown: true } },
    { ...profiles[0], usable: false, reason_text: "Its sign-in expired" },
  );
  assert.match(html, /Endpoint Codex main · Its sign-in expired · Quota unknown/);
  assert.equal(html.match(/Quota unknown/g).length, 1);
});
