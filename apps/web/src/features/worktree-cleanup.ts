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
}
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
  autoAt: number | null;
}

const RUNNING = ["running", "starting", "waiting"];
/** `auto_at` as milliseconds, whether it came as a date or as seconds since the epoch. */
function moment(value: string | number | null | undefined): number | null {
  if (value === null || value === undefined) return null;
  const at = typeof value === "number" ? value * 1000 : Date.parse(value);
  return Number.isFinite(at) ? at : null;
}

/**
 * The worktrees to list. `git worktree list` answers at once, so it is shown
 * first; the cleanup listing, which has to look into each directory, takes
 * over when it arrives. A server without one leaves the plain list.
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
      .map(tree => ({
        path: tree.path,
        branch: tree.branch ?? null,
        ticket: tree.ticket ?? null,
        sessions: tree.sessions ?? [],
        size: tree.size_bytes ?? null,
        free: tree.reclaimable_bytes ?? null,
        status: tree.status,
        reasons: tree.reasons ?? [],
        autoAt: moment(tree.auto_at),
      }));
  }
  return (branches?.worktrees ?? [])
    .filter(tree => !tree.main)
    .map(tree => ({
      path: tree.path,
      branch: tree.branch ?? null,
      ticket: null,
      sessions: sessions
        .filter(session => session.checkout_path === tree.path && !session.archived_at)
        .map(session => ({ id: session.id, title: session.title, running: RUNNING.includes(session.status) })),
      size: null,
      free: null,
      reasons: [],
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
const REASONS: Record<string, string> = {
  running: "A session is running in it",
  session_running: "A session is running in it",
  session_active: "A session is running in it",
  ticket_active: "Its ticket is not finished",
  ticket_open: "Its ticket is not finished",
  uncommitted: "Has uncommitted changes",
  uncommitted_changes: "Has uncommitted changes",
  dirty: "Has uncommitted changes",
  untracked: "Has files Git does not track",
  untracked_files: "Has files Git does not track",
  unpushed: "Has commits that are only on this machine",
  unpushed_commits: "Has commits that are only on this machine",
  local_only: "Has commits that are only on this machine",
  env_files: "Holds local files such as .env",
  local_files: "Holds local files such as .env",
  ignored_files: "Holds local files such as .env",
  no_ticket: "Belongs to no ticket",
  retention: "Finished recently, so the directory is kept a little longer",
  recently_finished: "Finished recently, so the directory is kept a little longer",
  merged: "Its work is merged",
  pushed: "Its work is pushed",
  read_only: "A read-only ticket that has ended",
  read_only_done: "A read-only ticket that has ended",
  locked: "Locked in Git",
  missing: "Its directory is gone",
};
/** Why, in keys to translate: what is known of `codes`, else what `status` means. */
export function reasonTexts(codes: readonly string[], status?: TreeStatus): string[] {
  const known = [...new Set(codes.filter(code => Object.hasOwn(REASONS, code)).map(code => REASONS[code] as string))];
  if (known.length) return known;
  return [status ? STATUS_REASONS[status] : "Tendly kept it to be safe"];
}

/** What one press may clean up, by what would happen, and what it leaves alone. */
export function cleanupPlan(rows: TreeRow[]) {
  const free = (tree: TreeRow) => tree.status === "removable" && !isRunning(tree);
  const artifacts = (tree: TreeRow) => tree.status === "artifacts_only" && tree.free !== 0 && !isRunning(tree);
  return {
    worktree: rows.filter(free),
    artifacts: rows.filter(artifacts),
    skipped: rows.filter(tree => !free(tree) && !artifacts(tree)),
  };
}
/** Bytes known so far, and whether any of `rows` is still being measured. */
export function freeable(rows: TreeRow[]) {
  return {
    bytes: rows.reduce((sum, tree) => sum + (tree.free ?? 0), 0),
    measuring: rows.some(tree => tree.free === null),
  };
}

/** Git refuses to remove a worktree holding work that is nowhere else: the one refusal force overrides. */
export const isDirtyRefusal = (message: string) =>
  /contains modified or untracked|is dirty|untracked files|uncommitted changes/i.test(message);
export const isRunningRefusal = (message: string) => /session\(s\) are running in this worktree/i.test(message);
