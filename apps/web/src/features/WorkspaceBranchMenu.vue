<script setup lang="ts">
import { computed, inject, nextTick, onBeforeUnmount, ref } from "vue";
import type {
  GitBranches,
  GitCleanup,
  GitCleanupCandidate,
  GitCleanupOutcome,
  GitOutcome,
  GitRef,
} from "@tendly/protocol";
import { ApiError, errorMessage, json, refusal, request, workspacePath } from "./api";
import { claimPrune } from "./branch-prune";
import { relativeTime } from "./git-model";
import { copyText } from "./clipboard";
import { vConfirmBar } from "./confirm-bar";
import { gitViewState } from "./git-view-state";
import { isComposingKey } from "./ime";
import { isMenuKey, menuEntries, openAt } from "./git-menu";
import { showToast } from "./toasts";
import { WORKSPACE_GIT } from "./workspace-git";
import GitMenu from "./GitMenu.vue";
import Icon from "./Icon.vue";
import Skeleton from "./Skeleton.vue";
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
 * switches to; and those whose work is already on the base branch (merged,
 * squashed or rebased) or whose upstream is gone, which can be cleaned up.
 * Everything else about a branch (merge, rebase, rename, delete) is in its
 * row's menu, by right-click or "⋯". A remote branch checks out as a local
 * branch that tracks it. Worktrees have a view of their own in the Git pane;
 * here is only the way to it. A session on a branch of its own moves from its
 * own chip instead.
 */
type Repo = GitBranches;
const props = defineProps<{ workspaceId: string; branch?: string | null; compact?: boolean }>();
const emit = defineEmits<{ switched: []; changed: [] }>();
const { t } = useI18n();
const open = ref(false),
  busy = ref(false),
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
const menu = ref<{ kind: "branch" | "remote" | "detached"; key: string; x: number; y: number }>();
const renaming = ref(""),
  renameTo = ref("");
const confirming = ref<{ kind: "delete" | "remote"; key: string; force: boolean }>();

const workspaceGit = inject(WORKSPACE_GIT, null);
const cleanup = ref<GitCleanup>();
const creating = ref(false),
  showAll = ref(false),
  sweeping = ref(false);
const sweepSkipped = ref<Array<{ name: string; reason?: string }>>([]);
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
const recent = computed(() =>
  ordered.value.filter(
    name => name !== repo.value?.current && !treeOf(name) && !candidates.value.has(name) && matches(name),
  ),
);
const RECENT_LIMIT = 8;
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
const cleanable = computed(() => (cleanup.value?.branches ?? []).filter(entry => matches(entry.name)));
/** What one press cleans up: only work found on the base, never a branch whose upstream is merely gone. */
const merged = computed(() => (cleanup.value?.branches ?? []).filter(entry => entry.reason !== "gone"));
/** The menu top to bottom; a group with nothing in it is left out. */
const groups = computed(() => {
  const current = repo.value?.current;
  return [
    { key: "current", names: current && matches(current) ? [current] : [] },
    { key: "recent", names: recentShown.value },
    { key: "clean", names: cleanable.value.map(entry => entry.name) },
  ].filter(group => group.names.length);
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
  const view = gitViewState(props.workspaceId);
  view.view = "worktrees";
  view.treeQuery = query;
  view.treeStatus = undefined;
  close();
  workspaceGit?.openGit(props.workspaceId);
}
/** `origin/feature/x` checks out as `feature/x`. */
const localFor = (remote: string) => remote.slice(remote.indexOf("/") + 1);
const remoteOf = (remote: string) => remote.slice(0, remote.indexOf("/"));
const track = (entry?: GitRef) =>
  entry ? [entry.ahead ? `↑${entry.ahead}` : "", entry.behind ? `↓${entry.behind}` : ""].filter(Boolean).join(" ") : "";
/** Git checks a branch out in one place at a time; one a worktree holds cannot come here. */
const heldElsewhere = (name: string) => worktrees.value.some(tree => tree.branch === name);
async function load() {
  void loadCleanup();
  try {
    repo.value = await request<Repo>(`${workspacePath(props.workspaceId)}/git/branches`);
    await nextTick();
    position();
  } catch (cause) {
    error.value = errorMessage(cause);
  }
}
/** Read apart from the list, since it runs a few Git commands per branch; the list shows without it. */
async function loadCleanup() {
  try {
    cleanup.value = await request<GitCleanup>(`${workspacePath(props.workspaceId)}/git/branches/cleanup`);
  } catch {
    cleanup.value = undefined;
  }
}
/** Deletes every branch found on the base, and a clean worktree holding one;
 * the server checks each again and says why it left any. */
async function sweep() {
  if (busy.value) return;
  busy.value = true;
  error.value = "";
  note.value = "";
  sweepSkipped.value = [];
  try {
    const outcome = await request<GitCleanupOutcome>(
      `${workspacePath(props.workspaceId)}/git/branches/cleanup`,
      json("POST", { branches: merged.value.map(entry => entry.name) }),
    );
    repo.value = outcome.branches;
    sweeping.value = false;
    const removed = outcome.results.filter(result => result.removed).length;
    sweepSkipped.value = outcome.results.filter(result => !result.removed);
    note.value = t(removed === 1 ? "Cleaned up {count} branch" : "Cleaned up {count} branches", { count: removed });
    emit("changed");
    await loadCleanup();
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = false;
  }
}
/** A background `fetch --prune` on open so branches deleted on the remote stop
 * lingering, then a reload to show it -- throttled per workspace, and silent:
 * offline, no remote or a declined credential just leaves the cached list. */
async function prune() {
  if (!claimPrune(prunedAt, props.workspaceId, Date.now())) return;
  try {
    await request(`${workspacePath(props.workspaceId)}/git/fetch`, json("POST", {}));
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
  resetRow();
  filter.value = "";
  creating.value = false;
  showAll.value = false;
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
  open.value = false;
  menu.value = undefined;
  resetRow();
  document.removeEventListener("pointerdown", outside, true);
}
function resetRow() {
  renaming.value = "";
  confirming.value = undefined;
  blocking.value = undefined;
  sweeping.value = false;
  sweepSkipped.value = [];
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
/** Closes the open question or form and hands the focus back to its row. */
function dismiss() {
  const key = renaming.value || confirming.value?.key;
  resetRow();
  void nextTick(() => {
    const row = Array.from(panel.value?.querySelectorAll<HTMLElement>("[data-ref]") ?? []).find(
      element => element.dataset.ref === key,
    );
    (row ?? search.value)?.focus();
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
  busy.value = true;
  error.value = "";
  try {
    const result = await work();
    if (result && typeof result === "object" && "branches" in result) repo.value = result as Repo;
    else await load();
    resetRow();
    after?.();
    emit("changed");
    return true;
  } catch (cause) {
    error.value = errorMessage(cause);
    return false;
  } finally {
    busy.value = false;
  }
}
/** Sessions in the workspace directory that a switch would change the files under. */
const blocking = ref<{ branch: string; create: boolean; start?: string; titles: string[] }>();
async function switchTo(branch: string, create = false, stopSessions = false, start?: string) {
  branch = branch.trim();
  if (!branch || branch === repo.value?.current || heldElsewhere(branch) || busy.value) return;
  busy.value = true;
  error.value = "";
  try {
    await request(
      `${workspacePath(props.workspaceId)}/git/switch`,
      json("POST", { branch, create, stop_sessions: stopSessions, ...(start ? { start_point: start } : {}) }),
    );
    blocking.value = undefined;
    created.value = "";
    close();
    emit("switched");
    emit("changed");
  } catch (cause) {
    const titles = cause instanceof ApiError && cause.status === 409 && !stopSessions ? await runningHere() : [];
    if (titles.length) blocking.value = { branch, create, start, titles };
    else error.value = errorMessage(cause);
  } finally {
    busy.value = false;
  }
}
async function runningHere() {
  try {
    const sessions = await request<Array<{ title: string; status: string; checkout_path?: string | null }>>(
      `/sessions?workspace_id=${encodeURIComponent(props.workspaceId)}`,
    );
    return sessions
      .filter(session => !session.checkout_path && ["running", "starting", "waiting"].includes(session.status))
      .map(session => session.title);
  } catch {
    return [];
  }
}
/** A remote branch: its local branch if there is one, else a new one tracking it. */
function checkoutRemote(name: string) {
  const local = localFor(name);
  if (repo.value?.branches.includes(local)) void switchTo(local);
  else void switchTo(local, true, false, name);
}
/** Merge a branch into the current one, or rebase the current one onto it. */
async function integrate(kind: "merge" | "rebase", rev: string) {
  if (busy.value) return;
  busy.value = true;
  error.value = "";
  note.value = "";
  try {
    const outcome = await request<GitOutcome>(`${workspacePath(props.workspaceId)}/git/${kind}`, json("POST", { rev }));
    note.value = outcome.conflicts
      ? t("Stopped on conflicts. Resolve them under Changes in the Git pane, then continue.")
      : t(kind === "merge" ? "Merged {branch}" : "Rebased onto {branch}", { branch: rev });
    emit("changed");
    await load();
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = false;
  }
}
function openMenu(event: MouseEvent | KeyboardEvent, kind: "branch" | "remote" | "detached", key: string) {
  const row = (event.currentTarget as HTMLElement).closest(".ws-row")?.querySelector<HTMLElement>("[data-ref]");
  const at = openAt(event, row);
  if (!at) return;
  resetRow();
  menu.value = { ...at, kind, key };
}
const menuItems = computed(() => {
  const target = menu.value,
    current = repo.value?.current;
  if (!target) return [];
  const { kind, key } = target,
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
            run: () => switchTo(key),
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
      !heldKeys.value.has(key) && { label: t("Rename…"), icon: "edit", writes: true, run: () => beginRename(key) },
    "-",
    kind === "branch" && {
      label: t("Delete branch…"),
      icon: "trash",
      danger: true,
      writes: true,
      off: (isCurrent || !!tree) && t("A branch that is checked out cannot be deleted"),
      run: () => (confirming.value = { kind: "delete", key, force: false }),
    },
    kind === "remote" && {
      label: t("Delete from remote…"),
      icon: "trash",
      danger: true,
      writes: true,
      run: () => (confirming.value = { kind: "remote", key, force: false }),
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
function beginRename(name: string) {
  renaming.value = name;
  renameTo.value = name;
}
async function rename() {
  const from = renaming.value,
    to = renameTo.value.trim();
  if (!to || to === from) {
    dismiss();
    return;
  }
  await run(
    () => request(`${workspacePath(props.workspaceId)}/git/branches/rename`, json("POST", { from, to })),
    () => {
      if (from === repo.value?.current || from === props.branch) emit("switched");
    },
  );
}
/** Deleting asks first; if Git refuses because the commits are merged nowhere
 * else, that is said and the second press is the forced one. */
async function confirm() {
  const target = confirming.value;
  if (!target) return;
  busy.value = true;
  error.value = "";
  if (target.kind === "remote") {
    try {
      await request(
        `${workspacePath(props.workspaceId)}/git/push`,
        json("POST", { remote: remoteOf(target.key), branch: localFor(target.key), delete: true }),
      );
      resetRow();
      await load();
      emit("changed");
    } catch (cause) {
      error.value = errorMessage(cause);
    } finally {
      busy.value = false;
    }
    return;
  }
  try {
    repo.value = await request<Repo>(
      `${workspacePath(props.workspaceId)}/git/branches/delete`,
      json("POST", { branch: target.key, force: target.force }),
    );
    resetRow();
    emit("changed");
  } catch (cause) {
    const reason = errorMessage(cause);
    if (!target.force && /not fully merged/i.test(reason)) confirming.value = { ...target, force: true };
    else error.value = reason;
  } finally {
    busy.value = false;
  }
}
onBeforeUnmount(close);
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
      :style="place"
      role="dialog"
      :aria-label="t('Switch the workspace branch')"
      @keydown.esc.stop="isComposingKey($event) || escape()"
    >
      <header
        class="ws-head"
        :title="t('Switches the directory every session here shares. A session in its own worktree is not affected.')"
      >
        {{ t("Workspace directory branch") }}
      </header>
      <label class="ws-search"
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
      <div v-else-if="note" class="ws-branch-ok" role="status">
        {{ note }}
        <ul v-if="sweepSkipped.length">
          <li v-for="skip in sweepSkipped" :key="skip.name">
            <b>{{ skip.name }}</b> · {{ t(refusal(skip.reason ?? "")) }}
          </li>
        </ul>
      </div>
      <div v-if="blocking" v-confirm-bar class="ws-confirm ws-blocking" role="alertdialog">
        <p>
          {{ t("Switching to {branch} changes the files under these running sessions:", { branch: blocking.branch }) }}
        </p>
        <ul>
          <li v-for="(title, index) in blocking.titles" :key="index" :title="title">{{ title }}</li>
        </ul>
        <p class="ws-branch-note">
          {{ t("End them and switch, or move a session to its own branch from its branch chip.") }}
        </p>
        <div>
          <button type="button" class="ws-btn quiet" data-cancel :disabled="busy" @click="dismiss">
            {{ t("Cancel") }}</button><button
            type="button"
            class="ws-btn danger solid"
            :disabled="busy"
            @click="switchTo(blocking.branch, blocking.create, true, blocking.start)"
          >
            {{ t("End them and switch") }}
          </button>
        </div>
      </div>
      <Skeleton v-if="!repo && !error" kind="rows" :count="4" />
      <template v-else-if="repo">
        <template v-for="group in groups" :key="group.key">
          <div v-if="group.key === 'clean'" class="ws-group-head">
            <span :title="cleanup?.base ? t('Their work is already on {branch}', { branch: cleanup.base }) : undefined"
              >{{ t("Can be cleaned up") }} · {{ cleanable.length }}</span
            >
            <button
              v-if="merged.length"
              type="button"
              class="ws-btn quiet ws-sweep"
              :disabled="busy"
              @click="
                resetRow();
                sweeping = true;
              "
            >
              {{ t("Clean up merged") }}
            </button>
          </div>
          <div v-else-if="group.key === 'recent'" class="ws-group-head">
            <span>{{ t("Recent") }}</span>
          </div>
          <div v-if="group.key === 'clean' && sweeping" v-confirm-bar class="ws-confirm" role="alertdialog">
            <p>
              {{
                t(
                  merged.length === 1
                    ? "Delete {count} branch whose work is already on {base}?"
                    : "Delete {count} branches whose work is already on {base}?",
                  { count: merged.length, base: cleanup?.base ?? "" },
                )
              }}<template v-if="merged.some(entry => entry.worktree)">
                {{
                  t(
                    "A worktree holding one goes too, unless a session runs there or it holds uncommitted changes or files Git ignores, such as .env.",
                  )
                }}</template
              >
            </p>
            <div>
              <button type="button" class="ws-btn quiet" data-cancel :disabled="busy" @click="sweeping = false">
                {{ t("Cancel") }}</button><button
                type="button"
                class="ws-btn danger solid"
                :disabled="busy"
                @click="sweep"
              >
                {{ t("Clean up") }}
              </button>
            </div>
          </div>
          <div
            v-for="name in group.names"
            :key="name"
            :class="['ws-row', { current: name === repo.current, 'has-menu': menu?.key === name }]"
            @contextmenu="openMenu($event, 'branch', name)"
          >
            <form v-if="renaming === name" class="ws-rename" @submit.prevent="rename">
              <input
                v-model="renameTo"
                :aria-label="t('New name for {branch}', { branch: name })"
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
                :data-ref="name"
                :aria-current="name === repo.current || undefined"
                :title="
                  treeOf(name)
                    ? `${name} · ${t('Checked out in another worktree')}`
                    : name === repo.current
                      ? `${name} · ${t('Current')}`
                      : t('Switch this checkout to {branch}', { branch: name })
                "
                @click="treeOf(name) ? openWorktrees(name) : switchTo(name)"
                @keydown="isMenuKey($event) && openMenu($event, 'branch', name)"
              >
                <Icon :name="name === repo.current ? 'check' : 'branch'" :size="14" /><span>{{ name }}</span>
                <small
                  v-if="candidates.get(name)"
                  :class="['ws-reason', candidates.get(name)!.reason]"
                  :title="t(REASONS[candidates.get(name)!.reason][1], { base: cleanup?.base ?? '' })"
                  >{{ t(REASONS[candidates.get(name)!.reason][0]) }}</small
                >
                <small v-else class="ws-meta"
                  ><b v-if="track(details.get(name))" class="ws-track" :title="details.get(name)?.upstream">{{
                    track(details.get(name))
                  }}</b
                  >{{ age(name) }}</small
                >
              </button>
              <button
                type="button"
                class="ws-more"
                :aria-label="t('More actions for {name}', { name })"
                :title="t('More actions')"
                aria-haspopup="menu"
                :aria-expanded="menu?.key === name"
                @click="openMenu($event, 'branch', name)"
              >
                <Icon name="more" :size="16" />
              </button>
            </template>
            <div
              v-if="confirming?.kind === 'delete' && confirming.key === name"
              :key="String(confirming.force)"
              v-confirm-bar
              class="ws-confirm"
              role="alertdialog"
            >
              <p>
                {{
                  confirming.force
                    ? t("{branch} has commits not merged anywhere else. Deleting it anyway loses them.", {
                        branch: name,
                      })
                    : t("Delete branch {branch}?", { branch: name })
                }}
              </p>
              <div>
                <button type="button" class="ws-btn quiet" data-cancel :disabled="busy" @click="dismiss">
                  {{ t("Cancel") }}</button><button
                  type="button"
                  class="ws-btn danger solid"
                  :disabled="busy"
                  @click="confirm"
                >
                  {{ t(confirming.force ? "Delete anyway" : "Delete") }}
                </button>
              </div>
            </div>
          </div>
          <button
            v-if="group.key === 'recent' && recentShown.length < recent.length"
            type="button"
            class="ws-section-toggle ws-show-all"
            @click="showAll = true"
          >
            {{ t("Show all {count}", { count: recent.length }) }}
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
            @contextmenu="openMenu($event, tree.branch ? 'branch' : 'detached', tree.branch || tree.path)"
          >
            <button
              type="button"
              class="ws-row-main"
              :data-ref="tree.branch || tree.path"
              @keydown="
                isMenuKey($event) && openMenu($event, tree.branch ? 'branch' : 'detached', tree.branch || tree.path)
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
              @click="openMenu($event, tree.branch ? 'branch' : 'detached', tree.branch || tree.path)"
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
            <div
              v-for="entry in remotes"
              :key="entry.name"
              :class="['ws-row', { 'has-menu': menu?.key === entry.name }]"
              @contextmenu="openMenu($event, 'remote', entry.name)"
            >
              <button
                type="button"
                class="ws-row-main"
                :data-ref="entry.name"
                :disabled="busy"
                :title="t('Check out {branch} as a local branch that tracks it', { branch: entry.name })"
                @click="checkoutRemote(entry.name)"
                @keydown="isMenuKey($event) && openMenu($event, 'remote', entry.name)"
              >
                <Icon name="globe" :size="14" /><span>{{ entry.name }}</span
                ><small v-if="repo.branches.includes(localFor(entry.name))">{{ t("Local") }}</small>
              </button>
              <button
                type="button"
                class="ws-more"
                :aria-label="t('More actions for {name}', { name: entry.name })"
                :title="t('More actions')"
                aria-haspopup="menu"
                :aria-expanded="menu?.key === entry.name"
                @click="openMenu($event, 'remote', entry.name)"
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
                    {{ t("Cancel") }}</button><button
                    type="button"
                    class="ws-btn danger solid"
                    :disabled="busy"
                    @click="confirm"
                  >
                    {{ t("Delete") }}
                  </button>
                </div>
              </div>
            </div>
          </template>
        </section>
        <footer class="ws-foot">
          <button v-if="workspaceGit" type="button" class="ws-section-toggle ws-worktrees" @click="openWorktrees()">
            <Icon name="folder" :size="14" /><span>{{ t("Worktrees") }}</span
            ><small>{{ worktrees.length }}</small
            ><Icon name="chevron" :size="14" />
          </button>
          <form v-if="creating" class="ws-create" @submit.prevent="switchTo(created, true)">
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
.ws-search:focus-within {
  border-color: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-soft);
}
.ws-filter {
  flex: 1;
  min-width: 0;
  border: 0;
  outline: 0;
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
.ws-sweep {
  color: var(--accent-ink);
}
.ws-row {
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
.ws-blocking {
  margin: 0 0 8px;
}
.ws-blocking ul {
  margin: 0 0 8px;
  padding-left: 18px;
  font-size: var(--text-sm);
  color: var(--ink);
}
.ws-blocking li {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ws-blocking .ws-branch-note {
  color: var(--ink-soft);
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
}
</style>
