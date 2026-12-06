import test from "node:test";
import assert from "node:assert/strict";
import { groupUnmanaged, UNMANAGED_SHOWN } from "./disk-unmanaged.ts";

test("leftovers that share a parent fold into one entry; a directory alone keeps its line", () => {
  const temp = "/private/var/folders/9s/abc/T/";
  const entries = groupUnmanaged([
    "/Users/kl/.cargo/shared-target",
    `${temp}tendly-agy-check-c6mg3vpf`,
    `${temp}tendly-api-015f2a32`,
    `${temp}tendly-api-08e2cf9f`,
  ]);
  assert.deepEqual(entries, [
    { path: "/Users/kl/.cargo/shared-target", names: [] },
    { path: temp, names: ["tendly-agy-check-c6mg3vpf", "tendly-api-015f2a32", "tendly-api-08e2cf9f"] },
  ]);
  // Fifty leftovers are two lines, well under what shows before "Show all".
  const many = Array.from({ length: 49 }, (_, index) => `${temp}tendly-api-${index}`);
  assert.equal(groupUnmanaged(["/Users/kl/.cargo/shared-target", ...many]).length, 2);
  assert.ok(UNMANAGED_SHOWN >= 2);
});

test("the server's order is kept, and a folded entry sits where its first directory was", () => {
  const entries = groupUnmanaged(["/a/one", "/b/x", "/c/only", "/b/y", "/d/"]);
  assert.deepEqual(
    entries.map(entry => `${entry.path}:${entry.names.join(",")}`),
    ["/a/one:", "/b/:x,y", "/c/only:", "/d/:"],
  );
});

test("Windows separators and a path with no parent are left readable", () => {
  assert.deepEqual(groupUnmanaged(["C:\\Temp\\tendly-a", "C:\\Temp\\tendly-b", "lonely", "other"]), [
    { path: "C:\\Temp\\", names: ["tendly-a", "tendly-b"] },
    { path: "lonely", names: [] },
    { path: "other", names: [] },
  ]);
  assert.deepEqual(groupUnmanaged([]), []);
});
