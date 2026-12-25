import { test } from "node:test";
import assert from "node:assert/strict";
import { branchWork, confirmedOf, rescope } from "./branch-work.ts";

const one = (name, worktree, reason = "merged") => ({ name, reason, ...(worktree ? { worktree } : {}) });
const asked = { base: "main", entries: [one("a"), one("b", "/trees/b")] };
const names = scope => scope.entries.map(entry => entry.name);

test("the same branches, worktrees and base need no second question, in any order", () => {
  assert.equal(rescope(asked, { base: "main", branches: [one("b", "/trees/b"), one("a")] }), undefined);
  const gone = { base: "main", branches: [...asked.entries, one("c", undefined, "gone")] };
  assert.equal(rescope(asked, gone), undefined, "one whose upstream is merely gone is not part of it");
});

test("another base, branch or worktree is asked about again, what is new first", () => {
  assert.equal(rescope(asked, { base: "develop", branches: asked.entries }).base, "develop");
  assert.deepEqual(names(rescope(asked, { base: "main", branches: [one("a")] })), ["a"]);
  assert.deepEqual(names(rescope(asked, { base: "main", branches: [...asked.entries, one("c")] })), ["c", "a", "b"]);
  for (const tree of [undefined, "/elsewhere/b"]) {
    const next = rescope(asked, { base: "main", branches: [one("a"), one("b", tree)] });
    assert.deepEqual([...next.changed], ["b"]);
  }
  assert.deepEqual(names(rescope(asked, { base: "main", branches: [] })), []);
});

test("what is sent names the base and the worktree of every branch, or that it has none", () => {
  assert.deepEqual(confirmedOf(asked), { base: "main", worktrees: { a: null, b: "/trees/b" } });
});

test("what is under way belongs to one workspace", () => {
  branchWork("w1").notice = "no";
  assert.equal(branchWork("w1").notice, "no");
  assert.equal(branchWork("w2").notice, undefined);
});
