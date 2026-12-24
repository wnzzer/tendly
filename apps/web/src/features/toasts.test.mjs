import { beforeEach, mock, test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { sourceText } from "../source-text.mjs";
import { dismissToast, pauseToast, resumePausedToasts, showToast, toasts } from "./toasts.ts";

beforeEach(() => {
  for (const toast of [...toasts]) dismissToast(toast.id);
  mock.timers.reset();
  mock.timers.enable({ apis: ["setTimeout"] });
});
const shown = () => toasts.map(toast => toast.message);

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

test("a held toast runs out once it is let go", () => {
  pauseToast(showToast("saved"));
  mock.timers.tick(60_000);
  assert.deepEqual(shown(), ["saved"]);
  resumePausedToasts();
  mock.timers.tick(5000);
  assert.deepEqual(shown(), []);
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
