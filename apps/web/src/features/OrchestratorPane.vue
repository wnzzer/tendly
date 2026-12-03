<script setup lang="ts">
/**
 * The super agent (docs/super-agent.md, prototype in
 * docs/assets/super-agent-prototype.html): the brain's conversation, what
 * waits for the person above it, and the tickets in a drawer beside it.
 * State stays in compact rows the conversation cannot wash away.
 */
import { SESSION_ACTIONS } from "./session-actions-context";
import TicketDetails from "./TicketDetails.vue";
import type { TicketConfiguration } from "./orchestrator";
import { profileUsable } from "./profile-preferences";
import { computed, inject, nextTick, onBeforeUnmount, onMounted, provide, ref, watch } from "vue";
import type { EndpointProfile, ProviderKind, Session, Workspace } from "@tendly/protocol";
import SessionPane from "./SessionPane.vue";
import ProviderIcon from "./ProviderIcon.vue";
import SlotStepper from "./SlotStepper.vue";
import Icon from "./Icon.vue";
import AcceptanceCondition from "./AcceptanceCondition.vue";
import TicketAcceptanceButton from "./TicketAcceptanceButton.vue";
import PermissionRequest from "./PermissionRequest.vue";
import { permissionKey, permissionTarget } from "./chat-approvals";
import { ticketExecutor } from "./ticket-executor";
import { ticketToastTarget } from "./ticket-notifications";
import { errorMessage } from "./api";
import { providerLabel } from "./clients";
import {
  acceptTicket,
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
  ticketAcceptanceActions,
  ticketOrder,
  ticketBranches,
  ticketStatus,
  ticketStatusText,
  unmetConditions,
  waitingOn,
  type AttentionItem,
  type Deliverable,
  type RequirementView,
  type Ticket,
} from "./orchestrator";
import { ORCHESTRATOR_CHAT } from "./orchestrator-chat";
import { InlineFileText } from "./MarkdownContent";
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
const sessionActions = inject(SESSION_ACTIONS);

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
let refreshRevision = 0;
async function refresh() {
  if (!props.brainSessionId) return;
  const revision = ++refreshRevision;
  try {
    const next = await listRequirements(props.brainSessionId);
    if (revision !== refreshRevision) return;
    views.value = next;
    loadError.value = "";
    void listEndpointHolds()
      .then(holds => (endpointHolds.value = holds))
      .catch(() => undefined);
    // Another window may pause or resize the slots.
    void refreshSchedulerSettings().catch(() => undefined);
  } catch (error) {
    if (revision !== refreshRevision) return;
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
const ticketDetailId = ref("");
const restartingTicket = ref(false);
const ticketDetailError = ref("");
const ticketDetail = computed(() =>
  views.value.flatMap(view => view.tickets).find(ticket => ticket.id === ticketDetailId.value),
);
const destinations = computed(() =>
  props.profiles.filter(
    profile =>
      profileUsable(profile) &&
      (!restartingTicket.value || !endpointHolds.value.some(hold => hold.endpoint_id === profile.id)),
  ),
);
function showTicket(id: string, restart = false) {
  ticketDetailId.value = id;
  restartingTicket.value = restart;
  ticketDetailError.value = "";
}
async function saveTicketConfiguration(configuration: TicketConfiguration) {
  const ticket = ticketDetail.value;
  if (!ticket || busy.value) return;
  busy.value = `executor:${ticket.id}`;
  ticketDetailError.value = "";
  try {
    await (restartingTicket.value ? restartTicket : setExecutor)(ticket.id, configuration);
    ticketDetailId.value = "";
    await refresh();
  } catch (error) {
    ticketDetailError.value = errorMessage(error);
  } finally {
    busy.value = "";
  }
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
function acceptFromRow(ticket: Ticket) {
  const actions = ticketAcceptanceActions(ticket);
  if (actions?.row === "details") showTicket(ticket.id);
  else if (actions?.row === "accept") void handleAccept(ticket);
}
function recheck(id: string) {
  void act(`recheck:${id}`, () => recheckTicket(id));
}
async function handleAccept(ticket: Ticket, force = false) {
  if (busy.value || !ticketAcceptanceActions(ticket)) return;
  busy.value = `accept:${ticket.id}`;
  try {
    const view = await acceptTicket(ticket.id, force);
    refreshRevision++;
    views.value = views.value.map(current => (current.requirement.id === view.requirement.id ? view : current));
    const updated = view.tickets.find(item => item.id === ticket.id);
    if (updated && updated.stage !== "delivered") {
      acceptBlocked.value = updated.id;
      showTicket(updated.id);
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
/** The unmet conditions' names, for the one line under a ticket that cannot be delivered yet. */
const unmetLabels = (ticket: Ticket) =>
  unmetConditions(ticket.acceptance)
    .map(entry => (entry.condition.label === "Cross-review" ? t("Cross-review") : entry.condition.label))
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
  showTicket,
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
  reserve: { mark: "‖", tone: "wait", label: "Below quota reserve" },
  question: { mark: "?", tone: "ask", label: "Waiting for your answer" },
  approval: { mark: "!", tone: "wait", label: "Waits for approval" },
  plan: { mark: "▤", tone: "wait", label: "Plan to approve" },
  ready: { mark: "✓", tone: "wait", label: "Waiting for your review" },
  stuck: { mark: "!", tone: "danger", label: "Stuck" },
  watchdog: { mark: "!", tone: "wait", label: "Worker progress" },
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
  return blockers.length ? t("after {keys}", { keys: blockers.join(", ") }) : "";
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
/**
 * The one hint a row may carry under who runs it: why it is held up, what it
 * asks, what it waits on. What its worker last said is in its details.
 */
function rowHint(ticket: Ticket) {
  if (ticket.approvals?.length) return "";
  const need = ticketAttention(ticket);
  if (need?.kind === "ready") {
    const labels = unmetLabels(ticket);
    return labels ? t("Acceptance not passed: {labels}", { labels }) : "";
  }
  return (
    cancelledNote(ticket) ||
    ticket.held_endpoint?.reason ||
    oneLine(ticket.start_error || need?.text) ||
    afterOf(ticket)
  );
}
/** A row's second line: its state, then client, endpoint, model and depth. */
const executorLine = (ticket: Ticket) =>
  [...Object.values(ticketExecutor(ticket, props.profiles, t)), workspaceLabel(ticket.workspace_id)]
    .filter(Boolean)
    .join(" · ");
/** Where a ticket's worker works: its worktree, else its workspace's directory. */
const checkoutOf = (ticket: Ticket) =>
  sessionOf(ticket)?.checkout_path ??
  ticket.checkout_path ??
  props.workspaces.find(workspace => workspace.id === ticket.workspace_id)?.root_path;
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
/** A requirement's rows: cancelled tickets stay out of the list until asked for. */
const shownCancelled = ref<Set<string>>(new Set());
const cancelledCount = (view: RequirementView) =>
  filter.value === "all"
    ? view.tickets.filter(ticket => ticket.stage === "cancelled" && matchesWorkspace(ticket)).length
    : 0;
const rows = (view: RequirementView) =>
  ticketOrder(view.tickets).filter(
    ticket => visible(ticket) && (ticket.stage !== "cancelled" || shownCancelled.value.has(view.requirement.id)),
  );
function toggleCancelled(id: string) {
  const next = new Set(shownCancelled.value);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  shownCancelled.value = next;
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
/** The checklist in groups: the requirement's own conditions, then each ticket's under its key and title. */
const checklistGroups = computed(() => {
  const groups: { key: string; title: string; items: typeof checklist.value }[] = [];
  for (const item of checklist.value) {
    const last = groups[groups.length - 1];
    if (last && last.key === item.key) last.items.push(item);
    else groups.push({ key: item.key, title: item.ticket?.title ?? t("Whole requirement"), items: [item] });
  }
  return groups;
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
              <template v-if="sessionActions">
                <button
                  type="button"
                  role="menuitem"
                  @click="((moreOpen = false), sessionActions.archive(brain, !brain.archived_at))"
                >
                  <span class="orch-menu-check" />{{ t(brain.archived_at ? "Restore" : "Archive") }}
                </button>
                <button type="button" role="menuitem" @click="((moreOpen = false), sessionActions.delete(brain))">
                  <span class="orch-menu-check" />{{ t("Delete session…") }}
                </button>
              </template>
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
                          : item.kind === "watchdog"
                            ? item.text
                            : ATTENTION[item.kind].label,
                      )
                }}</span><template v-if="item.kind !== 'plan' && item.kind !== 'watchdog' && item.text">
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
                <TicketAcceptanceButton
                  v-if="item.kind === 'ready' && item.ticket"
                  :ticket="item.ticket"
                  :disabled="!!busy"
                  @accept="handleAccept(item.ticket)"
                />
                <button
                  v-if="item.ticket && (item.ticket.stall || item.kind === 'reserve')"
                  type="button"
                  class="orch-btn"
                  :disabled="!!busy"
                  @click="showTicket(item.ticket.id, item.ticket.stage === 'running')"
                >
                  {{ t("Continue on another endpoint") }}
                </button>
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
                <button type="button" class="orch-link" @click="showTicket(item.ticket.id)">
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
                <TicketAcceptanceButton
                  :ticket="item.ticket"
                  :disabled="!!busy"
                  force
                  @accept="handleAccept(item.ticket, true)"
                />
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
              <div class="tf-title">
                <span :class="['dt', ticketStatus(selectedTicket).tone]" />
                <strong>{{ selectedTicket.key }} {{ selectedTicket.title }}</strong>
              </div>
              <p class="tf-sub">
                <span :class="['st', ticketStatus(selectedTicket).tone]">{{
                  ticketStatusText(selectedTicket, t, now)
                }}</span>
                · {{ executorLine(selectedTicket) }}
              </p>
              <PermissionRequest
                v-for="request in selectedTicket.approvals"
                :key="permissionKey(request)"
                :request="request"
                :ticket-key="selectedTicket.key"
                @decided="refreshApprovals"
              />
              <p v-if="ticketNote(selectedTicket)" class="tf-note">{{ ticketNote(selectedTicket) }}</p>
              <div class="tf-act">
                <TicketAcceptanceButton
                  :ticket="selectedTicket"
                  :disabled="!!busy"
                  @accept="handleAccept(selectedTicket)"
                />
                <TicketAcceptanceButton
                  :ticket="selectedTicket"
                  :disabled="!!busy"
                  force
                  @accept="handleAccept(selectedTicket, true)"
                />
                <button
                  type="button"
                  class="small-button"
                  :disabled="!!busy"
                  @click="
                    showTicket(
                      selectedTicket.id,
                      selectedTicket.stage === 'running' &&
                        !!(selectedTicket.stall || selectedTicket.quota_reserve?.below_reserve),
                    )
                  "
                >
                  {{ t("Details") }}
                </button>
                <button
                  v-if="sessionOf(selectedTicket)"
                  type="button"
                  class="small-button"
                  @click="openTicket(selectedTicket)"
                >
                  {{ t("Open") }}
                </button>
              </div>
            </div>
            <div v-for="group in checklistGroups" :key="group.key" class="ac">
              <h4 class="ac-h" :title="group.title">
                <b v-if="group.key">{{ group.key }}</b>{{ group.title }}
              </h4>
              <AcceptanceCondition
                v-for="item in group.items"
                :key="`${item.target}:${item.targetId}:${item.index}`"
                :condition="item.condition"
                :editable="item.editable"
                :can-recheck="item.canRecheck"
                :busy="!!busy"
                :now="now"
                :open-file="refFor(item.ticket, item.condition.workspace)"
                @check="toggleCondition(item, $event)"
                @recheck="recheck(item.targetId)"
                @open-verifier="openVerifier"
              />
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
                <span v-if="view.requirement.status === 'draft'" class="st idle"
                  >{{ t("Draft") }} · {{ t("{count} tickets", { count: view.progress.tickets }) }}</span
                >
                <template v-else>
                  <span class="seg5 mini"
                    ><i
                      v-for="segment in barSegments(view)"
                      :key="segment.stage"
                      :class="segment.stage"
                      :style="{ width: `${segment.share * 100}%` }"
                  /></span>
                  <span
                    class="gh-pct"
                    :title="
                      t('{done} of {total} tickets delivered', {
                        done: view.progress.delivered,
                        total: view.progress.tickets,
                      })
                    "
                    >{{ view.progress.delivered }}/{{ view.progress.tickets }}</span
                  >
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
              <template v-for="ticket in rows(view)" :key="ticket.id">
                <div
                  :class="[
                    'tr-line',
                    {
                      faded: ticket.stage === 'delivered' || ticket.stage === 'cancelled',
                      acts: !!ticketAcceptanceActions(ticket),
                    },
                  ]"
                >
                  <input
                    v-if="reachable(ticket)"
                    type="checkbox"
                    class="tr-pick"
                    :checked="picked.has(ticket.id)"
                    :aria-label="t('Select {key}', { key: ticket.key })"
                    @change="pick(ticket, ($event.target as HTMLInputElement).checked)"
                  /><span v-else class="tr-pick" />
                  <!-- One skeleton for every ticket: state and title, who runs it, and at most one hint. -->
                  <div
                    role="button"
                    tabindex="0"
                    class="tr openable"
                    :title="ticketTip(ticket)"
                    @click="showTicket(ticket.id)"
                    @keydown.enter.self="showTicket(ticket.id)"
                    @keydown.space.self.prevent="showTicket(ticket.id)"
                  >
                    <span :class="['dt', ticketStatus(ticket).tone]" />
                    <span class="nm"
                      ><span class="tr-key">{{ ticket.key }}</span
                      >{{ ticket.title }}</span
                    >
                    <span class="sub"
                      ><span :class="['st', ticketStatus(ticket).tone]">{{ ticketStatusText(ticket, t, now) }}</span> ·
                      {{ executorLine(ticket) }}</span
                    >
                    <span class="ago">{{ since(ticket.last_report?.created_at ?? ticket.updated_at, now) }}</span>
                    <span v-if="rowHint(ticket)" class="sub hint"
                      ><InlineFileText :text="rowHint(ticket)" :open-file="refFor(ticket)"
                    /></span>
                  </div>
                  <TicketAcceptanceButton
                    class="tr-accept"
                    :ticket="ticket"
                    :disabled="!!busy"
                    @accept="acceptFromRow(ticket)"
                  />
                </div>
                <PermissionRequest
                  v-for="request in ticket.approvals"
                  :key="permissionKey(request)"
                  class="drawer-permission"
                  :request="request"
                  :ticket-key="ticket.key"
                  @decided="refreshApprovals"
                />
              </template>
              <button
                v-if="cancelledCount(view)"
                type="button"
                class="gh-more"
                :aria-expanded="shownCancelled.has(view.requirement.id)"
                @click="toggleCancelled(view.requirement.id)"
              >
                {{
                  shownCancelled.has(view.requirement.id)
                    ? t("Hide cancelled")
                    : t("Show {count} cancelled", { count: cancelledCount(view) })
                }}
              </button>
            </template>
          </section>
          <p v-if="filter !== 'all' && !open.some(groupVisible)" class="drawer-empty">
            {{ filter === "waiting" ? t("Nothing waits for you") : t("Nothing is running") }}
          </p>
          <details v-if="closed.length && filter === 'all'" class="grp closed">
            <summary class="gh">
              <Icon class="gh-chevron" name="chevron" :size="12" />{{ t("Finished") }} {{ closed.length }}
            </summary>
            <button
              v-for="view in closed.filter(groupVisible)"
              :key="view.requirement.id"
              class="tr openable"
              @click="showDetail(view.requirement.id)"
            >
              <span :class="['dt', view.requirement.status === 'done' ? 'ok' : 'idle']" />
              <span class="nm solo">{{ view.requirement.title }}</span>
              <span :class="['st', view.requirement.status === 'done' ? 'ok' : 'idle']">{{
                view.requirement.status === "done" ? t("Done") : t("Cancelled")
              }}</span>
            </button>
          </details>
          <p v-if="!views.length" class="drawer-empty">
            {{ t("No requirements yet. Tell the super agent what you want done.") }}
          </p>
        </div>
        <!-- Only while tickets are picked: otherwise it takes no room. -->
        <footer v-if="pickedTickets.length" class="orch-bar">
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
  <Teleport to="body">
    <TicketDetails
      v-if="ticketDetail"
      :key="`${ticketDetail.id}:${restartingTicket}`"
      :ticket="ticketDetail"
      :profiles="profiles"
      :destinations="destinations"
      :restarting="restartingTicket"
      :busy="!!busy"
      :error="ticketDetailError || loadError"
      :now="now"
      :checkout="checkoutOf(ticketDetail)"
      :branch="branchOf(ticketDetail)"
      @close="ticketDetailId = ''"
      @save="saveTicketConfiguration"
      @restart="showTicket(ticketDetail.id, true)"
      @open-worker="
        openTicket(ticketDetail);
        ticketDetailId = '';
      "
    >
      <template #permissions>
        <PermissionRequest
          v-for="request in ticketDetail.approvals"
          :key="permissionKey(request)"
          :request="request"
          :ticket-key="ticketDetail.key"
          @decided="refreshApprovals"
        />
      </template>
      <template #acceptance>
        <AcceptanceCondition
          v-for="(condition, index) in ticketDetail.acceptance"
          :key="index"
          :condition="condition"
          :editable="condition.kind === 'person' && ticketAcceptanceActions(ticketDetail) !== undefined"
          :busy="!!busy"
          :now="now"
          :open-file="refFor(ticketDetail, condition.workspace)"
          @check="toggleCondition({ target: 'ticket', targetId: ticketDetail.id, index }, $event)"
          @open-verifier="
            openVerifier($event);
            ticketDetailId = '';
          "
        />
      </template>
      <template #actions>
        <TicketAcceptanceButton :ticket="ticketDetail" :disabled="!!busy" @accept="handleAccept(ticketDetail)" />
      </template>
      <template #menu>
        <TicketAcceptanceButton
          :ticket="ticketDetail"
          :disabled="!!busy"
          force
          role="menuitem"
          @accept="handleAccept(ticketDetail, true)"
        />
        <button
          v-if="ticketAcceptanceActions(ticketDetail) && hasAutoChecks(ticketDetail.acceptance)"
          type="button"
          role="menuitem"
          :disabled="!!busy"
          @click="recheck(ticketDetail.id)"
        >
          {{ t("Recheck") }}
        </button>
      </template>
    </TicketDetails>
  </Teleport>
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
.ticket-focus {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--space-1);
  margin-top: var(--space-2);
  padding: var(--space-2) 0;
  border-block: 1px solid var(--line);
  font-size: var(--text-xs);
  overflow-wrap: anywhere;
}
.tf-title {
  display: grid;
  grid-template-columns: 10px minmax(0, 1fr);
  align-items: baseline;
  gap: 7px;
  font-size: var(--text-sm);
}
.tf-sub,
.tf-note {
  margin: 0 0 0 17px;
  color: var(--faint);
}
.tf-note {
  color: var(--ink-soft);
}
.tf-act {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-1);
  margin: var(--space-1) 0 0 9px;
}
.orch-main {
  position: relative;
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
  display: grid;
  place-items: center;
  width: 56px;
  height: 56px;
  border-radius: var(--radius-lg);
  background: var(--accent-soft);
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
/* the top line: what waits for the person, folded or open, and the menu */
.orch-top {
  display: flex;
  flex: none;
  align-items: center;
  gap: 6px;
  min-width: 0;
  height: 40px;
  padding: 0 10px 0 12px;
}
.att-toggle {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
  height: 32px;
  padding: 0 8px;
  margin-left: -4px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--ink);
  font: inherit;
  font-size: var(--text-sm);
  white-space: nowrap;
  cursor: pointer;
}
.att-toggle:hover {
  background: var(--fill);
}
.att-toggle-dot {
  flex: none;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--warn);
}
.att-toggle-label {
  flex: none;
  font-weight: 600;
}
.att-toggle-count {
  flex: none;
  color: var(--warn-ink);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}
.att-peek {
  min-width: 0;
  overflow: hidden;
  color: var(--muted);
  text-overflow: ellipsis;
}
.att-chevron {
  --icon-color: currentColor;
  flex: none;
  color: var(--faint);
  transform: rotate(90deg);
  transition: transform var(--duration-fast, 0.12s);
}
.att-chevron.open {
  transform: rotate(-90deg);
}
.orch-calm {
  overflow: hidden;
  color: var(--faint);
  font-size: var(--text-xs);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.orch-quiet {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 5px;
  height: 28px;
  padding: 0 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--muted);
  font: inherit;
  font-size: var(--text-xs);
  cursor: pointer;
}
.orch-quiet:hover,
.orch-icon:hover {
  background: var(--fill);
  color: var(--ink);
}
.orch-quiet-count {
  color: var(--faint);
  font-variant-numeric: tabular-nums;
}
.orch-more {
  position: relative;
  flex: none;
}
.orch-icon {
  display: grid;
  place-items: center;
  width: 30px;
  height: 30px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--muted);
  cursor: pointer;
}
.orch-menu {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 6;
  display: flex;
  flex-direction: column;
  min-width: 200px;
  padding: 4px;
  border-radius: var(--radius-md);
  background: var(--elevated);
  box-shadow: var(--shadow-lg);
}
.orch-menu button {
  display: flex;
  align-items: center;
  gap: 6px;
  height: 32px;
  padding: 0 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--ink);
  font: inherit;
  font-size: var(--text-sm);
  text-align: left;
  cursor: pointer;
}
.orch-menu button:hover {
  background: var(--fill);
}
.orch-menu-check {
  display: inline-grid;
  place-items: center;
  width: 16px;
  color: var(--accent);
}
.orch-menu-note {
  margin: 4px 0 0;
  padding: 6px 8px 4px;
  border-top: 1px solid var(--border);
  color: var(--faint);
  font-size: var(--text-xs);
}
.orch-permission {
  padding: var(--space-2) var(--space-3);
}
.drawer-permission {
  margin: 0 var(--space-1) var(--space-2) var(--space-6);
  padding: var(--space-2);
  border-radius: var(--radius-sm);
  background: var(--surface);
}
/* waiting for you, opened out: a row each, its summary one line */
/* A block in the column, not a card over the conversation: the conversation
   starts below it, and no shadow suggests it floats. */
.orch-att {
  flex: none;
  max-height: 36%;
  overflow: auto;
  margin: 0 12px 8px;
  padding: 2px;
  border-radius: var(--radius-lg);
  background: var(--sunken);
}
.narrow .orch-att {
  max-height: 46%;
  margin: 0 8px 4px;
}
.att-row:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}
.att-row {
  display: grid;
  grid-template-columns: 20px minmax(0, 200px) minmax(0, 1fr) auto;
  align-items: center;
  gap: 8px;
  min-height: 36px;
  padding: 4px 8px;
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
}
.att-row.first {
  background: var(--elevated);
}
.att-mark {
  display: grid;
  place-items: center;
  width: 18px;
  height: 18px;
  border-radius: 50%;
  font-size: var(--text-xs);
  font-weight: 600;
}
.att-mark.wait {
  background: var(--warn-soft);
  color: var(--warn-ink);
}
.att-mark.ask {
  background: var(--info-soft);
  color: var(--info-ink);
}
.att-mark.danger {
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.att-who {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  font-weight: 600;
  white-space: nowrap;
}
.att-who-text {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.att-what {
  min-width: 0;
  overflow: hidden;
  color: var(--muted);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.att-state {
  font-weight: 600;
}
.att-actions {
  display: flex;
  gap: 5px;
}
/* The ticket entry shares the composer dock. */
.orch-sheet-handle {
  display: flex;
  align-items: center;
  width: 100%;
  min-height: 44px;
  padding: 0 14px;
  border: 0;
  border-radius: var(--radius-xl) var(--radius-xl) 0 0;
  background: transparent;
  color: var(--ink);
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.orch-sheet-handle:hover {
  background: var(--fill-hover);
}
.orch-sheet-chevron {
  flex: none;
  transform: rotate(-90deg);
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
.orch-sheet-stat.run {
  color: var(--accent-ink);
}
.orch-sheet-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex: none;
}
.orch-sheet-dot.run {
  background: var(--accent);
}
.orch-sheet-pct {
  color: var(--muted);
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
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
.seg5 i {
  display: block;
  height: 100%;
}
.seg5 .delivered {
  background: var(--seg-delivered);
}
.seg5 .review {
  background: var(--seg-review);
}
.seg5 .running {
  background: var(--seg-running);
}
/* chat: in the super agent, per-reply token counts and tool rows stay quiet */
.orch-chat :deep(.chat-turn-usage) {
  opacity: 0;
  transition: opacity var(--duration-fast, 0.12s);
}
.orch-chat :deep(.chat-message:hover .chat-turn-usage),
.orch-chat :deep(.chat-message:focus-within .chat-turn-usage) {
  opacity: 1;
}
.narrow .orch-chat :deep(.chat-turn-usage) {
  display: none;
}
.orch-chat :deep(.chat-tool-run > summary),
.orch-chat :deep(.chat-tool-solo > .chat-tool > summary) {
  color: var(--muted);
  font-size: var(--text-xs);
}
.orch-chat :deep(.chat-tool-run > summary strong),
.orch-chat :deep(.chat-tool-solo strong) {
  font-weight: 400;
}
.orch-chat :deep(.chat-tool-run > summary small) {
  color: var(--faint);
  font-family: inherit;
}
/* Where the conversation scrolls out under the top line it fades, so a message
   cut there reads as scrolled, not as covered. */
.orch-chat :deep(.chat-timeline) {
  -webkit-mask-image: linear-gradient(to bottom, transparent 0, black 40px);
  mask-image: linear-gradient(to bottom, transparent 0, black 40px);
}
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
  box-shadow: var(--shadow-lg);
  padding-bottom: env(safe-area-inset-bottom);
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
  row-gap: 0;
  padding: 6px 6px 6px 8px;
}
.narrow .att-what {
  grid-column: 2 / -1;
  grid-row: 2;
  font-size: var(--text-xs);
}
.narrow .orch-btn {
  height: 36px;
  padding: 0 12px;
  font-size: var(--text-sm);
}
.dh {
  display: flex;
  flex: none;
  align-items: center;
  gap: 8px;
  min-width: 0;
  padding: 6px 8px 6px 14px;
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
  font-weight: 600;
}
.dh-close {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--faint);
  cursor: pointer;
}
.dh-close:hover {
  background: var(--fill);
  color: var(--ink);
}
.narrow .dh-close {
  position: relative;
  width: 44px;
  height: 44px;
  border-radius: var(--radius-full);
  background: transparent;
  color: var(--ink);
}
.orch-workspace-filter {
  margin: 6px 8px;
  max-width: calc(100% - 16px);
}
.drawer-scroll {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding-bottom: 10px;
}
.ov {
  margin: 4px 10px 6px;
  padding: 10px 12px;
  border-radius: var(--radius-lg);
  background: var(--elevated);
}
.ov-h {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  font-size: var(--text-sm);
  font-weight: 600;
}
.ov-close {
  display: grid;
  flex: none;
  place-items: center;
  width: 24px;
  height: 24px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--faint);
  cursor: pointer;
}
.ov-close:hover {
  background: var(--fill);
  color: var(--ink);
}
.ov-title {
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.ov-pct {
  flex: none;
  margin-left: auto;
  color: var(--muted);
  font-size: var(--text-xs);
  font-weight: 400;
  white-space: nowrap;
}
.ov .seg5 {
  width: 100%;
}
.cp {
  padding: 6px 0 2px;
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
  grid-template-columns: minmax(0, 1fr);
  gap: 4px;
  margin-top: var(--space-2);
  font-size: var(--text-xs);
}
.ac-h {
  margin: 0;
  overflow: hidden;
  color: var(--muted);
  font-size: var(--text-xs);
  font-weight: 400;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.ac-h b {
  margin-right: 6px;
  color: var(--ink-soft);
  font-weight: 600;
}
.att-what :deep(.chat-file-ref),
.sub :deep(.chat-file-ref) {
  padding: 0 4px;
  line-height: 1.25;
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
.ac-dismiss {
  border: 0;
  background: transparent;
  color: var(--muted);
  font: inherit;
  cursor: pointer;
}
.att-checks {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  padding: 0 8px 4px 36px;
  font-size: var(--text-xs);
}
.att-checks-msg {
  min-width: 0;
  overflow: hidden;
  color: var(--danger-ink);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.att-checks-act {
  display: flex;
  flex: none;
  align-items: center;
  gap: 2px;
  margin-left: auto;
}
.orch-link {
  height: 24px;
  padding: 0 6px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--accent-ink);
  font: inherit;
  white-space: nowrap;
  cursor: pointer;
}
.orch-link:hover:not(:disabled) {
  background: var(--fill);
}
.orch-link:disabled {
  opacity: 0.5;
  cursor: default;
}
.narrow .orch-link {
  height: 36px;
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
  min-height: 36px;
  padding: 2px 8px 2px 14px;
  color: var(--muted);
  font-size: var(--text-xs);
  white-space: nowrap;
}
.slot-toggle,
.slot-more {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  min-height: 36px;
  padding-inline: 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--muted);
  font: inherit;
  cursor: pointer;
  text-decoration: none;
}
.slot-toggle {
  margin-inline-start: -8px;
}
.slot-toggle:hover,
.slot-toggle[aria-expanded="true"],
.slot-more:hover {
  background: var(--fill);
  color: var(--ink);
}
.slot-chevron {
  transform: rotate(90deg);
}
.slot-toggle[aria-expanded="true"] .slot-chevron {
  transform: rotate(-90deg);
}
.slot-inline {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto auto;
  align-items: center;
  gap: 8px;
  margin: 2px 10px 8px;
  padding: 6px;
  padding-inline-start: 10px;
  background: var(--surface);
  border-radius: var(--radius-md);
  color: var(--ink);
  font-size: var(--text-sm);
}
.slot-inline > span {
  font-weight: 600;
}
.slot-more {
  gap: 3px;
  white-space: nowrap;
}
.narrow .slot-toggle,
.narrow .slot-more {
  min-height: 44px;
}
.slot-bar {
  display: inline-flex;
  gap: 3px;
}
.slot-num {
  font-variant-numeric: tabular-nums;
}
.slots-pause {
  --icon-color: currentColor;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 28px;
  margin-left: auto;
  padding: 0 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--muted);
  font: inherit;
  cursor: pointer;
}
.slots-pause:hover:not(:disabled) {
  background: var(--fill);
  color: var(--ink);
}
.slots-pause.paused {
  color: var(--warn-ink);
  font-weight: 600;
}
.slot {
  width: 12px;
  height: 6px;
  border-radius: var(--radius-xs);
  background: var(--line);
}
.slot.used {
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
  min-height: 30px;
  padding: 4px 4px 2px;
  border: 0;
  background: transparent;
  color: var(--ink);
  font: inherit;
  font-size: var(--text-sm);
  font-weight: 600;
  text-align: left;
  cursor: pointer;
  list-style: none;
}
.gh-chevron {
  flex: none;
  color: var(--faint);
  transition: transform var(--duration-fast, 0.12s);
}
.gh-chevron.open,
.grp.closed[open] .gh-chevron {
  transform: rotate(90deg);
}
.gh-title {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.gh-pct {
  flex: none;
  min-width: 26px;
  color: var(--muted);
  font-size: var(--text-xs);
  font-weight: 400;
  font-variant-numeric: tabular-nums;
  text-align: right;
  white-space: nowrap;
}
.gh-sub {
  display: block;
  max-width: 100%;
  margin: 0 0 2px 23px;
  padding: 1px 4px;
  overflow: hidden;
  border: 0;
  border-radius: var(--radius-xs);
  background: transparent;
  color: var(--faint);
  font: inherit;
  font-size: var(--text-xs);
  text-align: left;
  white-space: nowrap;
  text-overflow: ellipsis;
  cursor: pointer;
}
.gh-sub:hover,
.gh-sub.on {
  background: var(--fill);
  color: var(--ink-soft);
}
/* A ticket row: state dot and title, then who runs it and when, then one hint if it needs one. */
.tr {
  display: grid;
  grid-template-columns: 10px minmax(0, 1fr) auto;
  align-items: baseline;
  gap: 1px 7px;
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
  position: relative;
  display: flex;
  align-items: flex-start;
  gap: 2px;
}
.tr-line > .tr {
  flex: 1;
  min-width: 0;
}
/* The row's one action sits on its title line; the title gives it room. */
/* Quiet: the accent fill is kept for the one main action of the details. */
.tr-accept {
  position: absolute;
  top: 3px;
  right: 4px;
  min-height: 24px;
}
.tr-line .tr-accept.primary {
  padding: 0 10px;
  border-color: var(--line-strong);
  background: var(--surface);
  color: var(--ink);
  font-weight: 400;
}
.tr-line .tr-accept.primary:hover:not(:disabled) {
  background: var(--fill);
}
.tr-line.acts .nm {
  padding-right: 56px;
}
.tr-pick {
  flex: none;
  width: 14px;
  height: 14px;
  margin: 8px 0 0 4px;
  accent-color: var(--accent);
}
.gh-more {
  margin: 0 0 2px 39px;
  padding: 2px 0;
  border: 0;
  background: transparent;
  color: var(--faint);
  font: inherit;
  font-size: var(--text-xs);
  cursor: pointer;
}
.gh-more:hover {
  color: var(--ink-soft);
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
.orch-bar-line.loose {
  margin: 6px 14px 0;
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
.tr-line.faded {
  opacity: 0.6;
}
.narrow .tr {
  min-height: 40px;
}
.narrow .tr-pick {
  margin-top: 12px;
}
.nm {
  grid-column: 2 / 4;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.nm.solo {
  grid-column: 2;
}
.tr-key {
  margin-right: 6px;
  color: var(--muted);
  font-variant-numeric: tabular-nums;
}
.ago {
  min-width: 22px;
  color: var(--faint);
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
  text-align: right;
  white-space: nowrap;
}
.sub {
  grid-column: 2;
  overflow: hidden;
  color: var(--faint);
  font-size: var(--text-xs);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.sub .st {
  font-weight: 400;
}
.sub.hint {
  grid-column: 2 / 4;
  color: var(--muted);
}
.dt {
  display: inline-block;
  align-self: center;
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
.dt.wait {
  background: var(--warn);
}
.dt.ask {
  background: var(--info);
}
.dt.danger {
  background: var(--danger);
}
/* a state is coloured text, never a filled chip */
.st {
  flex: none;
  color: var(--muted);
  font-size: var(--text-xs);
  font-weight: 600;
  white-space: nowrap;
}
.st.wait {
  color: var(--warn-ink);
}
.st.ask {
  color: var(--info-ink);
}
.st.run {
  color: var(--accent-ink);
}
.st.ok {
  color: var(--ok-ink);
}
.st.danger {
  color: var(--danger-ink);
}
.st.idle {
  color: var(--faint);
  font-weight: 400;
}
.grp.closed summary::-webkit-details-marker {
  display: none;
}
.grp.closed .gh {
  color: var(--muted);
  font-weight: 600;
}
.grp.closed summary {
  list-style: none;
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
.orch-setup-endpoint {
  display: grid;
  gap: 4px;
  width: 100%;
  color: var(--muted);
  font-size: var(--text-xs);
  text-align: left;
}
.orch-error {
  margin: 4px 16px;
  color: var(--danger-ink);
  font-size: var(--text-xs);
}
</style>
