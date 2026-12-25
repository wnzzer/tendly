import type { GitBranches, Session } from "@tendly/protocol";

/** What `/worktrees/cleanup` says may happen to a worktree. */
export type TreeStatus = "in_use" | "removable" | "artifacts_only" | "needs_decision";
export const TREE_STATUSES: TreeStatus[] = ["in_use", "removable", "artifacts_only", "needs_decision"];
export interface TreeTicket {
  id: string;
  key: string;
  title: string;
  stage: string;
}
export interface TreeSession {
  id: string;
  title: string;
  running: boolean;
}
export interface CleanupTree {
  path: string;
  branch?: string | null;
  ticket?: TreeTicket | null;
  sessions?: TreeSession[];
  size_bytes?: number | null;
  reclaimable_bytes?: number | null;
  status: TreeStatus;
  reasons?: string[];
  auto_at?: string | number | null;
  /** Files Git ignores that are not build output: up to 20 names, never contents. */
  ignored_files?: string[];
  /** What the entry was when listed; a deletion sends it back, and is refused once that changed. */
  confirm?: string;
}
export type CleanupMode = "worktree" | "artifacts";
export interface CleanupListing {
  worktrees: CleanupTree[];
  reclaimable_bytes?: number | null;
  measuring?: boolean;
}
export interface CleanupResult {
  path: string;
  outcome: "removed" | "artifacts_removed" | "skipped";
  freed_bytes?: number | null;
  reason?: string | null;
}
/** One worktree as listed. `status` is absent until the server has said it, or where it cannot. */
export interface TreeRow {
  path: string;
  branch: string | null;
  ticket: TreeTicket | null;
  sessions: TreeSession[];
  size: number | null;
  free: number | null;
  status?: TreeStatus;
  reasons: string[];
  ignored: string[];
  confirm?: string;
  autoAt: number | null;
}

const RUNNING = ["running", "starting", "waiting"];
/** `auto_at` as milliseconds, whether it came as a date or as seconds since the epoch. */
function moment(value: string | number | null | undefined): number | null {
  if (value === null || value === undefined) return null;
  const at = typeof value === "number" ? value * 1000 : Date.parse(value);
  return Number.isFinite(at) ? at : null;
}

/** One order for both listings, or the rows would change places when the second comes. */
const byPath = (a: { path: string }, b: { path: string }) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0);

/**
 * The worktrees to list. `git worktree list` answers at once, so it is shown
 * first; the cleanup listing, which has to look into each directory, takes
 * over when it arrives, with the same rows in the same order. A server without
 * one leaves the plain list.
 */
export function treeRows(
  branches: GitBranches | undefined,
  cleanup: CleanupListing | undefined,
  sessions: Session[],
): TreeRow[] {
  if (cleanup) {
    const main = new Set((branches?.worktrees ?? []).filter(tree => tree.main).map(tree => tree.path));
    return cleanup.worktrees
      .filter(tree => !main.has(tree.path))
      .sort(byPath)
      .map(tree => ({
        path: tree.path,
        branch: tree.branch ?? null,
        ticket: tree.ticket ?? null,
        sessions: tree.sessions ?? [],
        size: tree.size_bytes ?? null,
        free: tree.reclaimable_bytes ?? null,
        status: tree.status,
        reasons: tree.reasons ?? [],
        ignored: tree.ignored_files ?? [],
        confirm: tree.confirm,
        autoAt: moment(tree.auto_at),
      }));
  }
  return (branches?.worktrees ?? [])
    .filter(tree => !tree.main)
    .sort(byPath)
    .map(tree => ({
      path: tree.path,
      branch: tree.branch ?? null,
      ticket: null,
      sessions: sessions
        .filter(session => session.checkout_path === tree.path)
        .map(session => ({ id: session.id, title: session.title, running: RUNNING.includes(session.status) })),
      size: null,
      free: null,
      reasons: [],
      ignored: [],
      autoAt: null,
    }));
}

/** Every word typed is somewhere in the branch, the path, the ticket or a session. */
export function matchesTree(tree: TreeRow, query: string): boolean {
  const text = [tree.branch, tree.path, tree.ticket?.key, tree.ticket?.title, ...tree.sessions.map(item => item.title)]
    .join("\n")
    .toLowerCase();
  return query
    .toLowerCase()
    .split(/\s+/)
    .every(word => text.includes(word));
}

export const isRunning = (tree: TreeRow) => tree.sessions.some(session => session.running);

export const STATUS_LABELS: Record<TreeStatus, string> = {
  in_use: "In use",
  removable: "Can be removed",
  artifacts_only: "Build output only",
  needs_decision: "Needs your decision",
};
/** For a reason this page has no words for: what the status alone means. The code itself is never shown. */
const STATUS_REASONS: Record<TreeStatus, string> = {
  in_use: "Still being worked in",
  removable: "Its work is finished and kept elsewhere",
  artifacts_only: "Only its build output can go for now",
  needs_decision: "Look inside before deleting it",
};
/** The server's codes (docs/api.md, "Worktree cleanup"), for a worktree and for one a clean-up left alone. */
const REASONS: Record<string, string> = {
  session_running: "A session is running in it",
  preparing: "It is still being set up",
  ticket_active: "Its ticket is not finished",
  review_open: "Its ticket is still being reviewed",
  needed_by_ticket: "An unfinished ticket still needs it",
  workspace_root: "A workspace's directory is in it",
  nested_worktree: "Another worktree is inside it",
  waiting_period: "Finished recently, so the directory is kept a little longer",
  uncommitted_changes: "Has uncommitted changes",
  untracked_files: "Has files Git does not track",
  hidden_changes: "Has files Git was told not to look at for changes",
  local_commits: "Has commits that are only on this machine",
  ignored_files: "Has files Git ignores, such as .env",
  git_operation: "A merge or rebase in it is not finished",
  branch_changed: "It is no longer on its own branch",
  locked: "Locked in Git",
  unsafe_path: "Its path goes through a symbolic link",
  not_managed: "Tendly did not make it for a ticket",
  missing: "Its directory is gone",
  check_failed: "It could not be checked",
  legacy: "Made by an earlier version, so it is never cleaned up by itself",
  not_a_worktree: "It is no longer a worktree",
  main_checkout: "The repository's own directory",
  no_artifacts: "No build output to clear",
  changed: "It changed during the clean-up",
  failed: "Cleaning it up failed",
};
/** As many names as the server lists; there may be more. */
const NAMES_LISTED = 20;
type Translate = (key: string, values?: Record<string, string | number>) => string;
/** The ignored files by name, which is what the decision is about: the first `show`, and how many there are. */
export function ignoredText(files: readonly string[], t: Translate, show = 3): string {
  const names = files.slice(0, show).join(", "),
    count = files.length;
  if (count >= NAMES_LISTED) return t("Ignored by Git: {names} (at least {count} files)", { names, count });
  if (count > show) return t("Ignored by Git: {names} ({count} files)", { names, count });
  return t("Ignored by Git: {names}", { names });
}
/** Why, in words: what is known of the codes, else what the status means. */
export function reasonTexts(
  tree: { reasons: readonly string[]; status?: TreeStatus; ignored?: readonly string[] },
  t: Translate,
): string[] {
  const known = [...new Set(tree.reasons)]
    .filter(code => Object.hasOwn(REASONS, code))
    .map(code =>
      code === "ignored_files" && tree.ignored?.length ? ignoredText(tree.ignored, t) : t(REASONS[code] as string),
    );
  if (known.length) return known;
  return [t(tree.status ? STATUS_REASONS[tree.status] : "Tendly kept it to be safe")];
}

/** Made before Tendly kept a record: the person picks these one by one, nothing does it for them. */
export const isLegacy = (tree: { reasons: readonly string[] }) => tree.reasons.includes("legacy");
/** The server looks into a directory only when nothing else keeps it, so only then are its ignored files known. */
const NOT_INSPECTED = ["not_managed", "missing", "unsafe_path", "check_failed", "changed"];
export const isInspected = (tree: { reasons: readonly string[]; status?: TreeStatus }) =>
  !!tree.status && tree.status !== "in_use" && !tree.reasons.some(code => NOT_INSPECTED.includes(code));

/**
 * What a clean-up did not do although it was asked to, in words; nothing when
 * it did all of it. Build output may have gone although the rest stays, and a
 * part of the build output may stay too.
 */
export function leftText(
  result: CleanupResult,
  mode: CleanupMode,
  ignored: readonly string[] | undefined,
  t: Translate,
): string {
  if (result.outcome === "removed" || (result.outcome === "artifacts_removed" && !result.reason)) return "";
  const reason = reasonTexts({ reasons: result.reason ? [result.reason] : [], ignored }, t).join(" · ");
  if (result.outcome === "skipped") return reason;
  return mode === "worktree"
    ? t("Build output was cleared, the directory stays: {reason}", { reason })
    : t("Only part of the build output was cleared: {reason}", { reason });
}

/** What cleaning up `tree` takes away: all of it, or its build output alone. */
export const cleanupMode = (tree: Pick<TreeRow, "status">): CleanupMode =>
  tree.status === "removable" ? "worktree" : "artifacts";
/** What one press may clean up, by what would happen, and what it leaves alone. */
export function cleanupPlan(rows: TreeRow[]) {
  const free = (tree: TreeRow) => cleanupMode(tree) === "worktree" && !isRunning(tree);
  // One that waits for a decision keeps everything but its build output, once that is known to be there.
  const artifacts = (tree: TreeRow) =>
    !isRunning(tree) &&
    ((tree.status === "artifacts_only" && tree.free !== 0) || (tree.status === "needs_decision" && !!tree.free));
  const can = (tree: TreeRow) => free(tree) || artifacts(tree);
  return {
    worktree: rows.filter(tree => free(tree) && !isLegacy(tree)),
    artifacts: rows.filter(tree => artifacts(tree) && !isLegacy(tree)),
    legacy: rows.filter(tree => can(tree) && isLegacy(tree)),
    skipped: rows.filter(tree => !can(tree)),
  };
}
/** Bytes known so far, and whether any of `rows` is still being measured. */
export function freeable(rows: TreeRow[]) {
  return {
    bytes: rows.reduce((sum, tree) => sum + (tree.free ?? 0), 0),
    measuring: rows.some(tree => tree.free === null),
  };
}

/** What a clean-up of several came to: how many the server answered for, and how many it was never asked about. */
export function cleanupTally(total: number, answered: number, failed: number, t: Translate): string[] {
  const unrun = total - answered - failed;
  if (!failed && !unrun) return [];
  return [
    t("Done: {count}", { count: answered }),
    ...(failed ? [t("Failed: {count}", { count: failed })] : []),
    ...(unrun ? [t("Not run: {count}", { count: unrun })] : []),
  ];
}

/** Git refuses to remove a worktree holding work that is nowhere else: the one refusal force overrides. */
export const isDirtyRefusal = (message: string) =>
  /contains modified or untracked|is dirty|untracked files|uncommitted changes/i.test(message);
export const isRunningRefusal = (message: string) => /session\(s\) are running in this worktree/i.test(message);
