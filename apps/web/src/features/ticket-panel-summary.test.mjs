import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";

let server, Summary, orchestrator;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  Summary = (await server.ssrLoadModule("/src/features/TicketPanelSummary.vue")).default;
  orchestrator = await server.ssrLoadModule("/src/features/orchestrator.ts");
  (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n().setLocale("en");
});
after(async () => {
  await server?.close();
});

const now = new Date(2026, 11, 6, 15, 0).getTime();
const midnight = new Date(2026, 11, 6).toISOString();
const ticket = (id, changes) => ({
  id,
  key: id.toUpperCase(),
  title: `Ticket ${id}`,
  provider: "claude_code",
  stage: "running",
  session_id: `s-${id}`,
  activity: "idle",
  ...changes,
});
const tokens = (total, today, changes) => ({
  available: true,
  input: total,
  output: 0,
  cached: 0,
  total,
  today: { since: midnight, available: true, total: today, undated: 0 },
  sessions: 1,
  measured_sessions: 1,
  unmeasured: [],
  ...changes,
});
const render = props => {
  const app = createSSRApp(Summary, { now, ...props });
  app.component("RouterLink", {
    props: ["to"],
    setup:
      (_, { slots }) =>
      () =>
        slots.default?.(),
  });
  return renderToString(app);
};
const settle = settings => {
  orchestrator.schedulerSettings.value = settings;
  orchestrator.schedulerReady.value = true;
};
const text = html => html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");

test("it counts the workers in a turn and names only the tool each is calling", async () => {
  const html = await render({
    tickets: [
      ticket("a", { activity: "working", run: { tool: "Bash" } }),
      ticket("b", { activity: "working", run: {} }),
      ticket("c"),
      ticket("d", { stage: "cancelled", activity: "working", run: { tool: "Edit" } }),
    ],
    tokens: { a: tokens(2_000, 500), b: tokens(1_000, 1_000), c: tokens(0, 0) },
  });
  const words = text(html);
  assert.match(words, /Active workers 2 /);
  assert.match(words, /A Ticket a Bash/);
  assert.match(words, /B Ticket b —/);
  assert.doesNotMatch(words, /Edit/);
  // d has a worker but no report yet, so both sums say they are incomplete.
  assert.match(words, /Total tokens 3k\+/);
  assert.match(words, /Today 1\.5k\+/);
});

test("with nothing reported it shows a dash, not an estimate", async () => {
  const words = text(await render({ tickets: [ticket("a")], tokens: {} }));
  assert.match(words, /Total tokens — /);
  assert.match(words, /Today — /);
  assert.match(words, /No active workers/);
});

test("a day counted from another midnight is not passed off as today", async () => {
  const stale = tokens(800, 800, {
    today: { since: new Date(2026, 11, 5).toISOString(), available: true, total: 800, undated: 0 },
  });
  const words = text(await render({ tickets: [ticket("a")], tokens: { a: stale } }));
  assert.match(words, /Total tokens 800 /);
  assert.match(words, /Today — /);
});

test("slots show what the scheduler counts, each endpoint's limit and the native processes", async () => {
  const endpoint = "11111111-2222-3333-4444-555555555555";
  settle({
    slots: 2,
    per_endpoint: { [endpoint]: 1 },
    slots_in_use: { total: 2, by_endpoint: { [endpoint]: 1 } },
    native_chats: { running: 5, limit: 32, activity: { working: 2, idle: 3 } },
  });
  const words = text(
    await render({ tickets: [ticket("a")], tokens: {}, profiles: [{ id: endpoint, name: "Claude max" }] }),
  );
  assert.match(words, /Slots 2\/2 Full/);
  assert.match(words, /Claude max 1\/1/);
  assert.match(words, /Native chats 5\/32/);
  assert.match(words, /2 Working on a turn, 3 Idle between turns/);
});

test("slots not yet counted by the server show a dash, and a paused dispatch says so", async () => {
  settle({ slots: 4, paused: true });
  const words = text(await render({ tickets: [ticket("a")], tokens: {} }));
  assert.match(words, /Slots —\/4 Paused/);
  assert.doesNotMatch(words, /Native chats/);
  settle({ slots: 4, slots_in_use: { total: 1, by_endpoint: {} } });
  assert.match(text(await render({ tickets: [ticket("a")], tokens: {} })), /Slots 1\/4 Total/);
});
