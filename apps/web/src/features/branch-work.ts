import { shallowReactive } from "vue";
import type { GitCleanup, GitCleanupCandidate, GitCleanupConfirmed } from "@tendly/protocol";

/**
 * What the branch menu is deleting in a workspace, and what came of it while no
 * menu showed it. Kept by workspace, outside the menu: several menus lead to
 * one, and any of them may close, or go with its workspace, before the answer.
 */
export interface BranchWork {
  /** The branches being deleted now, and whether they are a clean-up. */
  running?: readonly string[];
  sweeping?: boolean;
  /** A failure nobody has seen yet: the next menu to open says it. */
  notice?: string;
  /** A clean-up that left some, not seen yet either: each with why. */
  result?: { removed: number; kept: ReadonlyMap<string, string> };
}
const works = new Map<string, BranchWork>();
export function branchWork(workspaceId: string): BranchWork {
  let work = works.get(workspaceId);
  if (!work) works.set(workspaceId, (work = shallowReactive<BranchWork>({})));
  return work;
}

/** What a clean-up is asked about, and then exactly what is sent. */
export interface SweepScope {
  base: string;
  entries: readonly GitCleanupCandidate[];
  /** Asked again because it changed: what is new in it, or has a worktree it did not have. */
  changed?: ReadonlySet<string>;
}
/** Only work found on the base, never a branch whose upstream is merely gone. */
export const mergedOf = (cleanup?: GitCleanup) => (cleanup?.branches ?? []).filter(entry => entry.reason !== "gone");

/** The same for the server, which deletes nothing once it is not so: a branch without a worktree is said to have none. */
export const confirmedOf = ({ base, entries }: SweepScope): GitCleanupConfirmed => ({
  base,
  worktrees: Object.fromEntries(entries.map(({ name, worktree }) => [name, worktree ?? null])),
});

/** `undefined` while `cleanup` would delete just what `asked` says; else what to ask instead, the news first. */
export function rescope(asked: SweepScope, cleanup: GitCleanup): SweepScope | undefined {
  const was = new Map(asked.entries.map(entry => [entry.name, entry.worktree])),
    now = mergedOf(cleanup),
    base = cleanup.base ?? "";
  const changed = new Set(
    now.filter(({ name, worktree }) => !was.has(name) || was.get(name) !== worktree).map(entry => entry.name),
  );
  if (base === asked.base && !changed.size && now.length === was.size) return undefined;
  const isNew = (entry: GitCleanupCandidate) => changed.has(entry.name);
  return { base, changed, entries: [...now.filter(isNew), ...now.filter(entry => !isNew(entry))] };
}
