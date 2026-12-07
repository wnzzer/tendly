import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";
import { styleOf } from "../source-text.mjs";
import {
  releaseNotesUrl,
  sharedUpdate,
  updateHint,
  updateStage,
  visibleReleaseNotes,
  waitForVersion,
} from "./update.ts";

const base = {
  current: "0.1.27",
  latest: "0.1.30",
  available: true,
  installed: null,
  method: "npm",
  writable: true,
  command: "npm install -g @wnzzer/tendly@latest",
  restart: "daemon",
  running_sessions: 0,
  check_error: null,
};

let server, UpdateHint, UpdateReleaseNotes, i18n;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  UpdateHint = (await server.ssrLoadModule("/src/features/UpdateHint.vue")).default;
  UpdateReleaseNotes = (await server.ssrLoadModule("/src/features/UpdateReleaseNotes.vue")).default;
  i18n = (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n();
});
after(async () => {
  await server?.close();
});

const render = (component, props) => renderToString(createSSRApp(component, props));
const text = html =>
  html
    .replace(/<!--.*?-->/g, "")
    .replace(/<[^>]+>/g, " ")
    .replace(/\s+/g, " ");

test("a waiting restart is offered before anything else", () => {
  assert.equal(updateStage({ ...base, installed: "0.1.30", available: false }), "restart");
  assert.equal(updateStage({ ...base, installed: "0.1.30", method: "manual" }), "restart");
});

test("an install the server cannot replace shows a command instead of a button", () => {
  assert.equal(updateStage({ ...base, method: "manual", latest: null, available: false }), "manual");
  assert.equal(updateStage({ ...base, writable: false }), "needs-permission");
});

test("a failed check is not reported as up to date", () => {
  assert.equal(updateStage({ ...base, latest: null, available: false, check_error: "offline" }), "check-failed");
  assert.equal(updateStage({ ...base, latest: "0.1.27", available: false }), "current");
  assert.equal(updateStage(base), "available");
});

test("a release only the official registry has is told apart from being up to date", () => {
  const behind = { ...base, latest: "0.1.27", available: false, mirror_behind: "0.1.30" };
  assert.equal(updateStage(behind), "mirror-behind");
  assert.equal(updateStage({ ...behind, mirror_behind: null }), "current");
  // A server older than this field says nothing about it.
  assert.equal(updateStage({ ...behind, mirror_behind: undefined }), "current");
  // Something the mirror does have, or a restart waiting, comes first.
  assert.equal(updateStage({ ...behind, available: true, latest: "0.1.29" }), "available");
  assert.equal(updateStage({ ...behind, installed: "0.1.29" }), "restart");
  assert.equal(updateHint(behind), "mirror-behind");
});

test("the top bar shows an update until it is finished, and nothing otherwise", () => {
  assert.equal(updateHint(undefined), undefined);
  assert.equal(updateHint(base), "available");
  assert.equal(updateHint({ ...base, writable: false }), "needs-permission");
  // Installed and waiting: still shown, now as the restart.
  assert.equal(updateHint({ ...base, installed: "0.1.30", available: false }), "restart");
  // Done, or nothing to say from here: no icon, no room taken.
  assert.equal(updateHint({ ...base, latest: "0.1.27", available: false }), undefined);
  assert.equal(updateHint({ ...base, latest: null, available: false, check_error: "offline" }), undefined);
  assert.equal(updateHint({ ...base, method: "manual", latest: null, available: false }), undefined);
});

test("release notes link to the version's release page", () => {
  assert.equal(releaseNotesUrl("0.1.149"), "https://github.com/wnzzer/tendly/releases/tag/v0.1.149");
});

test("visibleReleaseNotes trims entries and skips blank bodies", () => {
  assert.deepEqual(visibleReleaseNotes(undefined), []);
  assert.deepEqual(
    visibleReleaseNotes({
      release_notes: [
        { version: " 0.1.30 ", body: "  - Added feature\n" },
        { version: "0.1.29", body: "   " },
        { version: "", body: "- Ignored" },
      ],
    }),
    [{ version: "0.1.30", body: "- Added feature" }],
  );
});

test("header update popover renders markdown release notes in Chinese and English, and keeps them scrollable", async () => {
  const mod = await server.ssrLoadModule("/src/features/update.ts");
  mod.sharedUpdate.value = {
    ...base,
    current: "0.1.152",
    latest: "0.1.154",
    release_notes: [
      {
        version: "0.1.154",
        body: "### ✨ Changes\n- Show **release notes** (`update.rs`)\n- Link [commit](https://github.com/wnzzer/tendly/commit/abc1234)",
      },
      { version: "0.1.153", body: "### 🐛 Fixes\n- Fixed header popover" },
    ],
  };

  i18n.setLocale("en");
  const enHtml = await render(UpdateHint, { online: true, initialOpen: true });
  const enText = text(enHtml);
  assert.match(enText, /What's new|What&#39;s new/);
  assert.match(enText, /2 releases/);
  assert.match(enHtml, /class="chat-markdown"/);
  assert.match(enHtml, /<h3>.*Changes<\/h3>/);
  assert.match(enHtml, /<strong>release notes<\/strong>/);
  assert.match(enHtml, /<code>update\.rs<\/code>/);
  assert.match(enHtml, /href="https:\/\/github\.com\/wnzzer\/tendly\/releases\/tag\/v0\.1\.154"/);
  assert.match(enHtml, /href="https:\/\/github\.com\/wnzzer\/tendly\/releases\/tag\/v0\.1\.153"/);

  i18n.setLocale("zh-CN");
  const zhHtml = await render(UpdateHint, { online: true, initialOpen: true });
  const zhText = text(zhHtml);
  assert.match(zhText, /更新内容/);
  assert.match(zhText, /2 个版本/);
  assert.match(zhHtml, /更新说明/);

  // Single version omits the multi-release badge and per-version header.
  mod.sharedUpdate.value = {
    ...base,
    current: "0.1.153",
    latest: "0.1.154",
    release_notes: [{ version: "0.1.154", body: "- Single release change" }],
  };
  const singleHtml = await render(UpdateHint, { online: true, initialOpen: true });
  assert.doesNotMatch(text(singleHtml), /个版本|releases/);
  assert.doesNotMatch(singleHtml, /class="update-note-version"/);

  // Missing/empty release notes omits the notes box while keeping the external link.
  mod.sharedUpdate.value = { ...base, release_notes: [] };
  const emptyHtml = await render(UpdateHint, { online: true, initialOpen: true });
  assert.doesNotMatch(emptyHtml, /update-notes/);
  assert.match(emptyHtml, /https:\/\/github\.com\/wnzzer\/tendly\/releases\/tag\/v0\.1\.30/);

  // Scrollable styles are present in UpdateReleaseNotes.vue.
  const css = styleOf(new URL("./UpdateReleaseNotes.vue", import.meta.url));
  assert.match(css, /\.update-notes-scroll\{[^}]*max-height:[^;]+;[^}]*overflow-y:auto/);

  // Clean up shared state.
  mod.sharedUpdate.value = undefined;
  sharedUpdate.value = undefined;
  i18n.setLocale("zh-CN");
  // Keep UpdateReleaseNotes loaded and usable on its own too.
  assert.equal(await render(UpdateReleaseNotes, { notes: [] }), "<!---->");
});

function clock() {
  let time = 0;
  return {
    now: () => time,
    sleep: async ms => {
      time += ms;
    },
  };
}

test("waiting for a restart ignores the outage and the old version, and ends on the new one", async () => {
  const answers = [
    new Error("down"),
    { ok: true, version: "0.1.27" },
    new Error("down"),
    { ok: true, version: "0.1.30" },
  ];
  const health = async () => {
    const next = answers.shift();
    if (next instanceof Error) throw next;
    return next;
  };
  assert.equal(await waitForVersion("0.1.30", health, { ...clock(), intervalMs: 1000, timeoutMs: 10_000 }), true);
});

test("a restart that never brings the new version back times out", async () => {
  const health = async () => ({ ok: true, version: "0.1.27" });
  assert.equal(await waitForVersion("0.1.30", health, { ...clock(), intervalMs: 1000, timeoutMs: 5_000 }), false);
});
