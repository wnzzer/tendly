import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";

const chip = await readFile(new URL("./ChatEffortChip.vue", import.meta.url), "utf8");
const pane = await readFile(new URL("./ChatSessionPane.vue", import.meta.url), "utf8");

test("the depth slider sends one change when it is let go, not one per step", () => {
  // Sending a step at a time disabled the chip under the finger -- a request is
  // in flight, so the control locks -- and the drag ended at the second stop.
  // The gesture has to be able to run to its end before anything is sent.
  assert.match(chip, /type="range"[^>]*@input="dragEffort"[^>]*@change="commitEffort"/);
  const body = (source, name, arg = "event: Event") =>
    new RegExp(`function ${name}\\(${arg}\\) \\{([^{}]*)\\}`).exec(source)?.[1] ?? "";
  assert.doesNotMatch(body(chip, "dragEffort"), /emit|pickEffort/, "a step in a drag must not send anything");
  assert.match(body(chip, "commitEffort", ""), /emit\("pick"/, "letting go is what picks the level");
  // The chip only picks; the session sends, the default like any other stop.
  assert.match(pane, /<ChatEffortChip[^>]*@pick="pickEffort"/);
  assert.match(body(pane, "pickEffort", "stop: string"), /effortCommit\.pick\(stop\)/);
  assert.doesNotMatch(body(pane, "pickEffort", "stop: string"), /if \(stop\)/, "the default is sent too");
  // And the thumb has to follow the pointer while nothing is being sent, or the
  // drag would look frozen even though it works.
  assert.match(chip, /const effortIndex = computed\(\(\) => heldEffort\.value \?\?/);
});

test("a depth on its way neither locks the slider nor lets the thumb go", () => {
  const start = pane.indexOf("const effortCommit = createEffortCommit(");
  assert.notEqual(start, -1);
  const commit = pane.slice(start, pane.indexOf("/** A level let go on in the depth chip", start));
  // The busy mark disables the chip and its slider, under a finger or not.
  assert.doesNotMatch(commit, /runAction|actionBusy/);
  assert.match(pane, /const liveEffort = computed\(\(\) => effortCommit\.wanted\.value \?\? reportedEffort\.value\)/);
  // An answer that changes the level in effect must not end a drag under way.
  assert.doesNotMatch(chip, /watch\(/);
});
