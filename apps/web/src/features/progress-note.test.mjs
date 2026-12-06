import { test } from "node:test";
import assert from "node:assert/strict";
import { translate } from "../i18n/index.ts";
import { markupOf } from "../source-text.mjs";

const source = markupOf(new URL("./TicketDetails.vue", import.meta.url));

test("a ticket's detail shows its progress note, with findings and uncommitted changes folded", () => {
  assert.match(source, /ticket\.progress_note\?\.updated_at/);
  assert.match(source, /v-for="field in noteMain"/);
  assert.match(source, /v-for="field in noteMore"/);
  // The folded part opens from a button that says what is inside.
  assert.match(source, /@click="noteOpen = !noteOpen"/);
  for (const field of ["done", "current", "next"]) assert.match(source, new RegExp(`"${field}"`));
  for (const field of ["findings", "uncommitted"]) assert.match(source, new RegExp(`"${field}"`));
});

test("the progress note's labels are translated", () => {
  for (const label of [
    "Progress note",
    "Done so far",
    "Current step",
    "Next steps",
    "Findings and decisions",
    "Uncommitted changes",
    "Findings and uncommitted changes",
  ]) {
    assert.notEqual(translate(label, "zh-CN"), label, label);
    assert.equal(translate(label, "en"), label);
  }
});
