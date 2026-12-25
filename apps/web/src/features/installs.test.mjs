import assert from "node:assert/strict";
import test from "node:test";
import { installPercent } from "./installs.ts";

test("a download's bar is filled by what arrived, and unknown sizes are not guessed", () => {
  const step = (received, total, downloading = true) => ({ downloading, received, total });
  assert.equal(installPercent(step(0, 200)), 0);
  assert.equal(installPercent(step(99, 200)), 49);
  assert.equal(installPercent(step(300, 200)), 100);
  assert.equal(installPercent(step(50, null)), undefined);
  assert.equal(installPercent(step(50, null, false)), 100);
  assert.equal(installPercent(step(0, null, false)), undefined, "still being looked up");
});
