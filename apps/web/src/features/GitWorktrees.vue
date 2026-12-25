<script setup lang="ts">
import { computed, inject, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { GitBranches } from "@tendly/protocol";
import { ApiError, errorMessage, json, request, workspacePath } from "./api";
import { placeOf } from "./checkout-place";
import { useDelayed } from "./delayed";
import { useGit } from "./git-context";
import { gitViewState } from "./git-view-state";
import { isComposingKey } from "./ime";
import { moveInList } from "./list-keys";
import { isMenuKey, menuEntries, openAt } from "./git-menu";
import { SESSION_ACTIONS } from "./session-actions-context";
import { isRemove } from "./shortcuts";
import { formatBytes } from "./system-format";
import { showToast } from "./toasts";
import { WORKSPACE_GIT } from "./workspace-git";
import {
  cleanupMode,
  cleanupPlan,
  cleanupTally,
  freeable,
  isDirtyRefusal,
  isInspected,
  isLegacy,
  isRunning,
  isRunningRefusal,
  leftText,
  matchesTree,
  reasonTexts,
  STATUS_LABELS,
  TREE_STATUSES,
  treeRows,
  type CleanupListing,
  type CleanupMode,
  type CleanupResult,
  type TreeRow,
} from "./worktree-cleanup";
import { vLeaving } from "./leaving-rows";
import ActionButton from "./ActionButton.vue";
import GitMenu from "./GitMenu.vue";
import Icon from "./Icon.vue";
import LeavingRows from "./LeavingRows.vue";
import ModalDialog from "./ModalDialog.vue";
import ProgressBar from "./ProgressBar.vue";
import SessionBadge from "./SessionBadge.vue";
import Skeleton from "./Skeleton.vue";
import Spinner from "./Spinner.vue";
import { useI18n } from "../i18n";

/**
 * The repository's worktrees: whose each one is, what it takes on disk and
 * whether it can go. Opening and deleting one are on its row; the rest is in
 * its menu, by right-click or "⋯". Cleaning up goes through the server's own
 * rules and never forces; deleting one by hand may, after asking twice.
 */
const { t } = useI18n();
const git = useGit();
const emit = defineEmits<{ count: [count: number] }>();
const sessionActions = inject(SESSION_ACTIONS, null),
  workspaceGit = inject(WORKSPACE_GIT, null);
const place = computed(() => placeOf(git.place()));
const base = computed(() => workspacePath(place.value.workspaceId));
const state = computed(() => gitViewState(git.place()));
const query = computed({
  get: () => state.value.treeQuery ?? "",
  set: value => {
    state.value.treeQuery = value;
  },
});

// ---------------------------------------------------------------- the list
const branches = ref(state.value.trees?.branches),
  cleanup = ref(state.value.trees?.cleanup);
/**
 * A row's height is known once the cleanup listing says whose it is and what
 * can become of it. So the first list waits for both answers, and is drawn
 * once, where it stays; but not for longer than a few seconds.
 */
const listed = ref(!!cleanup.value);
const waited = useDelayed(() => !listed.value, 5000);
const held = computed(() => !listed.value && !waited.value);
const loading = ref(false),
  error = ref(""),
  /** Why the cleanup listing is missing, when the server has one and it failed. */
  unchecked = ref("");
/** The server is from before the cleanup listing. */
const unlisted = ref(false);
/** The cleanup listing is still to come, and its place is held. */
const awaited = computed(() => !cleanup.value && !unlisted.value && !unchecked.value && (held.value || loading.value));
let revision = 0,
  poll: ReturnType<typeof setTimeout> | undefined,
  wait = 0;

async function readCleanup(id: number) {
  try {
    const next = await request<CleanupListing>(`${base.value}/worktrees/cleanup`);
    if (id !== revision) return;
    cleanup.value = next;
    unchecked.value = "";
    // Sizes come as they are measured; asked for less often the longer it takes.
    if (next.measuring) {
      wait = Math.min(10000, wait ? wait * 1.5 : 1500);
      poll = setTimeout(() => void readCleanup(id), wait);
    }
  } catch (cause) {
    if (id !== revision) return;
    // An older server has no such listing: the plain one does.
    if (cause instanceof ApiError && cause.status === 404) {
      cleanup.value = undefined;
      unlisted.value = true;
    } else unchecked.value = errorMessage(cause);
  }
}
async function load() {
  const id = ++revision;
  clearTimeout(poll);
  wait = 0;
  loading.value = true;
  error.value = "";
  const plain = request<GitBranches>(`${base.value}/git/branches`).then(
    next => {
      if (id === revision) branches.value = next;
    },
    cause => {
      if (id === revision) error.value = errorMessage(cause);
    },
  );
  await Promise.all([plain, readCleanup(id)]);
  if (id !== revision) return;
  loading.value = false;
  listed.value = true;
}
watch(
  () => git.place(),
  () => {
    branches.value = state.value.trees?.branches;
    cleanup.value = state.value.trees?.cleanup;
    listed.value = !!cleanup.value;
    unlisted.value = false;
    unchecked.value = "";
    void load();
  },
);
watch([branches, cleanup], ([branches, cleanup]) => {
  state.value.trees = { branches, cleanup };
});
watch(git.revision, () => void load());
onMounted(load);
onBeforeUnmount(() => {
  revision++;
  clearTimeout(poll);
});

const rows = computed(() =>
  treeRows(
    branches.value,
    cleanup.value,
    (sessionActions?.all() ?? []).filter(session => session.workspace_id === place.value.workspaceId),
  ),
);
watch(
  () => rows.value.length,
  count => {
    if (branches.value || cleanup.value) emit("count", count);
  },
);
const counts = computed(() =>
  TREE_STATUSES.map(id => ({ id, count: rows.value.filter(tree => tree.status === id).length })).filter(
    entry => entry.count,
  ),
);
const status = computed({
  get: () => (counts.value.some(entry => entry.id === state.value.treeStatus) ? state.value.treeStatus : undefined),
  set: value => {
    state.value.treeStatus = value;
  },
});
const shown = computed(() =>
  (held.value ? [] : rows.value).filter(
    tree => (!status.value || tree.status === status.value) && matchesTree(tree, query.value),
  ),
);
const name = (tree: TreeRow) => tree.branch || t("Detached HEAD");
/** Its size is still to come. Its place is held; that sizes are being measured is said once, above the list. */
const isMeasuring = (tree: TreeRow) => tree.size === null && !!cleanup.value?.measuring;
const size = (tree: TreeRow) => (tree.size === null ? "—" : formatBytes(tree.size));
/** The end of a path is what tells two apart; the whole of it is in the tooltip. */
const tail = (path: string) => path.split(/[\\/]/).slice(-2).join("/");
const total = computed(() => rows.value.reduce((sum, tree) => sum + (tree.size ?? 0), 0));
const why = (tree: TreeRow) => reasonTexts(tree, t).join(" · ");
const automatic = (tree: TreeRow) =>
  !tree.autoAt || tree.status === "needs_decision"
    ? ""
    : tree.autoAt <= Date.now()
      ? t("Cleaned up by itself soon")
      : t("Cleaned up by itself after {date}", { date: new Date(tree.autoAt).toLocaleDateString() });
/** What is being done to a worktree right now, by its path: its row says so in place of its size. */
const working = ref(new Map<string, string>());
/** What a clean-up under way has come to so far, by path: said in its dialog, and which rows then leave the list. */
const settled = ref(new Map<string, string>());
const treePath = (tree: TreeRow) => tree.path;
const worked = computed(() => [...working.value.keys(), ...settled.value.keys()]);
/** Why this one cannot be deleted from here, if it cannot. */
function blocked(tree: TreeRow): string {
  if (working.value.has(tree.path)) return t("Another Git action is still running.");
  if (isRunning(tree)) return t("A session is running in it. End the session or move it to another branch first.");
  // Until the server says what is in it, there is nothing to confirm.
  if (loading.value && !cleanup.value) return t("Still being checked");
  if (tree.path === place.value.checkout)
    return t("This pane is showing this worktree. Delete it from the workspace's own Git pane.");
  return "";
}

// --------------------------------------------------------------- the rows
const list = ref<HTMLElement>(),
  search = ref<HTMLInputElement>();
/** One row is in the Tab order at a time; the arrows move between rows. */
const active = ref<string>();
const current = computed(() =>
  shown.value.some(tree => tree.path === active.value) ? active.value : shown.value[0]?.path,
);
const rowElements = () =>
  Array.from(list.value?.querySelectorAll<HTMLElement>(".git-tree-row:not([data-leaving])") ?? []);
/** After a row went away under the focus: the one now in its place, else the search. */
async function refocus(index: number) {
  await nextTick();
  const holder = document.activeElement;
  if (holder && holder !== document.body) return;
  const all = rowElements();
  (all[Math.min(index, all.length - 1)] ?? search.value)?.focus();
}
function rowKey(event: KeyboardEvent, tree: TreeRow) {
  // A key pressed on a button in the row is that button's.
  if (event.target !== event.currentTarget) {
    if (isMenuKey(event)) openMenu(event, tree);
    return;
  }
  if (moveInList(event, list.value, ".git-tree-row")) return;
  if (isMenuKey(event)) openMenu(event, tree);
  else if (event.key === "Enter") {
    event.preventDefault();
    openTree(tree);
  } else if (isRemove(event)) {
    event.preventDefault();
    if (!blocked(tree)) void remove(tree);
  }
}
function searchEscape(event: KeyboardEvent) {
  if (!query.value) return;
  event.preventDefault();
  event.stopPropagation();
  query.value = "";
}
/** The worktree's own Git pane: its changes, history and files. */
const openTree = (tree: TreeRow) => workspaceGit?.openGit(place.value.workspaceId, tree.path);
const sessionOf = (id: string) => sessionActions?.session(id);
function openSession(id: string) {
  const session = sessionOf(id);
  if (session) sessionActions?.open(session);
}

const menu = ref<{ x: number; y: number; tree: TreeRow }>();
function openMenu(event: MouseEvent | KeyboardEvent, tree: TreeRow) {
  const at = openAt(event, (event.currentTarget as HTMLElement).closest<HTMLElement>(".git-tree-row"));
  if (!at) return;
  active.value = tree.path;
  menu.value = { ...at, tree };
}
/** Why its build output cannot be cleared now. What else may be in the way, the server checks and says. */
function unclearable(tree: TreeRow): string | false {
  if (isRunning(tree)) return t("A session is running in it");
  if (tree.status === "in_use") return t("Still being worked in");
  return tree.free === 0 && t("No build output to clear");
}
const menuItems = computed(() => {
  const tree = menu.value?.tree;
  if (!tree) return [];
  const { branch, path, sessions } = tree;
  return menuEntries([
    { label: t("Open changes"), icon: "git", run: () => openTree(tree) },
    ...sessions.slice(0, 3).map(session => ({
      label: t("Open session {session}", { session: session.title }),
      icon: "terminal",
      off: !sessionOf(session.id) && t("The session is no longer there"),
      run: () => openSession(session.id),
    })),
    !sessions.length && { label: t("Open session"), icon: "terminal", off: t("No session works here"), run: () => {} },
    {
      label: t("Open directory in the file panel"),
      icon: "folder",
      run: () => workspaceGit?.openFiles(place.value.workspaceId, path),
    },
    !!branch && { label: t("Copy branch name"), icon: "clipboard", run: () => git.copy(branch) },
    { label: t("Copy path"), icon: "clipboard", run: () => git.copy(path) },
    !!branch && { label: t("Rename branch…"), icon: "edit", writes: true, run: () => rename(tree) },
    !!cleanup.value && {
      label: t("Clear build output only…"),
      icon: "archive",
      writes: true,
      off: unclearable(tree),
      run: () => clearOutput(tree),
    },
    "-",
    {
      label: t("Delete worktree…"),
      icon: "trash",
      danger: true,
      writes: true,
      off: blocked(tree),
      run: () => remove(tree),
    },
  ]);
});

// ------------------------------------------------------------- one of them
async function remove(tree: TreeRow) {
  // All of it is asked about `tree` as it is listed now, and sent with its `confirm`.
  const index = shown.value.findIndex(entry => entry.path === tree.path);
  const url = `${base.value}/git/worktrees/remove`;
  const asked = await git.ask({
    title: t("Delete this worktree?"),
    description: [
      `${name(tree)}\n${tree.path}`,
      t("The directory is deleted; the branch stays. Stopped sessions in it move back to the workspace directory."),
      ...(tree.status && tree.status !== "removable" ? [`${t(STATUS_LABELS[tree.status])}: ${why(tree)}`] : []),
      // Git refuses over changed files, but deletes ignored ones without a word.
      ...(tree.ignored.length
        ? [`${t("These files are deleted too, and Git has no copy of them:")}\n${tree.ignored.join("\n")}`]
        : isInspected(tree)
          ? []
          : [t("Files Git ignores, such as .env, are deleted too, and Git has no copy of them.")]),
    ].join("\n\n"),
    confirm: t("Delete worktree"),
    danger: true,
  });
  if (!asked) return;
  const attempt = async (force: boolean) => {
    if (git.busy.value) return undefined;
    working.value.set(tree.path, t("Deleting…"));
    const outcome = await git.run(
      async () => {
        try {
          await request(url, json("POST", { path: tree.path, force, confirm: tree.confirm }));
          return "removed";
        } catch (cause) {
          const message = errorMessage(cause);
          if (!force && isDirtyRefusal(message)) return "dirty";
          if (isRunningRefusal(message))
            throw new Error(t("A session is running in it. End the session or move it to another branch first."));
          throw cause;
        }
      },
      outcome => {
        if (outcome !== "removed") return undefined;
        dropped(new Set([tree.path]));
        return t("Deleted the worktree of {branch}", { branch: name(tree) });
      },
    );
    working.value.delete(tree.path);
    return outcome;
  };
  let outcome = await attempt(false);
  if (outcome === "dirty") {
    const forced = await git.ask({
      title: t("Discard uncommitted changes?"),
      description: [
        `${name(tree)}\n${tree.path}`,
        t("This worktree has changes that were never committed. Deleting it loses them for good."),
      ].join("\n\n"),
      confirm: t("Discard changes and delete"),
      danger: true,
    });
    if (forced) outcome = await attempt(true);
  }
  if (outcome === "removed") void refocus(index);
}
/** Gone from the list at once; the server's own list follows. */
function dropped(paths: Set<string>) {
  if (cleanup.value)
    cleanup.value = { ...cleanup.value, worktrees: cleanup.value.worktrees.filter(tree => !paths.has(tree.path)) };
  if (branches.value)
    branches.value = { ...branches.value, worktrees: branches.value.worktrees.filter(tree => !paths.has(tree.path)) };
}
async function rename(tree: TreeRow) {
  const from = tree.branch;
  if (!from) return;
  const answer = await git.ask({
    title: t("Rename branch"),
    fields: [{ key: "to", label: t("New name for {branch}", { branch: from }), value: from, required: true }],
    confirm: t("Rename"),
  });
  const to = String(answer?.to ?? "").trim();
  if (!to || to === from) return;
  await git.run(
    () => request(`${base.value}/git/branches/rename`, json("POST", { from, to })),
    t("Renamed to {branch}", { branch: to }),
  );
}

// ------------------------------------------------------------- all at once
const plan = computed(() => cleanupPlan(rows.value));
const candidates = computed(() => [...plan.value.worktree, ...plan.value.artifacts, ...plan.value.legacy]);
const chosen = computed(() => candidates.value.filter(tree => picked.value.has(tree.path)));
const groups = computed(() =>
  [
    { key: "worktree", title: t("The whole directory is deleted"), note: "", trees: plan.value.worktree },
    {
      key: "artifacts",
      title: t("Only build output is cleared; the directory stays"),
      note: "",
      trees: plan.value.artifacts,
    },
    {
      key: "legacy",
      title: t("Made by an earlier version"),
      note: t("Never cleaned up by themselves, so none is selected. Pick the ones you are done with."),
      trees: plan.value.legacy,
    },
  ].filter(group => group.trees.length),
);
const allPicked = (trees: TreeRow[]) => trees.every(tree => picked.value.has(tree.path));
function toggleAll(trees: TreeRow[]) {
  const next = new Set(picked.value),
    all = allPicked(trees);
  for (const tree of trees)
    if (all) next.delete(tree.path);
    else next.add(tree.path);
  picked.value = next;
}
const gain = computed(() => freeable(candidates.value));
const gainText = computed(() => {
  const bytes = cleanup.value?.reclaimable_bytes ?? gain.value.bytes;
  if (bytes) return formatBytes(bytes);
  return !cleanup.value || cleanup.value.measuring ? "—" : formatBytes(0);
});
const cleaning = ref(false),
  picked = ref(new Set<string>()),
  /** What the last clean-up left alone although it was asked to. */
  left = ref<{ path: string; name: string; reason: string }[]>([]);
const leftOf = computed(() => new Map(left.value.map(entry => [entry.path, entry.reason])));
/** What the summary says under its figure, and whether that is still to be finished. */
const summing = computed(() => awaited.value || !!cleanup.value?.measuring);
const summary = computed(() => [
  ...(held.value ? [] : [t("Worktrees: {count}", { count: rows.value.length })]),
  ...(!held.value && cleanup.value && (total.value || !cleanup.value.measuring)
    ? [t("{size} on disk", { size: formatBytes(total.value) })]
    : []),
  ...(summing.value ? [t("Measuring…")] : []),
]);
/** How far a clean-up of several has come; `stop` ends it after the one it is on. */
const progress = ref<{ done: number; total: number; stop: boolean }>();
const pickedGain = computed(() => freeable(chosen.value));
/** Something ticked would now lose more, or less, than it did when it was. */
const rescoped = ref(false);
watch(candidates, (now, was) => {
  if (!cleaning.value || git.busy.value) return;
  const modes = new Map(now.map(tree => [tree.path, cleanupMode(tree)]));
  const changed = was.filter(tree => picked.value.has(tree.path) && modes.get(tree.path) !== cleanupMode(tree));
  if (!changed.length) return;
  const next = new Set(picked.value);
  for (const tree of changed) next.delete(tree.path);
  picked.value = next;
  rescoped.value = true;
});
function beginCleanup() {
  rescoped.value = false;
  picked.value = new Set([...plan.value.worktree, ...plan.value.artifacts].map(tree => tree.path));
  left.value = [];
  cleaning.value = true;
}
function toggle(path: string) {
  const next = new Set(picked.value);
  if (!next.delete(path)) next.add(path);
  picked.value = next;
}
async function clean() {
  await cleanUp(chosen.value.map(tree => ({ path: tree.path, mode: cleanupMode(tree) })));
  void refocus(0);
}
async function clearOutput(tree: TreeRow) {
  const asked = await git.ask({
    title: t("Clear the build output?"),
    description: [
      `${name(tree)}\n${tree.path}`,
      t("Dependencies and build results go and can be made again. The directory, your files and the branch stay.") +
        (tree.free ? ` ${t("Frees {size}", { size: formatBytes(tree.free) })}` : ""),
    ].join("\n\n"),
    confirm: t("Clear build output"),
  });
  if (asked) await cleanUp([{ mode: "artifacts", path: tree.path }]);
}
/**
 * Asks the server to clean up, which checks each one again, and says what came
 * of it. One worktree at a time: how far it is shows, it can be stopped, and
 * there may be more of them than one request takes.
 */
async function cleanUp(jobs: { mode: CleanupMode; path: string }[]) {
  if (git.busy.value || !jobs.length) return;
  left.value = [];
  settled.value.clear();
  const names = new Map(rows.value.map(tree => [tree.path, name(tree)])),
    ignored = new Map(rows.value.map(tree => [tree.path, tree.ignored]));
  const url = `${base.value}/worktrees/cleanup`;
  const results: (CleanupResult & { mode: CleanupMode })[] = [];
  let answered = 0,
    failed = 0,
    failure: unknown;
  progress.value = { done: 0, total: jobs.length, stop: false };
  await git.run(async () => {
    for (const { path, mode } of jobs) {
      if (progress.value?.stop) break;
      working.value.set(path, t("Cleaning up…"));
      try {
        const answer = await request<{ results: CleanupResult[] }>(url, json("POST", { paths: [path], mode }));
        results.push(...answer.results.map(result => ({ ...result, mode })));
        answered++;
        for (const result of answer.results)
          settled.value.set(
            result.path,
            result.outcome === "skipped" ? t("Left alone") : result.outcome === "removed" ? t("Deleted") : t("Cleared"),
          );
      } catch (cause) {
        // The rest is not tried: the server may be gone, and this one's outcome is not known.
        failed++;
        failure = cause;
        break;
      } finally {
        working.value.delete(path);
      }
      if (progress.value) progress.value.done++;
    }
    // Before the list is read again, so none of these comes back for a moment.
    dropped(new Set(results.filter(result => result.outcome === "removed").map(result => result.path)));
    if (failed) throw failure;
  });
  settled.value.clear();
  progress.value = undefined;
  cleaning.value = false;
  // Some may be done although a later one failed: what happened is said either way.
  const count = (outcome: CleanupResult["outcome"]) => results.filter(result => result.outcome === outcome).length;
  const removed = count("removed"),
    cleared = count("artifacts_removed"),
    skipped = count("skipped");
  left.value = results.flatMap(result => {
    const reason = leftText(result, result.mode, ignored.get(result.path), t);
    return reason ? [{ path: result.path, name: names.get(result.path) ?? result.path, reason }] : [];
  });
  const tally = cleanupTally(jobs.length, answered, failed, t);
  const parts = [
    ...tally,
    ...(removed ? [t("Worktrees deleted: {count}", { count: removed })] : []),
    ...(cleared ? [t("Build output cleared: {count}", { count: cleared })] : []),
    ...(skipped ? [t("Left alone: {count}", { count: skipped })] : []),
  ];
  const freed = results.reduce((sum, result) => sum + (result.freed_bytes ?? 0), 0);
  if (freed) parts.push(t("Freed {size}", { size: formatBytes(freed) }));
  if (parts.length) showToast(parts.join(" · "), { tone: left.value.length || tally.length ? "warn" : "success" });
}
</script>

<template>
  <div class="git-trees">
    <div class="git-trees-head">
      <div v-if="cleanup || awaited || unchecked" class="git-trees-free">
        <span class="git-trees-sum">
          <strong>{{ t("{size} can be freed", { size: gainText }) }}</strong>
          <small>{{ summary.join(" · ") }}<Spinner v-if="summing" :size="10" /></small>
        </span>
        <button
          type="button"
          class="small-button primary"
          :disabled="git.busy.value || held || !candidates.length"
          @click="beginCleanup"
        >
          <Icon name="trash" :size="14" />{{ t("Clean up what is safe…") }}
        </button>
      </div>
      <div class="git-trees-filter">
        <label class="git-search field-box"
          ><Icon name="search" :size="14" /><input
            ref="search"
            v-model="query"
            :placeholder="t('Search branch, ticket or session…')"
            :aria-label="t('Search worktrees')"
            spellcheck="false"
            autocomplete="off"
            @keydown.esc="isComposingKey($event) || searchEscape($event)"
        /></label>
        <div
          v-if="!held && counts.length > 1"
          class="git-tree-statuses"
          role="group"
          :aria-label="t('Filter by status')"
        >
          <button type="button" :aria-pressed="!status" @click="status = undefined">
            {{ t("All") }}<span>{{ rows.length }}</span>
          </button>
          <button
            v-for="entry in counts"
            :key="entry.id"
            type="button"
            :aria-pressed="status === entry.id"
            @click="status = status === entry.id ? undefined : entry.id"
          >
            {{ t(STATUS_LABELS[entry.id]) }}<span>{{ entry.count }}</span>
          </button>
        </div>
      </div>
    </div>
    <div v-if="error && !rows.length" class="inline-error" role="alert">{{ error }}</div>
    <div v-else-if="unchecked" class="inline-notice" role="status">
      {{ t("Could not check what can be cleaned up: {reason}", { reason: unchecked }) }}
    </div>
    <div v-if="left.length" class="inline-notice git-trees-left" role="status">
      <div>
        <strong>{{ t("Not cleaned up in full: {count}", { count: left.length }) }}</strong>
        <ul>
          <li v-for="entry in left" :key="entry.path">{{ entry.name }} · {{ entry.reason }}</li>
        </ul>
      </div>
      <button type="button" class="icon-button" :aria-label="t('Dismiss')" @click="left = []">
        <Icon name="close" :size="14" />
      </button>
    </div>
    <div ref="list" class="git-tree-list" role="list" :aria-label="t('Worktrees')">
      <LeavingRows :rows="shown" :row-key="treePath" :busy="worked" v-slot="{ row: tree, leaving }"
        ><div
          v-leaving="leaving"
          role="listitem"
          :class="['git-tree-row', 'git-row', { 'has-menu': menu?.tree.path === tree.path }]"
          :tabindex="current === tree.path ? 0 : -1"
          :aria-label="name(tree)"
          :aria-busy="working.has(tree.path) || undefined"
          @focusin="active = tree.path"
          @keydown="rowKey($event, tree)"
          @contextmenu="openMenu($event, tree)"
        >
          <Icon name="branch" :size="16" class="git-tree-icon" />
          <div class="git-tree-main">
            <div class="git-tree-title">
              <strong :title="name(tree)">{{ name(tree) }}</strong>
              <span v-if="tree.status" :class="['git-tree-status', tree.status]">{{
                t(STATUS_LABELS[tree.status])
              }}</span>
            </div>
            <div v-if="tree.ticket" class="git-tree-owner" :title="`${tree.ticket.key} · ${tree.ticket.title}`">
              <b>{{ tree.ticket.key }}</b> {{ tree.ticket.title }}
            </div>
            <div v-else-if="!tree.sessions.length" class="git-tree-owner path" :title="tree.path">
              {{ tail(tree.path) }}
            </div>
            <button
              v-for="session in tree.sessions.slice(0, 2)"
              :key="session.id"
              type="button"
              class="git-tree-session"
              :tabindex="current === tree.path ? 0 : -1"
              :disabled="!sessionOf(session.id)"
              :title="t('Open {session}', { session: session.title })"
              @click="openSession(session.id)"
            >
              <SessionBadge v-if="sessionOf(session.id)" inline :session="sessionOf(session.id)!" /><span>{{
                session.title
              }}</span
              ><small v-if="session.running">{{ t("Running now") }}</small>
            </button>
            <small v-if="tree.sessions.length > 2" class="git-tree-why">{{
              t("and {count} more sessions", { count: tree.sessions.length - 2 })
            }}</small>
            <small
              v-if="tree.status"
              class="git-tree-why"
              :title="[why(tree), automatic(tree)].filter(Boolean).join(' · ')"
              >{{ why(tree) }}<template v-if="automatic(tree)"> · {{ automatic(tree) }}</template></small
            >
            <small v-else-if="awaited" class="git-tree-why" aria-hidden="true">&nbsp;</small>
            <small v-if="leftOf.get(tree.path)" class="git-tree-kept">{{
              t("Not cleaned up: {reason}", { reason: leftOf.get(tree.path)! })
            }}</small>
          </div>
          <span v-if="working.has(tree.path)" class="git-tree-size busy" role="status"
            ><Spinner :size="11" />{{ working.get(tree.path) }}</span
          >
          <span v-else-if="cleanup" class="git-tree-size"
            ><i v-if="isMeasuring(tree)" class="git-tree-unmeasured" aria-hidden="true" /><template v-else>{{
              size(tree)
            }}</template></span
          >
          <button
            type="button"
            class="icon-button git-tree-more"
            :tabindex="current === tree.path ? 0 : -1"
            :aria-label="t('More actions for {name}', { name: name(tree) })"
            :title="t('More actions')"
            aria-haspopup="menu"
            @click="openMenu($event, tree)"
          >
            <Icon name="more" :size="16" />
          </button>
          <span class="git-row-quick">
            <button
              type="button"
              class="icon-button hover-only"
              :tabindex="current === tree.path ? 0 : -1"
              :title="t('Open the changes in this worktree')"
              :aria-label="t('Open {name}', { name: name(tree) })"
              @click="openTree(tree)"
            >
              <Icon name="git" :size="14" />
            </button>
            <button
              type="button"
              class="icon-button danger hover-only"
              :tabindex="current === tree.path ? 0 : -1"
              :disabled="git.busy.value || !!blocked(tree)"
              :title="blocked(tree) || t('Delete this worktree')"
              :aria-label="t('Delete {name}', { name: name(tree) })"
              @click="remove(tree)"
            >
              <Icon name="trash" :size="14" />
            </button>
          </span></div
      ></LeavingRows>
      <Skeleton v-if="held || (loading && !rows.length)" kind="rows" :count="5" />
      <div v-else-if="!rows.length && !error" class="pane-empty">
        <span class="empty-icon"><Icon name="branch" :size="24" /></span>
        <h3>{{ t("No worktrees") }}</h3>
        <p>{{ t("A session or ticket that works on a branch of its own gets a directory here.") }}</p>
      </div>
      <div v-else-if="!shown.length && rows.length" class="pane-empty">
        <p>{{ t("No worktree matches.") }}</p>
        <button
          type="button"
          class="small-button"
          @click="
            query = '';
            status = undefined;
            search?.focus();
          "
        >
          {{ t("Show all") }}
        </button>
      </div>
    </div>

    <GitMenu
      v-if="menu"
      :x="menu.x"
      :y="menu.y"
      :label="name(menu.tree)"
      :items="menuItems"
      :busy="git.busy.value"
      @close="menu = undefined"
    />

    <ModalDialog
      v-if="cleaning"
      :title="t('Clean up worktrees')"
      wide
      :closable="!git.busy.value"
      @close="cleaning = false"
    >
      <div class="git-clean">
        <p class="form-description">
          {{ t("Branches always stay. Each one is checked again first, and anything not safe by then is left alone.") }}
        </p>
        <p v-if="rescoped" class="inline-notice" role="alert">
          {{
            t(
              "Some of what you ticked would now be deleted differently, so it is no longer ticked. Check the list and confirm again.",
            )
          }}
        </p>
        <section v-for="group in groups" :key="group.key" :data-group="group.key">
          <h3>
            {{ group.title }} <span>{{ group.trees.length }}</span><button
              type="button"
              class="text-button"
              :disabled="git.busy.value"
              @click="toggleAll(group.trees)"
            >
              {{ allPicked(group.trees) ? t("Select none") : t("Select all") }}
            </button>
          </h3>
          <p v-if="group.note" class="form-description">{{ group.note }}</p>
          <label v-for="tree in group.trees" :key="tree.path" class="git-clean-row">
            <input
              type="checkbox"
              :checked="picked.has(tree.path)"
              :disabled="git.busy.value"
              @change="toggle(tree.path)"
            />
            <span class="git-clean-name">
              <span :title="name(tree)">{{ name(tree) }}</span>
              <small v-if="tree.ticket" :title="tree.ticket.title"
                >{{ tree.ticket.key }} · {{ tree.ticket.title }}</small
              >
            </span>
            <small v-if="working.has(tree.path)" class="busy"><Spinner :size="11" />{{ working.get(tree.path) }}</small>
            <small v-else-if="settled.has(tree.path)" class="settled">{{ settled.get(tree.path) }}</small>
            <small v-else
              ><template v-if="group.key === 'legacy'"
                >{{ cleanupMode(tree) === "worktree" ? t("Whole directory") : t("Build output only") }} · </template
              >{{ tree.free === null ? "—" : formatBytes(tree.free) }}</small
            >
          </label>
        </section>
        <details v-if="plan.skipped.length">
          <summary>{{ t("Left alone: {count}", { count: plan.skipped.length }) }}</summary>
          <div v-for="tree in plan.skipped" :key="tree.path" class="git-clean-row">
            <span class="git-clean-name">
              <span :title="name(tree)">{{ name(tree) }}</span>
              <small>{{ why(tree) }}</small>
            </span>
          </div>
        </details>
      </div>
      <div class="dialog-actions git-clean-actions">
        <span v-if="progress" class="git-clean-gain" role="status"
          >{{
            t("Cleaning up {done} of {total}", {
              done: Math.min(progress.done + 1, progress.total),
              total: progress.total,
            })
          }}<ProgressBar :value="(progress.done / progress.total) * 100"
        /></span>
        <span v-else class="git-clean-gain"
          >{{ t("Selected: {count}", { count: chosen.length }) }}
          <template v-if="pickedGain.bytes">
            · {{ t("Frees {size}", { size: formatBytes(pickedGain.bytes) }) }}</template
          >
          <template v-if="pickedGain.measuring"> · {{ t("Measuring…") }}</template></span
        >
        <button
          v-if="progress"
          type="button"
          class="secondary-button"
          :disabled="progress.stop"
          @click="progress.stop = true"
        >
          {{ progress.stop ? t("Stopping…") : t("Stop after this one") }}
        </button>
        <button v-else type="button" class="secondary-button" data-cancel @click="cleaning = false">
          {{ t("Cancel") }}
        </button>
        <ActionButton
          class="primary-button danger"
          :busy="git.busy.value"
          :busy-label="t('Cleaning up…')"
          :disabled="!chosen.length"
          @click="clean"
        >
          {{ t("Clean up") }}
        </ActionButton>
      </div>
    </ModalDialog>
  </div>
</template>

<style>
.git-trees {
  display: flex;
  flex: 1;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
}
.git-trees-head {
  display: flex;
  flex-direction: column;
  flex-shrink: 0;
  gap: var(--space-3);
  padding: var(--space-3) var(--space-4);
  border-bottom: 1px solid var(--fill);
}
.git-trees-free {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
}
.git-trees-free > button {
  flex: none;
  min-height: 32px;
  padding: 0 12px;
}
.git-trees-sum {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}
.git-trees-sum strong {
  font-size: var(--text-base);
  font-weight: 600;
  color: var(--ink);
}
.git-trees-sum small {
  font-size: var(--text-xs);
  color: var(--muted);
}
.git-trees-filter {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-2) var(--space-3);
}
.git-trees-filter .git-search {
  flex: 1 1 220px;
  max-width: 360px;
}
.git-tree-statuses {
  display: flex;
  gap: 2px;
  min-width: 0;
  overflow-x: auto;
  scrollbar-width: none;
}
.git-tree-statuses button {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 6px;
  min-height: 28px;
  padding: 0 10px;
  border: 0;
  border-radius: var(--radius-full);
  background: none;
  color: var(--muted);
  font-size: var(--text-xs);
  cursor: pointer;
}
.git-tree-statuses button:hover {
  color: var(--ink);
  background: var(--fill);
}
.git-tree-statuses button[aria-pressed="true"] {
  color: var(--ink);
  background: var(--selected);
  font-weight: 600;
}
.git-tree-statuses span {
  font-weight: 400;
  color: var(--muted);
}
.git-trees-left {
  display: flex;
  align-items: flex-start;
  gap: var(--space-2);
}
.git-trees-left > div {
  flex: 1;
  min-width: 0;
  max-height: 140px;
  overflow: auto;
}
.git-trees-left ul {
  margin: 4px 0 0;
  padding-left: 18px;
}
.git-tree-list {
  display: flex;
  flex: 1;
  flex-direction: column;
  min-height: 0;
  padding: var(--space-2);
  overflow: auto;
}
.git-tree-row {
  display: grid;
  grid-template-columns: 16px minmax(0, 1fr) auto auto;
  flex-shrink: 0;
  align-items: start;
  column-gap: var(--space-3);
  padding: var(--space-3) var(--space-2);
  border-radius: var(--radius-md);
  /* A long list lays out only what is on screen. */
  content-visibility: auto;
  contain-intrinsic-size: auto 78px;
}
.git-tree-row:hover,
.git-tree-row.has-menu {
  background: var(--fill);
}
.git-tree-row:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: -2px;
}
.git-tree-icon {
  margin-top: 2px;
  color: var(--muted);
}
.git-tree-main {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 4px;
  min-width: 0;
}
.git-tree-title {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  max-width: 100%;
  min-width: 0;
}
.git-tree-title strong {
  min-width: 0;
  overflow: hidden;
  font-size: var(--text-sm);
  font-weight: 600;
  line-height: 20px;
  color: var(--ink);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-tree-status {
  flex: none;
  padding: 0 7px;
  border-radius: var(--radius-full);
  background: var(--fill);
  font-size: var(--text-xs);
  line-height: 18px;
  color: var(--ink-soft);
}
.git-tree-row:hover .git-tree-status:not(.needs_decision, .removable) {
  background: var(--fill-hover);
}
.git-tree-status.removable {
  background: var(--ok-soft);
  color: var(--ok-ink);
}
.git-tree-status.needs_decision {
  background: var(--warn-soft);
  color: var(--warn-ink);
}
.git-tree-kept {
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--warn-ink);
  overflow-wrap: anywhere;
}
.git-tree-owner,
.git-tree-why {
  max-width: 100%;
  overflow: hidden;
  font-size: var(--text-xs);
  line-height: 18px;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-tree-owner {
  color: var(--ink-soft);
}
.git-tree-owner b {
  font-weight: 600;
}
.git-tree-owner.path {
  font-family: var(--mono);
  color: var(--muted);
}
.git-tree-why {
  color: var(--muted);
}
.git-tree-session {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
  min-height: 20px;
  padding: 0;
  border: 0;
  background: none;
  font-size: var(--text-xs);
  color: var(--accent-ink);
  cursor: pointer;
}
.git-tree-session span {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-tree-session small {
  flex: none;
  color: var(--muted);
}
.git-tree-session:hover:not(:disabled) span {
  text-decoration: underline;
}
.git-tree-session:disabled {
  color: var(--ink-soft);
  cursor: default;
}
.git-tree-size {
  min-width: 64px;
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
  line-height: 28px;
  color: var(--ink-soft);
  text-align: right;
}
/* Where a size will be, once it is measured. */
.git-tree-unmeasured {
  display: inline-block;
  width: 44px;
  height: 8px;
  border-radius: var(--radius-xs);
  background: color-mix(in srgb, var(--ink) 9%, transparent);
  vertical-align: middle;
}
.git-trees .busy,
.git-clean .busy {
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
  gap: 5px;
  white-space: nowrap;
}
.git-trees-sum .spinner {
  margin-left: 6px;
  vertical-align: -1px;
}
.git-tree-more {
  width: 28px;
  height: 28px;
  color: var(--muted);
}
.git-tree-row > .git-row-quick {
  top: var(--space-3);
  right: calc(28px + 64px + var(--space-3) * 2 + var(--space-2));
  transform: none;
}
/* Narrow: the size and the actions take a line of their own under the text. */
@container git (max-width: 620px) {
  .git-tree-row {
    grid-template-columns: 16px minmax(0, 1fr) auto;
    row-gap: 4px;
  }
  .git-tree-size {
    grid-column: 2;
    grid-row: 2;
    line-height: 18px;
    text-align: left;
  }
  .git-tree-more {
    grid-column: 3;
    grid-row: 1;
  }
  .git-tree-row > .git-row-quick {
    right: calc(28px + var(--space-3) + var(--space-2));
  }
  .git-trees-filter .git-search {
    flex-basis: 100%;
    max-width: none;
  }
}
.git-pane.is-phone .git-tree-title strong {
  font-size: var(--text-base);
}
.git-pane.is-phone .git-tree-owner:not(.path),
.git-pane.is-phone .git-tree-why {
  white-space: normal;
}
.git-pane.is-phone .git-tree-statuses button {
  min-height: 40px;
}
.git-pane.is-phone .git-tree-session {
  min-height: 32px;
}
.git-clean {
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
}
.git-clean h3 {
  margin: 0 0 var(--space-1);
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--ink);
}
.git-clean h3 .text-button {
  margin-left: var(--space-2);
  font-size: var(--text-xs);
  font-weight: 400;
}
.git-clean h3 span {
  font-weight: 400;
  color: var(--muted);
}
.git-clean-row {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  min-height: 36px;
  padding: 4px 0;
  font-size: var(--text-sm);
}
label.git-clean-row {
  cursor: pointer;
}
.git-clean-row input {
  flex: none;
  width: 16px;
  height: 16px;
  margin: 0;
  accent-color: var(--accent);
}
.git-clean-name {
  display: flex;
  flex: 1;
  flex-direction: column;
  min-width: 0;
}
.git-clean-name > * {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-clean-row small {
  font-size: var(--text-xs);
  color: var(--muted);
}
.git-clean-row small.settled {
  color: var(--ink-soft);
}
.git-clean summary {
  font-size: var(--text-sm);
  color: var(--ink-soft);
  cursor: pointer;
}
/* The list scrolls; the buttons under it stay in view. */
.dialog-content:has(> .git-clean) {
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.dialog-content > .git-clean {
  min-height: 0;
  overflow: auto;
}
.git-clean > * {
  flex-shrink: 0;
}
.git-clean-actions {
  flex-shrink: 0;
  margin-top: 0;
  padding-top: var(--space-3);
}
.git-clean-gain {
  flex: 1;
  font-size: var(--text-xs);
  color: var(--muted);
}
@media (hover: none), (pointer: coarse) {
  .git-trees-free > button {
    min-height: 40px;
  }
  .git-tree-more {
    width: 40px;
    height: 40px;
    margin: -8px -4px 0 0;
  }
  .git-tree-row > .git-row-quick {
    display: none;
  }
  .git-clean-row {
    min-height: 44px;
  }
}
@media (max-width: 760px) {
  .git-tree-statuses button {
    min-height: 40px;
  }
}
@media (max-width: 760px) {
  .git-clean h3 .text-button {
    min-height: 40px;
  }
}
</style>
