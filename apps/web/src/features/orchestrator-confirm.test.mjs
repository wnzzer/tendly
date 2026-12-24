import { test } from "node:test";
import assert from "node:assert/strict";
import { sourceText } from "../source-text.mjs";

const pane = sourceText(new URL("./OrchestratorPane.vue", import.meta.url));

// The requirement's page is a native modal <dialog> (top layer, the rest of the
// document inert). A confirmation opened while it is up appears behind it and
// cannot be clicked, so every question goes through ask(), which closes the
// page first. The browser smoke covers the same path end to end.
test("every confirmation is opened through ask(), which closes the requirement's page first", () => {
  const body = pane.match(/function ask\([^)]*\) \{([\s\S]*?)\n\}/)?.[1] ?? "";
  assert.match(body, /detailId\.value = undefined/);
  assert.match(body, /confirming\.value = choice/);
  const direct = [...pane.matchAll(/confirming\.value = (?!undefined|choice)/g)];
  assert.deepEqual(
    direct.map(match => match[0]),
    [],
    "open a confirmation with ask(), not by assigning confirming",
  );
  const requirement = pane.match(/function performRequirement\([^)]*\) \{([\s\S]*?)\n\}/)?.[1] ?? "";
  assert.match(requirement, /id === "cancel"\) ask\(/, "cancelling a requirement asks too, from its row or its page");
});
