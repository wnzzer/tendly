<script setup lang="ts">
import { computed, inject, nextTick, onBeforeUnmount, ref, shallowRef, useId, watch } from "vue";
import type {
  GitBranches,
  GitCleanup,
  GitCleanupCandidate,
  GitCleanupOutcome,
  GitOutcome,
  GitRef,
} from "@tendly/protocol";
import { ApiError, errorMessage, json, refusal, request, workspacePath } from "./api";
import { serverText } from "./server-text";
import { claimPrune } from "./branch-prune";
import { branchWork, confirmedOf, mergedOf, rescope, type SweepScope } from "./branch-work";
import { relativeTime } from "./git-model";
import { copyText } from "./clipboard";
import { vConfirmBar } from "./confirm-bar";
import { gitViewState } from "./git-view-state";
import { isComposingKey } from "./ime";
import { isMenuKey, menuEntries, openAt } from "./git-menu";
import { showToast } from "./toasts";
import { WORKSPACE_GIT } from "./workspace-git";
import { vLeaving } from "./leaving-rows";
import ActionButton from "./ActionButton.vue";
import BranchSwitchConfirm from "./BranchSwitchConfirm.vue";
import GitMenu from "./GitMenu.vue";
import Icon from "./Icon.vue";
import LeavingRows from "./LeavingRows.vue";
import Skeleton from "./Skeleton.vue";
import Spinner from "./Spinner.vue";
import { useI18n } from "../i18n";

/** When each workspace was last pruned, shared across every menu instance so
 * the status bar, sidebar and Git pane throttle against one clock. */
const prunedAt = new Map<string, number>();

/**
 * The workspace directory's branch: switching it, and what is done to a branch.
 *
 * Shown wherever a workspace is named -- the status bar, the sidebar, the Git
 * pane -- as one control, so the three never disagree. Branches are grouped
 * by what can be done with them: the current one; recent ones a click
 * switches to; and, folded into one line, those whose work is already on the
 * base branch (merged, squashed or rebased) or whose upstream is gone.
 * That line has its place from the start and what it says arrives later, so
 * nothing moves from under the pointer.
 * Everything else about a branch (merge, rebase, rename, delete) is in its
 * row's menu, by right-click or "⋯". A remote branch checks out as a local
 * branch that tracks it. Worktrees have a view of their own in the Git pane;
 * here is only the way to it. A session on a branch of its own moves from its
 * own chip instead.
 *
 * An instance is one workspace's for life, and whoever shows it keys it by
 * that: what was listed, asked and sent can then never be another's.
 */
type Repo = GitBranches;
const props = defineProps<{ workspaceId: string; branch?: string | null; compact?: boolean }>();
const emit = defineEmits<{ switched: []; changed: [] }>();
const { t } = useI18n();
const workspace = props.workspaceId;
/** Shared with the workspace's other menus, and still there after this one is gone. */
const work = branchWork(workspace);
const uid = useId();
const open = ref(false),
  /** Something this menu asked for is under way. */
  acting = ref(false),
  error = ref(""),
  created = ref(""),
  note = ref(""),
  filter = ref("");
const repo = ref<Repo>();
const anchor = ref<HTMLElement>(),
  panel = ref<HTMLElement>(),
  search = ref<HTMLInputElement>();
const place = ref<Record<string, string>>({});
/** The row whose menu is open, and what is being done to it. */
const menu = ref<{ kind: "branch" | "remote" | "detached"; key: string; group: string; x: number; y: number }>();
/** `group:name` of the row being renamed. */
const renaming = ref(""),
  renameTo = ref("");
/** `group` is the list it was asked in: a branch may be a row in two of them. */
const confirming = ref<{ kind: "delete" | "remote"; key: string; force: boolean; group: string }>();

const workspaceGit = inject(WORKSPACE_GIT, null);
const cleanup = ref<GitCleanup>();
const creating = ref(false),
  showAll = ref(false);
/** The clean-up line: whether it is being read, could not be, is folded out, and how much of each part shows. */
const checking = ref(false),
  unchecked = ref(false),
  unfolded = ref(false),
  allMerged = ref(false),
  allGone = ref(false);
/** What is asked about and then sent; anything else the list comes to hold is asked about anew. */
const sweeping = shallowRef<SweepScope>();
/** Counts the questions, so that each new one is a bar of its own. */
const askedTimes = ref(0),
  /** A new list has only just taken the place of the one being read: a press now was meant for that. */
  unread = ref(false);
const sweepError = ref("");
/** What the last clean-up came to; `folded` once nothing is left to clean up and its line has gone. */
const swept = ref<{ removed: number; kept: number }>(),
  folded = ref(false);
/** Branches being deleted now, and why one was not, each said on its row. */
const working = computed<ReadonlySet<string>>(() => new Set(work.running)),
  busy = computed(() => acting.value || !!work.running),
  problems = ref<ReadonlyMap<string, string>>(new Map());
/** For assistive tech: the row that says it to the eye is gone. */
const said = ref("");
const worktrees = computed(() => (repo.value?.worktrees ?? []).filter(tree => !tree.main));
const matches = (name: string) =>
  !filter.value.trim() || name.toLowerCase().includes(filter.value.trim().toLowerCase());
const details = computed(() => new Map((repo.value?.local ?? []).map(entry => [entry.name, entry])));
const candidates = computed(() => new Map((cleanup.value?.branches ?? []).map(entry => [entry.name, entry])));
const treeOf = (name: string) => worktrees.value.find(tree => tree.branch === name);
/** Most recently committed first, as Git lists them; a branch Git gave no details for goes last. */
const ordered = computed(() => {
  const known = (repo.value?.local ?? []).map(entry => entry.name);
  return [...known, ...(repo.value?.branches ?? []).filter(name => !known.includes(name))];
});
/** Rows already among the recent ones when they were found to be merged: they are marked where they are, not moved. */
const pinned = ref<ReadonlySet<string>>(new Set());
const recent = computed(() =>
  ordered.value.filter(
    name =>
      name !== repo.value?.current &&
      !treeOf(name) &&
      (!candidates.value.has(name) || pinned.value.has(name)) &&
      matches(name),
  ),
);
const RECENT_LIMIT = 8;
/** "Show all" keeps its place too when what it stood for turns out to be merged: it then opens that list. */
const restBelow = ref(false);
const restCount = computed(() => ordered.value.filter(name => name !== repo.value?.current && !treeOf(name)).length);
const recentMore = computed(() =>
  restBelow.value && !searching.value && recent.value.length <= recentShown.value.length
    ? restCount.value
    : recent.value.length,
);
function showEvery() {
  showAll.value = true;
  if (!restBelow.value) return;
  restBelow.value = false;
  unfolded.value = allMerged.value = allGone.value = true;
}
const recentShown = computed(() =>
  showAll.value || filter.value.trim() ? recent.value : recent.value.slice(0, RECENT_LIMIT),
);
/** Only while searching: a branch that is not in the lists because a worktree has it. */
const held = computed(() =>
  filter.value.trim()
    ? worktrees.value
        .filter(tree => !(tree.branch && candidates.value.has(tree.branch)) && matches(tree.branch ?? tree.path))
        .slice(0, RECENT_LIMIT)
    : [],
);
/** Those only lead to their worktree: there is no row here to rename them in. */
const heldKeys = computed(() => new Set(held.value.map(tree => tree.branch)));
const searching = computed(() => !!filter.value.trim());
// Another list is another place for each row, so nothing is held to its own.
watch(filter, () => (pinned.value = new Set()));
/** What one press cleans up: only work found on the base, never a branch whose upstream is merely gone. */
const merged = computed(() => mergedOf(cleanup.value));
/** What only looks finished: its upstream is gone, but its work was not found. Never cleaned up with the rest. */
const gone = computed(() => (cleanup.value?.branches ?? []).filter(entry => entry.reason === "gone"));
const CLEAN_LIMIT = 5;
/** The first few and the count of all; one that could not be deleted always shows, with its reason. */
const some = (entries: GitCleanupCandidate[], all: boolean) =>
  all ? entries : entries.filter((entry, index) => index < CLEAN_LIMIT || problems.value.has(entry.name));
interface Group {
  key: string;
  title?: string;
  note?: string;
  names: string[];
  /** How many there are, when not all show. */
  more?: number;
  showAll?: () => void;
}
const names = (entries: readonly GitCleanupCandidate[]) => entries.map(entry => entry.name);
/** What the menu lists above the clean-up line. */
const groups = computed<Group[]>(() => {
  const current = repo.value?.current;
  return [
    { key: "current", names: current && matches(current) ? [current] : [] },
    {
      key: "recent",
      title: t("Recent"),
      names: recentShown.value,
      more: recentMore.value,
      showAll: showEvery,
    },
  ];
});
/** Folded out under that line; while searching, whatever matches, with no line to open first. */
const cleanGroups = computed<Group[]>(() => {
  if (searching.value) {
    const listed = new Set(recentShown.value);
    const found = (cleanup.value?.branches ?? []).filter(entry => matches(entry.name) && !listed.has(entry.name));
    const shown = allMerged.value ? found : found.slice(0, RECENT_LIMIT);
    return [
      {
        key: "found",
        title: t("Can be cleaned up"),
        names: names(shown),
        more: found.length,
        showAll: () => (allMerged.value = true),
      },
    ];
  }
  const open = unfolded.value;
  return [
    {
      key: "merged",
      // Under a line that says as much, only where there is something else to tell it from.
      title: gone.value.length ? t("Merged") : undefined,
      names: open ? names(some(merged.value, allMerged.value)) : [],
      more: merged.value.length,
      showAll: () => (allMerged.value = true),
    },
    {
      key: "gone",
      title: t("Remote deleted · not merged"),
      note: t("Not cleaned up with the rest"),
      names: open ? names(some(gone.value, allGone.value)) : [],
      more: gone.value.length,
      showAll: () => (allGone.value = true),
    },
  ];
});
const sweepRunning = computed(() => !!work.sweeping);
/** The clean-up line in words. */
const cleanLine = computed(() => {
  const count = merged.value.length;
  // Closed and opened again meanwhile: the question that said so is gone.
  if (sweepRunning.value && !sweeping.value) return t("Cleaning up {count}…", { count: work.running?.length ?? 0 });
  if (swept.value)
    return swept.value.kept
      ? t("Cleaned up {count}, kept {kept}", { count: swept.value.removed, kept: swept.value.kept })
      : t(swept.value.removed === 1 ? "Cleaned up {count} branch" : "Cleaned up {count} branches", {
          count: swept.value.removed,
        });
  if (count)
    return t(count === 1 ? "{count} merged branch can be cleaned up" : "{count} merged branches can be cleaned up", {
      count,
    });
  if (gone.value.length) return t("Remote deleted, not merged: {count}", { count: gone.value.length });
  if (cleanup.value) return t("Nothing to clean up");
  return unchecked.value ? t("Could not check for merged branches") : t("Checking for merged branches…");
});
const cleanable = computed(() => merged.value.length + gone.value.length);
/** A row as it is drawn: whole, so that one on its way out keeps its looks. */
interface BranchRow {
  name: string;
  candidate?: GitCleanupCandidate;
  track: string;
  upstream?: string;
  age: string;
}
const rowsOf = (group: Group): BranchRow[] =>
  group.names.map(name => {
    const ref = details.value.get(name);
    return {
      name,
      candidate: candidates.value.get(name),
      track: track(ref),
      upstream: ref?.upstream ?? undefined,
      age: age(name),
    };
  });
const rowName = (row: { name: string }) => row.name;
/** How many rows the deletion under way takes, over all the lists: a branch may be in two. */
const taking = computed(() => {
  const drawn = [...groups.value, ...cleanGroups.value].flatMap(group => group.names);
  return Math.max(working.value.size, drawn.filter(name => working.value.has(name)).length);
});
const remotes = computed(() => (repo.value?.remote ?? []).filter(entry => matches(entry.name)));
const showRemotes = ref(false);
const age = (name: string) => {
  const date = details.value.get(name)?.date;
  return date ? relativeTime(date, t) : "";
};
/** A one-commit squash is the same patch as its commit, so it is found the
 * way a rebase is; both read as merged, with how in the tooltip. */
const REASONS: Record<GitCleanupCandidate["reason"], [label: string, how: string]> = {
  merged: ["Merged", "Merged into {base}"],
  squashed: ["Merged (squash)", "Squashed into {base}"],
  rebased: ["Merged", "The same changes are on {base}"],
  gone: ["Remote deleted · not merged", "Its upstream branch was deleted, and its changes were not found on {base}"],
};
/** The worktrees, in the Git pane; `query` narrows them to one branch. */
function openWorktrees(query = "") {
  const view = gitViewState(workspace);
  view.view = "worktrees";
  view.treeQuery = query;
  view.treeStatus = undefined;
  close();
  workspaceGit?.openGit(workspace);
}
/** `origin/feature/x` checks out as `feature/x`. */
const localFor = (remote: string) => remote.slice(remote.indexOf("/") + 1);
const remoteOf = (remote: string) => remote.slice(0, remote.indexOf("/"));
const track = (entry?: GitRef) =>
  entry ? [entry.ahead ? `↑${entry.ahead}` : "", entry.behind ? `↓${entry.behind}` : ""].filter(Boolean).join(" ") : "";
/** Git checks a branch out in one place at a time; one a worktree holds cannot come here. */
const heldElsewhere = (name: string) => worktrees.value.some(tree => tree.branch === name);
/** An answer asked for before something was deleted would bring it back: only the latest counts. */
let listRun = 0,
  cleanRun = 0;
function setRepo(next: Repo) {
  listRun++;
  repo.value = next;
}
async function load() {
  void loadCleanup();
  await loadList();
}
async function loadList() {
  const id = ++listRun;
  try {
    const next = await request<Repo>(`${workspacePath(workspace)}/git/branches`);
    if (id !== listRun) return;
    repo.value = next;
    await nextTick();
    position();
  } catch (cause) {
    if (id === listRun) error.value = errorMessage(cause);
  }
}
/** Read apart from the list, since it runs a few Git commands per branch; the
 * list shows without it. Nothing comes back once a later reading has begun. */
async function readCleanup(): Promise<GitCleanup | undefined> {
  const id = ++cleanRun;
  checking.value = true;
  try {
    const next = await request<GitCleanup>(`${workspacePath(workspace)}/git/branches/cleanup`);
    if (id !== cleanRun) return undefined;
    // The rows on show stay where they are, whatever was found out about them.
    if (!searching.value && recentShown.value.length < recent.value.length) restBelow.value = true;
    pinned.value = new Set([...pinned.value, ...recentShown.value]);
    cleanup.value = next;
    unchecked.value = false;
    return next;
  } catch (cause) {
    if (id === cleanRun) throw cause;
    return undefined;
  } finally {
    if (id === cleanRun) checking.value = false;
  }
}
async function loadCleanup() {
  try {
    const next = await readCleanup();
    // One being sent is compared by the server; see `sweep`.
    if (next && sweeping.value && !busy.value) askAgain(sweeping.value, next);
  } catch {
    // What was known stays: the server compares it before anything is deleted.
    unchecked.value = true;
  }
}
/** Deleted: off the clean-up list at once, without waiting for it to be worked out again. */
function dropCandidates(deleted: ReadonlySet<string>) {
  const late = checking.value;
  cleanRun++;
  checking.value = false;
  restBelow.value = false;
  if (cleanup.value)
    cleanup.value = { ...cleanup.value, branches: cleanup.value.branches.filter(entry => !deleted.has(entry.name)) };
  if (late) void loadCleanup();
}
/** This menu is gone, and its workspace with it as far as the person is concerned. */
let disposed = false;
/** Keeps the focus in the menu while the button that had it cannot, and Esc with it. */
const hold = () => panel.value?.focus({ preventScroll: true });
/** Puts the focus somewhere sensible, unless it has gone to a place of its own. */
async function land(...selectors: string[]) {
  await nextTick();
  await nextTick(); // the confirmation bar hands its own back first, and the rows
  if (!open.value) return;
  const now = document.activeElement;
  if (now && now !== document.body && now !== panel.value) return;
  for (const selector of [...selectors, ".ws-clean-toggle", ".ws-row:not([data-leaving]) [data-ref]", ".ws-new"]) {
    const target = panel.value?.querySelector<HTMLElement>(selector);
    if (target) return target.focus();
  }
}
const refSelector = (key: string, group?: string) =>
  `${group ? `[data-group="${group}"]` : ""}[data-ref="${CSS.escape(key)}"]`;
function askSweep() {
  resetRow();
  sweeping.value = { base: cleanup.value?.base ?? "", entries: merged.value };
}
/** Once what `asked` named is no longer what would go it is void, and the new list is asked about.
 * `refused`: the server found it so, even if it is back to what it was by now. */
function askAgain(asked: SweepScope, next: GitCleanup, refused = false) {
  const scope = rescope(asked, next) ?? (refused ? { ...asked, changed: new Set<string>() } : undefined);
  if (!scope || sweeping.value !== asked) return;
  sweepError.value = "";
  sweeping.value = scope.entries.length ? scope : undefined;
  if (!sweeping.value) {
    // The question goes, and the button that had the focus with it.
    error.value = t("Nothing is left to clean up: the list has changed. Nothing was deleted.");
    void land('.ws-row:not([data-leaving]) [data-ref]:not([aria-current="true"])', ".ws-filter");
    return;
  }
  askedTimes.value++;
  unread.value = true;
  clearTimeout(reading);
  reading = setTimeout(() => (unread.value = false), READ_FOR);
}
let reading: ReturnType<typeof setTimeout> | undefined;
const READ_FOR = 800;
/** Says a failure where it will be seen: here, or in the next menu opened on this workspace. */
function tell(text: string) {
  if (open.value) error.value = text;
  else work.notice = text;
}
/** Deletes every branch that was confirmed, and a clean worktree holding one.
 * What was confirmed is sent with them: the server refuses all of it once that
 * is not what would go, and only then is the list read again and asked about.
 * It checks each branch too, and says why it left any. */
async function sweep() {
  const asked = sweeping.value;
  if (busy.value || unread.value || !asked?.entries.length) return;
  const sent = names(asked.entries);
  acting.value = true;
  error.value = "";
  sweepError.value = "";
  work.notice = work.result = undefined;
  work.sweeping = true;
  work.running = sent;
  hold();
  try {
    const outcome = await request<GitCleanupOutcome>(
      `${workspacePath(workspace)}/git/branches/cleanup`,
      json("POST", { branches: sent, confirmed: confirmedOf(asked) }),
    );
    const removed = new Set(outcome.results.filter(result => result.removed).map(result => result.name));
    const reasons = new Map(outcome.results.map(result => [result.name, result.reason]));
    // One somebody else deleted meanwhile is not there to be kept.
    const there = new Set(outcome.branches.branches);
    const kept = new Map(
      sent
        .filter(name => !removed.has(name) && there.has(name))
        .map(name => {
          const reason = reasons.get(name);
          return [name, reason ? t(refusal(reason)) : t("It was not deleted.")];
        }),
    );
    setRepo(outcome.branches);
    dropCandidates(new Set(sent.filter(name => !kept.has(name))));
    sweeping.value = undefined;
    work.result = { removed: removed.size, kept };
    if (open.value) showResult();
    else if (!kept.size) work.result = undefined;
    emit("changed");
  } catch (cause) {
    const status = cause instanceof ApiError ? cause.status : 0;
    if (status === 412 && sweeping.value === asked && (await reread(asked))) return;
    // A server from before `confirmed` takes no such request, and is not sent the old one instead.
    const reason =
      status === 422
        ? t(
            "This page is newer than the Tendly service it is talking to, so nothing was deleted. Update or restart Tendly, then refresh this page.",
          )
        : errorMessage(cause);
    if (sweeping.value === asked) sweepError.value = reason;
    else tell(t("Not cleaned up: {reason}", { reason }));
  } finally {
    work.running = work.sweeping = undefined;
    acting.value = false;
    if (sweeping.value) void land(".ws-clean-confirm [data-cancel]");
    else void land(kept0(), ".ws-clean-toggle");
  }
}
/** After a refusal: what would go now, asked about anew. False if it could not be read. */
async function reread(asked: SweepScope): Promise<boolean> {
  void loadList();
  try {
    let next: GitCleanup | undefined;
    // A refresh begun meanwhile knows more, so it is waited for.
    while (!next && sweeping.value === asked) next = await readCleanup();
    if (!next || sweeping.value !== asked) return false;
    askAgain(asked, next, true);
    return true;
  } catch {
    return false;
  }
}
/** What a clean-up came to, once; what was kept is shown where it is, with why. */
function showResult() {
  const result = work.result;
  if (!result) return;
  work.result = undefined;
  swept.value = { removed: result.removed, kept: result.kept.size };
  problems.value = result.kept;
  if (result.kept.size) unfolded.value = true;
  else foldLater();
}
// Asked for by another menu, or by this one's predecessor before its workspace was left.
watch(
  () => work.running,
  running => {
    if (running || acting.value || !open.value) return;
    showResult();
    void load();
  },
  { flush: "sync" },
);
/** The first branch a clean-up left. */
const kept0 = () => {
  const name = problems.value.keys().next().value;
  return name === undefined ? ".ws-clean-toggle" : refSelector(name, "merged");
};
/** Once all is cleaned up its line goes, after it has been read, and not from under a pointer in the menu. */
let folding: ReturnType<typeof setTimeout> | undefined;
const RESULT_FOR = 4000;
function foldLater() {
  clearTimeout(folding);
  folding = setTimeout(() => {
    if (!swept.value || swept.value.kept) return;
    // Unmerged ones are still listed: the line goes back to saying so.
    if (cleanable.value) swept.value = undefined;
    // A touch leaves :hover behind where it was, with no pointer there.
    else if (window.matchMedia("(hover: hover)").matches && panel.value?.matches(":hover")) foldLater();
    else {
      folded.value = true;
      void land();
    }
  }, RESULT_FOR);
}
/** A background `fetch --prune` on open so branches deleted on the remote stop
 * lingering, then a reload to show it -- throttled per workspace, and silent:
 * offline, no remote or a declined credential just leaves the cached list. */
async function prune() {
  if (!claimPrune(prunedAt, workspace, Date.now())) return;
  try {
    await request(`${workspacePath(workspace)}/git/fetch`, json("POST", {}));
    if (open.value) await load();
  } catch {
    /* keep the list we have */
  }
}
async function toggle() {
  if (open.value) {
    close();
    return;
  }
  open.value = true;
  error.value = "";
  clearRow();
  filter.value = "";
  creating.value = false;
  showAll.value = false;
  pinned.value = new Set();
  restBelow.value = false;
  unfolded.value = false;
  allMerged.value = false;
  allGone.value = false;
  folded.value = false;
  swept.value = undefined;
  problems.value = new Map();
  said.value = "";
  showResult();
  await nextTick();
  position();
  // Typing narrows the list at once; on a phone it would only raise the keyboard.
  if (!window.matchMedia("(pointer: coarse)").matches) search.value?.focus();
  void load();
  void prune();
  document.addEventListener("pointerdown", outside, true);
}
/** Esc on the chip itself, where focus stays after opening, closes the menu too. */
function anchorEscape(event: KeyboardEvent) {
  if (!open.value) return;
  event.stopPropagation();
  event.preventDefault();
  escape();
}
function close() {
  // It was on show here. One that came while this was closed waits for the next
  // menu, also when this one goes with its workspace.
  if (open.value) work.notice = undefined;
  open.value = false;
  menu.value = undefined;
  clearRow();
  clearTimeout(folding);
  document.removeEventListener("pointerdown", outside, true);
}
function resetRow() {
  work.notice = undefined;
  clearRow();
}
function clearRow() {
  renaming.value = "";
  confirming.value = undefined;
  blocking.value = undefined;
  sweeping.value = undefined;
  sweepError.value = "";
  // "All cleaned up" stays until its line folds away; "kept 2" is old news once something else is done.
  if (swept.value?.kept || cleanable.value) swept.value = undefined;
  note.value = "";
}
/** Esc steps back one level: an open question or form first, then the search, then the menu. */
function escape() {
  if (renaming.value || confirming.value || blocking.value || sweeping.value) dismiss();
  else if (creating.value) creating.value = false;
  else if (filter.value) filter.value = "";
  else {
    close();
    anchor.value?.focus();
    return;
  }
  // The field the focus was in may have gone with its form.
  void nextTick(() => {
    if (!panel.value?.contains(document.activeElement)) search.value?.focus();
  });
}
const rowId = (group: string, key: string) => `${group}:${key}`;
/** Closes the open question or form and hands the focus back to its row. */
function dismiss() {
  const asked = confirming.value ?? blocking.value;
  const form = blocking.value?.group === CREATE;
  const key = renaming.value || (asked && rowId(asked.group, asked.key));
  const line = !!sweeping.value;
  resetRow();
  void nextTick(() => {
    const row = Array.from(panel.value?.querySelectorAll<HTMLElement>("[data-ref]") ?? []).find(
      element => rowId(element.dataset.group ?? "", element.dataset.ref ?? "") === key,
    );
    const sweepButton = line ? panel.value?.querySelector<HTMLElement>(".ws-sweep") : undefined;
    const field = form ? panel.value?.querySelector<HTMLElement>(".ws-create input") : undefined;
    (sweepButton ?? field ?? row ?? search.value)?.focus();
  });
}
async function beginCreate() {
  creating.value = true;
  await nextTick();
  panel.value?.querySelector<HTMLInputElement>(".ws-create input")?.focus();
}
function outside(event: Event) {
  const target = event.target as Element;
  // A row's own menu is drawn outside the panel but belongs to it.
  if (target.closest?.(".context-menu-backdrop")) return;
  if (!anchor.value?.contains(target) && !panel.value?.contains(target)) close();
}
/** Opens toward whichever side of the anchor has room: up from the status bar, down from the sidebar. */
function position() {
  const box = anchor.value?.getBoundingClientRect();
  if (!box) return;
  const width = Math.min(360, window.innerWidth - 16),
    left = Math.max(8, Math.min(box.left, window.innerWidth - width - 8));
  const below = window.innerHeight - box.bottom,
    above = box.top;
  place.value =
    below >= 280 || below >= above
      ? { left: left + "px", top: box.bottom + 6 + "px", width: width + "px", maxHeight: below - 16 + "px" }
      : {
          left: left + "px",
          bottom: window.innerHeight - box.top + 6 + "px",
          width: width + "px",
          maxHeight: above - 16 + "px",
        };
}
async function run(work: () => Promise<Repo | unknown>, after?: () => void) {
  if (busy.value) return false;
  acting.value = true;
  error.value = "";
  try {
    const result = await work();
    if (result && typeof result === "object" && "branches" in result) setRepo(result as Repo);
    else await load();
    resetRow();
    after?.();
    emit("changed");
    return true;
  } catch (cause) {
    tell(serverText(errorMessage(cause), t));
    return false;
  } finally {
    acting.value = false;
  }
}
/** A switch, and where it was asked for: a row in one of the lists, or the form for a new branch. */
interface Switch {
  branch: string;
  create?: boolean;
  start?: string;
  group: string;
  key: string;
}
const CREATE = "create";
/** Sessions in the workspace directory that this switch would change the files under. */
const blocking = ref<Switch & { sessions: Array<{ title: string; updated_at: string }> }>();
const asksUnder = (group: string, key: string) => blocking.value?.group === group && blocking.value.key === key;
/** Opened upward, the panel would grow by the question and carry the row that was
 * pressed away from under the pointer, with a button in its place. So it keeps
 * the height it had, unless that leaves no room for the question. */
const heldHeight = ref<number>();
const ROOM_TO_ASK = 400;
const panelStyle = computed(() =>
  blocking.value && heldHeight.value
    ? { ...place.value, maxHeight: `min(${place.value.maxHeight}, ${heldHeight.value}px)` }
    : place.value,
);
async function switchTo(asked: Switch, stopSessions = false) {
  const branch = asked.branch.trim(),
    { create = false, start } = asked;
  if (!branch || branch === repo.value?.current || heldElsewhere(branch) || busy.value) return;
  acting.value = true;
  error.value = "";
  try {
    await request(
      `${workspacePath(workspace)}/git/switch`,
      json("POST", { branch, create, stop_sessions: stopSessions, ...(start ? { start_point: start } : {}) }),
    );
    blocking.value = undefined;
    created.value = "";
    close();
    emit("switched");
    emit("changed");
  } catch (cause) {
    const sessions = cause instanceof ApiError && cause.status === 409 && !stopSessions ? await runningHere() : [];
    if (sessions.length && open.value) {
      // One question at a time.
      resetRow();
      const upward = "bottom" in place.value;
      heldHeight.value = upward ? Math.max(panel.value?.getBoundingClientRect().height ?? 0, ROOM_TO_ASK) : undefined;
      blocking.value = { ...asked, branch, sessions };
    } else tell(errorMessage(cause));
  } finally {
    acting.value = false;
  }
}
/** Most recently active first. */
async function runningHere() {
  try {
    const sessions = await request<
      Array<{ title: string; status: string; updated_at: string; checkout_path?: string | null }>
    >(`/sessions?workspace_id=${encodeURIComponent(workspace)}`);
    return sessions
      .filter(session => !session.checkout_path && ["running", "starting", "waiting"].includes(session.status))
      .sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at));
  } catch {
    return [];
  }
}
/** A remote branch: its local branch if there is one, else a new one tracking it. */
function checkoutRemote(name: string) {
  const local = localFor(name);
  const at = { branch: local, group: "remote", key: name };
  void switchTo(repo.value?.branches.includes(local) ? at : { ...at, create: true, start: name });
}
/** Merge a branch into the current one, or rebase the current one onto it. */
async function integrate(kind: "merge" | "rebase", rev: string) {
  if (busy.value) return;
  acting.value = true;
  error.value = "";
  note.value = "";
  try {
    const outcome = await request<GitOutcome>(`${workspacePath(workspace)}/git/${kind}`, json("POST", { rev }));
    note.value = outcome.conflicts
      ? t("Stopped on conflicts. Resolve them under Changes in the Git pane, then continue.")
      : t(kind === "merge" ? "Merged {branch}" : "Rebased onto {branch}", { branch: rev });
    emit("changed");
    await load();
  } catch (cause) {
    tell(errorMessage(cause));
  } finally {
    acting.value = false;
  }
}
function openMenu(
  event: MouseEvent | KeyboardEvent,
  kind: "branch" | "remote" | "detached",
  key: string,
  group: string,
) {
  const row = (event.currentTarget as HTMLElement).closest(".ws-row")?.querySelector<HTMLElement>("[data-ref]");
  const at = openAt(event, row);
  if (!at) return;
  resetRow();
  menu.value = { ...at, kind, key, group };
}
const menuItems = computed(() => {
  const target = menu.value,
    current = repo.value?.current;
  if (!target) return [];
  const { kind, key, group } = target,
    tree = kind === "detached" ? key : treeOf(key)?.path;
  const isCurrent = kind === "branch" && key === current;
  return menuEntries([
    kind === "remote"
      ? { label: t("Check out"), icon: "download", writes: true, run: () => checkoutRemote(key) }
      : tree
        ? { label: t("Show worktree"), icon: "folder", run: () => openWorktrees(key) }
        : {
            label: t("Switch to this branch"),
            icon: "check",
            writes: true,
            off: isCurrent && t("Already on this branch"),
            run: () => switchTo({ branch: key, group, key }),
          },
    kind !== "detached" && { label: t("Copy branch name"), icon: "clipboard", run: () => copy(key) },
    !!tree && { label: t("Copy path"), icon: "clipboard", run: () => copy(tree) },
    ...(kind !== "detached" && current && !isCurrent
      ? [
          {
            label: t("Merge into {branch}", { branch: current }),
            icon: "git",
            writes: true,
            run: () => integrate("merge", key),
          },
          { label: t("Rebase onto this"), icon: "sync", writes: true, run: () => integrate("rebase", key) },
        ]
      : []),
    kind === "branch" &&
      !heldKeys.value.has(key) && {
        label: t("Rename…"),
        icon: "edit",
        writes: true,
        run: () => beginRename(key, group),
      },
    "-",
    kind === "branch" && {
      label: t("Delete branch…"),
      icon: "trash",
      danger: true,
      writes: true,
      off: (isCurrent || !!tree) && t("A branch that is checked out cannot be deleted"),
      run: () => askDelete("delete", key, group),
    },
    kind === "remote" && {
      label: t("Delete from remote…"),
      icon: "trash",
      danger: true,
      writes: true,
      run: () => askDelete("remote", key, group),
    },
  ]);
});
async function copy(text: string) {
  try {
    await copyText(text);
    showToast(t("Copied"));
  } catch {
    showToast(t("Could not copy to the clipboard in this browser."), { tone: "error" });
  }
}
function setProblem(name: string, reason?: string) {
  const next = new Map(problems.value);
  if (reason) next.set(name, reason);
  else next.delete(name);
  problems.value = next;
}
function askDelete(kind: "delete" | "remote", key: string, group: string) {
  setProblem(key);
  confirming.value = { kind, key, group, force: false };
}
function beginRename(name: string, group: string) {
  renaming.value = rowId(group, name);
  renameTo.value = name;
}
async function rename() {
  const from = renaming.value.slice(renaming.value.indexOf(":") + 1),
    to = renameTo.value.trim();
  if (!to || to === from) {
    dismiss();
    return;
  }
  await run(
    () => request(`${workspacePath(workspace)}/git/branches/rename`, json("POST", { from, to })),
    () => {
      if (from === repo.value?.current || from === props.branch) emit("switched");
    },
  );
}
/** Deleting asks first; if Git refuses because the commits are merged nowhere
 * else, that is said and the second press is the forced one. Any other refusal
 * is written on the branch's own row. */
async function confirm() {
  const target = confirming.value;
  if (!target || busy.value) return;
  const { key, group } = target;
  acting.value = true;
  error.value = said.value = "";
  work.notice = undefined;
  work.running = [key];
  // The row the focus goes to when this one is gone.
  const row = panel.value?.querySelector(refSelector(key, group))?.closest(".ws-row");
  const next = [row?.nextElementSibling, row?.previousElementSibling]
    .find(other => other?.matches(".ws-row"))
    ?.querySelector<HTMLElement>("[data-ref]");
  const nextRow = next ? refSelector(next.dataset.ref!, next.dataset.group) : ".ws-clean-toggle";
  hold();
  let after = nextRow;
  try {
    if (target.kind === "remote") {
      await request(
        `${workspacePath(workspace)}/git/push`,
        json("POST", { remote: remoteOf(key), branch: localFor(key), delete: true }),
      );
      if (repo.value) setRepo({ ...repo.value, remote: (repo.value.remote ?? []).filter(entry => entry.name !== key) });
      void load();
    } else {
      setRepo(
        await request<Repo>(
          `${workspacePath(workspace)}/git/branches/delete`,
          json("POST", { branch: key, force: target.force }),
        ),
      );
      dropCandidates(new Set([key]));
    }
    if (confirming.value === target) resetRow();
    said.value = t("Deleted {name}", { name: key });
    emit("changed");
  } catch (cause) {
    const reason = serverText(errorMessage(cause), t);
    after = refSelector(key, group);
    // Closed meanwhile, perhaps opened again: its row may not be on show.
    if (confirming.value !== target) tell(`${key} · ${t("Not deleted: {reason}", { reason })}`);
    else if (target.kind === "delete" && !target.force && /not fully merged/i.test(reason)) {
      confirming.value = { ...target, force: true };
      after = ".ws-row .ws-confirm [data-cancel]";
    } else {
      confirming.value = undefined;
      setProblem(key, t("Not deleted: {reason}", { reason }));
      said.value = `${key} · ${problems.value.get(key)}`;
    }
  } finally {
    work.running = undefined;
    acting.value = false;
    void land(after);
  }
}
onBeforeUnmount(() => {
  disposed = true;
  close();
  clearTimeout(reading);
});
</script>

<template>
  <button
    ref="anchor"
    type="button"
    :class="['ws-branch', { compact }]"
    :aria-expanded="open"
    :title="`${branch || t('Detached HEAD')} · ${t('Branch of the workspace directory · click to switch')}`"
    @click.stop="toggle"
    @keydown.esc="anchorEscape"
    @contextmenu.prevent.stop="open || toggle()"
  >
    <Icon name="branch" :size="compact ? 12 : 14" />
    <span>{{ branch || t("Detached HEAD") }}</span>
  </button>
  <Teleport to="body">
    <div
      v-if="open"
      ref="panel"
      class="ws-branch-panel"
      :style="panelStyle"
      role="dialog"
      tabindex="-1"
      :aria-label="t('Switch the workspace branch')"
      @keydown.esc.stop="isComposingKey($event) || escape()"
    >
      <header
        class="ws-head"
        :title="t('Switches the directory every session here shares. A session in its own worktree is not affected.')"
      >
        {{ t("Workspace directory branch") }}
      </header>
      <label class="ws-search field-box"
        ><Icon name="search" :size="14" /><input
          ref="search"
          v-model="filter"
          class="ws-filter"
          :placeholder="t('Filter branches')"
          :aria-label="t('Filter branches')"
          spellcheck="false"
          autocomplete="off"
      /></label>
      <p v-if="error" class="ws-branch-error" role="alert">{{ error }}</p>
      <div v-else-if="note" class="ws-branch-ok" role="status">{{ note }}</div>
      <p v-if="work.notice" class="ws-branch-error" role="alert">{{ work.notice }}</p>
      <p class="ws-said" role="status">{{ said }}</p>
      <Skeleton v-if="!repo && !error" kind="rows" :count="4" />
      <template v-else-if="repo">
        <template v-for="group in [...groups, ...cleanGroups]" :key="group.key">
          <!-- Its place is kept from the first moment, whatever it turns out to say. -->
          <LeavingRows
            v-if="group.key === 'merged'"
            :rows="folded ? [] : ['line']"
            :row-key="line => line"
            :busy="['line']"
            v-slot="{ leaving }"
          >
            <div v-leaving="leaving" class="ws-clean">
              <button
                type="button"
                class="ws-section-toggle ws-clean-toggle"
                :aria-expanded="cleanable ? unfolded : undefined"
                :aria-disabled="!cleanable || undefined"
                :title="cleanup?.base ? t('Their work is already on {branch}', { branch: cleanup.base }) : undefined"
                @click="cleanable && (unfolded = !unfolded)"
              >
                <Spinner v-if="checking && !cleanup" :size="14" />
                <Icon v-else-if="cleanable" name="chevron" :size="14" :class="{ open: unfolded }" />
                <Icon v-else name="check" :size="14" />
                <span role="status" :class="{ 'ws-clean-kept': swept?.kept, 'ws-clean-done': swept && !swept.kept }">{{
                  cleanLine
                }}</span>
                <small v-if="merged.length && gone.length && !swept">{{
                  t("{count} not merged", { count: gone.length })
                }}</small>
              </button>
              <button
                v-if="merged.length"
                type="button"
                class="ws-btn quiet ws-sweep"
                :aria-label="t('Clean up merged')"
                :disabled="busy || !!sweeping"
                @click="askSweep"
              >
                {{ t("Clean up") }}
              </button>
            </div>
          </LeavingRows>
          <div
            v-if="group.key === 'merged' && sweeping"
            :key="`ask-${askedTimes}`"
            v-confirm-bar
            class="ws-confirm ws-clean-confirm reveal"
            role="alertdialog"
          >
            <p v-if="sweeping.changed" class="ws-clean-changed" role="alert">
              {{ t("What would be deleted has changed. Check the new list and confirm again.") }}
            </p>
            <p>
              {{
                t(
                  sweeping.entries.length === 1
                    ? "Delete {count} branch whose work is already on {base}?"
                    : "Delete {count} branches whose work is already on {base}?",
                  { count: sweeping.entries.length, base: sweeping.base },
                )
              }}<template v-if="sweeping.entries.some(entry => entry.worktree)">
                {{
                  t(
                    "A worktree holding one goes too, unless a session runs there or it holds uncommitted changes or files Git ignores, such as .env.",
                  )
                }}</template
              >
            </p>
            <ul class="ws-clean-names" tabindex="0" :aria-label="t('Branches to delete')">
              <li
                v-for="entry in sweeping.entries"
                :key="entry.name"
                :title="[entry.name, entry.worktree].filter(Boolean).join('\n')"
              >
                <span>{{ entry.name }}</span><small v-if="sweeping.changed?.has(entry.name)" class="ws-clean-new">{{
                  t("changed")
                }}</small
                ><small v-if="entry.worktree">{{ t("with its worktree") }}</small>
              </li>
            </ul>
            <p v-if="sweepError" role="alert">{{ sweepError }}</p>
            <div>
              <span v-if="sweepRunning" class="ws-clean-running" role="status">{{
                t("Cleaning up {count}…", { count: sweeping.entries.length })
              }}</span>
              <button type="button" class="ws-btn quiet" data-cancel :disabled="busy" @click="dismiss">
                {{ t("Cancel") }}</button><ActionButton
                class="ws-btn danger solid"
                :busy="busy"
                :busy-label="t('Cleaning up…')"
                :disabled="unread"
                @click="sweep"
              >
                {{ t("Clean up") }}
              </ActionButton>
            </div>
          </div>
          <div v-if="group.title && group.names.length" class="ws-group-head">
            <span
              >{{ group.title }}<template v-if="group.key !== 'recent'"> · {{ group.more }}</template></span
            >
            <span v-if="group.note">{{ group.note }}</span>
          </div>
          <LeavingRows
            :rows="rowsOf(group)"
            :row-key="rowName"
            :busy="working"
            :count="taking"
            v-slot="{ row, leaving }"
          >
            <div
              v-leaving="leaving"
              :class="[
                'ws-row',
                {
                  current: row.name === repo.current,
                  'has-menu': menu?.key === row.name && menu.group === group.key,
                  working: leaving || working.has(row.name),
                },
              ]"
              :aria-busy="working.has(row.name) || undefined"
              @contextmenu="openMenu($event, 'branch', row.name, group.key)"
            >
              <form v-if="renaming === rowId(group.key, row.name)" class="ws-rename" @submit.prevent="rename">
                <input
                  v-model="renameTo"
                  :aria-label="t('New name for {branch}', { branch: row.name })"
                  maxlength="200"
                  spellcheck="false"
                  autocomplete="off"
                  @vue:mounted="
                    ({ el }: { el: HTMLInputElement }) => {
                      el.focus();
                      el.select();
                    }
                  "
                /><button type="submit" class="ws-btn primary" :disabled="busy">{{ t("Rename") }}</button
                ><button type="button" class="ws-btn quiet" @click="dismiss">{{ t("Cancel") }}</button>
              </form>
              <template v-else>
                <button
                  type="button"
                  class="ws-row-main"
                  :data-ref="row.name"
                  :data-group="group.key"
                  :aria-current="row.name === repo.current || undefined"
                  :aria-describedby="problems.get(row.name) ? `${uid}-${group.key}-${row.name}` : undefined"
                  :title="
                    treeOf(row.name)
                      ? `${row.name} · ${t('Checked out in another worktree')}`
                      : row.name === repo.current
                        ? `${row.name} · ${t('Current')}`
                        : t('Switch this checkout to {branch}', { branch: row.name })
                  "
                  @click="
                    treeOf(row.name)
                      ? openWorktrees(row.name)
                      : switchTo({ branch: row.name, group: group.key, key: row.name })
                  "
                  @keydown="isMenuKey($event) && openMenu($event, 'branch', row.name, group.key)"
                >
                  <Icon :name="row.name === repo.current ? 'check' : 'branch'" :size="14" /><span>{{ row.name }}</span>
                  <small v-if="leaving || working.has(row.name)" class="ws-working"
                    ><Spinner :size="11" />{{ t("Deleting…") }}</small
                  >
                  <small
                    v-else-if="row.candidate"
                    :class="['ws-reason', row.candidate.reason]"
                    :title="t(REASONS[row.candidate.reason][1], { base: cleanup?.base ?? '' })"
                    >{{ t(REASONS[row.candidate.reason][0]) }}</small
                  >
                  <small v-else class="ws-meta"
                    ><b v-if="row.track" class="ws-track" :title="row.upstream">{{ row.track }}</b
                    >{{ row.age }}</small
                  >
                </button>
                <button
                  type="button"
                  class="ws-more"
                  :aria-label="t('More actions for {name}', { name: row.name })"
                  :title="t('More actions')"
                  aria-haspopup="menu"
                  :aria-expanded="menu?.key === row.name && menu.group === group.key"
                  @click="openMenu($event, 'branch', row.name, group.key)"
                >
                  <Icon name="more" :size="16" />
                </button>
              </template>
              <div
                v-if="confirming?.kind === 'delete' && confirming.key === row.name && confirming.group === group.key"
                :key="String(confirming.force)"
                v-confirm-bar
                class="ws-confirm"
                role="alertdialog"
              >
                <p>
                  {{
                    confirming.force
                      ? t("{branch} has commits not merged anywhere else. Deleting it anyway loses them.", {
                          branch: row.name,
                        })
                      : t("Delete branch {branch}?", { branch: row.name })
                  }}
                </p>
                <div>
                  <button type="button" class="ws-btn quiet" data-cancel :disabled="busy" @click="dismiss">
                    {{ t("Cancel") }}</button><ActionButton
                    class="ws-btn danger solid"
                    :busy="busy"
                    :busy-label="t('Deleting…')"
                    @click="confirm"
                  >
                    {{ t(confirming.force ? "Delete anyway" : "Delete") }}
                  </ActionButton>
                </div>
              </div>
              <BranchSwitchConfirm
                v-if="blocking && asksUnder(group.key, row.name)"
                :branch="blocking.branch"
                :sessions="blocking.sessions"
                :busy="busy"
                @cancel="dismiss"
                @confirm="switchTo(blocking, true)"
              />
              <p v-if="problems.get(row.name) && !leaving" :id="`${uid}-${group.key}-${row.name}`" class="ws-problem">
                {{ problems.get(row.name) }}
              </p>
            </div>
          </LeavingRows>
          <button
            v-if="group.names.length && group.more && group.names.length < group.more"
            type="button"
            class="ws-section-toggle ws-show-all"
            @click="group.showAll?.()"
          >
            {{ t("Show all {count}", { count: group.more }) }}
          </button>
        </template>
        <template v-if="held.length">
          <div class="ws-group-head">
            <span>{{ t("In a worktree") }}</span>
          </div>
          <div
            v-for="tree in held"
            :key="tree.path"
            :class="['ws-row', { 'has-menu': menu?.key === (tree.branch || tree.path) }]"
            @contextmenu="openMenu($event, tree.branch ? 'branch' : 'detached', tree.branch || tree.path, 'held')"
          >
            <button
              type="button"
              class="ws-row-main"
              :data-ref="tree.branch || tree.path"
              data-group="held"
              @keydown="
                isMenuKey($event) &&
                openMenu($event, tree.branch ? 'branch' : 'detached', tree.branch || tree.path, 'held')
              "
              :title="`${tree.branch || t('Detached HEAD')} · ${tree.path}`"
              @click="openWorktrees(tree.branch || tree.path)"
            >
              <Icon name="folder" :size="14" /><span>{{ tree.branch || t("Detached HEAD") }}</span
              ><small>{{ t("Show worktree") }}</small>
            </button>
            <button
              type="button"
              class="ws-more"
              :aria-label="t('More actions for {name}', { name: tree.branch || tree.path })"
              :title="t('More actions')"
              aria-haspopup="menu"
              @click="openMenu($event, tree.branch ? 'branch' : 'detached', tree.branch || tree.path, 'held')"
            >
              <Icon name="more" :size="16" />
            </button>
          </div>
        </template>
        <section v-if="repo.remote?.length" class="ws-remotes">
          <button
            type="button"
            class="ws-section-toggle"
            :aria-expanded="showRemotes || !!filter.trim()"
            @click="showRemotes = !showRemotes"
          >
            <Icon name="chevron" :size="14" :class="{ open: showRemotes || !!filter.trim() }" />{{
              t("Remote branches")
            }}
            <small>{{ repo.remote.length }}</small>
          </button>
          <template v-if="showRemotes || filter.trim()">
            <LeavingRows :rows="remotes" :row-key="rowName" :busy="working" v-slot="{ row: entry, leaving }"
              ><div
                v-leaving="leaving"
                :class="[
                  'ws-row',
                  { 'has-menu': menu?.key === entry.name, working: leaving || working.has(entry.name) },
                ]"
                :aria-busy="working.has(entry.name) || undefined"
                @contextmenu="openMenu($event, 'remote', entry.name, 'remote')"
              >
                <button
                  type="button"
                  class="ws-row-main"
                  :data-ref="entry.name"
                  data-group="remote"
                  :aria-describedby="problems.get(entry.name) ? `${uid}-remote-${entry.name}` : undefined"
                  :disabled="busy"
                  :title="t('Check out {branch} as a local branch that tracks it', { branch: entry.name })"
                  @click="checkoutRemote(entry.name)"
                  @keydown="isMenuKey($event) && openMenu($event, 'remote', entry.name, 'remote')"
                >
                  <Icon name="globe" :size="14" /><span>{{ entry.name }}</span
                  ><small v-if="leaving || working.has(entry.name)" class="ws-working"
                    ><Spinner :size="11" />{{ t("Deleting…") }}</small
                  ><small v-else-if="repo.branches.includes(localFor(entry.name))">{{ t("Local") }}</small>
                </button>
                <button
                  type="button"
                  class="ws-more"
                  :aria-label="t('More actions for {name}', { name: entry.name })"
                  :title="t('More actions')"
                  aria-haspopup="menu"
                  :aria-expanded="menu?.key === entry.name"
                  @click="openMenu($event, 'remote', entry.name, 'remote')"
                >
                  <Icon name="more" :size="16" />
                </button>
                <div
                  v-if="confirming?.kind === 'remote' && confirming.key === entry.name"
                  v-confirm-bar
                  class="ws-confirm"
                  role="alertdialog"
                >
                  <p>
                    {{
                      t("Delete {branch} on {remote}? Everyone sharing the remote loses it.", {
                        branch: localFor(entry.name),
                        remote: remoteOf(entry.name),
                      })
                    }}
                  </p>
                  <div>
                    <button type="button" class="ws-btn quiet" data-cancel :disabled="busy" @click="dismiss">
                      {{ t("Cancel") }}</button><ActionButton
                      class="ws-btn danger solid"
                      :busy="busy"
                      :busy-label="t('Deleting…')"
                      @click="confirm"
                    >
                      {{ t("Delete") }}
                    </ActionButton>
                  </div>
                </div>
                <BranchSwitchConfirm
                  v-if="blocking && asksUnder('remote', entry.name)"
                  :branch="blocking.branch"
                  :sessions="blocking.sessions"
                  :busy="busy"
                  @cancel="dismiss"
                  @confirm="switchTo(blocking, true)"
                />
                <p v-if="problems.get(entry.name) && !leaving" :id="`${uid}-remote-${entry.name}`" class="ws-problem">
                  {{ problems.get(entry.name) }}
                </p>
              </div></LeavingRows
            >
          </template>
        </section>
        <footer class="ws-foot">
          <button v-if="workspaceGit" type="button" class="ws-section-toggle ws-worktrees" @click="openWorktrees()">
            <Icon name="folder" :size="14" /><span>{{ t("Worktrees") }}</span
            ><small>{{ worktrees.length }}</small
            ><Icon name="chevron" :size="14" />
          </button>
          <form
            v-if="creating"
            class="ws-create"
            @submit.prevent="switchTo({ branch: created, create: true, group: CREATE, key: CREATE })"
          >
            <input
              v-model="created"
              :placeholder="t('New branch name')"
              maxlength="200"
              spellcheck="false"
              autocomplete="off"
              :aria-label="t('New branch name')"
            /><button type="submit" class="ws-btn primary" :disabled="busy || !created.trim()">
              {{ t("Create") }}
            </button>
          </form>
          <button v-else type="button" class="ws-section-toggle ws-new" @click="beginCreate">
            <Icon name="plus" :size="14" />{{ t("New branch…") }}
          </button>
          <BranchSwitchConfirm
            v-if="blocking && asksUnder(CREATE, CREATE)"
            :branch="blocking.branch"
            :sessions="blocking.sessions"
            :busy="busy"
            @cancel="dismiss"
            @confirm="switchTo(blocking, true)"
          />
        </footer>
      </template>
    </div>
  </Teleport>
  <GitMenu
    v-if="menu && repo"
    :x="menu.x"
    :y="menu.y"
    :label="menu.key"
    :items="menuItems"
    :busy="busy"
    @close="menu = undefined"
  />
</template>

<style>
/* A row's menu opens over the panel it belongs to. */
body:has(> .ws-branch-panel) > .context-menu-backdrop {
  z-index: 1201;
}
</style>
<style scoped>
.ws-branch {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  max-width: 200px;
  padding: 2px 6px;
  border: 1px solid transparent;
  border-radius: var(--radius-sm);
  background: none;
  color: inherit;
  font: inherit;
  cursor: pointer;
}
.ws-branch span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ws-branch:hover,
.ws-branch[aria-expanded="true"] {
  background: var(--fill-hover);
  color: var(--ink);
}
/* In the sidebar a branch is a label on a pale ground, not a bordered pill. */
.ws-branch.compact {
  gap: 4px;
  padding: 1px 6px;
  font-size: var(--text-xs);
  color: var(--muted);
  background: var(--fill);
  max-width: 110px;
}
/* Dressed like the composer's chip menus (ChipMenu.vue): a quiet heading, rows
   that lift on hover, the current one in the selected tone. */
.ws-branch-panel {
  position: fixed;
  z-index: 1200;
  overflow-y: auto;
  /* Clear of the search box and the foot, which stay put over the list. */
  scroll-padding-block: 40px 96px;
  outline: none;
  padding: 6px;
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  background: var(--surface);
  box-shadow:
    var(--shadow-lg),
    inset 0 1px 0 var(--card-highlight);
  font-size: var(--text-sm);
  color: var(--ink);
  text-align: left;
}
.ws-head {
  padding: 6px 8px 8px;
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--ink-soft);
}
.ws-search {
  position: sticky;
  z-index: 1;
  top: 0;
  display: flex;
  align-items: center;
  gap: 8px;
  height: 32px;
  margin: 0 2px 6px;
  padding: 0 8px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--muted);
}
.ws-filter {
  flex: 1;
  min-width: 0;
  border: 0;
  background: none;
  color: var(--ink);
  font: inherit;
}
.ws-branch-panel > p {
  margin: 0 8px 6px;
  font-size: var(--text-xs);
  line-height: 1.6;
  color: var(--muted);
}
.ws-branch-panel .ws-branch-ok,
.ws-branch-panel .ws-branch-error {
  margin: 0 2px 6px;
  padding: 6px 8px;
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  line-height: 1.6;
  overflow-wrap: anywhere;
}
.ws-branch-panel .ws-branch-ok {
  color: var(--ok-ink);
  background: var(--ok-soft);
}
.ws-branch-panel .ws-branch-error {
  color: var(--danger-ink);
  background: var(--danger-soft);
}
.ws-branch-ok ul {
  margin: 4px 0 0;
  padding-left: 16px;
  color: var(--ink-soft);
}
.ws-group-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  min-height: 28px;
  margin-top: 8px;
  padding: 0 4px 0 8px;
  font-size: var(--text-xs);
  color: var(--muted);
}
/* The clean-up line: always one row high, so that what it says can come late. */
.ws-clean {
  --row-height: 34px;
  display: flex;
  align-items: center;
  min-width: 0;
  margin-top: 8px;
}
.ws-clean-toggle {
  flex: 1;
  min-width: 0;
}
.ws-clean-toggle > span:not(.spinner) {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ws-clean-toggle > small {
  flex: none;
}
.ws-clean-toggle[aria-disabled] {
  color: var(--muted);
  cursor: default;
}
.ws-clean-toggle[aria-disabled]:hover {
  background: none;
}
.ws-clean-toggle .ws-clean-done {
  color: var(--ok-ink);
}
.ws-clean-toggle .ws-clean-kept {
  color: var(--warn-ink);
}
.ws-clean-names {
  max-height: 132px;
  margin: 0 0 8px;
  padding: 4px 8px;
  overflow-y: auto;
  border-radius: var(--radius-sm);
  background: var(--surface);
  list-style: none;
  font-size: var(--text-xs);
  line-height: 20px;
  color: var(--ink);
}
.ws-clean-names:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: -2px;
}
.ws-clean-names li {
  display: flex;
  gap: 8px;
}
/* Whole, on as many lines as it takes: this is what is about to be deleted. */
.ws-clean-names span {
  flex: 1;
  min-width: 0;
  overflow-wrap: anywhere;
}
.ws-clean-names small {
  flex: none;
  font-size: inherit;
  color: var(--muted);
}
.ws-clean-names .ws-clean-new {
  color: var(--warn-ink);
}
.ws-confirm .ws-clean-changed {
  font-weight: 600;
}
.ws-confirm .ws-clean-running {
  flex: 1;
  align-self: center;
  font-size: var(--text-xs);
  color: var(--danger-ink);
}
.ws-said {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
}
.ws-row {
  --row-height: 34px;
  -webkit-user-select: none;
  user-select: none;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  border-radius: var(--radius-sm);
}
.ws-row:hover,
.ws-row.has-menu {
  background: var(--fill);
}
.ws-row.current {
  background: var(--selected);
}
.ws-row-main {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 34px;
  padding: 0 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  cursor: pointer;
  text-align: left;
  font: inherit;
  color: var(--ink-soft);
}
.ws-row-main > svg {
  color: var(--faint);
}
.ws-row-main > span {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ws-row.current .ws-row-main {
  color: var(--ink);
  font-weight: 600;
  cursor: default;
}
.ws-row.current .ws-row-main > svg {
  color: var(--accent-ink);
}
.ws-row-main:focus-visible,
.ws-more:focus-visible,
.ws-section-toggle:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: -2px;
}
.ws-row.working .ws-row-main > span:not(.spinner) {
  opacity: 0.55;
}
.ws-row-main .ws-working {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
/* Why this one is still here. */
.ws-problem {
  flex-basis: 100%;
  min-width: 0;
  margin: 0 8px 6px 30px;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--danger-ink);
  overflow-wrap: anywhere;
}
.ws-row-main small {
  flex: none;
  max-width: 45%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--text-xs);
  font-weight: 400;
  color: var(--muted);
}
.ws-meta {
  display: inline-flex;
  gap: 6px;
}
.ws-meta b {
  font-weight: 400;
}
.ws-row-main .ws-track {
  color: var(--accent-ink);
  font-family: var(--mono);
}
.ws-row-main .ws-reason:not(.gone) {
  color: var(--ok-ink);
}
.ws-row-main .ws-reason.gone {
  color: var(--warn-ink);
}
.ws-more {
  display: inline-grid;
  flex: none;
  place-items: center;
  width: 28px;
  height: 28px;
  margin-right: 3px;
  padding: 0;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  color: var(--muted);
  cursor: pointer;
  opacity: 0;
}
.ws-row:hover .ws-more,
.ws-row:focus-within .ws-more,
.ws-row.has-menu .ws-more {
  opacity: 1;
}
.ws-more:hover {
  background: var(--fill-hover);
  color: var(--ink);
}
.ws-section-toggle {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  min-height: 34px;
  padding: 0 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  font-size: var(--text-sm);
  color: var(--ink-soft);
  cursor: pointer;
  text-align: left;
}
.ws-section-toggle:hover {
  background: var(--fill);
  color: var(--ink);
}
.ws-section-toggle > svg {
  color: var(--muted);
  transition: transform var(--duration-fast);
}
.ws-section-toggle > svg.open {
  transform: rotate(90deg);
}
.ws-section-toggle small {
  font-size: var(--text-xs);
  color: var(--muted);
}
.ws-show-all {
  padding-left: 30px;
  font-size: var(--text-xs);
  color: var(--muted);
}
.ws-remotes {
  margin-top: 8px;
}
.ws-foot {
  position: sticky;
  z-index: 1;
  bottom: -6px;
  margin: 8px -6px -6px;
  padding: 6px;
  border-top: 1px solid var(--line);
  background: var(--surface);
}
.ws-worktrees > span {
  flex: 1;
}
/* One set of buttons for the whole menu: neutral by default, filled only to
   commit a form, red only for what destroys something. */
.ws-btn {
  height: 28px;
  padding: 0 10px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--surface);
  font-size: var(--text-xs);
  color: var(--ink-soft);
  cursor: pointer;
  white-space: nowrap;
}
.ws-btn:hover:not(:disabled) {
  background: var(--fill);
  color: var(--ink);
}
.ws-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
.ws-btn.primary {
  background: var(--accent);
  border-color: var(--accent);
  color: var(--on-accent);
}
.ws-btn.primary:hover:not(:disabled) {
  background: var(--accent-hover);
  color: var(--on-accent);
}
.ws-btn.danger.solid {
  background: var(--danger);
  border-color: var(--danger);
  color: var(--on-accent);
}
.ws-btn.danger.solid:hover:not(:disabled) {
  background: var(--danger-ink);
  color: var(--on-accent);
}
.ws-btn.quiet {
  border-color: transparent;
  background: none;
}
.ws-btn.quiet:hover:not(:disabled) {
  background: var(--fill);
}
.ws-btn.ws-sweep {
  color: var(--accent-ink);
}
.ws-confirm {
  flex-basis: 100%;
  min-width: 0;
  margin: 4px;
  padding: 10px 12px;
  border-radius: var(--radius-sm);
  background: var(--danger-soft);
}
.ws-confirm p {
  margin: 0 0 8px;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--danger-ink);
  overflow-wrap: anywhere;
}
.ws-confirm div {
  display: flex;
  justify-content: flex-end;
  gap: 6px;
}
.ws-rename,
.ws-create {
  display: flex;
  flex: 1;
  gap: 6px;
  min-width: 0;
  padding: 3px;
}
.ws-rename input,
.ws-create input {
  flex: 1;
  min-width: 0;
  height: 28px;
  padding: 0 8px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  font: inherit;
  background: var(--surface);
  color: var(--ink);
}
@media (pointer: coarse) {
  .ws-search {
    height: 44px;
  }
  .ws-filter,
  .ws-rename input,
  .ws-create input {
    font-size: var(--input-text);
  }
  .ws-more {
    opacity: 1;
    width: 40px;
    height: 40px;
  }
  .ws-row-main,
  .ws-section-toggle {
    min-height: 44px;
  }
  .ws-create input,
  .ws-rename input,
  .ws-btn {
    height: 40px;
  }
  .ws-row,
  .ws-clean {
    --row-height: 44px;
  }
}
</style>
