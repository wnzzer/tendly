import test from "node:test";
import assert from "node:assert/strict";
import { zhCN } from "../i18n/index.ts";
import { refusal } from "./api.ts";
import {
  cleanupMode,
  cleanupPlan,
  cleanupTally,
  freeable,
  isDirtyRefusal,
  isInspected,
  isRunningRefusal,
  leftText,
  matchesTree,
  reasonTexts,
  treeRows,
} from "./worktree-cleanup.ts";

const t = (key, values = {}) => key.replace(/\{(\w+)\}/g, (_, name) => values[name]);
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
  ignored: [],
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
  // An archived one too, as in the server's listing: a row is as high before that comes as after.
  assert.deepEqual(rows[0].sessions, [
    { id: "1", title: "Works", running: true },
    { id: "2", title: "Gone", running: false },
  ]);
  assert.deepEqual(treeRows(undefined, undefined, []), []);
});

test("the plain worktrees are in the order the cleanup listing has: by path", () => {
  const worktrees = ["/w/b", "/w/a-2", "/w/B", "/w/a"].map(path => ({ path, branch: path, main: false }));
  assert.deepEqual(
    treeRows({ worktrees }, undefined, []).map(tree => tree.path),
    ["/w/B", "/w/a", "/w/a-2", "/w/b"],
  );
  assert.equal(worktrees[0].path, "/w/b", "what the server said is left as it is");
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
  const why = (reasons, status) => reasonTexts({ reasons, status }, t);
  assert.deepEqual(why(["uncommitted_changes", "something_new"]), ["Has uncommitted changes"]);
  assert.deepEqual(why(["something_new"], "needs_decision"), ["Look inside before deleting it"]);
  assert.deepEqual(why(["something_new"]), ["Tendly kept it to be safe"]);
  assert.deepEqual(why(["toString", "constructor"]), ["Tendly kept it to be safe"]);
});

test("ignored files are named, the first few with how many there are", () => {
  const why = ignored => reasonTexts({ reasons: ["ignored_files"], status: "needs_decision", ignored }, t)[0];
  const many = Array.from({ length: 20 }, (_, index) => `f${index}`);
  assert.equal(why([".env"]), "Ignored by Git: .env");
  assert.equal(why([".env", "a", "b", "c"]), "Ignored by Git: .env, a, b (4 files)");
  // The server stops at 20 names, so 20 may be more.
  assert.equal(why(many), "Ignored by Git: f0, f1, f2 (at least 20 files)");
  assert.equal(why([]), "Has files Git ignores, such as .env");
  const listed = { worktrees: [{ path: "/a", status: "needs_decision", ignored_files: [".env"] }] };
  assert.deepEqual(treeRows(undefined, listed, [])[0].ignored, [".env"]);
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
    row("asks-empty", "needs_decision", { free: 0 }),
    row("asks-unmeasured", "needs_decision", { free: null }),
    row("unsaid", undefined),
    row("old", "removable", { reasons: ["legacy"] }),
    row("old-built", "needs_decision", { reasons: ["legacy", "local_commits"] }),
    row("old-running", "removable", { reasons: ["legacy"], ...running }),
  ]);
  // One from before the record is apart, so that nothing picks it but the person.
  assert.deepEqual(
    plan.legacy.map(tree => [tree.path, cleanupMode(tree)]),
    [
      ["old", "worktree"],
      ["old-built", "artifacts"],
    ],
  );
  assert.deepEqual(
    plan.worktree.map(tree => tree.path),
    ["free"],
  );
  assert.deepEqual(
    plan.artifacts.map(tree => tree.path),
    ["built", "asks"],
  );
  assert.equal(plan.skipped.length, 7);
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

// Every code of crates/server/src/worktree_cleanup.rs that a page can be sent.
const CODES = [
  ...["session_running", "preparing", "ticket_active", "review_open", "needed_by_ticket", "workspace_root"],
  ...["nested_worktree", "not_managed", "legacy", "missing", "unsafe_path", "check_failed", "changed"],
  ...["locked", "git_operation", "uncommitted_changes", "untracked_files", "hidden_changes", "ignored_files"],
  ...["branch_changed", "local_commits", "waiting_period", "not_a_worktree", "main_checkout", "no_artifacts", "failed"],
];
test("every reason the server gives has words, in both languages", () => {
  for (const code of CODES) {
    const [text] = reasonTexts({ reasons: [code] }, t);
    assert.notEqual(text, "Tendly kept it to be safe", code);
    assert.ok(zhCN[text], `missing translation: ${text}`);
  }
});

test("a clean-up that stopped short says what went and why the rest stays", () => {
  const left = (outcome, reason, mode) => leftText({ path: "/a", outcome, reason }, mode, [".env"], t);
  assert.equal(left("removed", null, "worktree"), "");
  assert.equal(left("artifacts_removed", null, "artifacts"), "");
  assert.equal(left("skipped", "ignored_files", "worktree"), "Ignored by Git: .env");
  assert.equal(
    left("artifacts_removed", "failed", "worktree"),
    "Build output was cleared, the directory stays: Cleaning it up failed",
  );
  assert.equal(
    left("artifacts_removed", "nested_worktree", "artifacts"),
    "Only part of the build output was cleared: Another worktree is inside it",
  );
});

test("ignored files count as known only where the server looked inside", () => {
  const seen = (status, ...reasons) => isInspected({ status, reasons });
  assert.ok(seen("removable"));
  assert.ok(seen("needs_decision", "legacy", "local_commits"));
  assert.ok(!seen("in_use", "ticket_active"));
  assert.ok(!seen("needs_decision", "not_managed"));
  assert.ok(!seen(undefined));
});

test("a clean-up that did not get through all says how many were done, failed and were not run", () => {
  assert.deepEqual(cleanupTally(3, 3, 0, t), []);
  assert.deepEqual(cleanupTally(5, 2, 1, t), ["Done: 2", "Failed: 1", "Not run: 2"]);
  assert.deepEqual(cleanupTally(5, 2, 0, t), ["Done: 2", "Not run: 3"]);
});

test("a refusal that names a path keeps it, and one nobody knows stays as it is", () => {
  const known =
    "Not deleted: /w/a b/child is another Git checkout inside this worktree, or cannot be read. Move or remove it first.";
  assert.ok(refusal(known).includes("/w/a b/child"));
  assert.ok(!refusal(known).includes("{path}"));
  assert.equal(refusal("fatal: something else"), "fatal: something else");
});
