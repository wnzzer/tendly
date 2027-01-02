// The composer's one chip for thinking depth and Fast. This runs its own setup,
// without its template, with each press made the way the browser does it: the
// box flips, then `change`. What it looks like is in codex-speed.e2e.mjs.
import assert from "node:assert/strict";
import { after, afterEach, before, test } from "node:test";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import vue from "@vitejs/plugin-vue";
import { createServer } from "vite";
import { createRenderer, h, shallowReactive, ssrContextKey } from "vue";

const realFetch = globalThis.fetch;
let server, Chip, app;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  Chip = {
    ...(await server.ssrLoadModule("/src/features/ChatEffortChip.vue")).default,
    render: () => null,
  };
});
afterEach(() => {
  app?.unmount();
  globalThis.fetch = realFetch;
});
after(() => server?.close());

const settled = async () => {
  for (let i = 0; i < 5; i++) await new Promise(done => setImmediate(done));
};
const json = (body, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const SPEED = {
  fast: false,
  supported: true,
  unstated: false,
  unknown_model: false,
  unread: false,
  sent_fast: null,
  failed: false,
  configuration_revision: 3,
  busy: false,
};

/** The chip, on a server that holds `speed`. What it was sent is in `sent`; `refuse` makes it say no. */
async function open(speed = {}, props = {}) {
  const host = { speed: { ...SPEED, ...speed }, sent: [], asked: 0, refuse: false, picked: [] };
  globalThis.fetch = async (_, init = {}) => {
    if (init.method !== "PUT") {
      host.asked++;
      return json(host.speed);
    }
    host.sent.push(JSON.parse(init.body));
    await host.hold;
    if (host.refuse) return json({ error: "Refused by the test" }, 409);
    return json(Object.assign(host.speed, { fast: host.sent.at(-1).fast }));
  };
  const none = () => null;
  const { createApp } = createRenderer({
    createComment: () => ({}),
    createElement: () => ({}),
    createText: () => ({}),
    insert: none,
    remove: none,
    patchProp: none,
    setText: none,
    setElementText: none,
    parentNode: none,
    nextSibling: none,
  });
  host.props = shallowReactive({
    choices: ["low", "high"],
    live: "high",
    manual: false,
    configurable: true,
    adjustable: true,
    speedOf: "s1",
    revision: 3,
    speedRefresh: 0,
    onPick: stop => host.picked.push(stop),
    ...props,
  });
  let chip;
  app = createApp({ render: () => h(Chip, { ...host.props, ref: value => (chip = value ?? chip) }) });
  // Built for the server, its setup notes there which module it is.
  app.provide(ssrContextKey, {});
  app.config.warnHandler = none;
  app.mount({});
  host.chip = chip.$.setupState;
  await settled();
  return host;
}
const press = (host, checked) => {
  const box = { checked };
  host.chip.switchFast({ target: box });
  return box;
};

test("what is not supported is left out, and with neither there is no chip", async () => {
  const seen = [];
  for (const choices of [["low", "high"], []])
    for (const supported of [true, false]) {
      const { chip } = await open({ supported }, { choices });
      seen.push([chip.shown, chip.fastOffered]);
      app.unmount();
    }
  assert.deepEqual(seen, [
    [true, true],
    [true, false],
    [true, true],
    [false, false],
  ]);
  // Another client has no Fast, and is not asked about one.
  const other = await open({}, { speedOf: undefined });
  assert.deepEqual([other.chip.shown, other.chip.fastShown, other.asked], [true, false, 0]);
});

test("the chip says the depth and, with the bolt, that Fast is on", async () => {
  const host = await open();
  assert.deepEqual([host.chip.label, host.chip.fastOn], ["high", false]);
  assert.match(host.chip.title, /high · Fast 已关闭$/);
  press(host, true);
  await settled();
  assert.deepEqual([host.chip.label, host.chip.fastOn], ["high", true]);
  assert.match(host.chip.title, /high · Fast 已开启$/);
  app.unmount();
  // With no depth to choose, it is the speed's own.
  const alone = await open({ fast: true }, { choices: [], live: "" });
  assert.equal(alone.chip.label, "Fast");
});

test("switching Fast leaves the depth alone, and picking a depth leaves Fast alone", async () => {
  const host = await open();
  press(host, true);
  await settled();
  assert.deepEqual(host.sent, [{ fast: true, configuration_revision: 3 }]);
  assert.deepEqual(host.picked, []);
  host.chip.dragEffort({ target: { value: "1" } });
  host.chip.commitEffort();
  assert.deepEqual(host.picked, ["low"]);
  assert.equal(host.sent.length, 1);
});

test("a turn locks the depth and not Fast; without Fast the chip stays shut", async () => {
  const running = { configurable: false, adjustable: false };
  const host = await open({ busy: true, sent_fast: false }, running);
  assert.equal(host.chip.fastLocked, false);
  const before = host.chip.fastStatus;
  assert.match(before, /本轮使用 Standard。 切换将在下一轮生效。/);
  press(host, true);
  await settled();
  assert.equal(host.chip.fastOn, true);
  assert.equal(host.chip.fastStatus, before, "no line comes or goes under the press");
  const source = await readFile(new URL("./ChatEffortChip.vue", import.meta.url), "utf8");
  assert.match(source, /:disabled="!configurable && !fastShown"/);
});

test("one press at a time, and a refused one goes back with the reason", async () => {
  const host = await open();
  let release;
  host.hold = new Promise(done => (release = done));
  host.refuse = true;
  const first = press(host, true);
  assert.deepEqual([host.chip.saving, host.chip.choosing], [true, true]);
  assert.equal(press(host, false).checked, true, "a second press waits for the first");
  release();
  await settled();
  assert.equal(host.sent.length, 1);
  assert.deepEqual([first.checked, host.chip.fast, host.chip.saving], [false, false, false]);
  assert.match(host.chip.fastTrouble, /Refused by the test/);
});

test("a list that could not be read keeps the switch: off can be chosen, on cannot", async () => {
  const unread = { supported: false, unread: true };
  const off = await open(unread);
  assert.deepEqual([off.chip.fastOffered, off.chip.fastLocked], [true, true]);
  app.unmount();
  const on = await open({ ...unread, fast: true });
  assert.deepEqual([on.chip.fastOffered, on.chip.fastLocked], [true, false]);
  assert.match(on.chip.fastTrouble, /读不到这个接口的模型列表.*下一轮使用 Standard。/);
});

test("Fast chosen for a model without it is not shown as on, and the panel says so", async () => {
  const { chip } = await open({ supported: false, fast: true });
  assert.deepEqual([chip.fastOffered, chip.fastOn, chip.fastShown], [false, false, true]);
  assert.match(chip.fastStatus, /未提供 Fast。 下一轮使用 Standard。/);
});

test("another configuration is asked about afresh, and its session's Fast stays until the answer", async () => {
  const host = await open({ fast: true });
  host.speed = { ...SPEED, fast: false, configuration_revision: 4 };
  host.props.revision = 4;
  await new Promise(done => setImmediate(done));
  await settled();
  assert.equal(host.asked, 2);
  assert.equal(host.chip.fastOn, false);
  press(host, true);
  await settled();
  assert.equal(host.sent.at(-1).configuration_revision, 4);
});
