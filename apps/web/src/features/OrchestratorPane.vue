<script setup lang="ts">
/**
 * The super agent (docs/super-agent.md, prototype in
 * docs/assets/super-agent-prototype.html): the brain's conversation, what
 * waits for the person above it, and the tickets in a drawer beside it.
 * State stays in compact rows the conversation cannot wash away.
 */
import { computed, onBeforeUnmount, onMounted, provide, ref, watch } from "vue";
import type { EndpointProfile, ProviderKind, Session, Workspace } from "@tendly/protocol";
import SessionPane from "./SessionPane.vue";
import ProviderIcon from "./ProviderIcon.vue";
import { errorMessage } from "./api";
import { providerLabel } from "./clients";
import {
  acceptTicket,
  acceptanceDetail,
  acceptanceStatus,
  approveRequirement,
  attention,
  checkRequirement,
  checkTicket,
  counts,
  createBrain,
  hasAutoChecks,
  hasFailedChecks,
  isAcceptanceRunning,
  recheckRequirement,
  recheckTicket,
  superAgentName,
  getSettings,
  saveSettings,
  setExecutor,
  listRequirements,
  requirementSummary,
  segments,
  since,
  ticketAttention,
  ticketFileReference,
  ticketOrder,
  unmetConditions,
  waitingOn,
  type Acceptance,
  type AttentionItem,
  type Deliverable,
  type RequirementView,
  type SchedulerSettings,
  type Ticket,
} from "./orchestrator";
import { ORCHESTRATOR_CHAT } from "./orchestrator-chat";
import { FileRefButton, InlineFileText } from "./MarkdownContent";
import OrchestratorPlan from "./OrchestratorPlan.vue";
import { formatChord } from "./shortcuts";
import { batchPlan, reachable, runBatch, type BatchAction, type BatchOutcome } from "./orchestrator-batch";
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
  openFile: [reference: { path: string; line?: number; checkout?: string | null; cwd?: string; session?: string }];
}>();
const { t } = useI18n();

const brain = computed(() => props.sessions.find(session => session.id === props.brainSessionId));
const views = ref<RequirementView[]>([]);
const settings = ref<SchedulerSettings>({ slots: 4 });
const slots = computed(() => settings.value.slots);
const paused = computed(() => !!settings.value.paused);
/** Stop starting new workers, or start again; running ones are left alone. */
function togglePause() {
  const next = { ...settings.value, paused: !paused.value };
  void act("pause", async () => (settings.value = await saveSettings(next)));
}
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

const open = computed(() =>
  views.value.filter(view => view.requirement.status === "draft" || view.requirement.status === "active"),
);
const closed = computed(() => views.value.filter(view => !open.value.includes(view)));
const selected = computed(
  () =>
    views.value.find(view => view.requirement.id === selectedId.value) ??
    open.value.find(view => view.requirement.status === "active") ??
    open.value[0],
);
const waiting = computed(() => attention(views.value));
const running = computed(() =>
  views.value.reduce((sum, view) => sum + view.tickets.filter(ticket => ticket.stage === "running").length, 0),
);
const ticketCount = computed(() => open.value.reduce((sum, view) => sum + view.progress.tickets, 0));

let timer: ReturnType<typeof setInterval> | undefined;
async function refresh() {
  if (!props.brainSessionId) return;
  try {
    views.value = await listRequirements(props.brainSessionId);
    loadError.value = "";
    // Another window may pause or resize the slots.
    void getSettings()
      .then(value => (settings.value = value))
      .catch(() => undefined);
  } catch (error) {
    loadError.value = errorMessage(error);
  }
  now.value = Date.now();
}
onMounted(() => {
  void refresh();
  // The ledger moves on its own (workers report, the scheduler starts them).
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
const sessionOf = (ticket: Ticket) => props.sessions.find(session => session.id === ticket.session_id);
function openTicket(ticket: Ticket) {
  const session = sessionOf(ticket);
  if (session) emit("openSession", session);
}
function openTicketFile(
  ticket: Ticket | undefined,
  reference: { path: string; line?: number },
  reportCheckout?: string | null,
) {
  emit(
    "openFile",
    ticketFileReference(reference, ticket, props.sessions, {
      reportCheckout,
      fallbackCheckout: brain.value?.checkout_path ?? null,
      fallbackSession: brain.value?.id,
    }),
  );
}
const refFor = (ticket?: Ticket) => (reference: { path: string; line?: number }) => openTicketFile(ticket, reference);

// ⌥↑ / ⌥↓ move through what waits for the person; Enter on a row does its main
// action. One item at a time: there is no "approve everything".
const current = ref(0);
const MOVE_KEYS = `${formatChord({ key: "↑", alt: true })} ${formatChord({ key: "↓", alt: true })}`;
const attRows: (HTMLElement | null)[] = [];
watch(
  () => waiting.value.length,
  length => {
    if (current.value >= length) current.value = Math.max(0, length - 1);
  },
);
function moveAttention(event: KeyboardEvent) {
  if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
  if (!waiting.value.length) return;
  event.preventDefault();
  const step = event.key === "ArrowDown" ? 1 : -1;
  current.value = (current.value + step + waiting.value.length) % waiting.value.length;
  attRows[current.value]?.focus();
}
const acceptBlocked = ref<string | null>(null);
async function handleAccept(ticket: Ticket, force = false) {
  busy.value = `accept:${ticket.id}`;
  try {
    const view = await acceptTicket(ticket.id, force);
    const updated = view.tickets.find(item => item.id === ticket.id);
    if (updated && updated.stage !== "delivered") {
      acceptBlocked.value = updated.id;
      selectedId.value = updated.requirement_id;
    } else if (acceptBlocked.value === ticket.id) {
      acceptBlocked.value = null;
    }
    await refresh();
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    busy.value = "";
  }
}
function conditionBadge(condition: Acceptance): { tone: string; label: string } {
  const status = acceptanceStatus(condition);
  if (status === "running") return { tone: "run", label: t("Checking…") };
  if (status === "failed") return { tone: "d", label: t("Failed") };
  if (status === "passed") return { tone: "r", label: condition.manual ? t("Manual") : t("Passed") };
  if (condition.kind === "review") return { tone: "w", label: t("Waiting for review") };
  if (condition.kind === "person") return { tone: "i", label: t("Waiting for confirmation") };
  return { tone: "i", label: t("Pending") };
}
function showAttentionChecks(ticket: Ticket): boolean {
  return (
    acceptBlocked.value === ticket.id || hasFailedChecks(ticket.acceptance) || isAcceptanceRunning(ticket.acceptance)
  );
}
function primary(item: AttentionItem) {
  if (busy.value) return;
  if (item.kind === "plan") void act(`approve:${item.requirement.id}`, () => approveRequirement(item.requirement.id));
  else if (item.kind === "ready") void handleAccept(item.ticket!);
  else if (item.ticket) openTicket(item.ticket);
}

// The drawer's batch bar: pick tickets, then send, steer or interrupt their workers at once.
const picked = ref(new Set<string>());
const pickedTickets = computed(() =>
  views.value.flatMap(view => view.tickets).filter(ticket => picked.value.has(ticket.id) && reachable(ticket)),
);
function pick(ticket: Ticket, on: boolean) {
  const next = new Set(picked.value);
  if (on) next.add(ticket.id);
  else next.delete(ticket.id);
  picked.value = next;
}
const batchText = ref("");
const batchOutcome = ref<BatchOutcome[]>([]);
async function batch(action: BatchAction) {
  const content = batchText.value.trim();
  if (action !== "interrupt" && !content) return;
  busy.value = `batch:${action}`;
  try {
    batchOutcome.value = await runBatch(batchPlan(action, pickedTickets.value), content);
    if (action !== "interrupt" && batchOutcome.value.some(step => step.call && !step.error)) batchText.value = "";
    await refresh();
  } finally {
    busy.value = "";
  }
}
/** One line for what the last batch did: who got it, who did not and why. */
const batchLine = computed(() => {
  const keys = (steps: BatchOutcome[]) => steps.map(step => step.ticket.key).join(", ");
  const done = batchOutcome.value.filter(step => step.call && !step.error && !step.queued),
    queued = batchOutcome.value.filter(step => step.queued && !step.error),
    busyOnes = batchOutcome.value.filter(step => step.skip === "busy"),
    idle = batchOutcome.value.filter(step => step.skip === "idle"),
    failed = batchOutcome.value.filter(step => step.error);
  return [
    done.length ? t("Reached {keys}", { keys: keys(done) }) : "",
    queued.length ? t("{keys} cannot steer: it gets it next turn", { keys: keys(queued) }) : "",
    busyOnes.length ? t("{keys} is working: steer it or wait", { keys: keys(busyOnes) }) : "",
    idle.length ? t("{keys} was not running", { keys: keys(idle) }) : "",
    ...failed.map(step => `${step.ticket.key}: ${step.error}`),
  ]
    .filter(Boolean)
    .join(" · ");
});

// The brain's conversation reads the ledger too: plans as tables, reports folded.
const conversationOnly = ref(false);
provide(ORCHESTRATOR_CHAT, {
  views,
  conversationOnly,
  busy,
  profiles: computed(() => props.profiles),
  setExecutor: (id, provider, endpoint) => void act(`executor:${id}`, () => setExecutor(id, provider, endpoint)),
  approve: id => void act(`approve:${id}`, () => approveRequirement(id)),
  openTicket: id => {
    const ticket = views.value.flatMap(view => view.tickets).find(item => item.id === id);
    if (ticket) openTicket(ticket);
  },
  openTicketFile: (id, reference, reportCheckout) => {
    const ticket = views.value.flatMap(view => view.tickets).find(item => item.id === id);
    openTicketFile(ticket, reference, reportCheckout);
  },
});

/** The mark, tone and label each kind of waiting item gets. */
const ATTENTION: Record<AttentionItem["kind"], { mark: string; tone: string; label: string }> = {
  start_failed: { mark: "×", tone: "d", label: "Could not start" },
  question: { mark: "?", tone: "q", label: "Waiting for your answer" },
  approval: { mark: "!", tone: "w", label: "Waits for approval" },
  plan: { mark: "▤", tone: "w", label: "Plan to approve" },
  ready: { mark: "✓", tone: "r", label: "Waiting for your review" },
  stuck: { mark: "!", tone: "d", label: "Stuck" },
  unreported: { mark: "…", tone: "d", label: "Did not report" },
};
const STAGE: Record<Ticket["stage"], { tone: string; label: string }> = {
  draft: { tone: "i", label: "Draft" },
  queued: { tone: "i", label: "Queued" },
  running: { tone: "run", label: "Running" },
  review: { tone: "r", label: "Waiting for your review" },
  delivered: { tone: "r", label: "Delivered" },
  cancelled: { tone: "i", label: "Cancelled" },
};
const DELIVERABLE: Record<Deliverable, string> = {
  code: "Code",
  file: "File",
  conclusion: "Conclusion",
  external: "External",
};
function pill(ticket: Ticket, tickets: readonly Ticket[]) {
  const need = ticketAttention(ticket);
  if (need) return { tone: ATTENTION[need.kind].tone, label: t(ATTENTION[need.kind].label) };
  const stage = STAGE[ticket.stage];
  const blockers = ticket.stage === "queued" ? waitingOn(ticket, tickets) : [];
  return {
    tone: stage.tone,
    label: blockers.length ? `${t(stage.label)} · ${t("after {keys}", { keys: blockers.join(" ") })}` : t(stage.label),
  };
}
function dot(ticket: Ticket) {
  const need = ticketAttention(ticket);
  if (need?.kind === "ready") return "ok";
  if (need?.kind === "question") return "q";
  if (need) return "w";
  return ({ running: "run", delivered: "ok", review: "ok" } as Record<string, string>)[ticket.stage] ?? "i";
}
<<<<<<< HEAD
const noteOf = (ticket: Ticket) => ticket.start_error ?? ticket.last_report?.summary ?? "";
const branchOf = (ticket: Ticket) => sessionOf(ticket)?.checkout_branch ?? ticket.checkout_branch ?? "";
/** What a requirement's line says after its bar: what it waits on, or how far it is from done. */
function lineNote(view: RequirementView) {
  if (view.requirement.status === "draft") return t("Draft");
  const first = view.tickets.map(ticketAttention).find(Boolean);
  if (first) return `◐ ${t(ATTENTION[first.kind].label)}`;
  const left = view.progress.critical_path.length;
  return left ? t("{count} steps left", { count: left }) : "";
}
=======
function subline(ticket: Ticket) {
  const branch = sessionOf(ticket)?.checkout_branch;
  return [ticket.start_error ?? ticket.last_report?.summary, branch].filter(Boolean).join(" · ");
}
const summary = computed(() => requirementSummary(open.value, t));
>>>>>>> tendly/layout

// The drawer's filter, and the drawer itself: open on a wide pane, a toggle on a narrow one.
type Filter = "all" | "waiting" | "running";
const filter = ref<Filter>("all");
function visible(ticket: Ticket) {
  if (filter.value === "waiting") return !!ticketAttention(ticket);
  if (filter.value === "running") return ticket.stage === "running";
  return true;
}
const collapsed = ref<Set<string>>(new Set());
function toggleGroup(id: string) {
  const next = new Set(collapsed.value);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  collapsed.value = next;
}
const root = ref<HTMLElement>();
const narrow = ref(false);
const drawerOpen = ref(true);
let sheetTouchY: number | undefined;
function onSheetTouchStart(event: TouchEvent) {
  sheetTouchY = event.touches[0]?.clientY;
}
function onSheetTouchEnd(event: TouchEvent, openDrawer: boolean) {
  const start = sheetTouchY;
  sheetTouchY = undefined;
  const end = event.changedTouches[0]?.clientY;
  if (start === undefined || end === undefined) return;
  const dy = end - start;
  if (openDrawer && dy < -28) drawerOpen.value = true;
  else if (!openDrawer && dy > 40) drawerOpen.value = false;
}
let observer: ResizeObserver | undefined;
onMounted(() => {
  if (!root.value || typeof ResizeObserver === "undefined") return;
  observer = new ResizeObserver(([entry]) => {
    const isNarrow = entry.contentRect.width < 860;
    if (isNarrow !== narrow.value) drawerOpen.value = !isNarrow;
    narrow.value = isNarrow;
  });
  observer.observe(root.value);
});
onBeforeUnmount(() => observer?.disconnect());

/** The overview's checklist: the requirement's own conditions, then each ticket's, marked with its key. */
const checklist = computed(() => {
  const view = selected.value;
  if (!view) return [];
  const reqEditable = view.requirement.status === "active";
  return [
    ...view.requirement.acceptance.map((condition, index) => ({
      condition,
      index,
      target: "requirement" as const,
      targetId: view.requirement.id,
      key: "",
      ticket: undefined as Ticket | undefined,
      editable: reqEditable,
      canRecheck: false,
    })),
    ...view.tickets
      .filter(ticket => ticket.stage !== "cancelled")
      .flatMap(ticket => {
        const editable =
          reqEditable && ticket.stage !== "draft" && ticket.stage !== "delivered" && ticket.stage !== "cancelled";
        const firstAuto = ticket.acceptance.findIndex(c => c.kind === "command" || c.kind === "file");
        return ticket.acceptance.map((condition, index) => ({
          condition,
          index,
          target: "ticket" as const,
          targetId: ticket.id,
          key: ticket.key,
          ticket,
          editable,
          canRecheck: editable && index === firstAuto,
        }));
      }),
  ];
});
const canRecheckSelectedRequirement = computed(
  () =>
    !!selected.value &&
    selected.value.requirement.status === "active" &&
    hasAutoChecks(selected.value.requirement.acceptance),
);
function toggleCondition(
  item: { target: "requirement" | "ticket"; targetId: string; index: number },
  checked: boolean,
) {
  void act(`check:${item.target}:${item.targetId}:${item.index}`, () =>
    item.target === "requirement"
      ? checkRequirement(item.targetId, item.index, checked)
      : checkTicket(item.targetId, item.index, checked),
  );
}
const barSegments = (view: RequirementView) => segments(view.progress).filter(segment => segment.stage !== "queued");

// No brain yet: choose where it lives and which client it is.
const BRAIN_CLIENTS: ProviderKind[] = ["claude_code", "codex"];
const setupWorkspace = ref(props.workspaceId ?? props.workspaces[0]?.id ?? "");
const setupClient = ref<ProviderKind>("claude_code");
/** Empty: the person's default endpoint for that client. */
const setupEndpoint = ref("");
const setupProfiles = computed(() => props.profiles.filter(profile => profile.provider === setupClient.value));
watch(setupClient, () => (setupEndpoint.value = ""));
/** The endpoint the brain runs on: the same one its composer shows and changes. */
const brainEndpoint = computed(() => {
  const session = brain.value;
  if (!session) return "";
  return (
    props.profiles.find(profile => profile.id === session.endpoint_profile_id)?.name ??
    session.endpoint_snapshot?.name ??
    ""
  );
});
const setupName = ref("");
const setupWorkspaceName = computed(() => props.workspaces.find(w => w.id === setupWorkspace.value)?.name ?? "");
/** What the header calls this one: its name, else its workspace's. */
const title = computed(() => {
  const session = brain.value;
  if (!session) return t("Super agent");
  return (
    superAgentName(session, props.workspaces.find(w => w.id === session.workspace_id)?.name ?? "") || t("Super agent")
  );
});
const setupError = ref("");
async function setUp() {
  if (!setupWorkspace.value) return;
  busy.value = "setup";
  setupError.value = "";
  try {
    emit(
      "brainCreated",
      await createBrain(setupWorkspace.value, setupClient.value, setupEndpoint.value || null, setupName.value),
    );
  } catch (error) {
    setupError.value = errorMessage(error);
  } finally {
    busy.value = "";
  }
}
</script>

<template>
  <section
    ref="root"
    :class="['orch', { narrow, 'drawer-closed': !drawerOpen || !brain }]"
    @keydown.capture="moveAttention"
  >
    <div v-if="!brainSessionId || !brain" class="orch-setup">
      <span class="orch-star big">★</span>
      <h3>{{ t("Super agent") }}</h3>
      <p>
        {{
          t(
            "A coordinating session plans your requirements into tickets and hands them to Claude Code, Codex, Pi and Gemini sessions. You approve each plan before anything starts.",
          )
        }}
      </p>
      <p v-if="brainSessionId && !brain" class="orch-error">{{ t("This super agent's session is gone.") }}</p>
      <label
        >{{ t("Workspace") }}
        <select v-model="setupWorkspace">
          <option v-for="workspace in workspaces" :key="workspace.id" :value="workspace.id">
            {{ workspace.name }}
          </option>
        </select></label
      >
      <label
        >{{ t("Name") }}
        <input v-model="setupName" :placeholder="setupWorkspaceName" maxlength="60" @keydown.enter="setUp"
      /></label>
      <div class="orch-seg" role="radiogroup" :aria-label="t('Client')">
        <button
          v-for="client in BRAIN_CLIENTS"
          :key="client"
          type="button"
          role="radio"
          :aria-checked="setupClient === client"
          :class="{ on: setupClient === client }"
          @click="setupClient = client"
        >
          <ProviderIcon :provider="client" :size="13" />{{ providerLabel(client) }}
        </button>
      </div>
      <label
        >{{ t("Endpoint") }}
        <select v-model="setupEndpoint">
          <option value="">{{ t("Default endpoint") }}</option>
          <option v-for="profile in setupProfiles" :key="profile.id" :value="profile.id">{{ profile.name }}</option>
        </select></label
      >
      <button class="primary-button" :disabled="!setupWorkspace || busy === 'setup'" @click="setUp">
        {{ t("Start the super agent") }}
      </button>
      <p v-if="setupError" class="orch-error">{{ setupError }}</p>
    </div>

    <template v-else>
      <div class="orch-main">
        <header class="orch-head">
          <button class="orch-title" :title="t('Rename')" @click="emit('renameRequest', brain.id)">
            <span class="orch-star">★</span>{{ title }}
          </button>
          <span
            class="orch-chip orch-brain-chip"
            :title="t('The super agent is the conversation below: change its endpoint and model under the message box')"
            ><ProviderIcon :provider="brain.provider" :size="13" />{{ providerLabel(brain.provider)
            }}<template v-if="brainEndpoint"> · {{ brainEndpoint }}</template></span
          >
          <span class="orch-chip" :title="t('Worker sessions running at once; your own sessions do not count')"
            >{{ t("Slots") }} {{ running }}/{{ slots }}</span
          >
          <span class="orch-spacer" />
          <button
            :class="['orch-chip', 'button', { paused }]"
            :disabled="busy === 'pause'"
            :aria-pressed="paused"
            :title="
              paused
                ? t('Queued tickets start again as slots allow')
                : t('Start no new workers; those running go on and still report')
            "
            @click="togglePause"
          >
            {{ paused ? `▶ ${t("Resume dispatch")}` : `‖ ${t("Pause dispatch")}` }}
          </button>
          <button v-if="!drawerOpen && !narrow" class="orch-chip button" @click="drawerOpen = true">
            {{ t("Tickets") }} {{ ticketCount }} ▸
          </button>
        </header>

        <section v-if="waiting.length" class="orch-att" :aria-label="t('Waiting for you')">
          <div class="att-head">
            ◐ {{ t("Waiting for you") }} · {{ waiting.length
            }}<span class="att-keys">{{ t("{keys} to move · no approve-all", { keys: MOVE_KEYS }) }}</span>
          </div>
          <template v-for="(item, index) in waiting" :key="`${item.kind}:${item.ticket?.id ?? item.requirement.id}`">
            <div
              :ref="row => (attRows[index] = row as HTMLElement | null)"
              :class="['att-row', { first: index === current }]"
              tabindex="0"
              @focus="current = index"
              @keydown.enter.self.prevent="primary(item)"
            >
              <span :class="['att-mark', ATTENTION[item.kind].tone]">{{ ATTENTION[item.kind].mark }}</span>
              <span class="att-who">
                <template v-if="item.ticket"
                  ><ProviderIcon :provider="item.ticket.provider" :size="13" />{{ item.ticket.key }}
                  {{ item.ticket.title }}</template
                ><template v-else>{{ item.requirement.title }}</template>
              </span>
              <span class="att-what">
                <template v-if="item.kind === 'plan'">{{
                  t("Plan to approve: {count} tickets", { count: Number(item.text) })
                }}</template>
                <template v-else-if="item.kind === 'question'"
                  >“<InlineFileText :text="item.text" :open-file="refFor(item.ticket)" />”</template
                >
                <template v-else
                  >{{ t(ATTENTION[item.kind].label)
                  }}<template v-if="item.text">
                    · <InlineFileText :text="item.text" :open-file="refFor(item.ticket)" /></template
                ></template>
                <span v-if="item.ticket" class="att-req"> · {{ item.requirement.title }}</span>
              </span>
              <span class="att-actions">
                <template v-if="item.kind === 'plan'">
                  <button
                    class="orch-btn ok"
                    :disabled="!!busy"
                    @click="act(`approve:${item.requirement.id}`, () => approveRequirement(item.requirement.id))"
                  >
                    {{ t("Approve start") }}
                  </button>
                  <button class="orch-btn" @click="((selectedId = item.requirement.id), (drawerOpen = true))">
                    {{ t("Plan") }}
                  </button>
                </template>
                <button
                  v-if="item.kind === 'ready'"
                  class="orch-btn ok"
                  :disabled="!!busy"
                  @click="handleAccept(item.ticket!)"
                >
                  {{ t("Accept") }}
                </button>
                <button v-if="item.ticket && sessionOf(item.ticket)" class="orch-btn" @click="openTicket(item.ticket)">
                  {{ item.kind === "question" ? t("Answer") : item.kind === "ready" ? t("Review") : t("Open") }}
                </button>
              </span>
            </div>
            <div v-if="item.kind === 'ready' && item.ticket && showAttentionChecks(item.ticket)" class="att-checks">
              <div class="att-checks-head">
                <span class="att-checks-msg">{{
                  t("Cannot deliver yet — {count} unmet", { count: unmetConditions(item.ticket.acceptance).length })
                }}</span>
                <span class="att-checks-act">
                  <button
                    v-if="hasAutoChecks(item.ticket.acceptance)"
                    type="button"
                    class="orch-btn"
                    :disabled="!!busy"
                    @click="act(`recheck:${item.ticket!.id}`, () => recheckTicket(item.ticket!.id))"
                  >
                    {{ t("Recheck") }}
                  </button>
                  <button
                    v-if="unmetConditions(item.ticket.acceptance).length"
                    type="button"
                    class="orch-btn"
                    :disabled="!!busy"
                    @click="handleAccept(item.ticket!, true)"
                  >
                    {{ t("Accept anyway") }}
                  </button>
                  <button
                    v-if="acceptBlocked === item.ticket.id"
                    type="button"
                    class="ac-dismiss"
                    :aria-label="t('Dismiss')"
                    @click="acceptBlocked = null"
                  >
                    ×
                  </button>
                </span>
              </div>
              <div v-for="entry in unmetConditions(item.ticket.acceptance)" :key="entry.index" class="att-check-item">
                <div class="att-check-row">
                  <span :class="['pill', conditionBadge(entry.condition).tone]">{{
                    conditionBadge(entry.condition).label
                  }}</span>
                  <span class="att-check-label" :title="acceptanceDetail(entry.condition)">{{
                    entry.condition.label
                  }}</span>
                  <code v-if="acceptanceDetail(entry.condition)" class="ac-detail">{{
                    acceptanceDetail(entry.condition)
                  }}</code>
                </div>
                <pre v-if="entry.condition.output" class="ac-out">{{ entry.condition.output }}</pre>
              </div>
            </div>
          </template>
        </section>

        <nav class="orch-prog" :aria-label="t('Requirements')">
          <button
            type="button"
            class="prog-summary"
            :title="summary.count ? t('Show tickets') : undefined"
            @click="drawerOpen = true"
          >
            <span :class="['prog-label', { empty: !summary.count }]">{{ summary.label }}</span>
            <span v-if="summary.count" class="seg5 prog-bar"
              ><i
                v-for="segment in summary.segments.filter(item => item.stage !== 'queued')"
                :key="segment.stage"
                :class="segment.stage"
                :style="{ width: `${segment.share * 100}%` }"
            /></span>
            <span v-if="summary.detail" class="prog-detail">{{ summary.detail }}</span>
          </button>
          <span class="orch-spacer" />
          <button
            class="orch-chip button"
            :aria-pressed="conversationOnly"
            @click="conversationOnly = !conversationOnly"
          >
            {{ conversationOnly ? t("Conversation only") : t("With events") }} ▾
          </button>
        </nav>
        <p v-if="loadError" class="orch-error">{{ loadError }}</p>

        <div class="orch-chat">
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
          >
            <template v-if="narrow && !drawerOpen" #before-composer>
              <button
                type="button"
                class="orch-sheet-handle"
                :aria-label="t('Show tickets')"
                :title="t('Show tickets')"
                @click="drawerOpen = true"
                @touchstart.passive="onSheetTouchStart"
                @touchend.passive="onSheetTouchEnd($event, true)"
              >
                <i class="orch-sheet-grab" aria-hidden="true" />
                <span class="orch-sheet-row">
                  <b>{{ t("Tickets") }}</b>
                  <span class="orch-sheet-count">{{ ticketCount }}</span>
                  <span class="orch-spacer" />
                  <span v-if="waiting.length" class="orch-sheet-stat wait">
                    <i class="orch-sheet-dot wait" />{{ t("{count} waiting", { count: waiting.length }) }}
                  </span>
                  <span v-if="running" class="orch-sheet-stat run">
                    <i class="orch-sheet-dot run" />{{ t("{count} running", { count: running }) }}
                  </span>
                </span>
              </button>
            </template>
          </SessionPane>
        </div>
      </div>

      <button
        v-if="narrow && drawerOpen"
        type="button"
        class="orch-scrim"
        :aria-label="t('Close')"
        @click="drawerOpen = false"
      />
      <aside
        v-if="drawerOpen"
        class="orch-drawer"
        @keydown.esc="narrow && (drawerOpen = false)"
        :aria-label="t('Tickets')"
      >
        <header class="dh" @touchstart.passive="onSheetTouchStart" @touchend.passive="onSheetTouchEnd($event, false)">
          <b>{{ t("Tickets") }}</b><span class="dh-count">{{ ticketCount }}</span>
          <div class="orch-seg small" role="tablist">
            <button
              role="tab"
              :aria-selected="filter === 'all'"
              :class="{ on: filter === 'all' }"
              @click="filter = 'all'"
            >
              {{ t("All") }}
            </button>
            <button
              role="tab"
              :aria-selected="filter === 'waiting'"
              :class="{ on: filter === 'waiting' }"
              @click="filter = 'waiting'"
            >
              {{ t("For you") }} {{ waiting.length }}
            </button>
            <button
              role="tab"
              :aria-selected="filter === 'running'"
              :class="{ on: filter === 'running' }"
              @click="filter = 'running'"
            >
              {{ t("Running") }} {{ running }}
            </button>
          </div>
          <button
            class="dh-close"
            :aria-label="t('Hide tickets')"
            :title="t('Hide tickets')"
            @click="drawerOpen = false"
          >
            ◂
          </button>
        </header>

        <div class="drawer-scroll">
          <section v-if="selected" class="ov">
            <div class="ov-h">
              <span class="ov-title">{{ selected.requirement.title }}</span><small>{{ t("estimated by stage") }}</small
              ><span class="ov-pct">{{ Math.round(selected.progress.estimate * 100) }}%</span>
            </div>
            <span class="seg5 tall"
              ><i
                v-for="segment in barSegments(selected)"
                :key="segment.stage"
                :class="segment.stage"
                :style="{ width: `${segment.share * 100}%` }"
            /></span>
            <div class="lg">
              <span v-for="segment in segments(selected.progress)" :key="segment.stage"
                ><i :class="segment.stage" />{{ t(STAGE[segment.stage].label) }} {{ segment.count }}</span
              >
            </div>
            <div v-if="selected.requirement.status === 'done'" class="cp done">
              ✓ {{ t("Done: every ticket delivered and every condition met") }}
            </div>
            <div v-else-if="selected.progress.critical_path.length" class="cp">
              {{ t("Still to go") }}:
              <template v-for="(key, index) in selected.progress.critical_path" :key="key"
                ><b :class="{ now: index === 0 }">{{ key }}</b
                ><span class="arr">→</span></template
              ><b>{{ t("delivered") }}</b>
              <div v-if="selected.progress.off_path.length" class="cp-off">
                {{ t("{keys} off the critical path", { keys: selected.progress.off_path.join("、") }) }}
              </div>
            </div>
            <div v-if="checklist.length" class="ac">
              <div v-for="item in checklist" :key="`${item.target}:${item.targetId}:${item.index}`" class="ac-item">
                <div class="ac-row">
                  <label :class="{ met: item.condition.met }" :title="acceptanceDetail(item.condition)">
                    <input
                      type="checkbox"
                      :checked="item.condition.met"
                      :disabled="!!busy || !item.editable"
                      @change="toggleCondition(item, ($event.target as HTMLInputElement).checked)"
                    />
                    <span class="ac-label"
                      ><InlineFileText :text="item.condition.label" :open-file="refFor(item.ticket)" /><template
                        v-if="
                          item.condition.kind === 'file' &&
                          item.condition.path &&
                          !item.condition.label.includes(item.condition.path)
                        "
                      >
                        <FileRefButton :path="item.condition.path" :open-file="refFor(item.ticket)" /></template
                      ><template v-if="item.key"> ({{ item.key }})</template></span
                    >
                  </label>
                  <span :class="['pill', conditionBadge(item.condition).tone]">{{
                    conditionBadge(item.condition).label
                  }}</span>
                  <button
                    v-if="item.canRecheck"
                    type="button"
                    class="ac-recheck"
                    :disabled="!!busy"
                    :title="t('Recheck')"
                    @click="act(`recheck:${item.targetId}`, () => recheckTicket(item.targetId))"
                  >
                    ↻
                  </button>
                  <span v-if="item.condition.met_at || item.condition.checked_at" class="ac-time">{{
                    since(item.condition.met_at ?? item.condition.checked_at, now)
                  }}</span>
                </div>
                <details
                  v-if="item.condition.output"
                  class="ac-out-wrap"
                  :open="acceptanceStatus(item.condition) === 'failed'"
                >
                  <summary>{{ t("View output") }}</summary>
                  <pre class="ac-out">{{ item.condition.output }}</pre>
                </details>
              </div>
            </div>
            <div class="ov-f">
              <span
                >{{ t("Acceptance") }} {{ selected.progress.acceptance.met }}/{{
                  selected.progress.acceptance.total
                }}</span
              ><span>{{ t("Started {time} ago", { time: since(selected.requirement.created_at, now) }) }}</span>
              <button
                v-if="canRecheckSelectedRequirement"
                type="button"
                class="ac-recheck ov-recheck"
                :disabled="!!busy"
                @click="
                  act(`recheck-req:${selected.requirement.id}`, () => recheckRequirement(selected!.requirement.id))
                "
              >
                {{ t("Recheck") }}
              </button>
            </div>
          </section>

          <div class="slots" :title="t('Worker sessions running at once; your own sessions do not count')">
            {{ t("Slots") }}<i v-for="n in slots" :key="n" :class="['slot', { used: n <= running }]" />{{ running }}/{{
              slots
            }}<b v-if="paused" class="slots-paused">· {{ t("Dispatch paused") }}</b>
          </div>

          <section v-for="view in open" :key="view.requirement.id" class="grp">
            <div class="gh-row">
              <button class="gh" @click="toggleGroup(view.requirement.id)">
                {{ collapsed.has(view.requirement.id) ? "▸" : "▾" }}
                {{ view.requirement.title }}
                <span v-if="view.requirement.status === 'draft'" class="pill i">{{ t("Draft") }}</span>
                <span v-else class="seg5 mini"
                  ><i
                    v-for="segment in barSegments(view)"
                    :key="segment.stage"
                    :class="segment.stage"
                    :style="{ width: `${segment.share * 100}%` }"
                /></span>
                <span class="gh-c">
                  <template v-if="view.requirement.status !== 'draft'"
                    >{{ t("about") }} {{ Math.round(view.progress.estimate * 100) }}%</template
                  >
                  <span v-if="counts(view).waiting" class="w">◐{{ counts(view).waiting }}</span>
                </span>
              </button>
              <button
                v-if="view.requirement.status === 'draft'"
                class="orch-btn"
                :disabled="!!busy"
                @click="act(`approve:${view.requirement.id}`, () => approveRequirement(view.requirement.id))"
              >
                {{ t("Approve start") }}
              </button>
            </div>
            <!-- A plan to approve shows its tickets, and who will run each can be changed first. -->
            <OrchestratorPlan
              v-if="view.requirement.status === 'draft' && !collapsed.has(view.requirement.id)"
              :requirement-id="view.requirement.id"
              compact
            />
            <template v-if="view.requirement.status !== 'draft' && !collapsed.has(view.requirement.id)">
              <div v-for="ticket in ticketOrder(view.tickets).filter(visible)" :key="ticket.id" class="tr-line">
                <input
                  v-if="reachable(ticket)"
                  type="checkbox"
                  class="tr-pick"
                  :checked="picked.has(ticket.id)"
                  :aria-label="t('Select {key}', { key: ticket.key })"
                  @change="pick(ticket, ($event.target as HTMLInputElement).checked)"
                /><span v-else class="tr-pick" />
                <div
                  role="button"
                  tabindex="0"
                  :class="[
                    'tr',
                    {
                      faded: ticket.stage === 'delivered' || ticket.stage === 'cancelled',
                      openable: !!sessionOf(ticket),
                    },
                  ]"
                  :title="ticket.task"
                  @click="openTicket(ticket)"
                  @keydown.enter.self="openTicket(ticket)"
                  @keydown.space.self.prevent="openTicket(ticket)"
                >
                  <span :class="['dt', dot(ticket)]" />
                  <ProviderIcon :provider="ticket.provider" :size="14" />
                  <span class="nm"
                    >{{ ticket.key }} {{ ticket.title }}
                    <span v-if="ticket.deliverable !== 'code'" class="pill i">{{
                      t(DELIVERABLE[ticket.deliverable])
                    }}</span></span
                  >
                  <span class="meta"
                    ><span :class="['pill', pill(ticket, view.tickets).tone]">{{
                      pill(ticket, view.tickets).label
                    }}</span>
                    {{ since(ticket.last_report?.created_at ?? ticket.updated_at, now) }}</span
                  >
                  <span v-if="noteOf(ticket) || branchOf(ticket)" class="sub"
                    ><InlineFileText
                      v-if="noteOf(ticket)"
                      :text="noteOf(ticket)"
                      :open-file="refFor(ticket)"
                    /><template v-if="noteOf(ticket) && branchOf(ticket)"> · </template
                    ><template v-if="branchOf(ticket)">{{ branchOf(ticket) }}</template></span
                  >
                </div>
              </div>
            </template>
          </section>
          <details v-if="closed.length" class="grp closed">
            <summary class="gh">▸ {{ t("Finished") }} {{ closed.length }}</summary>
            <button
              v-for="view in closed"
              :key="view.requirement.id"
              class="tr openable"
              @click="selectedId = view.requirement.id"
            >
              <span :class="['dt', view.requirement.status === 'done' ? 'ok' : 'i']" /><span />
              <span class="nm">{{ view.requirement.title }}</span>
              <span class="meta"
                ><span :class="['pill', view.requirement.status === 'done' ? 'r' : 'i']">{{
                  view.requirement.status === "done" ? t("Done") : t("Cancelled")
                }}</span></span
              >
            </button>
          </details>
          <p v-if="!views.length" class="drawer-empty">
            {{ t("No requirements yet. Tell the super agent what you want done.") }}
          </p>
        </div>
        <footer v-if="pickedTickets.length || batchLine" class="orch-bar">
          <p v-if="batchLine" class="orch-bar-line" role="status">
            {{ batchLine }}<button type="button" :aria-label="t('Dismiss')" @click="batchOutcome = []">×</button>
          </p>
          <template v-if="pickedTickets.length">
            <div class="orch-bar-who">
              {{ t("{count} selected", { count: pickedTickets.length }) }} ·
              <span v-for="ticket in pickedTickets" :key="ticket.id" class="orch-bar-chip"
                ><ProviderIcon :provider="ticket.provider" :size="12" />{{ ticket.key }} {{ ticket.title }}</span
              ><button type="button" class="orch-bar-clear" @click="picked = new Set()">{{ t("Clear") }}</button>
            </div>
            <div class="orch-bar-act">
              <input
                v-model="batchText"
                :placeholder="t('To the selected workers…')"
                @keydown.enter.exact.prevent="batch('send')"
              />
              <button type="button" :disabled="!!busy || !batchText.trim()" @click="batch('send')">
                {{ t("Send") }}
              </button>
              <button type="button" :disabled="!!busy || !batchText.trim()" @click="batch('steer')">
                {{ t("Steer") }}
              </button>
              <button type="button" class="danger" :disabled="!!busy" @click="batch('interrupt')">
                {{ t("Interrupt") }}
              </button>
            </div>
          </template>
        </footer>
      </aside>
    </template>
  </section>
</template>

<style scoped>
.orch {
  --seg-delivered: var(--ok-ink);
  --seg-review: color-mix(in srgb, var(--ok) 50%, var(--surface));
  --seg-running: repeating-linear-gradient(
    135deg,
    var(--accent) 0 4px,
    color-mix(in srgb, var(--accent) 60%, var(--surface)) 4px 8px
  );
  display: grid;
  grid-template-columns: minmax(0, 1fr) 372px;
  flex: 1;
  min-height: 0;
  min-width: 0;
  height: 100%;
  overflow: hidden;
  background: var(--surface);
  font-size: var(--text-sm);
}
.orch.drawer-closed {
  grid-template-columns: minmax(0, 1fr);
}
/* On a narrow pane the drawer is a sheet over the conversation, as on a phone. */
.orch.narrow {
  position: relative;
  grid-template-columns: minmax(0, 1fr);
}
.orch-scrim {
  position: absolute;
  inset: 0;
  z-index: 4;
  border: 0;
  background: color-mix(in srgb, var(--ink) 22%, transparent);
}
.orch-main {
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
}
.orch-spacer {
  flex: 1;
}
.orch-star {
  color: var(--accent);
}
.orch-star.big {
  font-size: var(--text-3xl);
}
/* head */
.orch-head {
  display: flex;
  flex: none;
  align-items: center;
  gap: 8px;
  padding: 9px 16px;
  border-bottom: 1px solid var(--border);
}
.orch-title {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
  max-width: 260px;
  padding: 2px 6px;
  margin-left: -6px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  font-size: var(--text-md);
  font-weight: 650;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  cursor: text;
}
.orch-title:hover {
  background: var(--fill);
}
.orch-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 25px;
  padding: 0 8px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--elevated);
  color: var(--ink-soft);
  font: inherit;
  font-size: var(--text-xs);
  white-space: nowrap;
}
.orch-chip.button {
  cursor: pointer;
}
.orch-chip.button:hover {
  border-color: var(--line-strong);
}
.orch-chip.paused {
  border-color: var(--warn-line);
  background: var(--warn-soft);
  color: var(--warn-ink);
  font-weight: 600;
}
.orch-btn {
  display: inline-flex;
  align-items: center;
  height: 23px;
  padding: 0 8px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--ink-soft);
  font: inherit;
  font-size: var(--text-xs);
  white-space: nowrap;
  cursor: pointer;
}
.orch-btn:hover:not(:disabled) {
  border-color: var(--line-strong);
  color: var(--ink);
}
.orch-btn.ok {
  border-color: var(--accent);
  background: var(--accent);
  color: var(--on-accent);
}
.orch-btn.ok:hover:not(:disabled) {
  background: var(--accent-hover);
  color: var(--on-accent);
}
.orch-btn:disabled {
  opacity: 0.6;
  cursor: default;
}
/* waiting for you */
.orch-att {
  flex: none;
  max-height: 36%;
  overflow: auto;
  margin: 8px 14px 0;
  padding: 4px;
  border: 0;
  border-radius: var(--radius-lg);
  background: var(--elevated);
  box-shadow: var(--shadow-md);
}
.att-keys {
  float: right;
  color: var(--faint);
  font-weight: 400;
}
.narrow .att-keys,
.narrow .orch-brain-chip {
  display: none;
}
.narrow .orch-head {
  padding: 6px 12px;
  gap: 6px;
}
.narrow .orch-att {
  margin: 8px 10px 0;
}
.att-row:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}
.att-head {
  padding: 4px 8px;
  color: var(--warn-ink);
  font-size: var(--text-xs);
  font-weight: 600;
}
.att-row {
  display: grid;
  grid-template-columns: 20px minmax(0, 168px) minmax(0, 1fr) auto;
  align-items: center;
  gap: 8px;
  padding: 6px 8px;
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
}
.att-row.first {
  background: var(--sunken);
}
.att-mark {
  display: grid;
  place-items: center;
  width: 18px;
  height: 18px;
  border-radius: 50%;
  font-size: var(--text-xs);
  font-weight: 700;
}
.att-mark.w {
  border: 1px solid var(--warn-line);
  background: var(--warn-soft);
  color: var(--warn-ink);
}
.att-mark.q {
  background: var(--info-soft);
  color: var(--info-ink);
}
.att-mark.r {
  background: var(--ok-soft);
  color: var(--ok-ink);
}
.att-mark.d {
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.att-who {
  display: flex;
  align-items: center;
  gap: 6px;
  overflow: hidden;
  font-weight: 560;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.att-what {
  overflow: hidden;
  color: var(--ink-soft);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.att-req {
  color: var(--muted);
}
.att-actions {
  display: flex;
  gap: 5px;
}
/* progress line: fixed single-line summary that opens the ticket drawer */
.orch-prog {
  display: flex;
  flex: none;
  align-items: center;
  flex-wrap: nowrap;
  gap: 10px;
  height: 36px;
  min-height: 36px;
  padding: 0 14px;
  border-bottom: 1px solid var(--border);
  color: var(--ink-soft);
  font-size: var(--text-xs);
  overflow: hidden;
}
.prog-summary {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  flex: 0 1 auto;
  margin-left: -6px;
  padding: 4px 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  white-space: nowrap;
  overflow: hidden;
  cursor: pointer;
}
.prog-summary:hover {
  background: var(--fill);
}
.prog-label {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--ink);
  font-weight: 600;
}
.prog-label.empty {
  font-weight: 400;
  color: var(--muted);
}
.prog-bar {
  width: 68px;
  height: 4px;
}
.prog-detail {
  flex: none;
  color: var(--muted);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
/* mobile bottom-sheet handle above the composer */
.orch-sheet-handle {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
  width: 100%;
  padding: 6px 14px 8px;
  border: 0;
  background: transparent;
  color: var(--ink);
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.orch-sheet-grab {
  display: block;
  width: 36px;
  height: 4px;
  border-radius: var(--radius-full);
  background: var(--line-strong);
}
.orch-sheet-row {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
}
.orch-sheet-row > b {
  font-size: var(--text-md);
  font-weight: 600;
}
.orch-sheet-count {
  color: var(--faint);
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
}
.orch-sheet-stat {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: var(--text-xs);
  font-weight: 600;
  white-space: nowrap;
}
.orch-sheet-stat.wait {
  color: var(--warn-ink);
}
.orch-sheet-stat.run {
  color: var(--accent-ink);
}
.orch-sheet-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex: none;
}
.orch-sheet-dot.wait {
  background: var(--warn);
}
.orch-sheet-dot.run {
  background: var(--accent);
}
.seg5 {
  display: flex;
  flex: none;
  height: 6px;
  overflow: hidden;
  border-radius: var(--radius-xs);
  background: var(--fill);
}
.seg5.tall {
  height: 8px;
  margin-top: 7px;
}
.seg5.mini {
  width: 48px;
  height: 5px;
}
.seg5 i,
.lg i {
  display: block;
  height: 100%;
}
.seg5 .delivered,
.lg .delivered {
  background: var(--seg-delivered);
}
.seg5 .review,
.lg .review {
  background: var(--seg-review);
}
.seg5 .running,
.lg .running {
  background: var(--seg-running);
}
.lg .queued {
  background: var(--line);
}
/* chat */
.orch-chat {
  position: relative;
  display: flex;
  flex: 1;
  min-height: 0;
  flex-direction: column;
  overflow: hidden;
}
/* drawer */
.orch-drawer {
  display: flex;
  flex-direction: column;
  min-height: 0;
  background: var(--sunken);
}
.narrow .orch-drawer {
  position: absolute;
  right: 0;
  bottom: 0;
  left: 0;
  z-index: 5;
  height: min(78%, 640px);
  border-top: 0;
  border-radius: var(--radius-xl) var(--radius-xl) 0 0;
  box-shadow: var(--shadow-xl);
}
.narrow .orch-drawer::before {
  content: "";
  flex: none;
  align-self: center;
  width: 36px;
  height: 4px;
  margin-top: 6px;
  border-radius: var(--radius-full);
  background: var(--line-strong);
}
.narrow .att-row {
  grid-template-columns: 20px minmax(0, 1fr) auto;
}
.narrow .att-what {
  grid-column: 2 / -1;
  grid-row: 2;
  white-space: normal;
}
.dh {
  display: flex;
  flex: none;
  align-items: center;
  gap: 8px;
  padding: 9px 14px;
  border-bottom: 1px solid var(--border);
}
.dh b {
  font-size: var(--text-md);
}
.dh-count {
  color: var(--muted);
  font-size: var(--text-xs);
}
.orch-seg {
  display: flex;
  padding: 2px;
  border-radius: var(--radius-sm);
  background: var(--fill);
}
.orch-seg.small {
  margin-left: auto;
}
.orch-seg button {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 3px 10px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--muted);
  font: inherit;
  font-size: var(--text-xs);
  cursor: pointer;
}
.orch-seg.small button {
  padding: 2px 8px;
  font-size: var(--text-xs);
}
.orch-seg button.on {
  background: var(--elevated);
  box-shadow: var(--shadow-sm);
  color: var(--ink);
  font-weight: 550;
}
.dh-close {
  border: 0;
  background: transparent;
  color: var(--faint);
  cursor: pointer;
}
.drawer-scroll {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding-bottom: 10px;
}
.ov {
  margin: 8px 10px 6px;
  padding: 12px 12px 10px;
  border: 0;
  border-radius: var(--radius-lg);
  background: var(--elevated);
  box-shadow: var(--shadow-md);
}
.ov-h {
  display: flex;
  align-items: baseline;
  gap: 8px;
  font-size: var(--text-md);
  font-weight: 650;
}
.ov-title {
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.ov-h small {
  flex: none;
  color: var(--muted);
  font-size: var(--text-xs);
  font-weight: 450;
}
.ov-pct {
  margin-left: auto;
  color: var(--accent-ink);
  font-size: var(--text-xl);
}
.ov .seg5 {
  width: 100%;
}
.lg {
  display: flex;
  flex-wrap: wrap;
  gap: 10px;
  margin: 6px 0 8px;
  color: var(--ink-soft);
  font-size: var(--text-xs);
}
.lg span {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.lg i {
  width: 9px;
  height: 9px;
  border-radius: var(--radius-xs);
}
.cp {
  padding: 6px 0;
  border-top: 1px dashed var(--line);
  border-bottom: 1px dashed var(--line);
  color: var(--ink-soft);
  font-size: var(--text-xs);
  line-height: 1.6;
}
.cp b {
  color: var(--ink);
  font-weight: 600;
}
.cp b.now {
  color: var(--warn-ink);
}
.cp .arr {
  margin: 0 3px;
  color: var(--faint);
}
.cp.done {
  color: var(--ok-ink);
}
.cp-off {
  color: var(--muted);
}
.ac {
  display: grid;
  gap: 4px;
  margin-top: 6px;
  font-size: var(--text-xs);
}
.ac-item {
  display: grid;
  gap: 3px;
}
.ac-row {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.ac label {
  display: flex;
  flex: 1;
  min-width: 0;
  align-items: center;
  gap: 7px;
  color: var(--ink-soft);
}
.ac-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ac input {
  flex: none;
  width: 12px;
  height: 12px;
  margin: 0;
  accent-color: var(--accent);
}
.att-what :deep(.chat-file-ref),
.sub :deep(.chat-file-ref),
.ac-label :deep(.chat-file-ref) {
  padding: 0 4px;
  line-height: 1.25;
}
.ac-time {
  flex: none;
  color: var(--faint);
  font-size: var(--text-xs);
}
.ac-recheck {
  flex: none;
  padding: 0 5px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--ink-soft);
  font: inherit;
  font-size: var(--text-xs);
  cursor: pointer;
}
.ac-recheck:hover:not(:disabled) {
  border-color: var(--line-strong);
  color: var(--ink);
}
.ac-recheck:disabled {
  opacity: 0.5;
  cursor: default;
}
.ov-recheck {
  margin-left: auto;
}
.ac-out-wrap {
  margin-left: 19px;
  color: var(--muted);
}
.ac-out-wrap summary {
  cursor: pointer;
  user-select: none;
}
.ac-out {
  margin: 3px 0 0;
  padding: 5px 7px;
  max-height: 120px;
  overflow: auto;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--fill);
  color: var(--ink-soft);
  font-family: var(--font-mono, monospace);
  font-size: var(--text-xs);
  white-space: pre-wrap;
  word-break: break-word;
}
.ac-detail {
  overflow: hidden;
  color: var(--muted);
  font-family: var(--font-mono, monospace);
  font-size: var(--text-xs);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ac-dismiss {
  border: 0;
  background: transparent;
  color: var(--muted);
  font: inherit;
  cursor: pointer;
}
.att-checks {
  display: grid;
  gap: 5px;
  padding: 6px 12px 8px 38px;
  border-top: 1px dashed color-mix(in srgb, var(--warn-line) 60%, transparent);
  background: color-mix(in srgb, var(--surface) 75%, var(--warn-soft));
  font-size: var(--text-xs);
}
.att-checks-head {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.att-checks-msg {
  color: var(--danger-ink);
  font-weight: 550;
}
.att-checks-act {
  display: flex;
  align-items: center;
  gap: 5px;
  margin-left: auto;
}
.att-check-item {
  display: grid;
  gap: 3px;
}
.att-check-row {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.att-check-label {
  color: var(--ink);
  font-weight: 520;
  white-space: nowrap;
}
.ov-f {
  display: flex;
  gap: 12px;
  margin-top: 8px;
  color: var(--muted);
  font-size: var(--text-xs);
}
.slots-paused {
  color: var(--warn-ink);
  font-weight: 600;
}
.slots {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 14px 8px;
  border-bottom: 1px solid var(--border);
  color: var(--muted);
  font-size: var(--text-xs);
}
.slot {
  width: 14px;
  height: 7px;
  border: 1px solid var(--line);
  border-radius: var(--radius-xs);
  background: var(--fill);
}
.slot.used {
  border-color: var(--accent);
  background: var(--accent);
}
.grp {
  padding: 8px 10px 2px;
}
.gh-row {
  display: flex;
  align-items: center;
  gap: 6px;
}
.gh {
  display: flex;
  flex: 1;
  align-items: center;
  gap: 7px;
  min-width: 0;
  padding: 4px 4px 5px;
  border: 0;
  background: transparent;
  color: var(--ink);
  font: inherit;
  font-size: var(--text-sm);
  font-weight: 620;
  text-align: left;
  cursor: pointer;
  list-style: none;
}
.gh-c {
  display: flex;
  gap: 6px;
  margin-left: auto;
  color: var(--muted);
  font-size: var(--text-xs);
  font-weight: 450;
}
.gh-c .w {
  color: var(--warn-ink);
}
.tr {
  display: grid;
  grid-template-columns: 10px 16px minmax(0, 1fr) auto;
  align-items: center;
  gap: 7px;
  width: 100%;
  padding: 5px 6px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  font-size: var(--text-sm);
  text-align: left;
}
.tr-line {
  display: flex;
  align-items: flex-start;
  gap: 2px;
}
.tr-line > .tr {
  flex: 1;
  min-width: 0;
}
.tr-pick {
  flex: none;
  width: 14px;
  height: 14px;
  margin: 8px 0 0 4px;
  accent-color: var(--accent);
}
.orch-bar {
  display: flex;
  flex: none;
  flex-direction: column;
  gap: 6px;
  padding: 8px 12px;
  border-top: 1px solid var(--border);
  background: var(--surface);
  font-size: var(--text-xs);
}
.orch-bar-line {
  display: flex;
  gap: 6px;
  margin: 0;
  color: var(--muted);
}
.orch-bar-line button,
.orch-bar-clear {
  margin-left: auto;
  border: 0;
  background: transparent;
  color: var(--faint);
  font: inherit;
  cursor: pointer;
}
.orch-bar-who {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  color: var(--ink-soft);
}
.orch-bar-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  max-width: 140px;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.orch-bar-act {
  display: flex;
  gap: 6px;
}
.orch-bar-act input {
  flex: 1;
  min-width: 0;
  padding: 4px 8px;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--bg, var(--surface));
  color: inherit;
  font: inherit;
}
.orch-bar-act button {
  padding: 3px 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--ink-soft);
  font: inherit;
  cursor: pointer;
}
.orch-bar-act button.danger {
  color: var(--danger);
}
.orch-bar-act button:disabled {
  opacity: 0.5;
  cursor: default;
}
.tr.openable {
  cursor: pointer;
}
.tr.openable:hover {
  background: var(--accent-soft);
}
.tr.faded {
  opacity: 0.6;
}
.nm {
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.meta {
  color: var(--muted);
  font-size: var(--text-xs);
  text-align: right;
  white-space: nowrap;
}
.sub {
  grid-column: 3 / 5;
  margin-top: -3px;
  overflow: hidden;
  color: var(--faint);
  font-size: var(--text-xs);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.dt {
  display: inline-block;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--faint);
}
.dt.ok {
  background: var(--ok);
}
.dt.run {
  background: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-soft);
}
.dt.w {
  background: var(--warn);
}
.dt.q {
  background: var(--info);
}
.pill {
  padding: 0 5px;
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  font-weight: 550;
}
.pill.w {
  background: var(--warn-soft);
  color: var(--warn-ink);
}
.pill.r {
  background: var(--ok-soft);
  color: var(--ok-ink);
}
.pill.run {
  background: var(--accent-soft);
  color: var(--accent-ink);
}
.pill.i {
  background: var(--fill);
  color: var(--muted);
}
.pill.q {
  background: var(--info-soft);
  color: var(--info-ink);
}
.pill.d {
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.grp.closed summary::-webkit-details-marker {
  display: none;
}
.grp.closed .gh {
  color: var(--muted);
  font-weight: 560;
}
.drawer-empty {
  padding: 16px 14px;
  color: var(--faint);
  font-size: var(--text-xs);
}
/* setup */
.orch-setup {
  display: flex;
  grid-column: 1 / -1;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 12px;
  max-width: 460px;
  margin: auto;
  padding: 24px;
  text-align: center;
}
.orch-setup h3 {
  margin: 0;
}
.orch-setup p {
  margin: 0;
  color: var(--ink-soft);
  line-height: 1.6;
}
.orch-setup label {
  display: flex;
  flex-direction: column;
  gap: 4px;
  width: 100%;
  color: var(--muted);
  font-size: var(--text-xs);
  text-align: left;
}
/* As the settings' selects draw it, with the focus on the box itself. */
.orch-setup select,
.orch-setup input {
  width: 100%;
  height: 36px;
  padding: 0 10px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background-color: var(--surface);
  color: var(--ink);
  font-size: var(--text-sm);
  transition:
    border-color var(--duration-fast, 0.12s),
    box-shadow var(--duration-fast, 0.12s);
}
.orch-setup input::placeholder {
  color: var(--faint);
}
.orch-setup select:hover,
.orch-setup input:hover {
  border-color: var(--line-strong);
}
.orch-setup select:focus-visible,
.orch-setup input:focus-visible {
  outline: none;
  border-color: var(--focus);
  box-shadow: 0 0 0 3px var(--accent-soft);
}
.orch-error {
  margin: 4px 16px;
  color: var(--danger-ink);
  font-size: var(--text-xs);
}
</style>
