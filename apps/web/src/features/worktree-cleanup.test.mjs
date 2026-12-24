import test from "node:test";
import assert from "node:assert/strict";
import {
  cleanupPlan,
  freeable,
  isDirtyRefusal,
  isRunningRefusal,
  matchesTree,
  reasonTexts,
  treeRows,
} from "./worktree-cleanup.ts";
import { isMenuKey, menuPoint } from "./menu-point.ts";

const branches = {
  worktrees: [
    { path: "/repo", branch: "main", main: true },
    { path: "/repo.worktrees/a", branch: "a", main: false },
    { path: "/repo.worktrees/b", branch: null, main: false },
  ],
};
const row = (path, status, more = {}) => ({
  path,
  branch: path,
  ticket: null,
  sessions: [],
  size: 10,
  free: 5,
  status,
  reasons: [],
  autoAt: null,
  ...more,
});

test("without a cleanup listing the plain worktrees are listed, with the sessions that work there", () => {
  const sessions = [
    { id: "1", title: "Works", checkout_path: "/repo.worktrees/a", status: "running" },
    { id: "2", title: "Gone", checkout_path: "/repo.worktrees/a", status: "exited", archived_at: "2026-01-01" },
    { id: "3", title: "Elsewhere", checkout_path: null, status: "running" },
  ];
  const rows = treeRows(branches, undefined, sessions);
  assert.deepEqual(
    rows.map(tree => [tree.path, tree.branch, tree.status, tree.size]),
    [
      ["/repo.worktrees/a", "a", undefined, null],
      ["/repo.worktrees/b", null, undefined, null],
    ],
  );
  assert.deepEqual(rows[0].sessions, [{ id: "1", title: "Works", running: true }]);
  assert.deepEqual(treeRows(undefined, undefined, []), []);
});

test("a cleanup listing takes over, never offers the main checkout, and tolerates what is not measured", () => {
  const rows = treeRows(
    branches,
    {
      worktrees: [
        { path: "/repo", branch: "main", status: "in_use" },
        { path: "/repo.worktrees/a", branch: "a", status: "artifacts_only", size_bytes: null, auto_at: 100 },
        { path: "/repo.worktrees/b", status: "removable", size_bytes: 3, auto_at: "not a date" },
      ],
    },
    [],
  );
  assert.deepEqual(
    rows.map(tree => [tree.path, tree.size, tree.autoAt]),
    [
      ["/repo.worktrees/a", null, 100000],
      ["/repo.worktrees/b", 3, null],
    ],
  );
});

test("an unknown reason is said in general words, never as its code", () => {
  assert.deepEqual(reasonTexts(["uncommitted", "dirty"]), ["Has uncommitted changes"]);
  assert.deepEqual(reasonTexts(["something_new"], "needs_decision"), ["Look inside before deleting it"]);
  assert.deepEqual(reasonTexts(["something_new"]), ["Tendly kept it to be safe"]);
  assert.deepEqual(reasonTexts(["toString", "constructor"]), ["Tendly kept it to be safe"]);
});

test("a clean-up takes only what the server calls safe, and nothing a session runs in", () => {
  const running = { sessions: [{ id: "1", title: "", running: true }] };
  const plan = cleanupPlan([
    row("free", "removable"),
    row("free-running", "removable", running),
    row("built", "artifacts_only"),
    row("built-empty", "artifacts_only", { free: 0 }),
    row("used", "in_use"),
    row("asks", "needs_decision"),
    row("unsaid", undefined),
  ]);
  assert.deepEqual(
    plan.worktree.map(tree => tree.path),
    ["free"],
  );
  assert.deepEqual(
    plan.artifacts.map(tree => tree.path),
    ["built"],
  );
  assert.equal(plan.skipped.length, 5);
  assert.deepEqual(freeable([row("a"), row("b", undefined, { free: null })]), { bytes: 5, measuring: true });
});

test("a search looks in the branch, the path, the ticket and the sessions", () => {
  const tree = row("/repo.worktrees/x", "in_use", {
    branch: "tendly/x",
    ticket: { id: "1", key: "GITUI", title: "重做界面", stage: "running" },
    sessions: [{ id: "1", title: "Night shift", running: false }],
  });
  for (const query of ["", "gitui", "重做", "night TENDLY", "worktrees/x"]) assert.ok(matchesTree(tree, query), query);
  assert.ok(!matchesTree(tree, "gitui missing"));
});

test("only Git's refusal over unsaved work may be forced", () => {
  assert.ok(isDirtyRefusal("fatal: '/x' contains modified or untracked files, use --force to delete it"));
  assert.ok(!isDirtyRefusal("1 session(s) are running in this worktree"));
  assert.ok(isRunningRefusal("1 session(s) are running in this worktree"));
});

test("a menu opens at the pointer, and at its row when a key asked for it", () => {
  let focused = 0;
  const row = {
    focus: () => focused++,
    getBoundingClientRect: () => ({ left: 10, right: 200, top: 40, bottom: 70, width: 190, height: 30 }),
  };
  assert.deepEqual(menuPoint({ type: "contextmenu", clientX: 50, clientY: 60, currentTarget: row }, row), {
    x: 50,
    y: 60,
  });
  const keyed = menuPoint({ type: "keydown", clientX: 0, clientY: 0, currentTarget: row }, row);
  assert.ok(keyed.x >= 10 && keyed.x <= 200 && keyed.y >= 40 && keyed.y <= 80, JSON.stringify(keyed));
  assert.equal(focused, 2);
  assert.ok(isMenuKey({ key: "ContextMenu" }));
  assert.ok(isMenuKey({ key: "F10", shiftKey: true }));
  assert.ok(!isMenuKey({ key: "F10", shiftKey: false }));
});
