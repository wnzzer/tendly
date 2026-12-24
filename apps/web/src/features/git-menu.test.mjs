import test from "node:test";
import assert from "node:assert/strict";
import { isMenuKey, keepsSystemMenu, menuEntries, openAt } from "./git-menu.ts";

const item = label => ({ label, icon: "git", run() {} });
const labels = entries => entries.map(entry => entry.label ?? entry.heading ?? entry);

test("what does not apply is left out, and with it a line that would separate nothing", () => {
  assert.deepEqual(labels(menuEntries([false, "-", item("a"), undefined, "-", "-", item("b"), "-", false])), [
    "a",
    "-",
    "b",
  ]);
  assert.deepEqual(menuEntries([false, "-"]), []);
});

function rowOf(selection = null) {
  const row = {
    focused: 0,
    focus: () => row.focused++,
    getBoundingClientRect: () => ({ left: 10, right: 200, top: 40, bottom: 70 }),
    ownerDocument: { getSelection: () => selection },
  };
  return row;
}
function event(type, row, more = {}) {
  const made = { type, currentTarget: row, target: {}, clientX: 0, clientY: 0, prevented: false, ...more };
  made.preventDefault = () => (made.prevented = true);
  made.stopPropagation = () => {};
  return made;
}

test("a menu opens at the pointer, under its button, or at the row a key asked for", () => {
  const row = rowOf();
  assert.deepEqual(openAt(event("contextmenu", row, { clientX: 50, clientY: 60 })), { x: 50, y: 60 });
  assert.deepEqual(openAt(event("click", row)), { x: 10, y: 74 });
  assert.deepEqual(openAt(event("keydown", row)), { x: 34, y: 64 });
  assert.equal(row.focused, 3, "the row has the focus, to get it back");
});

test("typed and selected text keep the system's menu", () => {
  const input = { closest: selector => (selector.includes("input") ? {} : null) };
  const selected = inRow => ({ isCollapsed: false, containsNode: () => inRow });
  assert.ok(keepsSystemMenu(input, {}, null));
  assert.ok(keepsSystemMenu({}, {}, selected(true)));
  assert.ok(!keepsSystemMenu({}, {}, selected(false)), "a selection elsewhere is not what was right-clicked");
  assert.ok(!keepsSystemMenu({}, {}, { isCollapsed: true, containsNode: () => true }));
  const kept = event("contextmenu", rowOf(selected(true)), { clientX: 5, clientY: 5 });
  assert.equal(openAt(kept), undefined);
  assert.equal(kept.prevented, false);
});

test("the Menu key and Shift+F10 ask for the menu", () => {
  assert.ok(isMenuKey({ key: "ContextMenu" }));
  assert.ok(isMenuKey({ key: "F10", shiftKey: true }));
  assert.ok(!isMenuKey({ key: "F10", shiftKey: false }));
});
