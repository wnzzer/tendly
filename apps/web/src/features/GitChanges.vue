<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { CHORDS, formatChord, isRemove, matches } from "./shortcuts";
import type { GitCommitDetail, GitDiff, GitFile } from "@tendly/protocol";
import { errorMessage } from "./api";
import { gitGet, gitPost, useGit } from "./git-context";
import { hunkPatch, isChangedFile, isConflictedFile, isStagedFile, pathsForGitFiles } from "./git-model";
import { gitViewState } from "./git-view-state";
import GitDiffLines from "./GitDiffLines.vue";
import Icon from "./Icon.vue";
import Skeleton from "./Skeleton.vue";
import GitMenu from "./GitMenu.vue";
import { isMenuKey, menuEntries, openAt, type GitMenuSpec } from "./git-menu";
import { useMobile } from "./mobile";
import { useI18n } from "../i18n";

/**
 * The working tree: what changed, what is staged, what conflicts, and the
 * commit that takes the staged part. A file's diff opens beside the list, and
 * each of its hunks can be staged, unstaged or discarded on its own.
 */
const { t } = useI18n();
const git = useGit();
const emit = defineEmits<{ stash: [paths?: string[]] }>();
const status = git.status,
  busy = git.busy;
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
    void stage([file], staged);
    return;
  }
  if (isRemove(event) && !staged) {
    event.preventDefault();
    discardTarget.value = [file];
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

const stage = (files: GitFile[], unstage: boolean) =>
  files.length
    ? git.run(() => gitPost(git.place(), unstage ? "unstage" : "stage", { paths: pathsForGitFiles(files) }))
    : undefined;
/**
 * Throwing away working-tree changes cannot be undone, so it always asks
 * first, naming how many files and whether any of them are new (new files are
 * deleted, not reverted). Only the unstaged group offers it: staged work is
 * never discarded from here.
 */
const discardTarget = ref<GitFile[]>(),
  discardBar = ref<HTMLElement>();
// Asking takes the focus to Cancel, so a stray Enter keeps the changes, as Esc does.
watch(discardTarget, async files => {
  if (!files) return;
  await nextTick();
  discardBar.value?.querySelector<HTMLElement>("[data-cancel]")?.focus();
});
const discardNew = computed(() => (discardTarget.value ?? []).filter(file => file.worktree === "?").length);
async function discard() {
  const files = discardTarget.value;
  if (!files?.length) return;
  await git.run(async () => {
    await gitPost(git.place(), "discard", { paths: files.map(file => file.path) });
    discardTarget.value = undefined;
  });
}
const resolve = (file: GitFile, side: "ours" | "theirs") =>
  git.run(() => gitPost(git.place(), "resolve", { path: file.path, side }));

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
  await git.run(() =>
    gitPost(git.place(), "apply", {
      path: choice.path,
      patch,
      cached: action !== "discard",
      reverse: action !== "stage",
    }),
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
const commitLabel = computed(() =>
  busy.value
    ? t("Working…")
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
      run: () => emit("stash"),
    },
    { label: t("Undo last commit…"), icon: "undo", writes: true, run: undoCommit },
  ]);
});
/** The menu of a changed file, or of a group of them: by right-click, "⋯" or the Menu key. */
const fileMenu = ref<GitMenuSpec & { staged: boolean; conflict?: boolean; file?: GitFile }>();
const fileKey = (staged: boolean, file?: GitFile) => `${staged}:${file?.path ?? ""}`;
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
        run: () => (discardTarget.value = files),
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
          { label: t("Mark resolved (stage)"), icon: "check", writes: true, run: () => stage([file], false) },
        ]
      : [
          {
            label: t(staged ? "Unstage" : "Stage"),
            icon: staged ? "minus" : "plus",
            writes: true,
            run: () => stage([file], staged),
          },
          !staged && {
            label: t("Stash this file…"),
            icon: "archive",
            writes: true,
            run: () => emit("stash", pathsForGitFiles([file])),
          },
          fresh && { label: t("Add to .gitignore"), icon: "edit", writes: true, run: () => ignore(file) },
          "-" as const,
          !staged && {
            label: t("Discard changes…"),
            icon: "undo",
            danger: true,
            writes: true,
            run: () => (discardTarget.value = [file]),
          },
        ]),
  ]);
});
const ignore = (file: GitFile) =>
  git.run(
    () => gitPost(git.place(), "ignore", { path: file.path }),
    t("Added {path} to .gitignore", { path: file.path }),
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
          :disabled="busy"
          @keydown="matches($event, CHORDS.confirm) && ($event.preventDefault(), commit())"
        />
        <label class="git-amend"
          ><input v-model="amend" type="checkbox" :disabled="busy" />{{ t("Amend last commit") }}</label
        >
        <div class="git-commit-buttons">
          <button
            class="primary-button"
            :title="`${commitLabel} (${formatChord(CHORDS.confirm)})`"
            :disabled="busy || !canCommit"
          >
            <Icon name="check" :size="14" /><span class="git-commit-label">{{ commitLabel }}</span>
          </button>
          <button
            type="button"
            class="primary-button git-commit-more"
            :aria-label="t('More commit actions')"
            :disabled="busy"
            @click="openCommitMenu"
          >
            <Icon name="chevron" :size="14" />
          </button>
        </div>
      </form>
      <div
        v-if="discardTarget"
        ref="discardBar"
        class="confirmation-bar git-discard-confirm"
        role="alertdialog"
        @keydown.esc.stop.prevent="discardTarget = undefined"
      >
        <span
          >{{
            discardTarget.length === 1
              ? t("Discard changes to {path}? This cannot be undone.", { path: discardTarget[0].path })
              : t("Discard changes to {count} files? This cannot be undone.", { count: discardTarget.length })
          }}<template v-if="discardNew">
            {{ t("{count} new files will be deleted.", { count: discardNew }) }}</template
          ></span
        >
        <div class="toolbar-buttons">
          <button type="button" class="small-button" data-cancel :disabled="busy" @click="discardTarget = undefined">
            {{ t("Cancel") }}</button><button
            type="button"
            class="small-button danger"
            :disabled="busy"
            @click="discard"
          >
            {{ t(busy ? "Working…" : "Discard") }}
          </button>
        </div>
      </div>
      <div class="git-groups">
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
              <button
                class="icon-button"
                :aria-label="t('Mark {path} resolved', { path: file.path })"
                :title="t('Mark resolved (stage)')"
                :disabled="busy"
                @click="stage([file], false)"
              >
                <Icon name="check" :size="14" /></button
              ><button
                type="button"
                class="icon-button"
                :aria-label="t('More actions for {name}', { name: file.path })"
                :title="t('More actions')"
                aria-haspopup="menu"
                @click="openFileMenu($event, false, file, true)"
              >
                <Icon name="more" :size="16" /></button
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
                class="text-button danger-text"
                :disabled="busy || !group.files.length"
                @click="discardTarget = group.files"
              >
                {{ t("Discard all") }}</button
              ><button
                class="text-button"
                :disabled="busy || !group.files.length"
                @click="stage(group.files, group.staged)"
              >
                {{ t(group.staged ? "Unstage all" : "Stage all") }}
              </button></span
            >
          </header>
          <div
            v-for="file in group.files"
            :key="file.path"
            :class="[
              'git-file',
              'git-row',
              {
                selected: selected?.path === file.path && selected.staged === group.staged,
                'has-menu': fileMenu?.key === fileKey(group.staged, file),
              },
            ]"
            @contextmenu="openFileMenu($event, group.staged, file)"
          >
            <button
              class="git-file-open"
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
                @click="discardTarget = [file]"
              >
                <Icon name="undo" :size="14" /></button
              ><button
                class="icon-button"
                :aria-label="t(group.staged ? 'Unstage {path}' : 'Stage {path}', { path: file.path })"
                :disabled="busy"
                @click="stage([file], group.staged)"
              >
                <Icon :name="group.staged ? 'minus' : 'plus'" :size="14" /></button
              ><button
                type="button"
                class="icon-button"
                :aria-label="t('More actions for {name}', { name: file.path })"
                :title="t('More actions')"
                aria-haspopup="menu"
                @click="openFileMenu($event, group.staged, file)"
              >
                <Icon name="more" :size="16" /></button
            ></span>
          </div>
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
        <GitDiffLines v-if="diff.diff" :diff="diff.diff" :actions="hunkActions" :busy="busy" @hunk="hunk" />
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
  transition: opacity 0.15s;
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
.git-discard-confirm {
  margin: 0 0 10px;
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
</style>
