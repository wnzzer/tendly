// The switches of the settings pages flip themselves before anything is asked
// or answered. This runs the panels' own setup, without their templates, with
// each press made the way the browser does it: the box flips, then `change`.
import assert from "node:assert/strict";
import { after, afterEach, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import vue from "@vitejs/plugin-vue";
import { createServer } from "vite";
import { createRenderer, h, shallowReactive, ssrContextKey } from "vue";

const realFetch = globalThis.fetch;
let server, RemoteAccessPanel, ProfilesDialog, toasts, app;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  const load = async file => ({ ...(await server.ssrLoadModule(file)).default, render: () => null });
  RemoteAccessPanel = await load("/src/features/RemoteAccessPanel.vue");
  ({ toasts } = await server.ssrLoadModule("/src/features/toasts.ts"));
  ProfilesDialog = await load("/src/features/ProfilesDialog.vue");
});
afterEach(() => app?.unmount());
after(async () => {
  globalThis.fetch = realFetch;
  await server?.close();
});

const settled = async () => {
  for (let i = 0; i < 5; i++) await new Promise(done => setImmediate(done));
};
const json = (body, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

function open(Panel, props = {}) {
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
  let panel;
  app = createApp({ render: () => h(Panel, { ...props, ref: value => (panel = value ?? panel) }) });
  // Built for the server, its setup notes there which module it is.
  app.provide(ssrContextKey, {});
  app.config.warnHandler = none;
  app.mount({});
  return panel.$.setupState;
}

test("over the tailnet the remote switch only asks, however often it is pressed", async () => {
  let enabled = true;
  const sent = [];
  globalThis.fetch = async (input, init = {}) => {
    if ((init.method ?? "GET") !== "GET") {
      sent.push(JSON.parse(init.body));
      enabled = sent.at(-1).enabled;
    }
    return json({ enabled, via_tailnet: true, phase: enabled ? "live" : "off", problem: null, verified: true });
  };
  const state = open(RemoteAccessPanel);
  await settled();
  const box = { checked: true };
  const press = async () => {
    box.checked = !box.checked;
    await state.toggle(box);
    await settled();
  };
  for (const time of ["first", "second", "third"]) {
    await press();
    assert.deepEqual(sent, [], `the ${time} press sends nothing`);
    assert.equal(state.confirmingOff, true, `the ${time} press leaves the question up`);
    assert.equal(box.checked, true, `the ${time} press leaves the switch on`);
  }
  await state.turnOff();
  assert.deepEqual(sent, [{ enabled: false }], "the button in the question is the answer");
  assert.equal(state.confirmingOff, false);
});

test("an endpoint's refused switch is put back on its own box, never on the endpoint shown since", async () => {
  const profile = (id, paused) => ({
    id,
    name: id,
    provider: "codex",
    base_url: "https://api.example.com",
    protocol: "responses",
    secret_ref: `secret-${id}`,
    model: null,
    capabilities: {},
    paused: paused ? { at: "2026-12-24T00:00:00Z" } : null,
    disabled: paused,
  });
  const held = [];
  globalThis.fetch = (input, init = {}) =>
    (init.method ?? "GET") === "GET"
      ? Promise.resolve(json({}, 404))
      : new Promise(done => held.push({ path: new URL(String(input), "http://localhost").pathname, done }));
  const a = profile("a", false),
    b = profile("b", true);
  const state = open(ProfilesDialog, shallowReactive({ profiles: [a, b], embedded: true }));
  await settled();
  state.editing = "a";

  // Refused with A still shown: the box goes back and the form says why.
  const box = { checked: false, isConnected: true };
  let done = state.switchEnabled(a, box);
  await settled();
  assert.match(held[0].path, /\/endpoint-profiles\/a\/enabled$/);
  held[0].done(json({ error: "refused" }, 409));
  await done;
  assert.equal(box.checked, true);
  assert.match(state.error, /refused/);

  // Refused once B is shown: A's box went with A, and B's form says nothing.
  const gone = { checked: false, isConnected: true };
  done = state.switchEnabled(a, gone);
  await settled();
  state.editing = "b";
  state.error = "";
  gone.isConnected = false;
  held[1].done(json({ error: "refused" }, 409));
  await done;
  assert.equal(gone.checked, false, "nothing is written to a box that is no longer A's");
  assert.equal(state.error, "", "B's form does not show A's refusal");

  // A switched from the list with B's form open, then C and back to B before the refusal.
  state.editing = "b";
  state.error = "B's own trouble";
  const listed = { checked: false, isConnected: true };
  done = state.switchEnabled(a, listed);
  await settled();
  assert.equal(state.error, "B's own trouble", "A's switch does not clear what B's form says");
  state.editing = "c";
  state.error = "";
  state.editing = "b";
  held[2].done(json({ error: "refused" }, 409));
  await done;
  assert.equal(listed.checked, true, "the box in the list is A's own");
  assert.equal(state.error, "", "B's form does not show A's refusal");
  assert.match(toasts.at(-1).message, /\ba\b.*refused/, "the toast names A");
});
