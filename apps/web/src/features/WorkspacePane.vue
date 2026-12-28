<script setup lang="ts">
import { computed } from "vue";
import type { EndpointProfile, GitStatus, PaneNode, ProviderKind, Session, Workspace } from "@tendly/protocol";
import { paneCheckout, paneString, paneSession, paneWorkspace } from "./pane-context";
import { placeKey } from "./checkout-place";
import NativeSessionPane from "./NativeSessionPane.vue";
import CreateSessionDialog from "./CreateSessionDialog.vue";
import SessionPane from "./SessionPane.vue";
import RemoteSessionPane from "./RemoteSessionPane.vue";
import FilePane from "./FilePane.vue";
import GitPane from "./GitPane.vue";
import OrchestratorPane from "./OrchestratorPane.vue";
import { ticketMarks } from "./orchestrator";
import { standInMachine } from "./ticket-remote";
import Icon from "./Icon.vue";
import { useI18n } from "../i18n";
const { t } = useI18n();
const props = defineProps<{
  pane: PaneNode;
  workspaces: Workspace[];
  sessions: Session[];
  profiles: EndpointProfile[];
  gitRefresh: Record<string, number>;
}>();
const emit = defineEmits<{
  openRemoteSession: [machine: { id: string; name: string }, session: { id: string; title: string; provider: string }];
  sessionChanged: [];
  newSession: [id: string | undefined, provider?: ProviderKind];
  openSession: [session: Session];
  renameRequest: [id: string];
  sessionEnvironment: [id: string];
  structuredSession: [id: string];
  profiles: [];
  revealSession: [id: string];
  keepSession: [id: string];
  /** `place`: the workspace and checkout (`placeKey`) a Git or file pane shows. */
  gitChanged: [place: string, status: GitStatus];
  openFile: [id: string, path: string, checkout: string | null];
  /** `machine`: the paired one the workspace is on, when it is not this one. */
  openReference: [
    id: string | undefined,
    reference: { path: string; line?: number; checkout?: string | null; cwd?: string; session?: string },
    machine?: { id: string; name: string },
  ];
  filesSaved: [place: string];
  browse: [id: string | undefined];
  draftCreated: [paneId: string, session: Session];
  closeDraft: [paneId: string];
  /** An escape-hatch terminal is done: its tab closes, which returns to its conversation. */
  leaveTerminal: [paneId: string];
  /** The super agent's pane made its brain: bind the pane to it. */
  brainCreated: [paneId: string, session: Session];
  /** The super agent's pane has shown the requirement it was opened on: the pane no longer asks for it. */
  requirementTaken: [pane: PaneNode];
}>();
const workspace = computed(() => paneWorkspace(props.pane, props.workspaces, props.sessions));
const session = computed(() => paneSession(props.pane, props.sessions));
const checkout = computed(() => paneCheckout(props.pane, props.sessions));
const place = computed(() => (workspace.value ? placeKey(workspace.value.id, checkout.value) : undefined));
/** A worktree's branch, as the sessions working there last recorded it, or its directory's name. */
const checkoutBranch = computed(() =>
  checkout.value
    ? (props.sessions.find(item => item.checkout_path === checkout.value)?.checkout_branch ??
      checkout.value.split(/[\\/]/).pop())
    : undefined,
);
const invalid = computed(
  () =>
    (!!paneString(props.pane, "workspace_id") && !workspace.value) ||
    (!!paneString(props.pane, "session_id") && !session.value) ||
    (!!paneString(props.pane, "path") && !workspace.value),
);
const choices = computed(() =>
  workspace.value ? props.sessions.filter(session => session.workspace_id === workspace.value!.id) : props.sessions,
);
const isAgent = computed(() => props.pane.kind === "agent_chat" || props.pane.kind === "terminal");
/** A file names its workspace in its own toolbar, so the bar above would say it twice. */
const fileShown = computed(
  () =>
    !invalid.value &&
    !!workspace.value &&
    !isAgent.value &&
    props.pane.kind !== "git_diff" &&
    !!paneString(props.pane, "path"),
);
/** A session still being set up: a tab with the form, until Create binds it to the new session. */
const draft = computed(() => isAgent.value && !session.value && props.pane.metadata?.draft === true);
/** The mark of a session that only stands in for a worker on another machine. */
const standIn = computed(() => {
  const mark = session.value && ticketMarks.value.get(session.value.id);
  return mark?.machine ? mark : undefined;
});
const draftProvider = computed(() => paneString(props.pane, "provider") as ProviderKind | undefined);
const callbacks = computed(() => {
  const id = workspace.value?.id,
    here = place.value,
    tree = checkout.value;
  return {
    newSession: (provider?: ProviderKind) => emit("newSession", id, provider),
    gitChanged: (status: GitStatus) => {
      if (here) emit("gitChanged", here, status);
    },
    openFile: (path: string) => {
      if (id) emit("openFile", id, path, tree);
    },
    filesSaved: () => {
      if (here) emit("filesSaved", here);
    },
    browse: () => emit("browse", id),
  };
});
function renameSession(id: string) {
  emit("renameRequest", id);
}
</script>
<template>
  <RemoteSessionPane
    v-if="paneString(pane, 'remote_session_id')"
    :key="`remote:${paneString(pane, 'remote_session_id')}`"
    :pane="pane"
    @open-session="(machine, session) => emit('openRemoteSession', machine, session)"
    @open-file="(machine, workspace, reference) => emit('openReference', workspace, reference, machine)"
  />
  <OrchestratorPane
    v-else-if="pane.kind === 'orchestrator'"
    :pane-id="pane.id"
    :brain-session-id="paneString(pane, 'brain_session_id')"
    :requirement-id="paneString(pane, 'requirement_id')"
    :ticket-id="paneString(pane, 'ticket_id')"
    :workspaces="workspaces"
    :sessions="sessions"
    :profiles="profiles"
    @brain-created="emit('brainCreated', pane.id, $event)"
    @requirement-taken="emit('requirementTaken', pane)"
    @open-session="emit('openSession', $event)"
    @open-remote-session="(machine, session) => emit('openRemoteSession', machine, session)"
    @changed="emit('sessionChanged')"
    @rename-request="renameSession"
    @environment="emit('sessionEnvironment', $event)"
    @profiles="emit('profiles')"
    @reveal="emit('revealSession', $event)"
    @keep="emit('keepSession', $event)"
    @open-file="(workspace, reference) => emit('openReference', workspace, reference)"
  />
  <section
    v-else
    :class="['workspace-pane', { 'agent-pane': isAgent && (!!session || draft) }]"
    :data-workspace-id="workspace?.id"
  >
    <div v-if="!fileShown" class="pane-workspace-bar">
      <span :title="checkout ?? workspace?.root_path"
        ><Icon name="folder" :size="12" />{{ workspace?.name || t("Unassigned workspace")
        }}<template v-if="checkoutBranch"> · ⎇ {{ checkoutBranch }}</template></span
      ><span class="pane-scope-label">{{ t("Fixed to this pane") }}</span>
    </div>
    <div v-if="invalid" class="pane-empty">
      <Icon name="info" :size="26" />
      <h3>{{ t("Pane source unavailable") }}</h3>
      <p>
        {{
          t(
            "This pane cannot resolve its original workspace or session. It will not use another workspace automatically.",
          )
        }}
      </p>
    </div>
    <!-- Bound to a ticket whose worker is on another machine: nobody here to talk to. -->
    <div v-else-if="session && standIn" class="pane-empty" data-stand-in>
      <Icon name="monitor" :size="26" />
      <h3>{{ t("This ticket runs on {machine}", { machine: standInMachine(standIn, t) }) }}</h3>
      <p>{{ t("Its conversation is there. The ticket shows how it stands and what you can do.") }}</p>
      <button type="button" class="small-button" @click="emit('openSession', session)">{{ t("Open ticket") }}</button>
    </div>
    <SessionPane
      v-else-if="isAgent && session"
      :key="`session:${session.id}`"
      :pane-id="pane.id"
      :session="session"
      :sessions="choices"
      :profiles="profiles"
      @changed="emit('sessionChanged')"
      @create="callbacks.newSession"
      @select="emit('openSession', $event)"
      @rename-request="renameSession"
      @environment="emit('sessionEnvironment', $event)"
      @profiles="emit('profiles')"
      @reveal="emit('revealSession', $event)"
      @keep="emit('keepSession', $event)"
      @leave="emit('leaveTerminal', pane.id)"
      @open-file="
        (reference: { path: string; line?: number; checkout?: string | null; cwd?: string; session?: string }) =>
          workspace && emit('openReference', workspace.id, reference)
      "
    />
    <CreateSessionDialog
      v-else-if="draft && workspace"
      inline
      :workspace="workspace"
      :profiles="profiles"
      :initial-provider="draftProvider"
      @close="emit('closeDraft', pane.id)"
      @created="emit('draftCreated', pane.id, $event)"
      @profiles="emit('profiles')"
    />
    <NativeSessionPane
      v-else-if="isAgent"
      :key="`${pane.id}:${workspace?.id ?? ''}`"
      :session="session"
      :sessions="choices"
      :profiles="profiles"
      :terminal="pane.kind === 'terminal'"
      @changed="emit('sessionChanged')"
      @create="callbacks.newSession"
      @select="emit('openSession', $event)"
      @environment="emit('sessionEnvironment', $event)"
      @structured="emit('structuredSession', $event)"
      @profiles="emit('profiles')"
      @open-file="
        (reference: { path: string; line?: number; checkout?: string | null; cwd?: string; session?: string }) =>
          workspace && emit('openReference', workspace.id, reference)
      "
    />
    <GitPane
      v-else-if="pane.kind === 'git_diff' && workspace"
      :key="`${pane.id}:${place}`"
      :workspace-id="workspace.id"
      :checkout="checkout"
      :refresh-token="gitRefresh[place!] ?? 0"
      @changed="callbacks.gitChanged"
      @open-file="callbacks.openFile"
    />
    <FilePane
      v-else-if="workspace"
      :key="`${pane.id}:${place}`"
      :workspace-id="workspace.id"
      :checkout="checkout"
      :path="paneString(pane, 'path')"
      :workspace-name="checkoutBranch ? `${workspace.name} ⎇ ${checkoutBranch}` : workspace.name"
      @saved="callbacks.filesSaved"
      @browse="callbacks.browse"
    />
    <div v-else class="pane-empty">
      <Icon name="folder" :size="28" />
      <h3>{{ t("Choose a workspace source") }}</h3>
      <p>{{ t("Open files or Git using a workspace shortcut in the sidebar.") }}</p>
    </div>
  </section>
</template>
<style scoped>
.workspace-pane {
  display: flex;
  flex: 1;
  min-height: 0;
  min-width: 0;
  flex-direction: column;
  height: 100%;
  overflow: hidden;
}
.pane-workspace-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex: none;
  min-height: 25px;
  padding: 4px 10px;
  border-bottom: 1px solid var(--accent-soft);
  background: var(--sunken);
  color: var(--ink-soft);
  font-size: var(--text-xs);
}
.pane-workspace-bar > span:first-child {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.pane-scope-label {
  font-size: var(--text-xs);
  color: var(--faint);
  white-space: nowrap;
}
.workspace-pane.agent-pane > .pane-workspace-bar {
  display: none;
}
@media (max-width: 650px) {
  .pane-scope-label {
    display: none;
  }
}
</style>
