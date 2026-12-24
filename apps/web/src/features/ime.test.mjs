import assert from "node:assert/strict";
import test from "node:test";
import { isComposingKey } from "./ime.ts";

test("a key the input method still owns is told apart", () => {
  assert.equal(isComposingKey({ isComposing: true, keyCode: 13 }), true);
  // Safari: the composition has ended by the time the confirming keydown arrives.
  assert.equal(isComposingKey({ isComposing: false, keyCode: 229 }), true);
  assert.equal(isComposingKey({ isComposing: false, keyCode: 13 }), false);
  assert.equal(isComposingKey({ isComposing: false, keyCode: 27 }), false);
});
