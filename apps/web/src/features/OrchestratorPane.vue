<script setup lang="ts">
/**
 * The super agent (docs/super-agent.md): the brain's conversation, with what
 * waits for the person above it and the tickets in a drawer beside it. State
 * stays in compact rows the conversation cannot wash away; the conversation
 * itself is the brain's session, as anywhere else.
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { EndpointProfile, ProviderKind, Session, Workspace } from "@tendly/protocol";
import SessionPane from "./SessionPane.vue";
import ProviderIcon from "./ProviderIcon.vue";
import Icon from "./Icon.vue";
import { errorMessage } from "./api";
import { providerLabel } from "./clients";
import {
  acceptTicket,
  approveRequirement,
  attention,
  checkRequirement,
  checkTicket,
  counts,
  createBrain,
  listRequirements,
  segments,
  since,
  ticketAttention,
  ticketOrder,
  type AttentionItem,
  type RequirementView,
  type Ticket,
} from "./orchestrator";
import { useI18n } from "../i18n";

const props = defineProps<{
  paneId: string;
  brainSessionId?: string;
  requirementId?: string;
  workspaces: Workspace[];
  sessions: Session[];
  profiles: EndpointProfile[];
  /** The workspace to offer first when there is no brain yet. */
  workspaceId?: string;
}>();
const emit = defineEmits<{
  brainCreated: [session: Session];
  openSession: [session: Session];
  changed: [];
  renameRequest: [id: string];
  environment: [id: string];
  profiles: [];
  reveal: [id: string];
  keep: [id: string];
  openFile: [reference: { path: string; line?: number; checkout?: string | null; cwd?: string }];
}>();
const { t } = useI18n();

const brain = computed(() => props.sessions.find(session => session.id === props.brainSessionId));
const views = ref<RequirementView[]>([]);
const loadError = ref("");
const busy = ref("");
const now = ref(Date.now());
const selectedId = ref<string | undefined>(props.requirementId);
watch(
  () => props.requirementId,
  id => {
    if (id) selectedId.value = id;
  },
);

/** Requirements still open come first; finished ones stay reachable below. */
const shown = computed(() => {
  const open = views.value.filter(view => view.requirement.status === "draft" || view.requirement.status === "active");
  const closed = views.value.filter(view => !open.includes(view));
  return [...open, ...closed];
});
const selected = computed(() => shown.value.find(view => view.requirement.id === selectedId.value) ?? shown.value[0]);
const waiting = computed(() => attention(views.value));
const activeLines = computed(() =>
  shown.value.filter(view => view.requirement.status === "draft" || view.requirement.status === "active"),
);

let timer: ReturnType<typeof setInterval> | undefined;
async function refresh() {
  if (!props.brainSessionId) return;
  try {
    views.value = await listRequirements(props.brainSessionId);
    loadError.value = "";
  } catch (error) {
    loadError.value = errorMessage(error);
  }
  now.value = Date.now();
}
onMounted(() => {
  void refresh();
  // The ledger moves on its own (workers report, the scheduler starts them):
  // look again every few seconds while the pane is open.
  timer = setInterval(() => {
    if (document.visibilityState === "visible") void refresh();
  }, 3000);
});
onBeforeUnmount(() => clearInterval(timer));
watch(
  () => props.brainSessionId,
  () => void refresh(),
);

async function act(key: string, action: () => Promise<unknown>) {
  busy.value = key;
  try {
    await action();
    await refresh();
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    busy.value = "";
  }
}

function sessionOf(ticket: Ticket) {
  return props.sessions.find(session => session.id === ticket.session_id);
}
function open(ticket: Ticket) {
  const session = sessionOf(ticket);
  if (session) emit("openSession", session);
}

const ATTENTION_LABELS: Record<AttentionItem["kind"], string> = {
  start_failed: "Could not start",
  question: "Asks you",
  approval: "Waits for approval",
  plan: "Plan to approve",
  ready: "Ready for review",
  stuck: "Stuck",
  unreported: "Did not report",
};
const STAGE_LABELS: Record<Ticket["stage"], string> = {
  draft: "Draft",
  queued: "Queued",
  running: "Running",
  review: "In review",
  delivered: "Delivered",
  cancelled: "Cancelled",
};
const STATUS_LABELS: Record<RequirementView["requirement"]["status"], string> = {
  draft: "Draft",
  active: "Under way",
  done: "Done",
  cancelled: "Cancelled",
};
function ticketState(ticket: Ticket) {
  const need = ticketAttention(ticket);
  return need ? t(ATTENTION_LABELS[need.kind]) : t(STAGE_LABELS[ticket.stage]);
}
function dot(ticket: Ticket) {
  const need = ticketAttention(ticket);
  if (need?.kind === "ready") return "ready";
  if (need) return "waiting";
  return ticket.stage;
}

// The drawer: open on a wide pane, a toggle on a narrow one.
const root = ref<HTMLElement>();
const narrow = ref(false);
const drawerOpen = ref(true);
let observer: ResizeObserver | undefined;
onMounted(() => {
  if (!root.value || typeof ResizeObserver === "undefined") return;
  observer = new ResizeObserver(([entry]) => {
    const isNarrow = entry.contentRect.width < 820;
    if (isNarrow !== narrow.value) drawerOpen.value = !isNarrow;
    narrow.value = isNarrow;
  });
  observer.observe(root.value);
});
onBeforeUnmount(() => observer?.disconnect());

// No brain yet: choose where it lives and which client it is.
const BRAIN_CLIENTS: ProviderKind[] = ["claude_code", "codex"];
const setupWorkspace = ref(props.workspaceId ?? props.workspaces[0]?.id ?? "");
const setupClient = ref<ProviderKind>("claude_code");
const setupError = ref("");
async function setUp() {
  if (!setupWorkspace.value) return;
  busy.value = "setup";
  setupError.value = "";
  try {
    emit("brainCreated", await createBrain(setupWorkspace.value, setupClient.value));
  } catch (error) {
    setupError.value = errorMessage(error);
  } finally {
    busy.value = "";
  }
}
</script>

<template>
  <section ref="root" class="orchestrator" :class="{ narrow }">
    <div v-if="!brainSessionId || !brain" class="orchestrator-setup">
      <Icon name="spark" :size="26" />
      <h3>{{ t("Super agent") }}</h3>
      <p>
        {{
          t(
            "A coordinating session plans your requirements into tickets and hands them to Claude Code, Codex, Pi and Gemini sessions. You approve each plan before anything starts.",
          )
        }}
      </p>
      <p v-if="brainSessionId && !brain" class="orchestrator-error">{{ t("This super agent's session is gone.") }}</p>
      <label
        >{{ t("Workspace") }}
        <select v-model="setupWorkspace">
          <option v-for="workspace in workspaces" :key="workspace.id" :value="workspace.id">
            {{ workspace.name }}
          </option>
        </select></label
      >
      <div class="orchestrator-clients" role="radiogroup" :aria-label="t('Brain')">
        <button
          v-for="client in BRAIN_CLIENTS"
          :key="client"
          type="button"
          role="radio"
          :aria-checked="setupClient === client"
          :class="['small-button', { primary: setupClient === client }]"
          @click="setupClient = client"
        >
          <ProviderIcon :provider="client" :size="14" />{{ providerLabel(client) }}
        </button>
      </div>
      <button class="primary-button" :disabled="!setupWorkspace || busy === 'setup'" @click="setUp">
        {{ t("Start the super agent") }}
      </button>
      <p v-if="setupError" class="orchestrator-error">{{ setupError }}</p>
    </div>

    <template v-else>
      <div class="orchestrator-main">
        <header class="orchestrator-head">
          <span class="orchestrator-name"
            ><Icon name="spark" :size="14" />{{ t("Super agent") }}
            <small
              ><ProviderIcon :provider="brain.provider" :size="12" />{{ providerLabel(brain.provider) }}</small
            ></span
          >
          <button
            class="icon-button"
            :aria-pressed="drawerOpen"
            :aria-label="t('Tickets')"
            :title="t('Tickets')"
            @click="drawerOpen = !drawerOpen"
          >
            <Icon name="layout" :size="14" />
          </button>
        </header>

        <section v-if="waiting.length" class="orchestrator-attention" :aria-label="t('Waiting for you')">
          <h4>{{ t("Waiting for you") }} ({{ waiting.length }})</h4>
          <div
            v-for="item in waiting"
            :key="`${item.kind}:${item.ticket?.id ?? item.requirement.id}`"
            :class="['attention-row', item.kind]"
          >
            <span class="attention-kind">{{ t(ATTENTION_LABELS[item.kind]) }}</span>
            <span class="attention-what">
              <template v-if="item.ticket"
                ><ProviderIcon :provider="item.ticket.provider" :size="12" /><b>{{ item.ticket.key }}</b>
                {{ item.ticket.title }}</template
              ><template v-else
                ><b>{{ item.requirement.title }}</b> ·
                {{ t("{count} tickets", { count: Number(item.text) }) }}</template
              >
            </span>
            <span v-if="item.ticket && item.text" class="attention-text" :title="item.text">{{ item.text }}</span>
            <span class="attention-actions">
              <button
                v-if="item.kind === 'plan'"
                class="small-button primary"
                :disabled="!!busy"
                @click="act(`approve:${item.requirement.id}`, () => approveRequirement(item.requirement.id))"
              >
                {{ t("Approve start") }}
              </button>
              <button
                v-if="item.kind === 'plan'"
                class="small-button"
                @click="
                  selectedId = item.requirement.id;
                  drawerOpen = true;
                "
              >
                {{ t("Plan") }}
              </button>
              <button
                v-if="item.kind === 'ready'"
                class="small-button primary"
                :disabled="!!busy"
                @click="act(`accept:${item.ticket!.id}`, () => acceptTicket(item.ticket!.id))"
              >
                {{ t("Accept") }}
              </button>
              <button v-if="item.ticket && sessionOf(item.ticket)" class="small-button" @click="open(item.ticket)">
                {{ item.kind === "question" ? t("Answer") : t("Open") }}
              </button>
            </span>
          </div>
        </section>

        <section v-if="activeLines.length" class="orchestrator-lines" :aria-label="t('Requirements')">
          <button
            v-for="view in activeLines"
            :key="view.requirement.id"
            :class="['requirement-line', { current: selected?.requirement.id === view.requirement.id }]"
            @click="
              selectedId = view.requirement.id;
              drawerOpen = true;
            "
          >
            <span class="requirement-title">{{ view.requirement.title }}</span>
            <span class="stage-bar" aria-hidden="true"
              ><i
                v-for="segment in segments(view.progress)"
                :key="segment.stage"
                :class="segment.stage"
                :style="{ width: `${segment.share * 100}%` }"
            /></span>
            <span class="requirement-count">{{ view.progress.delivered }}/{{ view.progress.tickets }}</span>
            <span v-if="view.requirement.status === 'draft'" class="requirement-draft">{{ t("Draft") }}</span>
            <span v-if="counts(view).running" class="count running">● {{ counts(view).running }}</span>
            <span v-if="counts(view).waiting" class="count waiting">◐ {{ counts(view).waiting }}</span>
          </button>
        </section>
        <p v-if="loadError" class="orchestrator-error">{{ loadError }}</p>

        <div class="orchestrator-chat">
          <SessionPane
            :key="`brain:${brain.id}`"
            :pane-id="paneId"
            :session="brain"
            :sessions="[brain]"
            :profiles="profiles"
            @changed="emit('changed')"
            @rename-request="emit('renameRequest', $event)"
            @environment="emit('environment', $event)"
            @profiles="emit('profiles')"
            @reveal="emit('reveal', $event)"
            @keep="emit('keep', $event)"
            @open-file="emit('openFile', $event)"
          />
        </div>
      </div>

      <aside v-if="drawerOpen" class="orchestrator-drawer" :aria-label="t('Tickets')">
        <section v-if="selected" class="overview">
          <h4>
            {{ selected.requirement.title }}
            <small>{{ t(STATUS_LABELS[selected.requirement.status]) }}</small>
          </h4>
          <p v-if="selected.requirement.goal" class="overview-goal">{{ selected.requirement.goal }}</p>
          <div class="overview-bar">
            <span class="stage-bar wide" aria-hidden="true"
              ><i
                v-for="segment in segments(selected.progress)"
                :key="segment.stage"
                :class="segment.stage"
                :style="{ width: `${segment.share * 100}%` }"
            /></span>
            <b>{{ Math.round(selected.progress.estimate * 100) }}%</b>
            <small>{{ t("estimated by stage") }}</small>
          </div>
          <p v-if="selected.requirement.status === 'done'" class="overview-done">
            <Icon name="check" :size="13" />{{ t("Done: every ticket delivered and every condition met") }}
          </p>
          <p v-else-if="selected.progress.critical_path.length" class="overview-path">
            {{ t("Still to go") }}: <b>{{ selected.progress.critical_path.join(" → ") }}</b> → {{ t("delivered") }}
            <template v-if="selected.progress.off_path.length">
              · {{ t("off the path") }}: {{ selected.progress.off_path.join(", ") }}</template
            >
          </p>
          <ul v-if="selected.requirement.acceptance.length" class="overview-checks">
            <li v-for="(condition, index) in selected.requirement.acceptance" :key="index">
              <label
                ><input
                  type="checkbox"
                  :checked="condition.met"
                  :disabled="condition.kind !== 'person' || !!busy"
                  @change="
                    act(`check:${index}`, () =>
                      checkRequirement(selected!.requirement.id, index, ($event.target as HTMLInputElement).checked),
                    )
                  "
                />{{ condition.label }}</label
              >
            </li>
          </ul>
          <small class="overview-meta"
            >{{ t("Acceptance") }} {{ selected.progress.acceptance.met }}/{{ selected.progress.acceptance.total }} ·
            {{ since(selected.requirement.created_at, now) }}</small
          >
        </section>

        <section v-for="view in shown" :key="view.requirement.id" class="ticket-group">
          <h5 @click="selectedId = view.requirement.id">
            {{ view.requirement.title }}
            <small>{{ view.progress.delivered }}/{{ view.progress.tickets }}</small>
          </h5>
          <div v-for="ticket in ticketOrder(view.tickets)" :key="ticket.id" class="ticket-row-wrap">
            <button
              :class="['ticket-row', { openable: !!sessionOf(ticket) }]"
              :title="ticket.start_error ?? ticket.last_report?.summary ?? ticket.task"
              @click="open(ticket)"
            >
              <span :class="['ticket-dot', dot(ticket)]" aria-hidden="true" />
              <ProviderIcon :provider="ticket.provider" :size="13" />
              <span class="ticket-key">{{ ticket.key }}</span>
              <span class="ticket-title">{{ ticket.title }}</span>
              <span class="ticket-state">{{ ticketState(ticket) }}</span>
              <span class="ticket-since">{{ since(ticket.last_report?.created_at ?? ticket.updated_at, now) }}</span>
            </button>
            <div v-if="ticket.stage === 'review' && ticket.acceptance.length > 1" class="ticket-checks">
              <label v-for="(condition, index) in ticket.acceptance" :key="index"
                ><input
                  type="checkbox"
                  :checked="condition.met"
                  :disabled="condition.kind !== 'person' || !!busy"
                  @change="
                    act(`tcheck:${ticket.id}:${index}`, () =>
                      checkTicket(ticket.id, index, ($event.target as HTMLInputElement).checked),
                    )
                  "
                />{{ condition.label }}</label
              >
            </div>
          </div>
        </section>
        <p v-if="!shown.length" class="drawer-empty">
          {{ t("No requirements yet. Tell the super agent what you want done.") }}
        </p>
      </aside>
    </template>
  </section>
</template>

<style scoped>
.orchestrator {
  display: flex;
  flex: 1;
  min-height: 0;
  min-width: 0;
  height: 100%;
  overflow: hidden;
}
.orchestrator.narrow {
  flex-direction: column;
}
.orchestrator-main {
  display: flex;
  flex: 1;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
}
.orchestrator-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex: none;
  padding: 4px 10px;
  border-bottom: 1px solid var(--line);
  background: var(--sunken);
  font-size: var(--text-sm);
}
.orchestrator-name {
  display: flex;
  align-items: center;
  gap: 6px;
  font-weight: 600;
}
.orchestrator-name small {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--ink-soft);
  font-weight: 400;
}
.orchestrator-attention,
.orchestrator-lines {
  flex: none;
  max-height: 32%;
  overflow: auto;
  border-bottom: 1px solid var(--line);
  padding: 4px 10px;
  font-size: var(--text-sm);
}
.orchestrator-attention h4 {
  margin: 2px 0 4px;
  font-size: var(--text-xs);
  color: var(--ink-soft);
  font-weight: 600;
}
.attention-row {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 28px;
  min-width: 0;
}
.attention-kind {
  flex: none;
  width: 8em;
  font-size: var(--text-xs);
  color: var(--warn-ink);
}
.attention-row.start_failed .attention-kind,
.attention-row.stuck .attention-kind {
  color: var(--danger-ink);
}
.attention-row.ready .attention-kind {
  color: var(--ok-ink);
}
.attention-what {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  flex: none;
  max-width: 40%;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.attention-text {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
  color: var(--ink-soft);
}
.attention-actions {
  display: flex;
  gap: 4px;
  flex: none;
  margin-left: auto;
}
.requirement-line {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  min-height: 26px;
  padding: 0 4px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.requirement-line:hover,
.requirement-line.current {
  background: var(--fill);
}
.requirement-title {
  flex: 0 1 14em;
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.stage-bar {
  display: flex;
  flex: 1 1 8em;
  max-width: 14em;
  height: 6px;
  overflow: hidden;
  border-radius: var(--radius-full);
  background: var(--fill);
}
.stage-bar.wide {
  max-width: none;
}
.stage-bar i {
  display: block;
  height: 100%;
}
.stage-bar .delivered {
  background: var(--ok);
}
.stage-bar .review {
  background: var(--teal);
}
.stage-bar .running {
  background: var(--accent);
}
.stage-bar .queued {
  background: var(--line-strong);
}
.requirement-count,
.count,
.requirement-draft {
  flex: none;
  font-size: var(--text-xs);
  color: var(--ink-soft);
}
.count.running {
  color: var(--accent-ink);
}
.count.waiting {
  color: var(--warn-ink);
}
.orchestrator-chat {
  display: flex;
  flex: 1;
  min-height: 0;
  flex-direction: column;
  /* Its empty state centres itself; it must not spill over the rows above. */
  position: relative;
  overflow: hidden;
}
.orchestrator-drawer {
  flex: none;
  width: 360px;
  overflow: auto;
  border-left: 1px solid var(--line);
  background: var(--sunken);
  padding: 8px 10px;
  font-size: var(--text-sm);
}
.narrow .orchestrator-drawer {
  width: auto;
  max-height: 45%;
  border-left: 0;
  border-top: 1px solid var(--line);
}
.overview {
  margin-bottom: 10px;
  padding: 8px 10px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--surface);
}
.overview h4 {
  margin: 0 0 4px;
  font-size: var(--text-md);
}
.overview-goal {
  margin: 0 0 6px;
  color: var(--ink-soft);
  font-size: var(--text-xs);
}
.overview-bar {
  display: flex;
  align-items: center;
  gap: 6px;
}
.overview-bar small,
.overview-meta {
  color: var(--faint);
  font-size: var(--text-xs);
}
.overview-path,
.overview-done {
  margin: 6px 0;
  font-size: var(--text-xs);
}
.overview-done {
  display: flex;
  align-items: center;
  gap: 4px;
  color: var(--ok-ink);
}
.overview-checks {
  margin: 4px 0;
  padding: 0;
  list-style: none;
  font-size: var(--text-xs);
}
.overview-checks label,
.ticket-checks label {
  display: flex;
  align-items: center;
  gap: 5px;
}
.ticket-group h5 {
  display: flex;
  justify-content: space-between;
  margin: 8px 0 2px;
  font-size: var(--text-xs);
  color: var(--ink-soft);
  cursor: pointer;
}
.ticket-row {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  min-height: 26px;
  padding: 0 4px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  text-align: left;
}
.ticket-row.openable {
  cursor: pointer;
}
.ticket-row.openable:hover {
  background: var(--fill);
}
.ticket-dot {
  flex: none;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--line-strong);
}
.ticket-dot.running {
  background: var(--accent);
}
.ticket-dot.waiting {
  background: var(--warn);
}
.ticket-dot.ready,
.ticket-dot.review {
  background: var(--teal);
}
.ticket-dot.delivered {
  background: var(--ok);
}
.ticket-dot.cancelled {
  background: transparent;
  border: 1px solid var(--line-strong);
}
.ticket-key {
  flex: none;
  font-weight: 600;
}
.ticket-title {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.ticket-state,
.ticket-since {
  flex: none;
  color: var(--ink-soft);
  font-size: var(--text-xs);
}
.ticket-since {
  width: 3em;
  text-align: right;
  color: var(--faint);
}
.ticket-checks {
  padding: 0 0 4px 26px;
  font-size: var(--text-xs);
}
.drawer-empty {
  color: var(--faint);
  font-size: var(--text-xs);
}
.orchestrator-setup {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  max-width: 440px;
  margin: auto;
  padding: 24px;
  text-align: center;
}
.orchestrator-setup h3 {
  margin: 0;
}
.orchestrator-setup p {
  margin: 0;
  color: var(--ink-soft);
}
.orchestrator-setup label {
  display: flex;
  flex-direction: column;
  gap: 4px;
  width: 100%;
  text-align: left;
  font-size: var(--text-sm);
}
.orchestrator-clients {
  display: flex;
  gap: 6px;
}
.orchestrator-clients .small-button {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.orchestrator-error {
  margin: 4px 10px;
  color: var(--danger-ink);
  font-size: var(--text-xs);
}
</style>
