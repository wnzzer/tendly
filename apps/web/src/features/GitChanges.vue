<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { CHORDS, formatChord, isRemove, matches } from "./shortcuts";
import type { GitCommitDetail, GitDiff, GitFile, GitStatus } from "@tendly/protocol";
import { errorMessage } from "./api";
import { gitGet, gitPost, useGit, type GitRunning } from "./git-context";
import {
  hunkPatch,
  isChangedFile,
  isConflictedFile,
  isStagedFile,
  pathsForGitFiles,
  stillToDiscard,
} from "./git-model";
import { gitViewState } from "./git-view-state";
import ActionButton from "./ActionButton.vue";
import GitDiffLines from "./GitDiffLines.vue";
import GitDiscardConfirm from "./GitDiscardConfirm.vue";
import Icon from "./Icon.vue";
import Skeleton from "./Skeleton.vue";
import Spinner from "./Spinner.vue";
import GitMenu from "./GitMenu.vue";
import { isMenuKey, menuEntries, openAt, type GitMenuSpec } from "./git-menu";
import { useMobile } from "./mobile";
import { showToast } from "./toasts";
import { useI18n } from "../i18n";

/**
 * The working tree: what changed, what is staged, what conflicts, and the
 * commit that takes the staged part. A file's diff opens beside the list, and
 * each of its hunks can be staged, unstaged or discarded on its own.
 */
const { t } = useI18n();
const git = useGit();
const emit = defineEmits<{ stash: [paths?: string[], from?: string] }>();
const status = git.status,
  busy = git.busy;
/** Whether the action under way is one of these: only the control it was started at shows it. */
const isRunning = (...names: string[]) => !!git.running.value && names.includes(git.running.value.name);
const fileKey = (staged: boolean, file?: GitFile) => `${staged}:${file?.path ?? ""}`;
const viewState = computed(() => gitViewState(git.place()));
const selected = computed({
  get: () => viewState.value.selected,
  set: value => {
    viewState.value.selected = value;
  },
});
const message = computed({
  get: () => viewState.value.message,
  set: value => {
    viewState.value.message = value;
  },
});
const amend = computed({
  get: () => !!viewState.value.amend,
  set: value => {
    viewState.value.amend = value;
  },
});
const diff = ref<GitDiff>();
const diffLoading = ref(false),
  diffError = ref("");
const conflicted = computed(() => status.value.files.filter(isConflictedFile));
const stagedFiles = computed(() => status.value.files.filter(isStagedFile));
const changedFiles = computed(() => status.value.files.filter(isChangedFile));
const groups = computed(() => [
  { title: "Staged changes", staged: true, files: stagedFiles.value },
  { title: "Changes", staged: false, files: changedFiles.value },
]);
const mobile = useMobile();
let diffRevision = 0,
  alive = true,
  blankTimer: ReturnType<typeof setTimeout> | undefined;

async function openDiff(path: string, staged: boolean) {
  const keepVisible = selected.value?.path === path && selected.value?.staged === staged && !!diff.value;
  selected.value = { path, staged };
  const requestId = ++diffRevision;
  diffLoading.value = !keepVisible;
  diffError.value = "";
  // A local diff usually answers within a frame or two: the last one stays,
  // dimmed, instead of the pane blanking to "Loading" and back. Only a slow
  // answer clears it, so another file's lines are never read as this one's.
  clearTimeout(blankTimer);
  if (!keepVisible)
    blankTimer = setTimeout(() => {
      if (alive && requestId === diffRevision && diffLoading.value) diff.value = undefined;
    }, 200);
  try {
    const result = await gitGet<GitDiff>(git.place(), `diff?path=${encodeURIComponent(path)}&staged=${staged}`);
    if (alive && requestId === diffRevision && JSON.stringify(diff.value) !== JSON.stringify(result))
      diff.value = result;
  } catch (cause) {
    if (alive && requestId === diffRevision) {
      diffError.value = errorMessage(cause);
      diff.value = undefined;
    }
  } finally {
    if (alive && requestId === diffRevision) {
      diffLoading.value = false;
      clearTimeout(blankTimer);
    }
  }
}
function show(path: string, staged: boolean) {
  void openDiff(path, staged);
  git.detailOpen.value = true;
}
/**
 * The change list's keys: ↑ ↓ Home End move, Enter opens the diff, Space
 * stages or unstages, Delete (⌘⌫ on a Mac) asks before discarding.
 */
function fileKeydown(event: KeyboardEvent, file: GitFile, staged: boolean) {
  if (isMenuKey(event)) {
    openFileMenu(event, staged, file);
    return;
  }
  if (event.altKey || event.ctrlKey || (event.metaKey && !isRemove(event))) return;
  const own = event.currentTarget as HTMLElement;
  const rows = Array.from(
    own.closest(".git-changes-list, .dock-content, body")?.querySelectorAll<HTMLElement>(".git-file-open") ?? [],
  );
  const index = rows.indexOf(own);
  const move =
    event.key === "ArrowDown"
      ? index + 1
      : event.key === "ArrowUp"
        ? index - 1
        : event.key === "Home"
          ? 0
          : event.key === "End"
            ? rows.length - 1
            : undefined;
  if (move !== undefined) {
    event.preventDefault();
    rows[Math.max(0, Math.min(rows.length - 1, move))]?.focus();
    return;
  }
  if (event.key === " ") {
    event.preventDefault();
    if (busy.value) return;
    // The row moves to the other group; the one after it takes its place under the focus.
    (rows[index + 1] ?? rows[index - 1])?.focus();
    void stage([file], staged, file);
    return;
  }
  if (isRemove(event) && !staged) {
    event.preventDefault();
    askDiscard([file], file);
  }
}
/** After every status: keep the file being read if it is still listed, else take the first. */
function reconcile() {
  const choice = selected.value;
  const all = [
    ...conflicted.value.map(file => ({ path: file.path, staged: false })),
    ...changedFiles.value.map(file => ({ path: file.path, staged: false })),
    ...stagedFiles.value.map(file => ({ path: file.path, staged: true })),
  ];
  // A file just staged or unstaged is followed to its other group.
  const still =
    choice &&
    (all.find(entry => entry.path === choice.path && entry.staged === choice.staged) ??
      all.find(entry => entry.path === choice.path));
  const next = still ?? all[0];
  if (next) void openDiff(next.path, next.staged);
  else {
    selected.value = undefined;
    diff.value = undefined;
    diffLoading.value = false;
    diffRevision++;
  }
}
watch(status, reconcile, { immediate: true });

/** `file`: the row it was asked at; without one, the group's header. */
const stage = (files: GitFile[], unstage: boolean, file?: GitFile) =>
  files.length
    ? git.run(
        () => gitPost(git.place(), unstage ? "unstage" : "stage", { paths: pathsForGitFiles(files) }),
        undefined,
        { name: `stage:${fileKey(unstage, file)}`, label: t(unstage ? "Unstaging…" : "Staging…") },
      )
    : undefined;
/**
 * Throwing away working-tree changes cannot be undone, so it always asks
 * first, naming how many files and whether any of them are new (new files are
 * deleted, not reverted). Only the unstaged group offers it: staged work is
 * never discarded from here.
 */
const discardTarget = ref<{ files: GitFile[]; row?: string; place: string; changed?: boolean; done?: boolean }>();
const discarding = computed(() => isRunning("discard"));
const list = ref<HTMLElement>();
/** `file`: the row it was asked at, and is asked under; without one, under the group's header. */
function askDiscard(files: GitFile[], file?: GitFile) {
  if (busy.value || discarding.value || !files.length) return;
  discardTarget.value = { files: [...files], row: file?.path, place: git.place() };
}
const changeRows = () => Array.from(list.value?.querySelectorAll<HTMLElement>("[data-change] .git-file-open") ?? []);
/** Takes the question away, and leaves the focus at the row or group it was about, or at what took its place. */
function closeDiscard(index = -1) {
  const target = discardTarget.value;
  if (!target) return;
  const held = document.activeElement;
  const ours = !held || held === document.body || !!held.closest(".git-discard-confirm");
  discardTarget.value = undefined;
  if (!ours) return;
  void nextTick(() => {
    const rows = changeRows();
    const group = list.value?.querySelector<HTMLElement>("[data-discard-all]:not(:disabled)");
    const at = target.row === undefined ? group : rows.find(row => row.dataset.path === target.row);
    (at ?? rows[Math.min(Math.max(index, 0), rows.length - 1)] ?? list.value)?.focus({ preventScroll: !at });
  });
}
/**
 * Files keep changing while the question is open. What it names only ever
 * shrinks, to what is still as it was when it was asked: nothing is discarded
 * that was not on it.
 */
function recheckDiscard() {
  const target = discardTarget.value;
  if (!target || target.done || discarding.value) return;
  const files = stillToDiscard(target.files, status.value.files);
  if (!files.length) {
    closeDiscard();
    showToast(t("Nothing was discarded: the files changed in the meantime."), { tone: "warn" });
  } else if (files.length < target.files.length) discardTarget.value = { ...target, files, changed: true };
}
watch(status, recheckDiscard);
// Another checkout: the question was not about its files. Synchronous, ahead of its empty first status.
watch(git.place, () => (discardTarget.value = undefined), { flush: "sync" });
async function discard() {
  const target = discardTarget.value;
  if (!target || busy.value || target.place !== git.place()) return;
  const index = changeRows().findIndex(row => row.dataset.path === target.files[0].path);
  await git.run(
    async () => {
      // The list on screen may be a moment old, and this cannot be undone.
      const now = await gitGet<GitStatus>(target.place, "status");
      if (stillToDiscard(target.files, now.files).length < target.files.length) return;
      await gitPost(target.place, "discard", { paths: target.files.map(file => file.path) });
      target.done = true;
    },
    undefined,
    { name: "discard", label: t("Discarding…") },
  );
  if (!alive || discardTarget.value !== target) return;
  if (target.done) closeDiscard(index);
  else recheckDiscard();
}
/** Asked from a row's menu: its "⋯" shows it. */
const moreOf = (file: GitFile): GitRunning => ({ name: `more:${fileKey(false, file)}` });
const resolve = (file: GitFile, side: "ours" | "theirs") =>
  git.run(() => gitPost(git.place(), "resolve", { path: file.path, side }), undefined, moreOf(file));

/** One hunk of the diff on screen, applied to the index or the working tree. */
async function hunk(action: string, index: number) {
  const current = diff.value,
    choice = selected.value;
  const patch = current && hunkPatch(current.diff, index);
  if (!patch || !choice) return;
  if (action === "discard") {
    const answer = await git.ask({
      title: t("Discard this hunk?"),
      description: t("The lines it changed in {path} go back to what is staged. This cannot be undone.", {
        path: choice.path,
      }),
      confirm: t("Discard"),
      danger: true,
    });
    if (!answer) return;
  }
  await git.run(
    () =>
      gitPost(git.place(), "apply", {
        path: choice.path,
        patch,
        cached: action !== "discard",
        reverse: action !== "stage",
      }),
    undefined,
    {
      name: `hunk:${action}:${index}`,
      label: t(action === "discard" ? "Discarding…" : action === "stage" ? "Staging…" : "Unstaging…"),
    },
  );
}
const hunkActions = computed(() => {
  const choice = selected.value,
    file = choice && status.value.files.find(entry => entry.path === choice.path);
  if (!choice || !file || diff.value?.binary || isConflictedFile(file) || file.worktree === "?") return [];
  return choice.staged
    ? [{ id: "unstage", label: t("Unstage hunk") }]
    : [
        { id: "discard", label: t("Discard"), danger: true },
        { id: "stage", label: t("Stage hunk") },
      ];
});

const canCommit = computed(
  () => !!message.value.trim() && (stagedFiles.value.length > 0 || amend.value) && !conflicted.value.length,
);
const committing = computed(() => isRunning("commit"));
const commitLabel = computed(() =>
  committing.value
    ? git.running.value!.label!
    : amend.value
      ? t("Amend commit")
      : t("Commit staged ({count})", { count: stagedFiles.value.length }),
);
/** `stageFirst`: stage these too, in the same action, before committing. */
async function commit(then?: "push", stageFirst: GitFile[] = []) {
  if (busy.value || !message.value.trim() || conflicted.value.length || (!stageFirst.length && !canCommit.value))
    return;
  const draft = viewState.value,
    sent = message.value,
    amending = amend.value;
  await git.run(
    async () => {
      if (stageFirst.length) await gitPost(git.place(), "stage", { paths: pathsForGitFiles(stageFirst) });
      const done = await gitPost<{ commit: string }>(git.place(), "commit", { message: sent.trim(), amend: amending });
      if (draft.message === sent) {
        draft.message = "";
        draft.amend = false;
      }
      if (then === "push") await gitPost(git.place(), "push", status.value.upstream ? {} : { set_upstream: true });
      return done;
    },
    done =>
      t(then === "push" ? "Committed {hash} and pushed · {message}" : "Committed {hash} · {message}", {
        hash: done.commit.slice(0, 10),
        message: sent.split("\n")[0],
      }),
    { name: "commit", label: t(then === "push" ? "Committing and pushing…" : "Committing…") },
  );
}
/** Stage every change, new files included, and commit them. */
const commitAll = () => commit(undefined, changedFiles.value);
/** Amending starts from the last commit's message, unless one is being written. */
watch(amend, async on => {
  if (!on || message.value.trim()) return;
  try {
    const head = await gitGet<GitCommitDetail>(git.place(), "commit/detail?rev=HEAD");
    if (amend.value && !message.value.trim()) message.value = head.message;
  } catch {
    /* No commit yet: nothing to amend from. */
  }
});
async function undoCommit() {
  let head: GitCommitDetail;
  try {
    head = await gitGet<GitCommitDetail>(git.place(), "commit/detail?rev=HEAD");
  } catch (cause) {
    await git.run(() => Promise.reject(cause));
    return;
  }
  if (!head.parents.length) {
    await git.run(() => Promise.reject(new Error(t("The first commit has nothing before it to go back to."))));
    return;
  }
  const answer = await git.ask({
    title: t("Undo the last commit?"),
    description: t(
      "{subject} is taken off the branch. Its changes stay, staged, and its message returns to the message box.",
      { subject: head.message.split("\n")[0] },
    ),
    confirm: t("Undo commit"),
  });
  if (!answer) return;
  await git.run(
    async () => {
      await gitPost(git.place(), "reset", { rev: head.parents[0], mode: "soft" });
      if (!message.value.trim()) message.value = head.message;
    },
    t("Undid {hash}. Its changes are staged.", { hash: head.hash.slice(0, 10) }),
    { name: "commit-more" },
  );
}

const commitMenu = ref<{ x: number; y: number }>();
function openCommitMenu(event: MouseEvent) {
  const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
  commitMenu.value = { x: box.left, y: box.bottom + 4 };
}
const commitItems = computed(() => {
  const unready = conflicted.value.length
    ? t("Resolve the conflicts first")
    : !message.value.trim() && t("Write a commit message first");
  return menuEntries([
    {
      label: t("Commit and push"),
      icon: "upload",
      writes: true,
      off: unready || (!canCommit.value && t("Nothing is staged")),
      run: () => commit("push"),
    },
    {
      label: t("Stage everything and commit"),
      icon: "check",
      writes: true,
      off:
        unready ||
        (!changedFiles.value.length && t("Nothing to stage")) ||
        (amend.value && t("Not while amending the last commit")),
      run: commitAll,
    },
    {
      label: t("Stash all changes…"),
      icon: "archive",
      writes: true,
      off: !status.value.files.length && t("No changes to stash"),
      run: () => emit("stash", undefined, "commit-more"),
    },
    { label: t("Undo last commit…"), icon: "undo", writes: true, run: undoCommit },
  ]);
});
/** The menu of a changed file, or of a group of them: by right-click, "⋯" or the Menu key. */
const fileMenu = ref<GitMenuSpec & { staged: boolean; conflict?: boolean; file?: GitFile }>();
function openFileMenu(event: MouseEvent | KeyboardEvent, staged: boolean, file?: GitFile, conflict = false) {
  const row = (event.currentTarget as HTMLElement).closest(".git-file")?.querySelector<HTMLElement>(".git-file-open");
  const at = openAt(event, row);
  if (at)
    fileMenu.value = {
      ...at,
      key: fileKey(staged, file),
      label: file?.path ?? t(staged ? "Staged changes" : "Changes"),
      staged,
      file,
      conflict,
    };
}
const fileItems = computed(() => {
  const menu = fileMenu.value;
  if (!menu) return [];
  const { file, staged } = menu;
  if (!file) {
    const files = staged ? stagedFiles.value : changedFiles.value;
    return menuEntries([
      {
        label: t(staged ? "Unstage all" : "Stage all"),
        icon: staged ? "minus" : "plus",
        writes: true,
        off: !files.length && t(staged ? "Nothing staged" : "Nothing to stage"),
        run: () => stage(files, staged),
      },
      {
        label: t("Stash all changes…"),
        icon: "archive",
        writes: true,
        off: !status.value.files.length && t("No changes to stash"),
        run: () => emit("stash"),
      },
      { label: t("Refresh Git changes"), icon: "refresh", writes: true, run: git.refresh },
      "-",
      !staged && {
        label: `${t("Discard all")}…`,
        icon: "undo",
        danger: true,
        writes: true,
        off: !files.length && t("Nothing to discard"),
        run: () => askDiscard(files),
      },
    ]);
  }
  const fresh = file.worktree === "?";
  return menuEntries([
    { label: t("Show diff"), icon: "git", run: () => show(file.path, staged) },
    { label: t("Open changed file in editor"), icon: "file", run: () => git.openFile(file.path) },
    {
      label: t("Show file history"),
      icon: "clock",
      off: fresh && t("Not committed yet"),
      run: () => git.showHistory(file.path),
    },
    { label: t("Copy path"), icon: "clipboard", run: () => git.copy(file.path) },
    ...(menu.conflict
      ? [
          { label: t("Keep current (ours)"), icon: "back", writes: true, run: () => resolve(file, "ours") },
          { label: t("Take incoming (theirs)"), icon: "arrow", writes: true, run: () => resolve(file, "theirs") },
          { label: t("Mark resolved (stage)"), icon: "check", writes: true, run: () => stage([file], false, file) },
        ]
      : [
          {
            label: t(staged ? "Unstage" : "Stage"),
            icon: staged ? "minus" : "plus",
            writes: true,
            run: () => stage([file], staged, file),
          },
          !staged && {
            label: t("Stash this file…"),
            icon: "archive",
            writes: true,
            run: () => emit("stash", pathsForGitFiles([file]), moreOf(file).name),
          },
          fresh && { label: t("Add to .gitignore"), icon: "edit", writes: true, run: () => ignore(file) },
          "-" as const,
          !staged && {
            label: t("Discard changes…"),
            icon: "undo",
            danger: true,
            writes: true,
            run: () => askDiscard([file], file),
          },
        ]),
  ]);
});
const ignore = (file: GitFile) =>
  git.run(
    () => gitPost(git.place(), "ignore", { path: file.path }),
    t("Added {path} to .gitignore", { path: file.path }),
    moreOf(file),
  );
const conflictCode = (file: GitFile) => file.index + file.worktree;
onBeforeUnmount(() => {
  alive = false;
  diffRevision++;
  clearTimeout(blankTimer);
});
</script>

<template>
  <div class="git-content git-changes">
    <div class="git-sidebar">
      <form class="commit-form" @submit.prevent="commit()">
        <textarea
          v-model="message"
          data-pane-input
          :aria-label="t('Commit message')"
          :placeholder="t(amend ? 'Message for the amended commit…' : 'Commit message…')"
          rows="2"
          :disabled="committing"
          @keydown="matches($event, CHORDS.confirm) && ($event.preventDefault(), commit())"
        />
        <label class="git-amend"
          ><input v-model="amend" type="checkbox" :disabled="committing" />{{ t("Amend last commit") }}</label
        >
        <div class="git-commit-buttons">
          <button
            class="primary-button"
            :title="`${commitLabel} (${formatChord(CHORDS.confirm)})`"
            :disabled="busy || !canCommit"
            :data-off="canCommit || committing ? undefined : ''"
            :aria-busy="committing || undefined"
          >
            <Spinner v-if="committing" :size="13" /><Icon v-else name="check" :size="14" /><span
              class="git-commit-label"
              >{{ commitLabel }}</span
            >
          </button>
          <ActionButton
            class="primary-button git-commit-more"
            :busy="isRunning('commit-more')"
            :aria-label="t('More commit actions')"
            :disabled="busy"
            @click="openCommitMenu"
          >
            <Icon name="chevron" :size="14" />
          </ActionButton>
        </div>
      </form>
      <div ref="list" class="git-groups" tabindex="-1">
        <section v-if="conflicted.length" class="git-group git-conflicts">
          <header>
            <strong
              >{{ t("Merge conflicts") }} <span>{{ conflicted.length }}</span></strong
            >
          </header>
          <div
            v-for="file in conflicted"
            :key="file.path"
            :class="[
              'git-file',
              'git-row',
              {
                selected: selected?.path === file.path && !selected.staged,
                'has-menu': fileMenu?.key === fileKey(false, file),
                working: isRunning(`stage:${fileKey(false, file)}`, moreOf(file).name),
              },
            ]"
            @contextmenu="openFileMenu($event, false, file, true)"
          >
            <button
              class="git-file-open"
              :title="file.path"
              @click="show(file.path, false)"
              @keydown="isMenuKey($event) && openFileMenu($event, false, file, true)"
            >
              <span class="git-file-code conflict">{{ conflictCode(file) }}</span><span>{{ file.path }}</span>
            </button>
            <span class="git-row-quick"
              ><button
                class="icon-button hover-only"
                :aria-label="t('Open changed file in editor')"
                :title="t('Open in editor to resolve')"
                @click="git.openFile(file.path)"
              >
                <Icon name="edit" :size="14" />
              </button>
              <ActionButton
                class="icon-button"
                :busy="isRunning(`stage:${fileKey(false, file)}`)"
                :aria-label="t('Mark {path} resolved', { path: file.path })"
                :title="t('Mark resolved (stage)')"
                :disabled="busy"
                @click="stage([file], false, file)"
              >
                <Icon name="check" :size="14" /></ActionButton
              ><ActionButton
                class="icon-button"
                :busy="isRunning(moreOf(file).name)"
                :aria-label="t('More actions for {name}', { name: file.path })"
                :title="t('More actions')"
                aria-haspopup="menu"
                @click="openFileMenu($event, false, file, true)"
              >
                <Icon name="more" :size="16" /></ActionButton
            ></span>
          </div>
        </section>
        <section
          v-for="group in groups"
          :key="group.title"
          class="git-group"
          @contextmenu="openFileMenu($event, group.staged)"
        >
          <header>
            <strong
              >{{ t(group.title) }} <span>{{ group.files.length }}</span></strong
            ><span class="git-group-actions"
              ><button
                v-if="!group.staged"
                data-discard-all
                class="text-button danger-text"
                :disabled="busy || !group.files.length"
                :data-off="group.files.length ? undefined : ''"
                @click="askDiscard(group.files)"
              >
                {{ t("Discard all") }}</button
              ><ActionButton
                class="text-button"
                :busy="isRunning(`stage:${fileKey(group.staged)}`)"
                :busy-label="t(group.staged ? 'Unstaging…' : 'Staging…')"
                :disabled="busy || !group.files.length"
                :data-off="group.files.length ? undefined : ''"
                @click="stage(group.files, group.staged)"
              >
                {{ t(group.staged ? "Unstage all" : "Stage all") }}
              </ActionButton></span
            >
          </header>
          <GitDiscardConfirm
            v-if="!group.staged && discardTarget && discardTarget.row === undefined"
            :files="discardTarget.files"
            :changed="discardTarget.changed"
            :running="discarding"
            :busy="busy"
            @cancel="closeDiscard()"
            @confirm="discard"
          />
          <template v-for="file in group.files" :key="file.path"
            ><div
              :data-change="group.staged ? undefined : ''"
              :class="[
                'git-file',
                'git-row',
                {
                  selected: selected?.path === file.path && selected.staged === group.staged,
                  'has-menu': fileMenu?.key === fileKey(group.staged, file),
                  asking: !group.staged && discardTarget?.row === file.path,
                  working: isRunning(`stage:${fileKey(group.staged, file)}`, `more:${fileKey(group.staged, file)}`),
                },
              ]"
              @contextmenu="openFileMenu($event, group.staged, file)"
            >
              <button
                class="git-file-open"
                :data-path="file.path"
                :title="file.original_path ? `${file.original_path} → ${file.path}` : file.path"
                @click="show(file.path, group.staged)"
                @keydown="fileKeydown($event, file, group.staged)"
              >
                <span :class="['git-file-code', { staged: group.staged }]">{{
                  group.staged ? file.index : file.worktree
                }}</span><span>{{ file.path }}</span></button
              ><span class="git-row-quick"
                ><button
                  v-if="!group.staged"
                  class="icon-button danger hover-only"
                  :aria-label="t('Discard changes to {path}', { path: file.path })"
                  :title="t('Discard changes')"
                  :disabled="busy"
                  @click="askDiscard([file], file)"
                >
                  <Icon name="undo" :size="14" /></button
                ><ActionButton
                  class="icon-button"
                  :busy="isRunning(`stage:${fileKey(group.staged, file)}`)"
                  :aria-label="t(group.staged ? 'Unstage {path}' : 'Stage {path}', { path: file.path })"
                  :disabled="busy"
                  @click="stage([file], group.staged, file)"
                >
                  <Icon :name="group.staged ? 'minus' : 'plus'" :size="14" /></ActionButton
                ><ActionButton
                  class="icon-button"
                  :busy="isRunning(`more:${fileKey(group.staged, file)}`)"
                  :aria-label="t('More actions for {name}', { name: file.path })"
                  :title="t('More actions')"
                  aria-haspopup="menu"
                  @click="openFileMenu($event, group.staged, file)"
                >
                  <Icon name="more" :size="16" /></ActionButton
              ></span>
            </div>
            <GitDiscardConfirm
              v-if="!group.staged && discardTarget?.row === file.path"
              :files="discardTarget.files"
              :changed="discardTarget.changed"
              :running="discarding"
              :busy="busy"
              @cancel="closeDiscard()"
              @confirm="discard"
          /></template>
          <p v-if="!group.files.length" class="group-empty">
            {{ t(group.staged ? "Nothing staged" : "Working tree clean") }}
          </p>
        </section>
      </div>
    </div>
    <div class="diff-view">
      <div v-if="selected" class="diff-title">
        <button
          v-if="mobile"
          type="button"
          class="icon-button git-back"
          :aria-label="t('Back to changes')"
          @click="git.detailOpen.value = false"
        >
          <Icon name="chevron" :size="18" /></button
        ><span class="truncate" :title="selected.path">{{ selected.path }}</span
        ><span class="diff-badge">{{ t(selected.staged ? "Staged" : "Working tree") }}</span
        ><button
          class="icon-button"
          :aria-label="t('Show file history')"
          :title="t('Show file history')"
          @click="git.showHistory(selected.path)"
        >
          <Icon name="clock" :size="14" /></button
        ><button
          class="icon-button"
          :aria-label="t('Open changed file in editor')"
          @click="git.openFile(selected.path)"
        >
          <Icon name="file" :size="14" />
        </button>
      </div>
      <Skeleton v-if="diffLoading && !diff" class="git-loading" :count="6" :label="t('Loading diff…')" />
      <div v-else-if="diffError" class="inline-error" role="alert">{{ diffError }}</div>
      <div v-else-if="!selected" class="pane-empty">
        <span class="empty-icon teal"><Icon name="check" :size="26" /></span>
        <h3>{{ t("All clear") }}</h3>
        <p>{{ t("File changes appear here as you and your agents work.") }}</p>
      </div>
      <div v-else-if="diff" :class="['git-diff-body', { stale: diffLoading }]">
        <div v-if="diff.binary" class="inline-notice">
          {{ t("Binary file changed. Open it in Explorer for a preview.") }}
        </div>
        <div v-if="diff.truncated" class="inline-notice">
          {{ t("This diff was truncated by the server output limit.") }}
        </div>
        <GitDiffLines
          v-if="diff.diff"
          :diff="diff.diff"
          :actions="hunkActions"
          :busy="busy"
          :running="git.running.value?.name.replace(/^hunk:/, '')"
          @hunk="hunk"
        />
        <div v-else class="pane-empty">
          <p>{{ t("No textual diff for this change.") }}</p>
        </div>
      </div>
    </div>
    <GitMenu
      v-if="commitMenu"
      :x="commitMenu.x"
      :y="commitMenu.y"
      :label="t('More commit actions')"
      :items="commitItems"
      :busy="busy"
      @close="commitMenu = undefined"
    />
    <GitMenu
      v-if="fileMenu"
      :x="fileMenu.x"
      :y="fileMenu.y"
      :label="fileMenu.label"
      :items="fileItems"
      :busy="busy"
      @close="fileMenu = undefined"
    />
  </div>
</template>

<style>
.git-changes.git-content {
  grid-template-columns: minmax(240px, min(34%, 340px)) minmax(0, 1fr);
}
.git-diff-body {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  transition: opacity var(--duration-fast);
}
.git-diff-body.stale {
  opacity: 0.55;
  transition-delay: 0.08s;
}
/* Narrow panes stack the list over the diff; this has to restate the single
   column, or the two-column rule above outranks the shared one and both halves
   get squeezed into the first row. */
@container git (max-width: 570px) {
  .git-changes.git-content {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
<style scoped>
.git-group-actions {
  display: flex;
  align-items: center;
  gap: 10px;
}
.git-groups:focus {
  outline: none;
}
/* The row being asked about, and one at work, keep their mark while the pointer is elsewhere. */
.git-file.asking {
  background: var(--fill-hover);
}
.git-file.working > .git-row-quick {
  opacity: 1;
}
.git-amend {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: var(--text-xs);
  color: var(--muted);
  cursor: pointer;
  user-select: none;
}
.git-amend input {
  margin: 0;
}
.git-commit-buttons {
  display: flex;
  gap: 1px;
}
.git-commit-buttons > .primary-button:first-child {
  flex: 1;
  min-width: 0;
  border-top-right-radius: 0;
  border-bottom-right-radius: 0;
}
.git-commit-label {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.git-commit-buttons > .git-commit-more {
  flex: none;
  width: 32px;
  padding: 0;
  border-top-left-radius: 0;
  border-bottom-left-radius: 0;
}
.git-commit-more :deep(svg) {
  transform: rotate(90deg);
}
.git-conflicts > header > strong {
  color: var(--danger-ink) !important;
}
.git-file-code.conflict {
  color: var(--danger);
  min-width: 16px;
}
@media (max-width: 760px) {
  .git-amend {
    min-height: 40px;
  }
  .git-commit-buttons > .git-commit-more {
    width: 40px;
  }
}
</style>
