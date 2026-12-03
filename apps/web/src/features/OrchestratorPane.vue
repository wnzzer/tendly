<script setup lang="ts">
/**
 * The super agent (docs/super-agent.md, prototype in
 * docs/assets/super-agent-prototype.html): the brain's conversation, what
 * waits for the person above it, and the tickets in a drawer beside it.
 * State stays in compact rows the conversation cannot wash away.
 */
import { computed, inject, nextTick, onBeforeUnmount, onMounted, provide, ref, watch } from "vue";
import type { EndpointProfile, ProviderKind, Session, Workspace } from "@tendly/protocol";
import SessionPane from "./SessionPane.vue";
import ProviderIcon from "./ProviderIcon.vue";
import SlotStepper from "./SlotStepper.vue";
import Icon from "./Icon.vue";
import AcceptanceMeta from "./AcceptanceMeta.vue";
import PermissionRequest from "./PermissionRequest.vue";
import { permissionKey, permissionTarget } from "./chat-approvals";
import TicketExecutor from "./TicketExecutor.vue";
import { ticketToastTarget } from "./ticket-notifications";
import { errorMessage } from "./api";
import { providerLabel } from "./clients";
import {
  acceptTicket,
  acceptanceDetail,
  acceptanceStatus,
  approveRequirement,
  knownBrains,
  refreshBrains,
  attention,
  checkRequirement,
  checkTicket,
  createBrain,
  hasAutoChecks,
  hasFailedChecks,
  isAcceptanceRunning,
  oneLine,
  recheckRequirement,
  recheckTicket,
  refreshSchedulerSettings,
  schedulerSettings as settings,
  schedulerReady,
  schedulerSaving,
  updateSchedulerSettings,
  setExecutor,
  listRequirements,
  listEndpointHolds,
  restartTicket,
  type EndpointHold,
  requirementSummary,
  segments,
  since,
  ticketFileReference,
  ticketNote,
  ticketAttention,
  ticketOrder,
  ticketBranches,
  ticketStatus,
  unmetConditions,
  waitingOn,
  type Acceptance,
  type AttentionItem,
  type Deliverable,
  type RequirementView,
  type Ticket,
} from "./orchestrator";
import { ORCHESTRATOR_CHAT } from "./orchestrator-chat";
import { FileRefButton, InlineFileText } from "./MarkdownContent";
import OrchestratorPlan from "./OrchestratorPlan.vue";
import EndpointPicker from "./EndpointPicker.vue";
import { PROFILE_CHOICE_REQUIRED, isProfileSelectionValid, preferredProfileSelection } from "./profile-preferences";
import { loadPreferences, preferenceFor } from "./preferences";
import { formatChord } from "./shortcuts";
import { batchPlan, reachable, runBatch, type BatchAction, type BatchOutcome } from "./orchestrator-batch";
import { useI18n } from "../i18n";

const props = defineProps<{
  paneId: string;
  brainSessionId?: string;
  requirementId?: string;
  ticketId?: string;
  workspaces: Workspace[];
  sessions: Session[];
  profiles: EndpointProfile[];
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
  openFile: [
    workspace: string | undefined,
    reference: { path: string; line?: number; checkout?: string | null; cwd?: string; session?: string },
  ];
}>();
const { t } = useI18n();

const brain = computed(() => props.sessions.find(session => session.id === props.brainSessionId));
const views = ref<RequirementView[]>([]);

const slots = computed(() => settings.value.slots);
const slotMarkers = computed(() => Math.min(slots.value, 8));
const paused = computed(() => !!settings.value.paused);
/** Stop starting new workers, or start again; running ones are left alone. */
function togglePause() {
  void act("pause", () => updateSchedulerSettings(current => ({ paused: !current.paused })));
}
const loadError = ref("");
const busy = ref("");
const now = ref(Date.now());
/** The requirement whose details (what is left, its conditions) the drawer shows; none until asked. */
const detailId = ref<string | undefined>(props.requirementId);
const detailTicketId = ref<string | undefined>(props.ticketId);
const open = computed(() =>
  views.value.filter(view => view.requirement.status === "draft" || view.requirement.status === "active"),
);
const closed = computed(() => views.value.filter(view => !open.value.includes(view)));
const selected = computed(() => views.value.find(view => view.requirement.id === detailId.value));
const endpointHolds = ref<EndpointHold[]>([]);
const selectedTicket = computed(() => selected.value?.tickets.find(ticket => ticket.id === detailTicketId.value));
const brainPermissions = computed(
  () => knownBrains.value.find(item => item.session.id === props.brainSessionId)?.approvals ?? [],
);
const workspaceFilter = ref("");
const allTickets = computed(() => views.value.flatMap(view => view.tickets));
const ticketWorkspaces = computed(() => [...new Set(allTickets.value.map(ticket => ticket.workspace_id))]);
const workspaceName = (id: string) => props.workspaces.find(workspace => workspace.id === id)?.name ?? id;
const workspaceLabel = (id: string) => (ticketWorkspaces.value.length > 1 ? workspaceName(id) : "");
const matchesWorkspace = (ticket: Ticket) => !workspaceFilter.value || ticket.workspace_id === workspaceFilter.value;
watch(ticketWorkspaces, ids => {
  if (!ids.includes(workspaceFilter.value)) workspaceFilter.value = "";
});
const waiting = computed(() =>
  attention(views.value).filter(item =>
    item.ticket
      ? matchesWorkspace(item.ticket)
      : views.value.some(view => view.requirement.id === item.requirement.id && view.tickets.some(matchesWorkspace)),
  ),
);
const running = computed(() =>
  views.value.reduce((sum, view) => sum + view.tickets.filter(ticket => ticketStatus(ticket).running).length, 0),
);
const ticketCount = computed(() => open.value.reduce((sum, view) => sum + view.progress.tickets, 0));
/** Tickets that read as running in the drawer: the same ones its "Running" filter lists. */
const runningCount = computed(() =>
  open.value
    .filter(view => view.requirement.status === "active")
    .reduce((sum, view) => sum + view.tickets.filter(ticket => ticketStatus(ticket).running).length, 0),
);

let timer: ReturnType<typeof setInterval> | undefined;
async function refresh() {
  if (!props.brainSessionId) return;
  try {
    views.value = await listRequirements(props.brainSessionId);
    loadError.value = "";
    void listEndpointHolds()
      .then(holds => (endpointHolds.value = holds))
      .catch(() => undefined);
    // Another window may pause or resize the slots.
    void refreshSchedulerSettings().catch(() => undefined);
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

function refreshApprovals() {
  void refresh();
  void refreshBrains().catch(() => undefined);
}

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
function restartOptions(ticket: Ticket) {
  return props.profiles.filter(
    profile =>
      profile.provider !== "terminal" &&
      profile.usable !== false &&
      profile.id !== (ticket.stall?.endpoint_id ?? ticket.endpoint_id) &&
      !endpointHolds.value.some(hold => hold.endpoint_id === profile.id),
  );
}
function resumeOnEndpoint(ticket: Ticket, event: Event) {
  const select = event.target as HTMLSelectElement;
  const profile = restartOptions(ticket).find(option => option.id === select.value);
  select.value = "";
  if (profile && !busy.value)
    void act(`restart:${ticket.id}`, () =>
      restartTicket(ticket.id, { provider: profile.provider, endpointId: profile.id }),
    );
}
const sessionOf = (ticket: Ticket) => props.sessions.find(session => session.id === ticket.session_id);
function openTicket(ticket: Ticket) {
  const session = sessionOf(ticket);
  if (session) emit("openSession", session);
}
function openVerifier(id: string) {
  const session = props.sessions.find(candidate => candidate.id === id);
  if (session) emit("openSession", session);
}
function openTicketFile(
  ticket: Ticket | undefined,
  reference: { path: string; line?: number },
  reportCheckout?: string | null,
  workspace?: string,
) {
  emit(
    "openFile",
    ticket?.workspace_id ?? workspace,
    ticketFileReference(reference, ticket, props.sessions, { reportCheckout }),
  );
}
const refFor = (ticket?: Ticket, workspace?: string) => (reference: { path: string; line?: number }) =>
  openTicketFile(ticket, reference, undefined, workspace);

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
  attOpen.value = true;
  void nextTick(() => attRows[current.value]?.focus());
}
const acceptBlocked = ref<string | null>(null);
async function handleAccept(ticket: Ticket, force = false) {
  busy.value = `accept:${ticket.id}`;
  try {
    const view = await acceptTicket(ticket.id, force);
    const updated = view.tickets.find(item => item.id === ticket.id);
    if (updated && updated.stage !== "delivered") {
      acceptBlocked.value = updated.id;
      detailId.value = updated.requirement_id;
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
  if (status === "running")
    return { tone: "run", label: condition.kind === "review" ? t("Under review") : t("Checking…") };
  if (status === "failed") return { tone: "danger", label: t("Failed") };
  if (status === "passed") return { tone: "ok", label: condition.manual ? t("Manual") : t("Passed") };
  if (condition.kind === "review") return { tone: "wait", label: t("Waiting for review") };
  if (condition.kind === "person") return { tone: "idle", label: t("Waiting for confirmation") };
  return { tone: "idle", label: t("Pending") };
}
/** The unmet conditions' names, for the one line under a ticket that cannot be delivered yet. */
const unmetLabels = (ticket: Ticket) =>
  unmetConditions(ticket.acceptance)
    .map(entry => entry.condition.label)
    .join("、");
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
let outcomeTimer: ReturnType<typeof setTimeout> | undefined;
onBeforeUnmount(() => clearTimeout(outcomeTimer));
async function batch(action: BatchAction) {
  const content = batchText.value.trim();
  if (action !== "interrupt" && !content) return;
  busy.value = `batch:${action}`;
  try {
    batchOutcome.value = await runBatch(batchPlan(action, pickedTickets.value), content);
    if (action !== "interrupt" && batchOutcome.value.some(step => step.call && !step.error)) batchText.value = "";
    // Done with them: the bar goes, and what happened shows for a moment in the drawer's head.
    if (batchOutcome.value.every(step => !step.error)) picked.value = new Set();
    clearTimeout(outcomeTimer);
    outcomeTimer = setTimeout(() => (batchOutcome.value = []), 8000);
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
  workspaceLabel,
  matchesWorkspace,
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
  start_failed: { mark: "×", tone: "danger", label: "Could not start" },
  held: { mark: "‖", tone: "danger", label: "Endpoint unavailable" },
  question: { mark: "?", tone: "ask", label: "Waiting for your answer" },
  approval: { mark: "!", tone: "wait", label: "Waits for approval" },
  plan: { mark: "▤", tone: "wait", label: "Plan to approve" },
  ready: { mark: "✓", tone: "wait", label: "Waiting for your review" },
  stuck: { mark: "!", tone: "danger", label: "Stuck" },
};
const DELIVERABLE: Record<Deliverable, string> = {
  code: "Code",
  file: "File",
  conclusion: "Conclusion",
  external: "External",
};
/** What a waiting item is called in one line. */
const itemTitle = (item: AttentionItem) =>
  item.ticket ? `${item.ticket.key} ${item.ticket.title}` : item.requirement.title;
/** What a queued ticket still waits on, as secondary text. */
function afterOf(ticket: Ticket) {
  const blockers = ticket.stage === "queued" ? waitingOn(ticket, allTickets.value) : [];
  return blockers.length ? t("after {keys}", { keys: blockers.join(" ") }) : "";
}
/** A row's hover: its task, what it delivers and where it works; none of it needs a column. */
const ticketTip = (ticket: Ticket) =>
  [
    ticket.task,
    `${t("Deliverable")}: ${t(DELIVERABLE[ticket.deliverable])}`,
    branchOf(ticket),
    ticketBranches(ticket, t),
  ]
    .filter(Boolean)
    .join("\n");
/** A cancelled ticket's worker is stopped; where the work it left stays. */
function cancelledNote(ticket: Ticket) {
  if (ticket.stage !== "cancelled" || !ticket.session_id) return "";
  if (ticket.activity && ticket.activity !== "stopped") return t("Cancelled; its worker is still stopping");
  const path = sessionOf(ticket)?.checkout_path ?? ticket.checkout_path;
  return path
    ? t("Worker stopped; its work directory is kept at {path}", { path })
    : t("Worker stopped; its work stays in the workspace directory");
}
const drawerNote = (ticket: Ticket) =>
  ticket.approvals?.length ? "" : cancelledNote(ticket) || ticket.held_endpoint?.reason || ticketNote(ticket);
const branchOf = (ticket: Ticket) => sessionOf(ticket)?.checkout_branch ?? ticket.checkout_branch ?? "";
const summary = computed(() => requirementSummary(open.value, t));

// The drawer's filter, and the drawer itself: open on a wide pane, a toggle on a narrow one.
type Filter = "all" | "waiting" | "running";
const filter = ref<Filter>("all");
function visible(ticket: Ticket) {
  if (!matchesWorkspace(ticket)) return false;
  if (filter.value === "waiting") return ticketStatus(ticket).waiting;
  if (filter.value === "running") return ticketStatus(ticket).running;
  return true;
}
/** Under a filter, a group shows only when something in it matches: a plan waits for the person. */
function groupVisible(view: RequirementView) {
  if (workspaceFilter.value && !view.tickets.some(matchesWorkspace)) return false;
  if (filter.value === "all") return true;
  if (view.requirement.status === "draft") return filter.value === "waiting";
  return view.tickets.some(visible);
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
const slotEditor = ref<HTMLElement>();
const slotToggle = ref<HTMLButtonElement>();
const slotEditorOpen = ref(false);

function dismissSlotEditor(event: MouseEvent) {
  const target = event.target;
  if (!(target instanceof Node) || slotToggle.value?.contains(target) || slotEditor.value?.contains(target)) return;
  slotEditorOpen.value = false;
}

function closeSlotEditor() {
  slotEditorOpen.value = false;
  slotToggle.value?.focus();
}

watch(slotEditorOpen, (open, _, onCleanup) => {
  if (!open) return;
  document.addEventListener("click", dismissSlotEditor, true);
  onCleanup(() => document.removeEventListener("click", dismissSlotEditor, true));
});
watch(drawerOpen, open => {
  if (!open) slotEditorOpen.value = false;
});

const toastAnchor = ref<HTMLElement>();
const layer = inject(ticketToastTarget, undefined);
watch(toastAnchor, node => {
  if (layer) layer.value = node;
});
onBeforeUnmount(() => {
  if (layer && layer.value === toastAnchor.value) layer.value = undefined;
});
watch(
  () => [props.brainSessionId, props.requirementId, props.ticketId],
  () => {
    if (props.requirementId) {
      drawerOpen.value = true;
      showDetail(props.requirementId, props.ticketId);
    } else detailId.value = undefined;
  },
);
/**
 * "Waiting for you" opened out. Folded to one line by default, on every
 * width: nothing stacks above the conversation unless the person opens it,
 * and the choice is remembered.
 */
const ATT_KEY = "tendly.orchestrator.waiting-open";
const attOpen = ref(readAttOpen());
watch(
  () => [...brainPermissions.value, ...waiting.value.flatMap(item => item.ticket?.approvals ?? [])].map(permissionKey),
  (next, before) => {
    if (next.some(id => !before.includes(id))) attOpen.value = true;
  },
);
function readAttOpen() {
  try {
    return localStorage.getItem(ATT_KEY) === "1";
  } catch {
    return false;
  }
}
watch(attOpen, open => {
  try {
    localStorage.setItem(ATT_KEY, open ? "1" : "0");
  } catch {
    /* Still folds for this window. */
  }
});
const drawerScroll = ref<HTMLElement>();
function toggleDetail(id: string) {
  detailId.value = detailId.value === id ? undefined : id;
  if (detailId.value) void nextTick(() => drawerScroll.value?.scrollTo({ top: 0 }));
}
function showDetail(id: string, ticketId?: string) {
  detailTicketId.value = ticketId;
  detailId.value = undefined;
  toggleDetail(id);
}
/** The drawer, scrolled to a requirement's group: where its plan is. */
function showRequirement(id: string) {
  drawerOpen.value = true;
  collapsed.value.delete(id);
  void nextTick(() =>
    drawerScroll.value?.querySelector(`[data-requirement="${id}"]`)?.scrollIntoView({ block: "start" }),
  );
}
// The menu behind "⋯": closes on a pointer outside it or Escape.
const moreOpen = ref(false);
const moreRoot = ref<HTMLElement>();
function closeMore(event: Event) {
  if (!moreOpen.value) return;
  if (event instanceof KeyboardEvent ? event.key === "Escape" : !moreRoot.value?.contains(event.target as Node))
    moreOpen.value = false;
}
onMounted(() => {
  document.addEventListener("pointerdown", closeMore, true);
  document.addEventListener("keydown", closeMore);
});
onBeforeUnmount(() => {
  document.removeEventListener("pointerdown", closeMore, true);
  document.removeEventListener("keydown", closeMore);
});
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
    if (isNarrow !== narrow.value) drawerOpen.value = !isNarrow || !!props.requirementId;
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
const setupClient = ref<ProviderKind>("claude_code");
/**
 * Always an explicit, usable endpoint: there is no default. The one this
 * client last used is preselected while it can still run; otherwise none is.
 */
const lastUsedEndpoint = () =>
  preferredProfileSelection(
    setupClient.value,
    props.profiles,
    preferenceFor(setupClient.value)?.last_endpoint_profile_id,
  );
const setupEndpoint = ref(lastUsedEndpoint());
const setupTouched = ref(false);
const setupProfiles = computed(() => props.profiles.filter(profile => profile.provider === setupClient.value));
const setupEndpointValid = computed(() =>
  isProfileSelectionValid(setupClient.value, setupEndpoint.value, props.profiles),
);
watch(setupClient, () => {
  setupTouched.value = false;
  setupEndpoint.value = lastUsedEndpoint();
});
// Preferences and the endpoint list arrive after the form: preselect once they do,
// and drop a choice that is no longer usable.
watch(
  () => props.profiles,
  () => {
    if (!setupTouched.value) setupEndpoint.value = lastUsedEndpoint();
    else if (!setupEndpointValid.value) setupEndpoint.value = PROFILE_CHOICE_REQUIRED;
  },
);
void loadPreferences().then(() => {
  if (!setupTouched.value) setupEndpoint.value = lastUsedEndpoint();
});
const setupName = ref("");
const setupError = ref("");
async function setUp() {
  if (!setupEndpointValid.value) return;
  busy.value = "setup";
  setupError.value = "";
  try {
    const created = await createBrain(setupClient.value, setupEndpoint.value, setupName.value);
    // The server remembered this endpoint as the client's last used.
    void loadPreferences(true);
    emit("brainCreated", created);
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
      <span class="orch-star big"><Icon name="superAgent" :size="32" /></span>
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
        >{{ t("Name") }}
        <input v-model="setupName" :placeholder="t('Super agent')" maxlength="60" @keydown.enter="setUp"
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
      <div class="orch-setup-endpoint">
        <span>{{ t("Endpoint") }}</span>
        <EndpointPicker
          :model-value="setupEndpoint"
          :profiles="setupProfiles"
          :client="providerLabel(setupClient)"
          :disabled="busy === 'setup'"
          @update:model-value="
            id => {
              setupEndpoint = id;
              setupTouched = true;
            }
          "
          @manage="emit('profiles')"
        />
      </div>
      <button class="primary-button" :disabled="!setupEndpointValid || busy === 'setup'" @click="setUp">
        {{ t("Start the super agent") }}
      </button>
      <p v-if="setupError" class="orch-error">{{ setupError }}</p>
    </div>

    <template v-else>
      <div ref="toastAnchor" class="orch-main">
        <!-- One line: what waits for the person (folds on a phone), the drawer when it is shut, and a menu. -->
        <div class="orch-top">
          <button
            v-if="waiting.length || brainPermissions.length"
            type="button"
            class="att-toggle"
            :aria-expanded="attOpen"
            :title="t('{keys} to move · no approve-all', { keys: MOVE_KEYS })"
            @click="attOpen = !attOpen"
          >
            <i class="att-toggle-dot" aria-hidden="true" />
            <span class="att-toggle-label">{{ t("Waiting for you") }}</span>
            <b class="att-toggle-count">{{ waiting.length + brainPermissions.length }}</b>
            <span v-if="!attOpen && brainPermissions[0]" class="att-peek">
              · {{ permissionTarget(brainPermissions[0]) || t(brainPermissions[0].title) }}
            </span>
            <span v-else-if="!attOpen && waiting[0]" class="att-peek">
              ·
              {{
                waiting[0].kind === "approval"
                  ? [waiting[0].ticket?.key, waiting[0].text].filter(Boolean).join(" ")
                  : itemTitle(waiting[0])
              }}
            </span>
            <Icon :class="['att-chevron', { open: attOpen }]" name="chevron" :size="14" />
          </button>
          <span v-else class="orch-calm">{{ t("Nothing waits for you") }}</span>
          <span class="orch-spacer" />
          <button
            v-if="!drawerOpen && !narrow"
            type="button"
            class="orch-quiet"
            :title="t('Show tickets')"
            @click="drawerOpen = true"
          >
            {{ t("Tickets") }} <span class="orch-quiet-count">{{ ticketCount }}</span>
          </button>
          <div ref="moreRoot" class="orch-more">
            <button
              type="button"
              class="orch-icon"
              :aria-label="t('More actions')"
              :title="t('More actions')"
              :aria-expanded="moreOpen"
              @click="moreOpen = !moreOpen"
            >
              <Icon name="more" :size="16" />
            </button>
            <div v-if="moreOpen" class="orch-menu" role="menu">
              <button
                type="button"
                role="menuitemcheckbox"
                :aria-checked="conversationOnly"
                @click="((conversationOnly = !conversationOnly), (moreOpen = false))"
              >
                <span class="orch-menu-check"><Icon v-if="conversationOnly" name="check" :size="14" /></span
                >{{ t("Conversation only") }}
              </button>
              <button type="button" role="menuitem" @click="((moreOpen = false), emit('renameRequest', brain.id))">
                <span class="orch-menu-check" />{{ t("Rename") }}
              </button>
              <p class="orch-menu-note">{{ t("{keys} to move · no approve-all", { keys: MOVE_KEYS }) }}</p>
            </div>
          </div>
        </div>

        <section
          v-if="attOpen && (brainPermissions.length || waiting.length)"
          class="orch-att"
          :aria-label="t('Waiting for you')"
        >
          <PermissionRequest
            v-for="request in brainPermissions"
            :key="permissionKey(request)"
            class="orch-permission"
            :request="request"
            :ticket-key="t('Super agent')"
            @decided="refreshApprovals"
          />
          <template v-for="(item, index) in waiting" :key="`${item.kind}:${item.ticket?.id ?? item.requirement.id}`">
            <template v-if="item.ticket?.approvals?.length">
              <PermissionRequest
                v-for="request in item.ticket.approvals"
                :key="permissionKey(request)"
                class="orch-permission"
                :request="request"
                :ticket-key="item.ticket.key"
                @decided="refreshApprovals"
              />
            </template>
            <div
              v-else
              :ref="row => (attRows[index] = row as HTMLElement | null)"
              :class="['att-row', { first: index === current }]"
              tabindex="0"
              @focus="current = index"
              @keydown.enter.self.prevent="primary(item)"
            >
              <span :class="['att-mark', ATTENTION[item.kind].tone]">{{ ATTENTION[item.kind].mark }}</span>
              <span class="att-who" :title="item.ticket ? `${item.ticket.title} · ${item.requirement.title}` : ''">
                <template v-if="item.ticket"
                  ><ProviderIcon :provider="item.ticket.provider" :size="13" /><span class="att-who-text"
                    >{{ item.ticket.key }} {{ item.ticket.title }}</span
                  ></template
                ><span v-else class="att-who-text">{{ item.requirement.title }}</span>
                <span
                  v-if="item.ticket && workspaceLabel(item.ticket.workspace_id)"
                  class="orch-workspace-label"
                  :title="workspaceName(item.ticket.workspace_id)"
                  >{{ workspaceLabel(item.ticket.workspace_id) }}</span
                >
              </span>
              <span class="att-what" :title="item.text">
                <span :class="['att-state', ATTENTION[item.kind].tone]">{{
                  item.kind === "plan"
                    ? t("Plan to approve: {count} tickets", { count: Number(item.text) })
                    : t(
                        item.kind === "held" && item.ticket?.base_error
                          ? "Base unavailable"
                          : ATTENTION[item.kind].label,
                      )
                }}</span><template v-if="item.kind !== 'plan' && item.text">
                  ·
                  <InlineFileText :text="oneLine(item.text)" :open-file="refFor(item.ticket)" /></template
              ></span>
              <span class="att-actions">
                <template v-if="item.kind === 'plan'">
                  <button
                    class="orch-btn ok"
                    :disabled="!!busy"
                    @click="act(`approve:${item.requirement.id}`, () => approveRequirement(item.requirement.id))"
                  >
                    {{ t("Approve start") }}
                  </button>
                  <button class="orch-btn" @click="showRequirement(item.requirement.id)">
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
                <select
                  v-if="item.ticket?.stall && restartOptions(item.ticket).length"
                  class="orch-btn"
                  :aria-label="t('Continue on another endpoint')"
                  :disabled="!!busy"
                  @change="resumeOnEndpoint(item.ticket, $event)"
                >
                  <option value="" selected disabled>{{ t("Continue on another endpoint") }}</option>
                  <option v-for="profile in restartOptions(item.ticket)" :key="profile.id" :value="profile.id">
                    {{ providerLabel(profile.provider) }} · {{ profile.name }}
                  </option>
                </select>
                <button v-if="item.ticket && sessionOf(item.ticket)" class="orch-btn" @click="openTicket(item.ticket)">
                  {{ item.kind === "question" ? t("Answer") : item.kind === "ready" ? t("Review") : t("Open") }}
                </button>
              </span>
            </div>
            <!-- One line: what keeps it from being delivered. The conditions and their output are in the drawer. -->
            <div
              v-if="attOpen && item.kind === 'ready' && item.ticket && showAttentionChecks(item.ticket)"
              class="att-checks"
            >
              <span class="att-checks-msg" :title="unmetLabels(item.ticket)">{{
                isAcceptanceRunning(item.ticket.acceptance)
                  ? t("Checking acceptance: {labels}", { labels: unmetLabels(item.ticket) })
                  : t("Acceptance not passed: {labels}", { labels: unmetLabels(item.ticket) })
              }}</span>
              <span class="att-checks-act">
                <button type="button" class="orch-link" @click="((drawerOpen = true), showDetail(item.requirement.id))">
                  {{ t("Details") }}
                </button>
                <button
                  v-if="hasAutoChecks(item.ticket.acceptance)"
                  type="button"
                  class="orch-link"
                  :disabled="!!busy"
                  @click="act(`recheck:${item.ticket!.id}`, () => recheckTicket(item.ticket!.id))"
                >
                  {{ t("Recheck") }}
                </button>
                <button
                  v-if="unmetConditions(item.ticket.acceptance).length"
                  type="button"
                  class="orch-link"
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
          </template>
        </section>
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
            @open-file="emit('openFile', undefined, $event)"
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
                <span class="orch-sheet-row">
                  <b>{{ t("Tickets") }}</b>
                  <span class="orch-sheet-count">{{ ticketCount }}</span>
                  <span class="orch-spacer" />
                  <span v-if="runningCount" class="orch-sheet-stat run">
                    <i class="orch-sheet-dot run" />{{ t("{count} running", { count: runningCount }) }}
                  </span>
                  <span v-if="summary.detail" class="orch-sheet-pct">{{ summary.detail }}</span>
                  <Icon name="chevron" :size="15" class="orch-sheet-chevron" />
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
              {{ t("Running") }} {{ runningCount }}
            </button>
          </div>
          <button
            :class="['dh-close', { 'mobile-surface-button': narrow }]"
            :aria-label="t('Hide tickets')"
            :title="t('Hide tickets')"
            @click="drawerOpen = false"
          >
            <Icon :name="narrow ? 'close' : 'chevron'" :size="14" />
          </button>
        </header>

        <div ref="drawerScroll" class="drawer-scroll">
          <select
            v-if="ticketWorkspaces.length > 1"
            v-model="workspaceFilter"
            class="orch-btn orch-workspace-filter"
            :aria-label="t('Workspace')"
          >
            <option value="">{{ t("All workspaces") }}</option>
            <option v-for="id in ticketWorkspaces" :key="id" :value="id">{{ workspaceName(id) }}</option>
          </select>
          <p v-if="batchLine && !pickedTickets.length" class="orch-bar-line loose" role="status">
            {{ batchLine }}<button type="button" :aria-label="t('Dismiss')" @click="batchOutcome = []">×</button>
          </p>
          <div>
            <div class="slots" :title="t('Worker sessions running at once; your own sessions do not count')">
              <button
                ref="slotToggle"
                type="button"
                class="slot-toggle"
                :aria-expanded="slotEditorOpen"
                @click="slotEditorOpen = !slotEditorOpen"
                @keydown.esc.stop="closeSlotEditor"
              >
                <span>{{ t("Slots") }}</span>
                <span class="slot-bar" aria-hidden="true">
                  <i
                    v-for="n in slotMarkers"
                    :key="n"
                    :class="['slot', { used: n <= Math.ceil((running * slotMarkers) / slots) }]"
                  />
                </span>
                <span class="slot-num">{{ running }}/{{ slots }}</span>
                <Icon class="slot-chevron" name="chevron" :size="12" />
              </button>
              <b v-if="paused" class="slots-paused">{{ t("Dispatch paused") }}</b>
              <button
                type="button"
                :class="['slots-pause', { paused }]"
                :disabled="busy === 'pause' || schedulerSaving || !schedulerReady"
                :aria-pressed="paused"
                :title="
                  paused
                    ? t('Queued tickets start again as slots allow')
                    : t('Start no new workers; those running go on and still report')
                "
                @click="togglePause"
              >
                <Icon :name="paused ? 'play' : 'stop'" :size="12" />{{
                  paused ? t("Resume dispatch") : t("Pause dispatch")
                }}
              </button>
            </div>
            <div v-if="slotEditorOpen" ref="slotEditor" class="slot-inline" @keydown.esc.stop="closeSlotEditor">
              <span>{{ t("Running at once") }}</span>
              <SlotStepper />
              <RouterLink class="slot-more" to="/settings/preferences#super-agent" :aria-label="t('More settings')">
                {{ t("More options") }} <Icon name="chevron" :size="12" />
              </RouterLink>
            </div>
          </div>

          <section v-if="selected" class="ov">
            <div class="ov-h">
              <span class="ov-title">{{ selected.requirement.title }}</span><span
                class="ov-pct"
                :title="t('estimated by stage')"
                >{{ t("about") }} {{ Math.round(selected.progress.estimate * 100) }}%</span
              ><button type="button" class="ov-close" :aria-label="t('Close')" @click="detailId = undefined">
                <Icon name="close" :size="13" />
              </button>
            </div>
            <span class="seg5 tall"
              ><i
                v-for="segment in barSegments(selected)"
                :key="segment.stage"
                :class="segment.stage"
                :style="{ width: `${segment.share * 100}%` }"
            /></span>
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
            <div v-if="selectedTicket" class="ticket-focus">
              <strong>{{ selectedTicket.key }} {{ selectedTicket.title }}</strong>
              <p v-if="selectedTicket.permission_mode">
                {{
                  selectedTicket.permission_mode === "full_trust"
                    ? t("Worker permissions: Full trust")
                    : t("Worker permissions: {mode}", { mode: selectedTicket.permission_mode })
                }}
              </p>
              <PermissionRequest
                v-for="request in selectedTicket.approvals"
                :key="permissionKey(request)"
                :request="request"
                :ticket-key="selectedTicket.key"
                @decided="refreshApprovals"
              />
              <p v-if="ticketNote(selectedTicket)">{{ ticketNote(selectedTicket) }}</p>
              <select
                v-if="selectedTicket?.stall && restartOptions(selectedTicket).length"
                class="orch-btn"
                :aria-label="t('Continue on another endpoint')"
                :disabled="!!busy"
                @change="resumeOnEndpoint(selectedTicket, $event)"
              >
                <option value="" selected disabled>{{ t("Continue on another endpoint") }}</option>
                <option v-for="profile in restartOptions(selectedTicket)" :key="profile.id" :value="profile.id">
                  {{ providerLabel(profile.provider) }} · {{ profile.name }}
                </option>
              </select>
              <TicketExecutor
                v-if="selectedTicket.stage === 'queued'"
                :ticket="selectedTicket"
                :profiles="profiles"
                :disabled="!!busy"
                @change="
                  (provider, endpoint) =>
                    act(`executor:${selectedTicket!.id}`, () => setExecutor(selectedTicket!.id, provider, endpoint))
                "
              />
              <button
                v-if="ticketAttention(selectedTicket)?.kind === 'ready'"
                type="button"
                class="orch-btn primary"
                :disabled="!!busy"
                @click="handleAccept(selectedTicket)"
              >
                {{ t("Accept") }}
              </button>
              <button
                v-if="sessionOf(selectedTicket)"
                type="button"
                class="orch-btn"
                @click="openTicket(selectedTicket)"
              >
                {{ t("Open") }}
              </button>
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
                      ><InlineFileText
                        :text="item.condition.label"
                        :open-file="refFor(item.ticket, item.condition.workspace)"
                      /><template
                        v-if="
                          item.condition.kind === 'file' &&
                          item.condition.path &&
                          !item.condition.label.includes(item.condition.path)
                        "
                      >
                        <FileRefButton
                          :path="item.condition.path"
                          :open-file="refFor(item.ticket, item.condition.workspace)" /></template
                      ><template v-if="item.key"> ({{ item.key }})</template></span
                    >
                  </label>
                  <span :class="['st', conditionBadge(item.condition).tone]">{{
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
                <AcceptanceMeta :condition="item.condition" @open-verifier="openVerifier" />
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

          <section
            v-for="view in open.filter(groupVisible)"
            :key="view.requirement.id"
            class="grp"
            :data-requirement="view.requirement.id"
          >
            <div class="gh-row">
              <button
                class="gh"
                :aria-expanded="!collapsed.has(view.requirement.id)"
                :title="view.requirement.title"
                @click="toggleGroup(view.requirement.id)"
              >
                <Icon
                  :class="['gh-chevron', { open: !collapsed.has(view.requirement.id) }]"
                  name="chevron"
                  :size="12"
                />
                <span class="gh-title">{{ view.requirement.title }}</span>
                <span v-if="view.requirement.status === 'draft'" class="st idle">{{ t("Draft") }}</span>
                <template v-else>
                  <span class="seg5 mini"
                    ><i
                      v-for="segment in barSegments(view)"
                      :key="segment.stage"
                      :class="segment.stage"
                      :style="{ width: `${segment.share * 100}%` }"
                  /></span>
                  <span class="gh-pct">{{ Math.round(view.progress.estimate * 100) }}%</span>
                </template>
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
            <button
              v-if="view.requirement.status !== 'draft'"
              type="button"
              :class="['gh-sub', { on: detailId === view.requirement.id }]"
              @click="toggleDetail(view.requirement.id)"
            >
              {{ t("Acceptance") }} {{ view.progress.acceptance.met }}/{{ view.progress.acceptance.total
              }}<template v-if="view.progress.critical_path.length">
                · {{ t("Still to go") }} {{ view.progress.critical_path.join(" → ") }}</template
              >
            </button>
            <!-- A plan to approve shows its tickets, and who will run each can be changed first. -->
            <OrchestratorPlan
              v-if="view.requirement.status === 'draft' && !collapsed.has(view.requirement.id)"
              :requirement-id="view.requirement.id"
              compact
            />
            <template v-if="view.requirement.status !== 'draft' && !collapsed.has(view.requirement.id)">
              <template v-for="ticket in ticketOrder(view.tickets).filter(visible)" :key="ticket.id">
                <div class="tr-line">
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
                    :title="ticketTip(ticket)"
                    @click="openTicket(ticket)"
                    @keydown.enter.self="openTicket(ticket)"
                    @keydown.space.self.prevent="openTicket(ticket)"
                  >
