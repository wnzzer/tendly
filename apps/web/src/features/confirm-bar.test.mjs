import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

// The listeners are bound when the module loads, so the page is stood in first --
// after Vue, which would take the stand-in for a real document.
await import("vue");
const listeners = {};
let overlays = [];
let menu = null;
globalThis.window = { addEventListener: (type, listener) => (listeners[type] = listener) };
globalThis.document = {
  body: {},
  activeElement: null,
  querySelector: () => menu,
  querySelectorAll: () => overlays,
};
const { vConfirmBar, cancelConfirmBarIn } = await import("./confirm-bar.ts");

function button() {
  const self = {
    isConnected: true,
    disabled: false,
    clicks: 0,
    focus: () => (document.activeElement = self),
    click: () => self.disabled || self.clicks++,
    closest: () => self,
  };
  return self;
}
function bar() {
  const cancel = button();
  return { cancel, contains: node => node === cancel, querySelector: () => cancel };
}
const elsewhere = { closest: () => null };
function esc(target = elsewhere, extra = {}) {
  const event = { key: "Escape", target, defaultPrevented: false, isComposing: false, keyCode: 27, ...extra };
  event.stopped = false;
  event.preventDefault = () => (event.defaultPrevented = true);
  event.stopPropagation = () => (event.stopped = true);
  listeners.keydown(event);
  return event;
}

test("a bar takes the focus to Cancel, and Esc is that Cancel and no one else's", async () => {
  const trigger = button(),
    shown = bar();
  listeners.click({ target: trigger });
  vConfirmBar.mounted(shown);
  assert.equal(document.activeElement, shown.cancel);
  const event = esc(shown.cancel);
  assert.equal(shown.cancel.clicks, 1);
  assert.ok(event.defaultPrevented && event.stopped);
  document.activeElement = document.body;
  vConfirmBar.unmounted(shown);
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(document.activeElement, trigger, "back to the button that asked");
  assert.ok(!esc().defaultPrevented, "no bar, no claim on Esc");
});

test("Esc cannot close a running action, and still does not reach the page", () => {
  const shown = bar();
  vConfirmBar.mounted(shown);
  shown.cancel.disabled = true;
  const event = esc();
  assert.equal(shown.cancel.clicks, 0);
  assert.ok(event.defaultPrevented && event.stopped);
  vConfirmBar.unmounted(shown);
});

test("composing, a field elsewhere, a menu and a dialog over the bar keep their Esc", () => {
  const shown = bar();
  vConfirmBar.mounted(shown);
  esc(shown.cancel, { isComposing: true });
  esc({ closest: () => ({}) });
  menu = {};
  esc(shown.cancel);
  menu = null;
  overlays = [{ contains: () => false }];
  esc(shown.cancel);
  assert.equal(shown.cancel.clicks, 0);
  overlays = [{ contains: () => true }];
  esc(shown.cancel);
  assert.equal(shown.cancel.clicks, 1, "a bar inside the dialog answers before the dialog");
  overlays = [];
  vConfirmBar.unmounted(shown);
});

test("Esc from a field beside the bar is left to the field, then cancels the bar of that dialog only", () => {
  const shown = bar();
  vConfirmBar.mounted(shown);
  const field = { closest: () => field };
  assert.ok(!esc(field).defaultPrevented, "the field has it first");
  assert.equal(shown.cancel.clicks, 0);
  assert.equal(cancelConfirmBarIn({ contains: () => false }), false, "a bar elsewhere is not the dialog's");
  assert.equal(shown.cancel.clicks, 0);
  assert.equal(cancelConfirmBarIn({ contains: node => node === shown }), true);
  assert.equal(shown.cancel.clicks, 1);
  vConfirmBar.unmounted(shown);
  assert.equal(cancelConfirmBarIn({ contains: () => true }), false, "no bar, the dialog closes");
});

test("every confirmation bar is an alertdialog with Cancel ahead of the action", () => {
  for (const [file, bars] of [
    ["ProfilesDialog.vue", 3],
    ["AccountsDialog.vue", 3],
    ["RemoteAccessPanel.vue", 1],
    ["GitRepoDialog.vue", 1],
  ]) {
    const source = readFileSync(new URL(file, import.meta.url), "utf8");
    const found = source.split(/(?=<\w+[^<>]*?\sv-confirm-bar\b)/).slice(1);
    assert.equal(found.length, bars, file);
    for (const part of found) {
      assert.match(part.slice(0, part.indexOf(">")), /role="alertdialog"/, file);
      const [first, second] = part.match(/<(button|ActionButton)\b[\s\S]*?<\/\1/g);
      assert.match(first, /data-cancel/, file);
      assert.doesNotMatch(second, /data-cancel/, file);
    }
  }
});
