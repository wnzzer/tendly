import { test } from "node:test";
import assert from "node:assert/strict";
import { readSidebarHead, saveSidebarHead } from "./sidebar-head.ts";

function memory(value = null) {
  return { getItem: () => value, setItem: (_, next) => (value = next) };
}

test("the head of the sidebar is remembered as it was", () => {
  const storage = memory();
  assert.equal(readSidebarHead(storage), undefined, "never seen here");
  for (const head of [
    { agents: 0, search: false },
    { agents: 2, search: true },
  ]) {
    saveSidebarHead(head, storage);
    assert.deepEqual(readSidebarHead(storage), head);
  }
});

test("a damaged or denied memory counts as none", () => {
  for (const value of [
    "",
    "{",
    "[]",
    "3",
    '{"agents":1}',
    '{"agents":-1,"search":true}',
    '{"agents":1e9,"search":true}',
  ])
    assert.equal(readSidebarHead(memory(value)), undefined, value);
  const denied = () => {
    throw new Error("denied");
  };
  assert.equal(readSidebarHead({ getItem: denied }), undefined);
  assert.equal(readSidebarHead(undefined), undefined);
  assert.doesNotThrow(() => saveSidebarHead({ agents: 1, search: true }, { setItem: denied }));
});
