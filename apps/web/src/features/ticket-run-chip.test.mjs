import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";

let server, Chip;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  Chip = (await server.ssrLoadModule("/src/features/TicketRunChip.vue")).default;
  (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n().setLocale("en");
});
after(async () => {
  await server?.close();
});

const ticket = changes => ({
  id: "t1",
  key: "A",
  stage: "running",
  session_id: "s1",
  activity: "working",
  run: { turn_started_at: new Date(Date.now() - 125_000).toISOString(), tool: "Bash" },
  ...changes,
});
const tokens = changes => ({
  available: true,
  input: 12_000,
  output: 800,
  cached: 9_000,
  total: 12_800,
  sessions: 1,
  measured_sessions: 1,
  unmeasured: [],
  ...changes,
});
const render = props => renderToString(createSSRApp(Chip, props));

test("a running turn names its tool and how long it has run, with the tokens beside it", async () => {
  const html = await render({ ticket: ticket(), tokens: tokens() });
  assert.match(html, /class="run-chip working"/);
  assert.match(html, /Bash/);
  assert.match(html, /2m 0\ds/);
  assert.match(html, /13k<small[^>]*>tok<\/small>/);
  assert.match(html, /aria-label="Bash · 2m 0\ds — Tokens: 12k in \(of which 9k cached\) · 800 out · 1 session\(s\)"/);
});

test("a ticket's reviewers count in its tokens, and their share is said apart", async () => {
  const html = await render({
    ticket: ticket({ stage: "delivered", run: null }),
    tokens: tokens({
      input: 17_000,
      total: 17_900,
      sessions: 2,
      measured_sessions: 2,
      review: { input: 5_000, output: 100, cached: 4_000, total: 5_100, sessions: 1 },
    }),
  });
  assert.match(html, /18k<small[^>]*>tok<\/small>/);
  assert.match(html, /· 2 session\(s\) · of which review 5.1k \(1 session\(s\)\)"/);
});

test("a turn with no tool name still says it is in progress", async () => {
  const html = await render({ ticket: ticket({ run: { turn_started_at: new Date().toISOString(), tool: null } }) });
  assert.match(html, /Turn in progress/);
});

test("tokens no client reported show a dash and say why; a partial sum is a floor", async () => {
  const gone = { session_id: "x", provider: "codex", reason: "terminal_session" };
  const none = await render({
    ticket: ticket({ activity: "stopped", run: null }),
    tokens: tokens({ available: false, total: 0, measured_sessions: 0, unmeasured: [gone] }),
  });
  assert.match(none, /—<small[^>]*>tok<\/small>/);
  assert.match(none, /Tokens unavailable: a terminal-mode worker/);
  const some = await render({ ticket: ticket(), tokens: tokens({ sessions: 2, unmeasured: [gone] }) });
  assert.match(some, /13k\+<small[^>]*>/);
  assert.match(some, /Excludes 1 session\(s\) with no count/);
});

test("a ticket that is not in flight shows only its tokens, and nothing when it has none", async () => {
  const delivered = await render({ ticket: ticket({ stage: "delivered", run: null }), tokens: tokens() });
  assert.doesNotMatch(delivered, /run-dot/);
  assert.match(delivered, /13k/);
  const queued = await render({ ticket: ticket({ stage: "queued", session_id: null, run: null }) });
  assert.doesNotMatch(queued, /run-chip/);
});

test("a list row shows only how long the turn has run; tokens and the tool are its tooltip's", async () => {
  const counted = await render({ compact: true, ticket: ticket({ activity: "idle", run: null }), tokens: tokens() });
  assert.doesNotMatch(counted, /run-chip/);
  const working = await render({ compact: true, ticket: ticket(), tokens: tokens() });
  assert.match(working, /class="run-time"[^>]*>2m 0\ds</);
  assert.doesNotMatch(working, /class="run-(what|tokens)"/);
  assert.match(working, /title="Bash · 2m 0\ds — Tokens: 12k in/);
  const untimed = await render({ compact: true, ticket: ticket({ run: { tool: "Bash" } }), tokens: tokens() });
  assert.match(untimed, /class="run-what"[^>]*>Bash</);
});

test("a ticket on another machine names it, also when nothing runs; one of this machine does not", async () => {
  const away = {
    machine: "m",
    machine_name: "Studio <b>",
    remote: { status: "running", state: "running", reachable: false },
  };
  const html = await render({ ticket: ticket(away), compact: true });
  assert.match(html, /class="run-machine"/);
  assert.match(html, /Studio &lt;b&gt;/);
  assert.doesNotMatch(html, /run-time/, "what it did last is not what it does now");
  assert.match(html, /aria-label="On Studio &lt;b&gt;"/);
  assert.doesNotMatch(await render({ ticket: ticket(), compact: true }), /run-machine/);
});
