import assert from "node:assert/strict";
import test from "node:test";
import { initialDialogFocus, returnFocusToDialog } from "./dialog-focus.ts";

/** A dialog that answers each selector with what the test put under its kind. */
function box(found) {
  const kind = selector => {
    if (selector.startsWith("[autofocus]")) return "autofocus";
    if (selector.startsWith(".dialog-content input")) return "fields";
    if (selector.includes(":is(.danger")) return "danger";
    if (selector.includes(".primary-button")) return "primary";
    if (selector.includes("[data-cancel]")) return "cancel";
    if (selector.startsWith(".dialog-header")) return "close";
    return "other";
  };
  return {
    querySelector: selector => found[kind(selector)]?.[0] ?? null,
    querySelectorAll: selector => found[kind(selector)] ?? [],
  };
}
const element = (name, more = {}) => ({ name, offsetParent: {}, ...more });
const pick = found => initialDialogFocus(box(found))?.name;

const close = element("close");
const cancel = element("cancel");
const primary = element("primary");
const text = element("text", { type: "text" });

test("autofocus comes first, then the first field, then the main button", () => {
  const all = { close: [close], primary: [primary], fields: [text] };
  assert.equal(pick({ ...all, autofocus: [element("asked")] }), "asked");
  assert.equal(pick(all), "text");
  assert.equal(pick({ close: [close], primary: [primary] }), "primary");
  assert.equal(pick({ close: [close] }), "close");
});

test("a checkbox or a field off screen is not the first field", () => {
  const fields = [element("box", { type: "checkbox" }), element("gone", { type: "text", offsetParent: null }), text];
  assert.equal(pick({ fields, close: [close] }), "text");
});

test("a dialog with a dangerous button lands on Cancel, never on an action", () => {
  const danger = [element("danger")];
  assert.equal(pick({ danger, primary: [primary], cancel: [cancel], close: [close] }), "cancel");
  assert.equal(pick({ danger, primary: [primary], close: [close] }), "close");
});

test("the focus returns to what had it, or to the dialog when that cannot take it", t => {
  const target = (takes = true, more = {}) => {
    const self = { isConnected: true, focus: () => takes && (document.activeElement = self), ...more };
    return self;
  };
  const field = target(),
    disabled = target(false),
    outside = target();
  const dialog = target(true, { getClientRects: () => [{}], contains: node => node === field || node === disabled });
  let dialogs = [dialog];
  globalThis.document = { activeElement: null, querySelectorAll: () => dialogs };
  t.after(() => delete globalThis.document);
  for (const [before, expected] of [
    [field, field],
    [disabled, dialog],
    [outside, dialog],
    [null, dialog],
  ]) {
    document.activeElement = null;
    assert.equal(returnFocusToDialog(before), true);
    assert.equal(document.activeElement, expected);
  }
  dialogs = [];
  assert.equal(returnFocusToDialog(field), false);
});
