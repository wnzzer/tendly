// Every dialog is opened by tests/e2e/interaction.e2e.mjs, which checks how it
// feels to use. That needs a browser; this only makes sure none was left out.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { basename } from "node:path";
import { DIALOGS } from "../../../../tests/e2e/interaction.mjs";

const SOURCE = new URL("../", import.meta.url);

/** Whether a component shows a dialog: it imports ModalDialog, or has a `<dialog>` of its own. */
function showsDialog(source) {
  return (
    /["'][^"']*\/ModalDialog\.vue["']/.test(source) || /<dialog\b/.test(source.slice(source.search(/^<template>/m)))
  );
}
const components = readdirSync(SOURCE, { recursive: true })
  .filter(file => file.endsWith(".vue") && basename(file) !== "ModalDialog.vue")
  .map(file => ({
    component: basename(file, ".vue"),
    dialog: showsDialog(readFileSync(new URL(file.replaceAll("\\", "/"), SOURCE), "utf8")),
  }));

test("a component that shows a dialog is told by its source", () => {
  assert.ok(
    showsDialog('<script setup>\nimport ModalDialog from "./ModalDialog.vue";\n</script>\n<template><p /></template>'),
  );
  assert.ok(showsDialog("<script setup></script>\n<template><dialog open /></template>"));
  assert.ok(!showsDialog("<script setup>\n// like a <dialog>\n</script>\n<template><p /></template>"));
});

test("every component that shows a dialog is in DIALOGS", () => {
  const listed = new Set(DIALOGS.map(({ component }) => component));
  const missing = components.filter(({ component, dialog }) => dialog && !listed.has(component));
  assert.deepEqual(
    missing.map(({ component }) => component),
    [],
    "add it to DIALOGS in tests/e2e/interaction.mjs with how to open it, or why it cannot be opened",
  );
});

test("DIALOGS lists only what shows a dialog, once, and gives a reason for each exception", () => {
  const dialogs = new Set(components.filter(({ dialog }) => dialog).map(({ component }) => component));
  const seen = new Set();
  for (const { component, open, why, stays } of DIALOGS) {
    assert.ok(dialogs.has(component), `${component} shows no dialog any more: take it out of DIALOGS`);
    assert.ok(!seen.has(component), `${component} is listed twice`);
    seen.add(component);
    assert.ok(open ? !why : why?.trim(), `${component} needs either a way to open it or a reason why not`);
    assert.ok(stays === undefined || stays.trim?.(), `${component}: say why Esc does not close it`);
  }
});
