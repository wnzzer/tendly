import { beforeEach, mock, test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { sourceText } from "../source-text.mjs";
import { dismissToast, holdToasts, showToast, shownToasts, toasts } from "./toasts.ts";

beforeEach(() => {
  for (const toast of [...toasts]) dismissToast(toast.id);
  mock.timers.reset();
  mock.timers.enable({ apis: ["setTimeout"] });
});
const shown = () => shownToasts.value.map(toast => toast.message);

test("an error stays until dismissed, a confirmation goes after 5 s and one with an action after 8 s", () => {
  const error = showToast("failed", { tone: "error", duration: 10000 });
  showToast("saved");
  showToast("archived", { action: { label: "Undo", run() {} } });
  mock.timers.tick(4999);
  assert.deepEqual(shown(), ["failed", "saved", "archived"]);
  mock.timers.tick(1);
  assert.deepEqual(shown(), ["failed", "archived"]);
  mock.timers.tick(3000);
  assert.deepEqual(shown(), ["failed"]);
  mock.timers.tick(3_600_000);
  assert.deepEqual(shown(), ["failed"]);
  dismissToast(error);
  assert.deepEqual(shown(), []);
});

test("the same message is one toast, unless it carries an action", () => {
  const first = showToast("failed", { tone: "error" });
  assert.equal(showToast("failed", { tone: "error" }), first);
  assert.equal(toasts.length, 1);
  const action = { label: "Undo", run() {} };
  showToast("archived", { action });
  showToast("archived", { action });
  assert.equal(toasts.length, 3, "each Undo is kept");
});

test("a repeat starts the wait again", () => {
  showToast("saved");
  mock.timers.tick(4000);
  showToast("saved");
  mock.timers.tick(4000);
  assert.deepEqual(shown(), ["saved"]);
  mock.timers.tick(1000);
  assert.deepEqual(shown(), []);
});

test("confirmations never push out an error", () => {
  showToast("failed", { tone: "error" });
  for (const message of ["a", "b", "c", "d"]) showToast(message);
  assert.deepEqual(shown(), ["failed", "b", "c", "d"]);
});

const undo = { label: "Undo", run() {} };
test("one that can be acted on is never pushed out: the next ones wait for room, and their time starts then", () => {
  showToast("a", { action: undo });
  showToast("saved");
  showToast("b", { action: undo });
  showToast("c", { action: undo });
  assert.deepEqual(shown(), ["a", "b", "c"], "the plain one gave way");
  mock.timers.tick(4000);
  showToast("d", { action: undo });
  showToast("done");
  assert.deepEqual(shown(), ["a", "b", "c"]);
  mock.timers.tick(4000);
  assert.deepEqual(shown(), ["d", "done"]);
  mock.timers.tick(4999);
  assert.deepEqual(shown(), ["d", "done"]);
  mock.timers.tick(1);
  assert.deepEqual(shown(), ["d"]);
  mock.timers.tick(3000);
  assert.deepEqual(shown(), []);
});

test("nothing goes while the pointer or the focus is on the toasts, and each has its whole time after", () => {
  for (const message of ["a", "b", "c"]) showToast(message);
  mock.timers.tick(4000);
  holdToasts("pointer", true);
  holdToasts("focus", true);
  showToast("d");
  mock.timers.tick(60_000);
  holdToasts("pointer", false);
  mock.timers.tick(60_000);
  assert.deepEqual(shown(), ["a", "b", "c"], "the focus still holds them, and d does not push a away");
  holdToasts("focus", false);
  mock.timers.tick(4999);
  assert.deepEqual(shown(), ["a", "b", "c"]);
  mock.timers.tick(1);
  assert.deepEqual(shown(), ["d"]);
});

// A modal opened any other way would cover the toasts and leave them inert.
test("every modal dialog is opened through useModalDialog", () => {
  const dir = new URL("./", import.meta.url);
  const direct = readdirSync(dir).filter(
    name =>
      /\.(vue|ts)$/.test(name) && name !== "modal-layer.ts" && /\.showModal\(/.test(sourceText(new URL(name, dir))),
  );
  assert.deepEqual(direct, []);
});
