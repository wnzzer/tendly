import test from "node:test";
import assert from "node:assert/strict";
import { chosenSelection, installContextMenuPolicy, keepsNativeMenu } from "./native-context-menu.ts";

const element = matches => ({ closest: selector => (matches && selector.split(", ").includes(matches) ? {} : null) });

test("the browser menu gives way in the app chrome", () => {
  assert.equal(keepsNativeMenu(element(null)), false);
  assert.equal(keepsNativeMenu({ parentElement: element(null) }), false, "a text node asks its parent");
});

test("the browser menu stays for typing, selection, links, images and the terminal", () => {
  for (const kind of ["input", "textarea", "a[href]", "img", ".xterm", ".wterm", ".terminal-host", ".chat-markdown"])
    assert.equal(keepsNativeMenu(element(kind)), true, kind);
  assert.equal(keepsNativeMenu(element(null), "selected words"), true);
  assert.equal(keepsNativeMenu(null), true, "nothing to judge by");
});

function fakeDocument() {
  const on = {};
  return {
    on,
    selection: "",
    activeElement: null,
    getSelection() {
      return this.selection;
    },
    addEventListener: (type, listener) => (on[type] ??= []).push(listener),
    removeEventListener: (type, listener) => (on[type] = on[type].filter(entry => entry !== listener)),
    fire: (type, event) => on[type].forEach(listener => listener(event)),
  };
}

test("the word a Mac selects under a right-click is not one the person chose", () => {
  const doc = fakeDocument(),
    remove = installContextMenuPolicy(doc);
  doc.fire("pointerdown", { button: 2 });
  assert.equal(chosenSelection("word"), false, "nothing was selected as the button went down");
  doc.selection = "word";
  doc.fire("pointerdown", { button: 2 });
  assert.equal(chosenSelection("word"), true, "it was selected already");
  doc.fire("pointerdown", { button: 0 });
  assert.equal(chosenSelection("another"), true, "selected with the left button");
  remove();
  assert.ok(Object.values(doc.on).every(listeners => !listeners.length));
});

test("Shift+F10 right-clicks what has the focus, and leaves the key alone where nothing answers", t => {
  t.after(() => delete globalThis.MouseEvent);
  globalThis.MouseEvent ??= class {
    constructor(type, init) {
      Object.assign(this, { type, defaultPrevented: false }, init);
    }
  };
  const doc = fakeDocument();
  installContextMenuPolicy(doc);
  const asked = [];
  const press = (matches, answers) => {
    doc.activeElement = {
      ...element(matches),
      getBoundingClientRect: () => ({ left: 100, top: 50, width: 200, height: 20 }),
      dispatchEvent: event => {
        asked.push([event.type, event.clientX, event.clientY]);
        event.defaultPrevented = answers;
      },
    };
    let prevented = false;
    doc.fire("keydown", { key: "F10", shiftKey: true, preventDefault: () => (prevented = true) });
    return prevented;
  };
  assert.equal(press(null, true), true);
  assert.deepEqual(asked, [["contextmenu", 124, 60]]);
  assert.equal(press(null, false), false);
  asked.length = 0;
  assert.equal(press("textarea", true), false);
  assert.deepEqual(asked, [], "a text field keeps the system's menu");
});
