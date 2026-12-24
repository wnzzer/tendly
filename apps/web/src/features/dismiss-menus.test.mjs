import test from "node:test";
import assert from "node:assert/strict";
import { MENU_SELECTOR, installMenuDismissal } from "./dismiss-menus.ts";

test("outside presses close menus but never content disclosures", () => {
  for (const menu of ["dock-add-menu", "dock-layout-menu", "chat-menu", "session-menu", "chip-menu"])
    assert.ok(MENU_SELECTOR.includes(`details.${menu}[open]`), menu);
  assert.ok(MENU_SELECTOR.includes("details.chip-menu[open]:not([data-inline-panel])"));
  for (const content of ["environment-editor", "chat-tool-run", "account-more", "advanced-directory"])
    assert.ok(!MENU_SELECTOR.includes(content), content);
});

test("Esc closes an open menu, but not while an input method is composing", t => {
  globalThis.Node ??= class {};
  t.after(() => delete globalThis.Node);
  const listeners = {};
  const menu = { open: true, contains: () => false, removeAttribute: () => (menu.open = false) };
  const doc = {
    activeElement: null,
    addEventListener: (type, listener) => (listeners[type] = listener),
    removeEventListener() {},
    querySelectorAll: () => (menu.open ? [menu] : []),
  };
  installMenuDismissal(doc);
  const esc = extra =>
    listeners.keydown({
      key: "Escape",
      isComposing: false,
      keyCode: 27,
      preventDefault() {},
      stopPropagation() {},
      ...extra,
    });
  esc({ isComposing: true });
  esc({ keyCode: 229 });
  assert.equal(menu.open, true);
  esc();
  assert.equal(menu.open, false);
});
