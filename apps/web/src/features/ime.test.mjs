import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import test from "node:test";
import { isComposingKey } from "./ime.ts";

test("a key the input method still owns is told apart", () => {
  assert.equal(isComposingKey({ isComposing: true, keyCode: 13 }), true);
  // Safari: the composition has ended by the time the confirming keydown arrives.
  assert.equal(isComposingKey({ isComposing: false, keyCode: 229 }), true);
  assert.equal(isComposingKey({ isComposing: false, keyCode: 13 }), false);
  assert.equal(isComposingKey({ isComposing: false, keyCode: 27 }), false);
});

test("every Esc a component handles leaves a composing one to the input method", () => {
  // Menus of buttons only: nothing in them composes.
  const menus = /closeSessionMenu|hide\(true\)|drawerMenuOpen|discardTarget|anchorEscape|^emit\('close'\)$/;
  const offenders = [];
  for (const folder of ["./", "../components/"])
    for (const name of readdirSync(new URL(folder, import.meta.url)).filter(name => name.endsWith(".vue")))
      for (const [, handler] of readFileSync(new URL(folder + name, import.meta.url), "utf8").matchAll(
        /@keydown\.esc[.\w]*="([^"]*)"/g,
      ))
        if (!handler.includes("isComposingKey($event)") && !menus.test(handler)) offenders.push(`${name}: ${handler}`);
  assert.deepEqual(offenders, []);
});
