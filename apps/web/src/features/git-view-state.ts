import { reactive } from "vue";
import type { TreeStatus } from "./worktree-cleanup";

export type GitView = "changes" | "history" | "stashes" | "worktrees";
/** `historyPath` narrows history to one file; `historyAll` shows every branch. */
export interface GitViewState {
  message: string;
  amend?: boolean;
  selected?: { path: string; staged: boolean };
  view?: GitView;
  historyAll?: boolean;
  historyPath?: string;
  commit?: string;
  stash?: string;
  /** What the worktrees are narrowed to. */
  treeQuery?: string;
  treeStatus?: TreeStatus;
}
const views = reactive(new Map<string, GitViewState>());
/** UI drafts must survive the layout projecting a split into tabs. */
export function gitViewState(workspaceId: string): GitViewState {
  if (!views.has(workspaceId)) views.set(workspaceId, { message: "" });
  return views.get(workspaceId)!;
}
export function hasGitDrafts() {
  return [...views.values()].some(view => view.message.trim().length > 0);
}
