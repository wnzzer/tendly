<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, provide, ref, watch } from "vue";
import type { GitBranches, GitOutcome, GitRemote, GitStash, GitStatus } from "@tendly/protocol";
import { ApiConnectionError, ApiError, errorMessage } from "./api";
import { explainError, type Explained } from "./explain-error";
import { serverText } from "./server-text";
import InlineError from "./InlineError.vue";
import { gitFailureMatters } from "./workspace-git";
import { placeKey } from "./checkout-place";
import { copyText } from "./clipboard";
import {
  GIT_CONTEXT,
  gitGet,
  gitPost,
  isOutcome,
  type GitContext,
  type GitRunning,
  type PromptAnswer,
  type PromptSpec,
} from "./git-context";
import { isConflictedFile } from "./git-model";
import { gitViewState, type GitView } from "./git-view-state";
import GitChanges from "./GitChanges.vue";
import GitHistory from "./GitHistory.vue";
import GitStashes from "./GitStashes.vue";
import GitWorktrees from "./GitWorktrees.vue";
import GitPrompt from "./GitPrompt.vue";
import GitRepoDialog from "./GitRepoDialog.vue";
import ActionButton from "./ActionButton.vue";
import Icon from "./Icon.vue";
import Spinner from "./Spinner.vue";
import WorkspaceBranchMenu from "./WorkspaceBranchMenu.vue";
import GitMenu from "./GitMenu.vue";
import { menuEntries } from "./git-menu";
import { useMobile } from "./mobile";
import { showToast } from "./toasts";
import { useI18n } from "../i18n";

/**
 * A workspace's repository: the working tree, its history, its stashes and its
 * worktrees, with syncing against remotes in the toolbar. Every action goes through one
 * `run`, so one thing happens at a time and the status always follows.
 */
const { t } = useI18n();
/** `checkout`: the worktree of a session the pane was opened for; without it, the workspace directory. */
const props = defineProps<{ workspaceId: string; checkout?: string | null; refreshToken?: number }>();
const place = computed(() => placeKey(props.workspaceId, props.checkout));
const emit = defineEmits<{ changed: [status: GitStatus]; openFile: [path: string] }>();
const status = ref<GitStatus>({ branch: null, files: [] });
const remotes = ref<GitRemote[]>([]);
const viewState = computed(() => gitViewState(place.value));
const view = computed<GitView>({
  get: () => viewState.value.view ?? "changes",
  set: value => {
    viewState.value.view = value;
    detailOpen.value = false;
  },
});
const loading = ref(false),
  busy = ref(false),
  running = ref<GitRunning>(),
  error = ref(""),
  warning = ref("");
/** What did not work with a remote, or reading the status of a repository already shown. */
const problem = ref<Explained>(),
  readProblem = ref<Explained>();
/** Why the status itself could not be read: not a repository, or no Git. The pane then has nothing to act on. */
const unavailable = ref("");
/** Why nothing is known of the repository yet: it could not be asked, which does not say there is none. */
const unread = ref<Explained>();
/** Whether there is a repository to show and act on. */
const shown = computed(() => !unavailable.value && !unread.value);
const revision = ref(0),
  stashCount = ref(0),
  treeCount = ref(0);
/** A phone shows the list or one detail, not both: picking opens the detail over the list. */
const mobile = useMobile(),
  detailOpen = ref(false);
const conflicts = computed(() => status.value.files.filter(isConflictedFile).length);
let statusRevision = 0,
  /** The status shown was read from this checkout. */
  known = false,
  runs = 0,
  alive = true;

let reading: Promise<void> | undefined;
function refresh() {
  return (reading = readStatus());
}
/** Reads the status, and waits for the newer reading that took over if files moved meanwhile: a few at most. */
async function refreshed() {
  let own = refresh();
  for (let turn = 0; turn < 3; turn++) {
    await own;
    if (!alive || !reading || reading === own) return;
    own = reading;
  }
}
async function readStatus() {
  const requestId = ++statusRevision;
  loading.value = true;
  unavailable.value = "";
  try {
    const next = await gitGet<GitStatus>(place.value, "status");
    if (!alive || requestId !== statusRevision) return;
    status.value = next;
    known = true;
    readProblem.value = unread.value = undefined;
    emit("changed", next);
  } catch (cause) {
    if (!alive || requestId !== statusRevision) return;
    // Not being answered says nothing about the repository: what is shown stays.
    const untold = gitFailureMatters(cause) || (cause instanceof ApiError && cause.status >= 500);
    const explained = () => explainError(t("read the Git status"), cause, { reads: true });
    if (known && gitFailureMatters(cause)) readProblem.value = explained();
    else {
      known = false;
      status.value = { branch: null, files: [] };
      unread.value = untold ? explained() : undefined;
      if (!untold) unavailable.value = errorMessage(cause);
    }
  } finally {
    if (alive && requestId === statusRevision) loading.value = false;
  }
}
async function loadRepo() {
  let repository = true;
  try {
    remotes.value = await gitGet<GitRemote[]>(place.value, "remotes");
  } catch (cause) {
    if (known && gitFailureMatters(cause)) return;
    remotes.value = [];
    repository = false;
  }
  try {
    stashCount.value = (await gitGet<GitStash[]>(place.value, "stashes")).length;
  } catch {
    stashCount.value = 0;
  }
  // The view itself counts what it lists; this is for the tab before it is opened.
  if (view.value === "worktrees") return;
  if (!repository) {
    treeCount.value = 0;
    return;
  }
  try {
    const { worktrees } = await gitGet<GitBranches>(place.value, "branches");
    treeCount.value = worktrees.filter(tree => !tree.main).length;
  } catch {
    treeCount.value = 0;
  }
}

const root = ref<HTMLElement>();
/** Reads a repository that could not be read before. The button for it goes once it is, and the focus moves on. */
async function readAgain() {
  void loadRepo();
  await refreshed();
  await nextTick();
  if (document.activeElement === document.body)
    root.value?.querySelector<HTMLElement>(".git-tabs [aria-selected=true], .git-unavailable button")?.focus();
}
/** Read everything again: after a branch moved elsewhere, or on request. */
function reload() {
  error.value = "";
  problem.value = undefined;
  revision.value++;
  void refresh();
  void loadRepo();
}
/**
 * `as` names the control that shows it is working; the others only wait, and
 * keep their words. `doing` says what it is ("push to origin/main"), for when
 * it does not work; without it the error is shown as it came.
 */
async function run<T>(
  work: () => Promise<T>,
  success?: string | ((result: T) => string | undefined),
  as: GitRunning = { name: "" },
  doing?: string,
): Promise<T | undefined> {
  if (busy.value) return undefined;
  const id = ++runs;
  let answered = true;
  busy.value = true;
  running.value = as;
  error.value = "";
  problem.value = undefined;
  warning.value = "";
  try {
    const result = await work();
    if (!alive) return result;
    if (isOutcome(result) && result.conflicts) {
      warning.value = t("Stopped on conflicts. Resolve them under Changes, then continue.");
      view.value = "changes";
    } else {
      const done = typeof success === "function" ? success(result) : success;
      if (done) showToast(done);
    }
    return result;
  } catch (cause) {
    answered = !(cause instanceof ApiConnectionError);
    // The pane may show another checkout by now, which this is not about.
    if (alive && doing && id === runs) problem.value = explainError(doing, cause);
    else if (alive && !doing) error.value = serverText(errorMessage(cause), t);
    return undefined;
  } finally {
    if (alive) {
      // The pane may show another checkout by now, with an action of its own.
      if (id === runs) busy.value = false;
      // With nobody answering, every view would only say so again.
      if (answered) revision.value++;
      await refreshed();
      // Until here the list still shows what was: its control goes on saying so.
      if (id === runs) running.value = undefined;
      if (answered) void loadRepo();
    }
  }
}

/** The dialog the views ask through; one at a time. */
const prompt = ref<{ spec: PromptSpec; answer: (value: PromptAnswer | undefined) => void }>();
function ask(spec: PromptSpec) {
  prompt.value?.answer(undefined);
  return new Promise<PromptAnswer | undefined>(resolve => {
    prompt.value = {
      spec,
      answer: value => {
        prompt.value = undefined;
        resolve(value);
      },
    };
  });
}
async function copy(text: string) {
  try {
    await copyText(text);
    showToast(t("Copied"));
  } catch {
    showToast(t("Could not copy to the clipboard in this browser."), { tone: "error" });
  }
}
function showHistory(path?: string) {
  viewState.value.historyPath = path;
  view.value = "history";
}

const context: GitContext = {
  place: () => place.value,
  status,
  remotes,
  busy,
  running,
  revision,
  detailOpen,
  run,
  refresh,
  ask,
  openFile: path => emit("openFile", path),
  showHistory,
  copy,
};
provide(GIT_CONTEXT, context);

// ------------------------------------------------------------------ sync
const remoteName = computed(
  () => remotes.value.find(remote => remote.name === "origin")?.name ?? remotes.value[0]?.name,
);
const isRunning = (...names: string[]) => !!running.value && names.includes(running.value.name);
const fetchAll = () =>
  run(
    () => gitPost(place.value, "fetch", {}),
    t("Fetched from every remote"),
    { name: "fetch", label: t("Fetching…") },
    t("fetch from the remotes"),
  );
const pull = (mode?: string) =>
  run(
    () => gitPost<GitOutcome>(place.value, "pull", mode ? { mode } : {}),
    outcome => (outcome.conflicts ? undefined : t("Pulled {upstream}", { upstream: status.value.upstream ?? "" })),
    { name: "pull", label: t("Pulling…") },
    t("pull {upstream}", { upstream: status.value.upstream ?? "" }),
  );
const pushing = (): GitRunning => ({ name: "push", label: t("Pushing…") });
const push = () =>
  run(
    () => gitPost<GitOutcome>(place.value, "push", {}),
    t("Pushed to {upstream}", { upstream: status.value.upstream ?? "" }),
    pushing(),
    t("push to {upstream}", { upstream: status.value.upstream ?? "" }),
  );
/** Pulls what a push was refused for. What comes next is to push again, so the focus is left on that. */
async function pullFirst() {
  await pull();
  await nextTick();
  if (alive && document.activeElement === document.body)
    root.value?.querySelector<HTMLElement>(problem.value ? ".git-problem button" : ".git-push")?.focus();
}
async function publish() {
  if (!status.value.branch) return;
  let remote = remoteName.value;
  if (remotes.value.length > 1) {
    const answer = await ask({
      title: t("Publish {branch}", { branch: status.value.branch }),
      choices: [
        {
          key: "remote",
          label: t("Remote"),
          value: remote!,
          options: remotes.value.map(entry => ({ value: entry.name, label: `${entry.name} · ${entry.url}` })),
        },
      ],
      confirm: t("Publish"),
    });
    if (!answer) return;
    remote = String(answer.remote);
  }
  await run(
    () => gitPost(place.value, "push", { remote, set_upstream: true }),
    t("Published {branch} to {remote}", { branch: status.value.branch!, remote: remote! }),
    { name: "push", label: t("Publishing…") },
    t("publish {branch} to {remote}", { branch: status.value.branch!, remote: remote! }),
  );
}
async function forcePush() {
  const answer = await ask({
    title: t("Force push {branch}?", { branch: status.value.branch ?? "" }),
    description: t(
      "Replaces {upstream} with your branch, dropping commits there that you do not have. It is refused if someone pushed since you last fetched (force-with-lease).",
      { upstream: status.value.upstream ?? t("the remote branch") },
    ),
    confirm: t("Force push"),
    danger: true,
  });
  if (answer)
    await run(
      () => gitPost(place.value, "push", { force: true }),
      t("Force-pushed {branch}", { branch: status.value.branch ?? "" }),
      pushing(),
      t("force-push {branch}", { branch: status.value.branch ?? "" }),
    );
}
/** Merge another branch into this one, or rebase this one onto it. */
async function integrate(kind: "merge" | "rebase") {
  let branches: GitBranches;
  try {
    branches = await gitGet<GitBranches>(place.value, "branches");
  } catch (cause) {
    error.value = errorMessage(cause);
    return;
  }
  const names = [
    ...(branches.local ?? []).map(entry => entry.name).filter(name => name !== branches.current),
    ...(branches.remote ?? []).map(entry => entry.name),
  ];
  if (!names.length) {
    error.value = t("There is no other branch.");
    return;
  }
  const current = branches.current ?? "HEAD";
  const answer = await ask(
    kind === "merge"
      ? {
          title: t("Merge into {branch}", { branch: current }),
          choices: [
            {
              key: "rev",
              label: t("Branch to merge"),
              value: names[0],
              options: names.map(name => ({ value: name, label: name })),
            },
          ],
          checks: [
            { key: "no_ff", label: t("Always create a merge commit (--no-ff)") },
            { key: "squash", label: t("Squash: stage the changes for one commit, without merging history") },
          ],
          confirm: t("Merge"),
        }
      : {
          title: t("Rebase {branch}", { branch: current }),
          description: t(
            "Replays the commits of {branch} on top of the branch you choose. Rewrites them: avoid it for commits already pushed and shared.",
            { branch: current },
          ),
          choices: [
            {
              key: "rev",
              label: t("Onto"),
              value: names[0],
              options: names.map(name => ({ value: name, label: name })),
            },
          ],
          confirm: t("Rebase"),
        },
  );
  if (!answer) return;
  const rev = String(answer.rev);
  await run(
    () =>
      gitPost<GitOutcome>(
        place.value,
        kind,
        kind === "merge" ? { rev, no_ff: !!answer.no_ff, squash: !!answer.squash } : { rev },
      ),
    outcome =>
      outcome.conflicts
        ? undefined
        : t(kind === "merge" ? "Merged {branch}" : "Rebased onto {branch}", { branch: rev }),
    { name: "more" },
  );
}
/** `from`: the control it was asked at, which shows it. */
async function stash(paths?: string[], from = "") {
  const answer = await ask({
    title: paths?.length ? t("Stash {path}", { path: paths[0] }) : t("Stash changes"),
    fields: [{ key: "message", label: t("Message"), placeholder: t("What is this work?") }],
    checks: paths?.length
      ? []
      : [
          { key: "include_untracked", label: t("Include new (untracked) files"), value: true },
          { key: "keep_index", label: t("Keep staged changes in place too") },
        ],
    confirm: t("Stash"),
  });
  if (!answer) return;
  await run(
    () =>
      gitPost(place.value, "stashes", {
        message: String(answer.message ?? ""),
        include_untracked: paths?.length ? true : !!answer.include_untracked,
        keep_index: !!answer.keep_index,
        paths: paths ?? [],
      }),
    t("Changes stashed"),
    { name: from },
  );
}
const operationLabels: Record<string, string> = {
  merge: "Merge in progress",
  rebase: "Rebase in progress",
  "cherry-pick": "Cherry-pick in progress",
  revert: "Revert in progress",
};
const operationDone: Record<string, [string, string]> = {
  merge: ["Merge completed", "Merge aborted"],
  rebase: ["Rebase completed", "Rebase aborted"],
  "cherry-pick": ["Cherry-pick completed", "Cherry-pick aborted"],
  revert: ["Revert completed", "Revert aborted"],
};
/** Aborting throws away what has been resolved so far, so each kind says what that is. */
const abortQuestions: Record<string, { title: string; description: string }> = {
  merge: {
    title: "Abort the merge?",
    description:
      "The merge is undone. Conflict resolutions you have not committed will be lost. This cannot be undone.",
  },
  rebase: {
    title: "Abort the rebase?",
    description:
      "The branch goes back to where it was before the rebase. Uncommitted conflict resolutions, and those already continued in this rebase, will be lost. This cannot be undone.",
  },
  "cherry-pick": {
    title: "Abort the cherry-pick?",
    description:
      "The cherry-pick is undone. Conflict resolutions you have not committed will be lost. This cannot be undone.",
  },
  revert: {
    title: "Abort the revert?",
    description:
      "The revert is undone. Conflict resolutions you have not committed will be lost. This cannot be undone.",
  },
};
async function operation(action: "continue" | "abort" | "skip") {
  const kind = status.value.operation ?? "merge";
  const [completed, aborted] = operationDone[kind];
  if (action === "abort") {
    const at = place.value;
    const { title, description } = abortQuestions[kind];
    const answer = await ask({ title: t(title), description: t(description), confirm: t("Abort"), danger: true });
    // The pane may have moved on while the question was open: abort only what was asked about.
    if (!answer || place.value !== at || status.value.operation !== kind) return;
  }
  await run(
    () => gitPost<GitOutcome>(place.value, "operation", { action }),
    outcome => (outcome.conflicts ? undefined : t(action === "abort" ? aborted : completed)),
    { name: action },
  );
}
const init = () => run(() => gitPost(place.value, "init"), t("Created a Git repository here"), { name: "init" });

const moreMenu = ref<{ x: number; y: number }>();
function openMore(event: MouseEvent) {
  const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
  moreMenu.value = { x: box.right - 240, y: box.bottom + 4 };
}
const showRepo = ref(false);
const moreItems = computed(() => {
  const upstream = !status.value.upstream && t("The branch follows no remote branch yet");
  const operation = !!status.value.operation && t("Finish or abort what is in progress first");
  const detached = !status.value.branch && t("Not on a branch");
  const item = (label: string, icon: string, run: () => unknown, off: string | false = false) => ({
    label,
    icon,
    run,
    off,
    writes: true,
  });
  const remote = remotes.value.length > 0;
  return menuEntries([
    remote && { heading: t("Sync") },
    remote && item(t("Fetch from every remote"), "sync", fetchAll),
    remote && item(t("Pull (merge)"), "download", () => pull("merge"), upstream),
    remote && item(t("Pull (rebase)"), "download", () => pull("rebase"), upstream),
    remote && item(t("Pull (fast-forward only)"), "download", () => pull("ff-only"), upstream),
    remote && item(t("Push"), "upload", push, upstream),
    remote && item(t("Publish branch to…"), "globe", publish, detached),
    { heading: t("Branch") },
    item(t("Merge a branch into this one…"), "git", () => integrate("merge"), operation),
    item(t("Rebase this branch onto…"), "sync", () => integrate("rebase"), operation || detached),
    item(
      t("Stash all changes…"),
      "archive",
      () => stash(undefined, "more"),
      !status.value.files.length && t("No changes to stash"),
    ),
    { label: t("Remotes and tags…"), icon: "settings", run: () => (showRepo.value = true) },
    "-",
    remote && { ...item(t("Force push…"), "upload", forcePush, upstream), danger: true },
  ]);
});

watch(
  place,
  () => {
    statusRevision++;
    runs++;
    busy.value = false;
    running.value = undefined;
    status.value = { branch: null, files: [] };
    known = false;
    problem.value = readProblem.value = unread.value = undefined;
    error.value = "";
    warning.value = "";
    void refresh();
    void loadRepo();
  },
  { immediate: true, flush: "sync" },
);
// Files change often while agents work: the status follows every change,
// history and stashes only while they are on screen.
watch(
  () => props.refreshToken,
  () => {
    if (busy.value) return;
    void refresh();
    // Files moving in here say nothing about the other worktrees, and measuring those is not cheap.
    if (view.value === "history" || view.value === "stashes") revision.value++;
  },
);
onBeforeUnmount(() => {
  alive = false;
  statusRevision++;
  prompt.value?.answer(undefined);
});
const tabs = computed(() => [
  { id: "changes" as const, label: t("Changes"), count: status.value.files.length },
  { id: "history" as const, label: t("History") },
  { id: "stashes" as const, label: t("Stashes"), count: stashCount.value },
  { id: "worktrees" as const, label: t("Worktrees"), count: treeCount.value },
]);
</script>

<template>
  <section
    ref="root"
    :class="['git-pane', { 'is-phone': mobile, 'show-diff': mobile && detailOpen, 'is-working': busy || running }]"
  >
    <div class="content-toolbar git-toolbar">
      <span class="git-branch-bar"
        ><span v-if="checkout" class="git-worktree" :title="t('Works in worktree {path}', { path: checkout })"
          ><Icon name="branch" :size="14" /><span>{{ status.branch || t("Detached HEAD") }}</span
          ><small>{{ t("Own directory") }}</small></span
        ><WorkspaceBranchMenu
          v-else-if="shown"
          :key="workspaceId"
          :workspace-id="workspaceId"
          :branch="status.branch"
          @switched="reload"
          @changed="reload"
        /><span
          v-if="status.upstream"
          class="git-upstream"
          :title="t('Tracks {upstream}', { upstream: status.upstream })"
          >{{ status.upstream }}</span
        ></span
      >
      <span v-if="shown" class="toolbar-buttons git-sync">
        <template v-if="status.upstream">
          <ActionButton
            :class="['git-sync-button', { due: status.behind }]"
            :busy="isRunning('pull')"
            :busy-label="t('Pulling…')"
            :disabled="busy"
            :title="t('Pull from {upstream}', { upstream: status.upstream })"
            :aria-label="t('Pull from {upstream}', { upstream: status.upstream })"
            @click="pull()"
          >
            <Icon name="download" :size="16" /><span v-if="status.behind">{{ status.behind }}</span>
          </ActionButton>
          <ActionButton
            :class="['git-sync-button', 'git-push', { due: status.ahead }]"
            :busy="isRunning('push')"
            :busy-label="t('Pushing…')"
            :disabled="busy"
            :title="t('Push to {upstream}', { upstream: status.upstream })"
            :aria-label="t('Push to {upstream}', { upstream: status.upstream })"
            @click="push"
          >
            <Icon name="upload" :size="16" /><span v-if="status.ahead">{{ status.ahead }}</span>
          </ActionButton>
        </template>
        <ActionButton
          v-else-if="status.branch && remotes.length"
          class="small-button"
          :busy="isRunning('push')"
          :busy-label="t('Publishing…')"
          :disabled="busy"
          :title="t('Push {branch} and track it', { branch: status.branch })"
          @click="publish"
        >
          <Icon name="upload" :size="14" />{{ t("Publish branch") }}
        </ActionButton>
        <ActionButton
          v-if="remotes.length"
          class="icon-button"
          :busy="isRunning('fetch')"
          :busy-label="t('Fetching…')"
          :disabled="busy"
          :title="t('Fetch from every remote')"
          :aria-label="t('Fetch from every remote')"
          @click="fetchAll"
        >
          <Icon name="sync" :size="16" />
        </ActionButton>
        <ActionButton
          class="icon-button"
          :busy="isRunning('more')"
          :busy-label="t('Working…')"
          :aria-label="t('More Git actions')"
          :title="t('More Git actions')"
          @click="openMore"
        >
          <Icon name="more" :size="16" />
        </ActionButton>
        <button
          class="icon-button"
          :disabled="busy || loading"
          :aria-label="t('Refresh Git changes')"
          :title="t('Refresh Git changes')"
          @click="reload"
        >
          <Icon name="refresh" :size="16" />
        </button>
      </span>
    </div>
    <nav v-if="shown" class="git-tabs" role="tablist" :aria-label="t('Git views')">
      <button
        v-for="tab in tabs"
        :key="tab.id"
        type="button"
        role="tab"
        :aria-selected="view === tab.id"
        :class="{ selected: view === tab.id }"
        @click="view = tab.id"
      >
        {{ tab.label }}<span v-if="tab.count" class="count-badge">{{ tab.count }}</span>
      </button>
      <span v-if="running" class="git-working" role="status"
        ><Spinner :size="11" /><span>{{ running.label ?? t("Working…") }}</span></span
      >
    </nav>
    <div v-if="status.operation" class="confirmation-bar git-operation" role="status">
      <span
        ><strong>{{ t(operationLabels[status.operation]) }}</strong> ·
        {{
          conflicts === 1
            ? t("One conflicted file. Resolve it, mark it resolved, then continue.")
            : conflicts
              ? t("{count} conflicted files. Resolve them, mark them resolved, then continue.", { count: conflicts })
              : t("No conflicts left. Continue to finish.")
        }}</span
      >
      <span class="flex-spacer" />
      <ActionButton
        class="small-button primary"
        :busy="isRunning('continue')"
        :disabled="busy || !!conflicts"
        :data-off="conflicts ? '' : undefined"
        @click="operation('continue')"
      >
        {{ t("Continue") }}
      </ActionButton>
      <ActionButton
        v-if="status.operation !== 'merge'"
        class="small-button"
        :busy="isRunning('skip')"
        :disabled="busy"
        @click="operation('skip')"
      >
        {{ t("Skip") }}
      </ActionButton>
      <ActionButton class="small-button danger" :busy="isRunning('abort')" :disabled="busy" @click="operation('abort')">
        {{ t("Abort") }}
      </ActionButton>
    </div>
    <!-- One at a time: a lost connection fails the action and the reading after it alike. -->
    <InlineError
      v-if="problem || (readProblem && !error)"
      class="git-problem"
      :error="(problem ?? readProblem)!"
      dismissible
      @dismiss="problem = readProblem = undefined"
    >
      <button
        v-if="problem?.remedy === 'pull' && status.upstream"
        type="button"
        class="text-button git-pull-first"
        :disabled="busy"
        @click="pullFirst"
      >
        {{ t("Pull") }}
      </button>
    </InlineError>
    <div v-if="error" class="inline-error git-message" role="alert">
      <span>{{ error }}</span><button
        type="button"
        class="icon-button"
        :aria-label="t('Dismiss')"
        @click="
          error = '';
          readProblem = undefined;
        "
      >
        <Icon name="close" :size="14" />
      </button>
    </div>
    <div v-else-if="warning && !problem && !status.operation" class="inline-notice git-message" role="alert">
      <span>{{ warning }}</span><button
        type="button"
        class="icon-button"
        :aria-label="t('Dismiss')"
        @click="warning = ''"
      >
        <Icon name="close" :size="14" />
      </button>
    </div>
    <div v-if="unavailable" class="pane-empty git-unavailable">
      <span class="empty-icon"><Icon name="git" :size="24" /></span>
      <h3>{{ t("Git unavailable") }}</h3>
      <p>
        {{
          t(
            "This directory is not a Git repository yet. Create one here to track changes, or register a repository as the workspace.",
          )
        }}
      </p>
      <ActionButton class="primary-button" :busy="isRunning('init')" :disabled="busy" @click="init">
        <Icon name="plus" :size="14" />{{ t("Initialize repository") }}
      </ActionButton>
      <details>
        <summary>{{ t("Details") }}</summary>
        <code>{{ unavailable }}</code>
      </details>
    </div>
    <div v-else-if="unread" class="pane-empty git-unread">
      <InlineError :error="unread" />
      <ActionButton class="small-button" :busy="loading" :busy-label="t('Loading…')" @click="readAgain">
        <Icon name="refresh" :size="14" />{{ t("Retry") }}
      </ActionButton>
    </div>
    <GitChanges v-else-if="view === 'changes'" @stash="stash" />
    <GitHistory v-else-if="view === 'history'" />
    <GitWorktrees v-else-if="view === 'worktrees'" @count="count => (treeCount = count)" />
    <GitStashes v-else @stash="stash()" @count="count => (stashCount = count)" />
    <GitMenu
      v-if="moreMenu"
      :x="moreMenu.x"
      :y="moreMenu.y"
      :width="240"
      :label="t('More Git actions')"
      :items="moreItems"
      :busy="busy"
      @close="moreMenu = undefined"
    />
    <GitPrompt v-if="prompt" :key="prompt.spec.title" :spec="prompt.spec" @answer="prompt.answer" />
    <GitRepoDialog v-if="showRepo" @close="showRepo = false" />
  </section>
</template>

<style>
.git-toolbar {
  gap: var(--space-2);
  min-height: 44px;
  padding: 0 var(--space-2) 0 var(--space-3);
}
.git-branch-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  font-size: var(--text-sm);
  font-weight: 600;
}
.git-worktree {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  padding: 1px 6px;
  border-radius: var(--radius-sm);
  color: var(--accent-ink);
}
.git-worktree > span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-worktree small {
  flex: none;
  font-size: var(--text-xs);
  font-weight: 400;
  color: var(--muted);
}
.git-loading {
  padding: var(--space-4);
}
.git-upstream {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font: var(--text-xs) var(--mono);
  color: var(--faint);
}
.git-sync {
  gap: 2px;
}
.git-sync-button {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 28px;
  min-width: 28px;
  padding: 0 7px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  color: var(--muted);
  font: 600 var(--text-xs) var(--mono);
  cursor: pointer;
}
.git-sync-button:hover:not(:disabled) {
  background: var(--fill);
  color: var(--ink);
}
.git-sync-button.due {
  color: var(--accent-ink);
  background: var(--accent-soft);
}
.git-sync-button:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
.git-tabs {
  display: flex;
  align-items: center;
  gap: 2px;
  padding: var(--space-1) var(--space-2) var(--space-2);
  border-bottom: 1px solid var(--fill);
  flex-shrink: 0;
  overflow-x: auto;
  scrollbar-width: none;
}
.git-tabs > button {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 6px;
  height: 28px;
  padding: 0 12px;
  border: 0;
  border-radius: var(--radius-full);
  background: none;
  color: var(--muted);
  font-size: var(--text-sm);
  font-weight: 500;
  cursor: pointer;
}
.git-tabs > button:hover {
  background: var(--fill);
  color: var(--ink);
}
.git-tabs > button.selected {
  background: var(--selected);
  color: var(--ink);
  font-weight: 600;
}
.git-tabs .count-badge {
  min-width: 0;
  padding: 0;
  background: none;
  font-weight: 400;
}
/* Held at the end of the strip: with little room it lies over the tabs instead of being cut off. */
.git-working {
  position: sticky;
  right: 0;
  z-index: 1;
  display: inline-flex;
  align-items: center;
  flex: none;
  gap: 6px;
  align-self: stretch;
  margin-left: auto;
  padding: 0 var(--space-2);
  background: var(--surface);
  font-size: var(--text-xs);
  color: var(--muted);
}
.git-operation {
  flex-shrink: 0;
}
.git-message {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  white-space: pre-wrap;
}
.git-message > span {
  flex: 1;
  min-width: 0;
  max-height: 160px;
  overflow: auto;
}
/* While an action runs the controls are disabled; a quick one finishes before
   they fade, so the pane does not blink on every stage, pull or refresh. */
.git-pane :is(button, textarea, input):disabled {
  transition: opacity var(--duration-fast) 0.25s;
}
/* The one at work shows it. The others take no press but keep their looks,
   except one that could not be used anyway (`data-off`). */
.git-pane.is-working :is(.git-toolbar, .git-operation, .git-changes) button:disabled:not([data-off]) {
  opacity: 1;
}
.git-message > .icon-button {
  width: 24px;
  height: 24px;
  color: inherit;
  opacity: 0.7;
}
.git-pane .segmented {
  display: inline-flex;
  padding: 2px;
  border-radius: var(--radius-full);
  background: var(--fill);
}
.git-pane .segmented button,
.git-repo-tabs button {
  height: 24px;
  padding: 0 10px;
  border: 0;
  border-radius: var(--radius-full);
  background: none;
  color: var(--muted);
  font-size: var(--text-xs);
  cursor: pointer;
  white-space: nowrap;
}
.git-pane .segmented button.selected,
.git-repo-tabs button.selected {
  background: var(--surface);
  color: var(--ink);
  box-shadow: var(--shadow-sm);
}
.git-repo-tabs {
  display: inline-flex;
  padding: 2px;
  border-radius: var(--radius-full);
  background: var(--fill);
}
.git-repo-tabs button {
  height: 26px;
  padding: 0 12px;
}
.git-unavailable details {
  margin-top: var(--space-3);
  max-width: 420px;
  font-size: var(--text-xs);
  color: var(--muted);
}
.git-unavailable summary {
  cursor: pointer;
}
.git-unavailable code {
  display: block;
  margin-top: var(--space-2);
  padding: var(--space-2) var(--space-3);
  border-radius: var(--radius-sm);
  background: var(--fill);
  font-family: var(--mono);
  text-align: left;
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}
@container git (max-width: 420px) {
  .git-upstream {
    display: none;
  }
}
.git-pane.is-phone .git-tabs {
  padding: 6px 10px;
}
.git-pane.is-phone .git-tabs > button {
  height: 40px;
  padding: 0 12px;
}
.git-pane.is-phone.show-diff > .git-tabs,
.git-pane.is-phone.show-diff > .git-operation {
  display: none;
}
</style>
