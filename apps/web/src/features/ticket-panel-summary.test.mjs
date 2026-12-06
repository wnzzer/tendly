import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";

let server, Summary;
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
const render = props => renderToString(createSSRApp(Summary, { now, ...props }));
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
  assert.match(words, /A · Ticket a Bash/);
  assert.match(words, /B · Ticket b —/);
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
