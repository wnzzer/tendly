import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp, h } from "vue";
import { renderToString } from "vue/server-renderer";
import { styleOf } from "../source-text.mjs";

let server, Summary, Popover, orchestrator;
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
  Popover = (await server.ssrLoadModule("/src/features/TicketSlotsPopover.vue")).default;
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
const mount = (component, props) => {
  const app = createSSRApp(component, props);
  app.component("RouterLink", {
    props: ["to"],
    setup:
      (_, { slots }) =>
      () =>
        h("a", null, slots.default?.()),
  });
  return renderToString(app);
};
const render = props => mount(Summary, { now, ...props });
const settle = settings => {
  orchestrator.schedulerSettings.value = settings;
  orchestrator.schedulerReady.value = true;
};
const text = html =>
  html
    .replace(/<!--.*?-->/g, "")
    .replace(/<[^>]+>/g, " ")
    .replace(/\s+/g, " ");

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
  assert.match(words, / 2 Active workers /);
  assert.match(words, / A Bash /);
  assert.match(words, / B — /);
  assert.doesNotMatch(words, /Edit/);
  // d has a worker but no report yet, so both sums say they are incomplete.
  assert.match(words, / 3k\+ tok /);
  assert.match(words, /Today 1\.5k\+/);
});

test("with nothing reported it leaves the sums and the empty state out, and estimates nothing", async () => {
  const html = await render({ tickets: [ticket("a")], tokens: {} });
  const words = text(html);
  assert.match(words, / 0 Active workers /);
  assert.doesNotMatch(words, /tok|Today|—\s*$/);
  assert.doesNotMatch(words, /No active workers/);
  // No worker in a turn: no list of tools, not an empty one.
  assert.doesNotMatch(html, /class="tools"/);
});

test("a day counted from another midnight is not passed off as today", async () => {
  const stale = tokens(800, 800, {
    today: { since: new Date(2026, 11, 5).toISOString(), available: true, total: 800, undated: 0 },
  });
  const words = text(await render({ tickets: [ticket("a")], tokens: { a: stale } }));
  assert.match(words, / 800 tok /);
  assert.doesNotMatch(words, /Today/);
});

test("the line is one row of text with no card around it, and the details stay out of it", async () => {
  const endpoint = "11111111-2222-3333-4444-555555555555";
  settle({
    slots: 2,
    per_endpoint: { [endpoint]: 1 },
    slots_in_use: { total: 2, by_endpoint: { [endpoint]: 1 } },
    native_chats: { running: 5, limit: 32, activity: { working: 2, idle: 3 } },
  });
  const html = await render({ tickets: [ticket("a")], tokens: {}, profiles: [{ id: endpoint, name: "Claude max" }] });
  const words = text(html);
  assert.match(words, /Slots 2\/2 Full/);
  // The stepper, the endpoint limits and the native processes are behind the slots, not on the panel.
  assert.match(html, /<button[^>]*aria-haspopup="dialog"[^>]*aria-expanded="false"[^>]*data-slots/);
  assert.doesNotMatch(html, /slot-stepper|role="dialog"/);
  assert.doesNotMatch(words, /Claude max|Native chats|Running at once/);
});

test("the slots' panel holds the limit, each endpoint's own, and the native processes once, explained", async () => {
  const endpoint = "11111111-2222-3333-4444-555555555555";
  settle({
    slots: 2,
    per_endpoint: { [endpoint]: 1 },
    slots_in_use: { total: 2, by_endpoint: { [endpoint]: 1 } },
    native_chats: { running: 5, limit: 32, activity: { working: 2, idle: 3 } },
  });
  const html = await mount(Popover, { profiles: [{ id: endpoint, name: "Claude max" }] });
  const words = text(html);
  assert.match(html, /role="dialog"/);
  assert.match(html, /slot-stepper/);
  assert.match(words, /Running at once/);
  assert.match(words, /All slots are taken/);
  assert.match(words, /Claude max 1\/1/);
  assert.equal(words.match(/Native chats/g).length, 1);
  assert.match(words, /Native chats 5\/32 2 Working on a turn, 3 Idle between turns/);
  assert.match(words, /Client processes alive on this machine at once \(Claude Code, Codex, agy and the like\)/);
  assert.match(words, /protects the machine&#39;s memory and CPU|protects the machine's memory and CPU/);
  assert.doesNotMatch(html, /data-native-warning/);
});

test("native processes reach the line only near their limit or after a refused start", async () => {
  const line = async native_chats => {
    settle({ slots: 4, slots_in_use: { total: 1, by_endpoint: {} }, native_chats });
    return await render({ tickets: [ticket("a")], tokens: {} });
  };
  assert.doesNotMatch(await line({ running: 25, limit: 32 }), /data-native-warning/);
  const near = await line({ running: 26, limit: 32 });
  assert.match(near, /class="[^"]*native-warning near[^"]*"/);
  assert.match(text(near), /Native chats 26\/32 /);
  assert.doesNotMatch(text(near), /start refused/);
  const refused = await line({ running: 32, limit: 32, refused_secs_ago: 5 });
  assert.match(refused, /class="[^"]*native-warning refused[^"]*"/);
  assert.match(text(refused), /Native chats 32\/32 · start refused/);
  // The panel that opens says what to do about it.
  assert.match(text(await mount(Popover, {})), /A start was just refused: the native process limit is reached/);

  const { nativeChatsWarning } = orchestrator;
  assert.equal(nativeChatsWarning(null), null);
  assert.equal(nativeChatsWarning({ running: 0, limit: 32 }), null);
  assert.equal(nativeChatsWarning({ running: 7, limit: 8 }), "near");
  // An old refusal, with room again, is no longer news; null from the server is no refusal.
  assert.equal(nativeChatsWarning({ running: 3, limit: 32, refused_secs_ago: 121 }), null);
  assert.equal(nativeChatsWarning({ running: 3, limit: 32, refused_secs_ago: null }), null);
  assert.equal(nativeChatsWarning({ running: 3, limit: 32, refused_secs_ago: 120 }), "refused");
});

test("the slots' panel says how many idle helpers sleep, and when", async () => {
  settle({
    slots: 4,
    slots_in_use: { total: 1, by_endpoint: {} },
    native_chats: { running: 5, limit: 32, activity: { idle: 5 }, idle_stop: { minutes: 15, idle: 2, next_secs: 240 } },
  });
  const html = await mount(Popover, {});
  assert.match(html, /data-idle-stop/);
  assert.match(text(html), /2 idle · asleep in 4 min/);
  settle({
    slots: 4,
    native_chats: { running: 5, limit: 32, activity: { idle: 5 }, idle_stop: { minutes: 0, idle: 0 } },
  });
  assert.match(text(await mount(Popover, {})), /Idle helpers are not put to sleep automatically/);
  settle({ slots: 4, native_chats: { running: 5, limit: 32, activity: { idle: 5 } } });
  assert.doesNotMatch(await mount(Popover, {}), /data-idle-stop/);
});

test("two workers in a turn beside one slot taken: the line and the slots' panel say which holds it and why the other does not", async () => {
  const kunlun = "7d3feae3-0000-0000-0000-000000000000";
  const max = "a07e2b31-0000-0000-0000-000000000000";
  // SC-IPWL runs on kunlun Codex; UI-MAIN's worker ends the turn in which it
  // handed its ticket over. The scheduler counts one.
  settle({
    slots: 8,
    per_endpoint: { [kunlun]: 2 },
    slots_in_use: {
      total: 1,
      by_endpoint: { [kunlun]: 1 },
      tickets: [{ id: "sc", key: "SC-IPWL", title: "Ticket sc", requirement_id: "r", endpoint_id: kunlun }],
    },
  });
  const tickets = [
    ticket("sc", { key: "SC-IPWL", activity: "working", endpoint_id: kunlun, run: { tool: "Bash" } }),
    ticket("ui", {
      key: "UI-MAIN",
      stage: "review",
      acceptance: [],
      activity: "working",
      endpoint_id: max,
      run: { tool: "Edit" },
    }),
    ticket("old", { key: "OLD", stage: "running", stall: { kind: "quota" }, activity: "working", run: {} }),
  ];
  assert.deepEqual(
    orchestrator.workingWithoutSlot(tickets).map(({ ticket, reason }) => [ticket.key, reason]),
    [
      ["UI-MAIN", "review"],
      ["OLD", "stalled"],
    ],
  );
  const html = await render({ tickets, tokens: {} });
  const words = text(html);
  assert.match(words, / 3 Active workers /);
  assert.match(words, /Slots 1\/8 /);
  // The slots' hover names the holder and the workers that hold none, with why.
  const slotTitle = html.match(/title="([^"]*)"[^>]*data-slots/)?.[1] ?? "";
  assert.match(slotTitle, /Holding a slot: SC-IPWL/);
  assert.match(slotTitle, /Working without a slot: UI-MAIN \(in review\), OLD \(held up\)/);
  assert.match(slotTitle, /Super agents hold no slot; nor does a worker or reviewer that is idle or waits for you/);
  // Under the line, each worker in a turn without a slot says so.
  assert.match(words, / SC-IPWL Bash UI-MAIN Edit no slot OLD — no slot/);
  const popover = text(await mount(Popover, { tickets, profiles: [{ id: kunlun, name: "kunlun Codex" }] }));
  assert.match(popover, /SC-IPWL Ticket sc kunlun Codex/);
  assert.match(popover, /UI-MAIN Ticket ui no slot · in review/);
  assert.match(popover, /kunlun Codex 1\/2/);
});

test("reviews and repairs that hold a slot are counted and named as such", async () => {
  const codex = "7d3feae3-0000-0000-0000-000000000000";
  const claude = "a07e2b31-0000-0000-0000-000000000000";
  const holder = (id, work, endpoint_id) => ({
    id,
    key: id.toUpperCase(),
    title: `Ticket ${id}`,
    requirement_id: "r",
    endpoint_id,
    work,
  });
  const holders = [holder("a", "worker", codex), holder("b", "review", claude), holder("c", "repair", codex)];
  settle({
    slots: 3,
    slots_in_use: { total: 3, reviews: 1, repairs: 1, by_endpoint: { [codex]: 2, [claude]: 1 }, tickets: holders },
  });
  const reviewing = id => ticket(id, { key: id.toUpperCase(), stage: "review", acceptance: [], activity: "working" });
  const tickets = [ticket("a", { key: "A", activity: "working" }), reviewing("b"), reviewing("c")];
  // B's slot is its reviewer's, not its worker's; C's worker has its own.
  assert.deepEqual(
    orchestrator.workingWithoutSlot(tickets, holders).map(({ ticket }) => ticket.key),
    ["B"],
  );
  const slotTitle = (await render({ tickets, tokens: {} })).match(/title="([^"]*)"[^>]*data-slots/)?.[1] ?? "";
  assert.match(slotTitle, /Slots 3\/3/);
  assert.match(slotTitle, /1 of them reviews/);
  assert.match(slotTitle, /Holding a slot: A, B \(reviewing\), C \(repairing or answering\)/);
  const popover = text(await mount(Popover, { tickets, profiles: [{ id: claude, name: "Claude" }] }));
  assert.match(popover, /1 of them reviews/);
  assert.match(popover, /B Ticket b reviewing Claude/);
  assert.match(popover, /C Ticket c repairing or answering/);
});

test("slots not yet counted by the server show a dash, and a paused dispatch says so", async () => {
  settle({ slots: 4, paused: true });
  const words = text(await render({ tickets: [ticket("a")], tokens: {} }));
  assert.match(words, /Slots —\/4 Paused/);
  assert.doesNotMatch(words, /Native chats/);
  settle({ slots: 4, slots_in_use: { total: 1, by_endpoint: {} } });
  const counted = text(await render({ tickets: [ticket("a")], tokens: {} }));
  assert.match(counted, /Slots 1\/4 /);
  assert.doesNotMatch(counted, /Full|Paused/);
});

test("the account cap stays visible at a single endpoint and clearing it updates both limits immediately", async () => {
  const fetched = globalThis.fetch;
  const current = {
    slots: 16,
    account_soft_limit: 3,
    per_endpoint: { plus: 10 },
    endpoint_load: [
      { id: "plus", name: "Codex Plus", running: 3, soft_limit: 10, account_running: 3, account_limit: 3 },
    ],
  };
  settle(current);
  assert.match(text(await mount(Popover, {})), /Codex Plus 3\/10 Shared account 3\/3/);
  globalThis.fetch = async (_url, init) => {
    if (init?.method !== "PUT") return Response.json(current);
    const body = JSON.parse(init.body);
    assert.deepEqual(body, { slots: 16, account_soft_limit: null, per_endpoint: {} });
    return Response.json(body);
  };
  try {
    await orchestrator.updateSchedulerSettings(settings => ({
      account_soft_limit: null,
      per_endpoint: orchestrator.endpointLimits(settings, "plus", null),
    }));
    const words = text(await mount(Popover, {}));
    assert.match(words, /Codex Plus 3\/Unlimited/);
    assert.doesNotMatch(words, /3\/3|3\/10/);
  } finally {
    globalThis.fetch = fetched;
  }
});

test("saving a new native process limit moves the limit shown beside the count", async () => {
  const fetched = globalThis.fetch;
  let stored = { slots: 4, native_chat_limit: 32 };
  globalThis.fetch = async (_url, init) => {
    if (init?.method === "PUT") {
      const body = JSON.parse(init.body);
      // The read-only parts are never sent back.
      assert.equal("native_chats" in body, false);
      assert.equal("slots_in_use" in body, false);
      stored = body;
      return new Response(JSON.stringify(stored), { headers: { "Content-Type": "application/json" } });
    }
    return new Response(
      JSON.stringify({
        ...stored,
        native_chats: { running: 30, limit: stored.native_chat_limit },
        slots_in_use: { total: 0, by_endpoint: {} },
      }),
      { headers: { "Content-Type": "application/json" } },
    );
  };
  try {
    await orchestrator.refreshSchedulerSettings();
    assert.equal(orchestrator.nativeChatsWarning(orchestrator.schedulerSettings.value.native_chats), "near");
    await orchestrator.updateSchedulerSettings(() => ({ native_chat_limit: 64 }));
    const saved = orchestrator.schedulerSettings.value;
    assert.equal(saved.native_chat_limit, 64);
    assert.deepEqual(saved.native_chats, { running: 30, limit: 64 });
    assert.equal(orchestrator.nativeChatsWarning(saved.native_chats), null);
  } finally {
    globalThis.fetch = fetched;
  }
});

test("the line is one row that cannot wrap, and what it drops for room is in the slots' panel", async () => {
  const css = styleOf(new URL("./TicketPanelSummary.vue", import.meta.url));
  const line = css.match(/^\.status-line\{[^}]*\}/m)?.[0];
  assert.ok(line, "the line has a rule of its own");
  assert.doesNotMatch(line, /flex-wrap/);
  assert.match(css, /^\.status-item\{[^}]*flex:none[^}]*white-space:nowrap/m);

  // On the server nothing is measured, so nothing has given way yet.
  settle({ slots: 4, slots_in_use: { total: 1, by_endpoint: {} } });
  const html = await render({ tickets: [ticket("a")], tokens: { a: tokens(3_000, 1_500) } });
  assert.match(html, /class="status-line"[^>]*data-tightness="0"/);
  assert.match(text(html), / 3k tok /);
  assert.match(text(html), /Today 1\.5k/);

  // The sums are in the panel the slots open, worded as on the line; with none reported it says nothing of them.
  const panel = text(await mount(Popover, { total: "3k+", today: "1.5k+" }));
  assert.match(panel, /Tokens 3k\+ /);
  assert.match(panel, /Today 1\.5k\+ /);
  assert.doesNotMatch(await mount(Popover, {}), /data-tokens/);
  assert.match(text(await mount(Popover, { total: "800" })), /Tokens 800 /);
  assert.doesNotMatch(text(await mount(Popover, { total: "800" })), /Today/);
});

test("review summary counts appear when tickets are under review, failed, or waiting, with clickable filter buttons", async () => {
  const review = (extra = {}) => ({ label: "Cross-review", kind: "review", met: false, status: "pending", ...extra });
  const tickets = [
    ticket("r1", { stage: "review", verifier_activity: "working", acceptance: [review({ status: "running" })] }),
    ticket("r2", {
      stage: "review",
      acceptance: [review({ status: "failed", output: "Review timed out without a verdict" })],
    }),
    ticket("r3", {
      stage: "review",
      acceptance: [review({ status: "pending", output: "No verifier could review this: quota" })],
    }),
  ];
  const html = await render({ tickets, tokens: {}, activeFilter: "review_attention" });
  const words = text(html);
  assert.match(words, /1 reviews in progress/);
  assert.match(words, /1 reviews need attention/);
  assert.match(words, /1 waiting for review endpoint/);
  assert.match(html, /data-review-filter="review_running"[^>]*aria-pressed="false"/);
  assert.match(html, /data-review-filter="review_attention"[^>]*aria-pressed="true"/);
  assert.match(html, /data-review-filter="review_waiting"[^>]*aria-pressed="false"/);
  assert.match(html, /status-badge review live inline/);
  assert.match(html, /status-badge failed inline/);
});
