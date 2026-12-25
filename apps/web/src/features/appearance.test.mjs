import test from "node:test";
import assert from "node:assert/strict";
import { holdPageScale } from "./appearance.ts";

test("a zooming gesture is refused, and everything else is left to the browser", t => {
  const listeners = new Map();
  const before = globalThis.document;
  t.after(() => (globalThis.document = before));
  globalThis.document = {
    addEventListener(name, listener, options) {
      assert.deepEqual(options, { passive: false, capture: true }, `${name} can be refused, wherever it lands`);
      listeners.set(name, listener);
    },
  };
  holdPageScale();
  const refused = (name, event) => {
    let prevented = false;
    listeners.get(name)({ cancelable: true, preventDefault: () => (prevented = true), ...event });
    return prevented;
  };
  assert.equal(refused("wheel", { ctrlKey: true, deltaY: -4 }), true, "a trackpad's pinch, or Ctrl with the wheel");
  assert.equal(refused("wheel", { ctrlKey: false, deltaY: 40 }), false);
  assert.equal(refused("wheel", { ctrlKey: false, deltaX: 40 }), false);
  assert.equal(refused("touchmove", { touches: [{}, {}] }), true);
  assert.equal(refused("touchmove", { touches: [{}] }), false, "one finger scrolls");
  assert.equal(refused("touchmove", { touches: [{}, {}], cancelable: false }), false, "too late to refuse");
  for (const name of ["gesturestart", "gesturechange", "gestureend"]) assert.equal(refused(name, {}), true);
  assert.equal(listeners.has("keydown"), false, "the browser's zoom keys are its own");
});
