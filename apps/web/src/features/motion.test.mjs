import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import vue from "@vitejs/plugin-vue";
import { createServer } from "vite";
import { createSSRApp, effectScope, h, nextTick, ref } from "vue";
import { renderToString } from "vue/server-renderer";
import { styleOf } from "../source-text.mjs";

const dir = new URL("./", import.meta.url);
const read = name => readFile(new URL(name, dir), "utf8");
const sleep = ms => new Promise(done => setTimeout(done, ms));
let server;
let load;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  load = name => server.ssrLoadModule(`/src/features/${name}`);
});
after(() => server?.close());
const render = (component, props, slot) =>
  renderToString(createSSRApp(() => h(component, props, slot && (() => slot))));

/** Timers only start in a page; the helpers are run as if in one. */
async function inPage(run) {
  const had = "window" in globalThis;
  if (!had) globalThis.window = globalThis;
  const scope = effectScope();
  try {
    await scope.run(run);
  } finally {
    scope.stop();
    if (!had) delete globalThis.window;
  }
}

test("a loading state waits 200 ms, and a quick answer never shows one", async () => {
  const { useDelayed, LOADING_DELAY } = await load("delayed.ts");
  assert.equal(LOADING_DELAY, 200);
  await inPage(async () => {
    const loading = ref(true);
    const shown = useDelayed(() => loading.value, 60);
    await sleep(15);
    assert.equal(shown.value, false, "not yet");
    loading.value = false;
    await sleep(90);
    assert.equal(shown.value, false, "answered in time: never shown");
    loading.value = true;
    await sleep(120);
    assert.equal(shown.value, true, "still loading");
    loading.value = false;
    assert.equal(shown.value, false, "gone with the answer, not a timer later");
  });
});

test("a skeleton takes its room at once but is unseen and unannounced at first", async () => {
  const html = await render((await load("Skeleton.vue")).default, { kind: "rows", count: 4 });
  assert.match(html, /class="skeleton rows"/);
  assert.match(html, /role="status" aria-busy="true"/);
  assert.equal(html.match(/class="skeleton-item"/g).length, 4);
  assert.doesNotMatch(html, /skeleton-label/, "nothing to read out before it shows");
  const css = styleOf(new URL("Skeleton.vue", dir));
  assert.match(css, /\.skeleton\{[^}]*visibility:hidden/);
  assert.doesNotMatch(css, /animation|infinite/, "it does not shimmer");
});

test("a progress bar scales its fill, says nothing it does not know, and grows in only when asked", async () => {
  const Bar = (await load("ProgressBar.vue")).default;
  const known = await render(Bar, { value: 42.4, label: "Quota" });
  assert.match(known, /role="progressbar"[^>]*aria-valuenow="42"/);
  assert.match(known, /transform:\s?scaleX\(0\.424\)/);
  assert.doesNotMatch(known, /width|entering|unknown/);
  assert.match(await render(Bar, { value: 140 }), /scaleX\(1\)/, "never past the track");
  assert.match(await render(Bar, { value: 10, enter: true }), /entering/);
  const unknown = await render(Bar, { label: "Quota" });
  assert.match(unknown, /unknown/);
  assert.doesNotMatch(unknown, /aria-valuenow|scaleX/);
});

test("an action button says what it is doing and takes no press while busy", async () => {
  const Button = (await load("ActionButton.vue")).default;
  assert.match(
    await render(Button, { class: "small-button" }, "Accept"),
    /^<button type="button" class="small-button"[^>]*>/,
  );
  const busy = await render(Button, { busy: true, busyLabel: "Accepting…" }, "Accept");
  assert.match(busy, /disabled[^>]*aria-busy="true"/);
  assert.match(busy, /Accepting…/);
  assert.doesNotMatch(busy, />Accept</);
});

test("two presses in one tick are one action", async () => {
  const Button = (await load("ActionButton.vue")).default;
  const props = { busy: false, disabled: false };
  let clicks = 0;
  let prevented = 0;
  const event = { preventDefault: () => prevented++ };
  let state;
  const Host = {
    setup() {
      state = Button.setup(props, { expose() {}, emit: () => clicks++ });
      return () => null;
    },
  };
  await renderToString(createSSRApp(Host));
  state.press(event);
  state.press(event);
  assert.equal(clicks, 1);
  assert.equal(prevented, 1, "nor does the second submit a form");
  await nextTick();
  await nextTick();
  state.press(event);
  assert.equal(clicks, 2, "free again once the page has caught up");
  props.busy = true;
  await nextTick();
  await nextTick();
  state.press(event);
  assert.equal(clicks, 2);
});

test("only a row just added is new: not the first list, a batch, or one seen before", async () => {
  const { useFreshKeys } = await load("fresh-keys.ts");
  await inPage(async () => {
    const keys = ref([]);
    const fresh = useFreshKeys(() => keys.value);
    const now = async next => {
      keys.value = next;
      await nextTick();
      return [...fresh.value];
    };
    assert.deepEqual(await now(["a", "b"]), []);
    assert.deepEqual(await now(["a", "b", "c"]), ["c"]);
    await sleep(450);
    assert.deepEqual([...fresh.value], []);
    assert.deepEqual(await now(["b"]), []);
    assert.deepEqual(await now(["a", "b", "c"]), [], "back, not new");
    assert.deepEqual(await now(["a", "b", "c", "1", "2", "3", "4"]), [], "a batch");
  });
});

test("there is one spinner: no other component turns something of its own", async () => {
  const names = (await readdir(dir)).filter(name => name.endsWith(".vue") || name.endsWith(".css"));
  for (const name of names) {
    const own = [...(await read(name)).matchAll(/@keyframes ([\w-]*spin[\w-]*)/g)].map(match => match[1]);
    // The working mark in the conversation is the brand's, not a loading spinner.
    const allowed = name === "motion.css" ? ["spin"] : own.filter(key => key === "chat-spin");
    assert.deepEqual(own, allowed, name);
  }
});

test("only what was being deleted leaves a list, together, and holds nothing back", async () => {
  const { useLeavingRows, LEAVE_FOR, LEAVE_MOST } = await load("leaving-rows.ts");
  await inPage(async () => {
    globalThis.matchMedia = () => ({ matches: false });
    const list = ref(["a", "b", "c", "d", "e"]);
    const busy = ref([]);
    const rows = useLeavingRows(
      () => list.value,
      row => row,
      () => busy.value,
    );
    const drawn = () => rows.value.map(entry => (entry.leaving ? `(${entry.key})` : entry.key)).join("");
    list.value = ["a", "b", "c", "d"];
    await nextTick();
    assert.equal(drawn(), "abcd", "a poll or a filter took it: it just goes");
    busy.value = ["a", "b", "c"];
    await nextTick();
    // `c` was refused, and the list and what was busy change in one go.
    list.value = ["c", "d"];
    busy.value = [];
    await nextTick();
    assert.equal(drawn(), "(a)(b)cd", "each where it was, both at once");
    list.value = ["b", "c", "d"];
    await nextTick();
    assert.equal(drawn(), "(a)bcd", "one that came back is a row again");
    await sleep(LEAVE_FOR + 40);
    assert.equal(drawn(), "bcd");
    for (const [length, leaving] of [
      [LEAVE_MOST + 1, 0],
      [LEAVE_MOST, LEAVE_MOST],
    ]) {
      list.value = Array.from({ length }, (_, index) => `n${index}`);
      busy.value = [...list.value];
      await nextTick();
      list.value = [];
      await nextTick();
      assert.equal(rows.value.length, leaving, `${length} at once`);
    }
    globalThis.matchMedia = () => ({ matches: true });
    list.value = ["x", "y"];
    busy.value = ["x"];
    await nextTick();
    list.value = ["y"];
    await nextTick();
    assert.ok(!rows.value.some(entry => entry.key === "x"), "reduced motion: gone at once");
    delete globalThis.matchMedia;
  });
});

test("shared motion moves nothing that lays out or repaints, and reduced motion stops it", async () => {
  const css = await read("motion.css");
  for (const [, name, frames] of css.matchAll(/@keyframes ([\w-]+) \{([\s\S]*?)\n\}/g))
    for (const [, property] of frames.matchAll(/^\s+([\w-]+):/gm)) {
      // The one exception: a deleted row gives up its room (docs/ui-design.md, "列表删除").
      if (name === "row-leave" && /^((min-)?height|(margin|padding)-block|border-block-width)$/.test(property))
        continue;
      assert.ok(["transform", "translate", "opacity"].includes(property), property);
    }
  assert.doesNotMatch(css, /infinite/, "loops belong to what is under way");
  assert.match(css, /prefers-reduced-motion: reduce\)[\s\S]*transform: none/);
  const page = await readFile(new URL("../styles.css", dir), "utf8");
  const reduced = page.match(/@media \(prefers-reduced-motion: reduce\) \{\s*\*[\s\S]*?\n\}/)?.[0] ?? "";
  assert.match(reduced, /animation: none !important/);
  assert.match(reduced, /transition: none !important/);
});
