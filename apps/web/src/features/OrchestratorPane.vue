<script setup lang="ts">
/**
 * The super agent (docs/super-agent.md, prototype in
 * docs/assets/super-agent-prototype.html): the brain's conversation, what
 * waits for the person above it, and the tickets in a drawer beside it.
 * State stays in compact rows the conversation cannot wash away.
 */
import { SESSION_ACTIONS } from "./session-actions-context";
import { serverText } from "./server-text";
import { returnFocusToOpener, surroundings } from "./dialog-focus";
import { LEAVE_MOST } from "./leaving-rows";
import RiskBadge from "./RiskBadge.vue";
import RiskDialog from "./RiskDialog.vue";
import TicketDetails from "./TicketDetails.vue";
import TicketRunChip from "./TicketRunChip.vue";
import TicketPanelSummary from "./TicketPanelSummary.vue";
import TicketReviewBadge from "./TicketReviewBadge.vue";
import type { TicketTokens } from "./ticket-run";
import TicketStateIcon from "./TicketStateIcon.vue";
import { reviewHidesRowWord, reviewSummaryCounts, ticketReviewState } from "./ticket-review";
import RequirementDetails from "./RequirementDetails.vue";
import type { EndReviewResult, TicketConfiguration } from "./orchestrator";
import {
  computed,
  inject,
  nextTick,
  onBeforeUnmount,
  onBeforeUpdate,
  onMounted,
  onUpdated,
  provide,
  ref,
  shallowRef,
  watch,
} from "vue";
import type { EndpointProfile, ProviderKind, Session, Workspace } from "@tendly/protocol";
import SessionPane from "./SessionPane.vue";
import ProviderIcon from "./ProviderIcon.vue";
import Icon from "./Icon.vue";
import { showToast } from "./toasts";
import ActionButton from "./ActionButton.vue";
import Skeleton from "./Skeleton.vue";
import StageBar from "./StageBar.vue";
import { useFreshKeys } from "./fresh-keys";
import AcceptanceCondition from "./AcceptanceCondition.vue";
import TicketAcceptanceButton from "./TicketAcceptanceButton.vue";
import TicketRowActions from "./TicketRowActions.vue";
import RowMore from "./RowMore.vue";
import type { MaybeEntry } from "./row-menu";
import { appSessionActions, sessionMenu } from "./session-menu";
import TicketAsk from "./TicketAsk.vue";
import TicketInline from "./TicketInline.vue";
import TicketRemoteActions from "./TicketRemoteActions.vue";
import ModalDialog from "./ModalDialog.vue";
import PermissionRequest from "./PermissionRequest.vue";
import { approvalTitle, permissionKey, permissionTarget } from "./chat-approvals";
import { ticketExecutor } from "./ticket-executor";
import { codeRefusedText, machineName, remoteNote, remoteText, remoteTrouble } from "./ticket-remote";
import { runChipSaysRunning, tokensSummary } from "./ticket-run";
import { errorMessage } from "./api";
import { AGENT_CLIENTS, agentClient, providerLabel } from "./clients";
import {
  acceptTicket,
  emergencyCandidates,
  emergencyRelease,
  fixable,
  forceOffered,
  forcePolicy,
  setTicketRisk,
  type RiskTier,
  approveRequirement,
  cancelRequirement,
  cancelTicket,
  retryTicket,
  knownBrains,
  paneWaiting,
  refreshBrains,
  attention,
  checksUnderWay,
  checkRequirement,
  checkTicket,
  createBrain,
  acceptanceHint,
  attentionLine,
  attentionText,
  hasAutoChecks,
  isPillAction,
  RISK_TIER_LABEL,
  riskBadge,
  oneLine,
  recheckRequirement,
  recheckTicket,
  switchReviewEndpoint,
  adoptReport,
  refreshSchedulerSettings,
  loadTicketTokens,
  schedulerSettings as settings,
  schedulerReady,
  schedulerSaving,
  updateSchedulerSettings,
  setExecutor,
  listRequirements,
  getRequirement,
  listEndpointHolds,
  continueTicket,
  restartTicket,
  type EndpointHold,
  requirementSummary,
  segments,
  since,
  ticketFileReference,
  ticketAttention,
  ticketAcceptanceActions,
  ticketRowActions,
  swapDefault,
  swapDestinations,
  requirementRowActions,
  recoveryText,
  isWorking,
  ticketOrder,
  finishedSections,
  FINISHED_PAGE,
  ticketBranches,
  ticketNote,
  heldText,
  waitingText,
  stageAtWork,
  ticketStatus,
  ticketStatusBrief,
  ticketSwitches,
  workerAsleep,
  reviewInProgress,
  reviewDeferredText,
  latestReviewBudget,
  reviewBudgetSummary,
  reviewRepair,
  reviewEndable,
  settleable,
  settleNotes,
  settleQuestion,
  stallDetail,
  settleTicket,
  endReviews,
  waitingOn,
  workingAfterDelivery,
  type AttentionItem,
  type Deliverable,
  type ObjectRef,
  type RequirementView,
  type RowAction,
  type RowActionId,
  type RowActions,
  type Ticket,
} from "./orchestrator";
import { ORCHESTRATOR_CHAT } from "./orchestrator-chat";
import { withMentionAction } from "./brain-mentions";
import { clockDue, reuseUnchanged } from "./ledger-views";
import {
  conditionKey,
  createLedgerActions,
  NO_ANSWER,
  PENDING_LABEL,
  PENDING_NAME,
  type LedgerActionTarget,
  type PendingKind,
} from "./ledger-actions";
import {
  accepting,
  adopting,
  approving,
  cancelling,
  cancellingRequirement,
  changingRisk,
  configuring,
  endingReviews,
  interrupting,
  rechecking,
  recheckingRequirement,
  releasing,
  goingOn,
  restarting,
  retrying,
  sending,
  settling,
  switchingReview,
  ticking,
  tickingRequirement,
} from "./action-outcomes";
import ActionWait from "./ActionWait.vue";
import { InlineFileText } from "./MarkdownContent";
import OrchestratorPlan from "./OrchestratorPlan.vue";
import EndpointPicker from "./EndpointPicker.vue";
import { backendCapabilities } from "./backend-capabilities";
import { PROFILE_CHOICE_REQUIRED, isProfileSelectionValid, preferredProfileSelection } from "./profile-preferences";
import { loadPreferences, preferenceFor } from "./preferences";
import { formatChord } from "./shortcuts";
import {
  batchPlan,
  busy as inTurn,
  reachable,
  runBatch,
  type BatchAction,
  type BatchOutcome,
} from "./orchestrator-batch";
import { useI18n } from "../i18n";
import { useRequirementNotice } from "./requirement-notice";
import { isComposingKey } from "./ime";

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
  /** The worker of a ticket on another machine, in a tab here. */
  openRemoteSession: [machine: { id: string; name: string }, session: { id: string; title: string; provider: string }];
  changed: [];
  renameRequest: [id: string];
  environment: [id: string];
  profiles: [];
  reveal: [id: string];
  keep: [id: string];
  /** The requirement (and ticket) the pane was opened on is shown: drop them from the pane's parameters. */
  requirementTaken: [];
  openFile: [
    workspace: string | undefined,
    reference: { path: string; line?: number; checkout?: string | null; cwd?: string; session?: string },
  ];
}>();
const { t } = useI18n();
const sessionActions = inject(SESSION_ACTIONS);

const brain = computed(() => props.sessions.find(session => session.id === props.brainSessionId));
/** The panel's brief list (see `RequirementView.brief`). Shallow: it is only
 * ever replaced, and thousands of tickets need no deep proxies. */
const views = shallowRef<RequirementView[]>([]);
/** Each view's text as it came: a poll that brings nothing new keeps the
 * objects (and the rendering) it has. */
const viewText = new WeakMap<object, string>();
function takeViews(next: RequirementView[]) {
  const merged = reuseUnchanged(views.value, next, viewText);
  if (merged.changed) {
    views.value = merged.views;
    actionsListed();
  }
  return merged.changed;
}
/** Requirements read in full for a page open on them (the list is brief). */
const fullViews = shallowRef<Record<string, RequirementView>>({});
const fullOf = (view: RequirementView | undefined) =>
  view?.brief ? (fullViews.value[view.requirement.id] ?? view) : view;

const paused = computed(() => !!settings.value.paused);
/** Stop starting new workers, or start again; running ones are left alone. */
function togglePause() {
  // One switch for the whole scheduler, so it holds itself and nothing on the page.
  pausing.value = true;
  const shown = sameBrain();
  void updateSchedulerSettings(current => ({ paused: !current.paused }))
    .catch(error => {
      if (shown()) loadError.value = errorMessage(error);
    })
    .finally(() => (pausing.value = false));
}
const pausing = ref(false);
const loadError = ref("");
/** The super agent whose requirements have been asked for and answered: before that, an empty list says nothing. */
const listedFor = ref<string>();
const now = ref(Date.now());
/** The requirement whose details (what is left, its conditions) the drawer shows; none until asked. */
const detailId = ref<string | undefined>();
const detailTicketId = ref<string | undefined>();
/** Under way, but every ticket it had was cancelled: nothing left to watch, so it waits with the finished. */
const settled = (view: RequirementView) =>
  view.requirement.status === "active" &&
  view.tickets.length > 0 &&
  view.tickets.every(ticket => ticket.stage === "cancelled");
const open = computed(() =>
  views.value.filter(
    view =>
      (view.requirement.status === "draft" ||
        view.requirement.status === "active" ||
        view.tickets.some(workingAfterDelivery) ||
        view.tickets.some(reviewEndable) ||
        view.tickets.some(ticket => reviewInProgress(ticket) || (ticket.kind === "fix" && ticket.stage === "draft"))) &&
      !settled(view),
  ),
);
/** Finished requirements (the server lists them by priority, then age). */
const closed = computed(() => {
  const shown = new Set(open.value);
  return views.value.filter(view => !shown.has(view));
});
const finishedLimit = ref(FINISHED_PAGE);
/** The finished section: the most recently finished first, a few at a time, by day. */
const finished = computed(() => finishedSections(closed.value.filter(groupVisible), finishedLimit.value, now.value));
const FINISHED_DAY = { today: "Today", yesterday: "Yesterday", earlier: "Earlier" } as const;
/** The quiet words after a finished requirement's title: when, how many tickets, and a cancellation. */
/** Finished requirements opened in place to show their tickets; folded until clicked. */
const finishedOpen = ref<Set<string>>(new Set());
function toggleFinished(id: string) {
  const next = new Set(finishedOpen.value);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  finishedOpen.value = next;
}
function finishedMeta(view: RequirementView, at: number) {
  const words = [at ? since(new Date(at).toISOString(), now.value) : ""];
  if (view.progress.tickets) words.push(t("{count} tickets", { count: view.progress.tickets }));
  if (view.requirement.status === "cancelled") words.push(t("Cancelled"));
  else if (settled(view)) words.push(t("All tickets cancelled"));
  return words.filter(Boolean).join(" · ");
}
const selected = computed(() => fullOf(views.value.find(view => view.requirement.id === detailId.value)));
const endpointHolds = ref<EndpointHold[]>([]);
const brainPermissions = computed(
  () => knownBrains.value.find(item => item.session.id === props.brainSessionId)?.approvals ?? [],
);
const workspaceFilter = ref("");
const allTickets = computed(() => views.value.flatMap(view => view.tickets));
/** Tickets just added come in; the rows around them stand still. */
const freshTickets = useFreshKeys(() => allTickets.value.map(ticket => ticket.id));
const ticketWorkspaces = computed(() => [...new Set(allTickets.value.map(ticket => ticket.workspace_id))]);
const workspaceName = (id: string) => props.workspaces.find(workspace => workspace.id === id)?.name ?? id;
const workspaceLabel = (id: string) => (ticketWorkspaces.value.length > 1 ? workspaceName(id) : "");
const matchesWorkspace = (ticket: Ticket) => !workspaceFilter.value || ticket.workspace_id === workspaceFilter.value;
watch(ticketWorkspaces, ids => {
  if (!ids.includes(workspaceFilter.value)) workspaceFilter.value = "";
});
/** All that waits for the person, whatever the drawer is narrowed to: a number that left some out would hide them. */
const waiting = computed(() => attention(views.value));
const waitingTickets = computed(() => new Set(waiting.value.flatMap(item => item.ticket?.id ?? [])));
/** What a waiting item is known by: its ticket, or the plan's requirement. */
const waitingId = (item: AttentionItem) => item.ticket?.id ?? item.requirement.id;
/** The same with the super agent's own requests first: the order the number and the keys lead through. */
const waitingIds = computed(() => [...brainPermissions.value.map(permissionKey), ...waiting.value.map(waitingId)]);
const waitingCount = computed(() => waitingIds.value.length);
/** How many wait in each requirement: a folded one says so. */
const waitingIn = computed(() => {
  const counts = new Map<string, number>();
  for (const { requirement } of waiting.value) counts.set(requirement.id, (counts.get(requirement.id) ?? 0) + 1);
  return counts;
});
const ticketCount = computed(() => open.value.reduce((sum, view) => sum + view.progress.tickets, 0));
/** Tickets that read as running in the drawer: the same ones its "Running" filter lists. */
const runningCount = computed(() =>
  open.value.reduce((sum, view) => sum + view.tickets.filter(ticket => ticketStatus(ticket).running).length, 0),
);

/** How long a read may go unanswered before it is given up and asked again. */
const READ_WAIT = 30_000;
let timer: ReturnType<typeof setInterval> | undefined;
let refreshRevision = 0;
const TOKENS_EVERY = 30_000;
let tokensAt = 0;
let tokensRevision = 0;
const ticketTokens = shallowRef<Record<string, TicketTokens>>({});
/** The request (by `refreshRevision`) whose requirement list came last; older and other brains' never land. */
const listedRevision = ref(0);
async function refresh() {
  const brain = props.brainSessionId;
  if (!brain) return;
  const revision = ++refreshRevision;
  let changed = false;
  try {
    // One poll at a time: without a limit, a read that is never answered would end them all.
    const next = await listRequirements(brain, true, AbortSignal.timeout(READ_WAIT));
    if (revision !== refreshRevision) return;
    changed = takeViews(next);
    listedRevision.value = revision;
    void loadFullViews();
    loadError.value = "";
    // Token sums read each worker's whole history, so they are asked for less often than the ledger moves.
    if (Date.now() - tokensAt >= TOKENS_EVERY) {
      tokensAt = Date.now();
      const tokenRequest = ++tokensRevision;
      const midnight = new Date(tokensAt);
      midnight.setHours(0, 0, 0, 0);
      void loadTicketTokens(brain, midnight.toISOString())
        .then(tokens => {
          if (tokenRequest === tokensRevision) ticketTokens.value = tokens;
        })
        // The last sums stand until they can be read again.
        .catch(() => undefined);
    }
    void listEndpointHolds()
      .then(holds => (endpointHolds.value = holds))
      .catch(() => undefined);
    // Another window may pause or resize the slots.
    void refreshSchedulerSettings().catch(() => undefined);
  } catch (error) {
    if (revision !== refreshRevision) return;
    loadError.value =
      (error as Error | undefined)?.name === "TimeoutError"
        ? t("The list has not been answered for a while; reading it again.")
        : errorMessage(error);
  }
  listedFor.value = brain;
  // The whole pane reads the clock, so a poll that brought nothing new leaves it until it is due.
  if (clockDue(now.value, changed)) now.value = Date.now();
}
onMounted(() => {
  void refresh();
  // The ledger moves on its own (workers report, the scheduler starts them).
  // One poll at a time: on a large ledger an answer can take longer than the interval.
  let polling = false;
  timer = setInterval(() => {
    if (document.visibilityState !== "visible" || polling) return;
    polling = true;
    void refresh().finally(() => (polling = false));
  }, 3000);
});
onBeforeUnmount(() => clearInterval(timer));
// The sidebar shows this very number while the pane is up. Before the list is read there is none to show.
watch(
  () => {
    const brain = props.brainSessionId;
    const read = !!brain && listedFor.value === brain && (!!views.value.length || !loadError.value);
    return read ? { brain, count: waitingCount.value } : undefined;
  },
  shown => (shown ? paneWaiting.set(props.paneId, shown) : paneWaiting.delete(props.paneId)),
  { immediate: true },
);
onBeforeUnmount(() => paneWaiting.delete(props.paneId));
/** Counts the switches, so an answer can tell that the pane was away meanwhile, even if it is back. */
let brainSwitches = 0;
watch(
  () => props.brainSessionId,
  () => {
    brainSwitches++;
    tokensAt = 0;
    ++tokensRevision;
    ++refreshRevision;
    views.value = [];
    fullViews.value = {};
    ticketTokens.value = {};
    // What was open or said is about the other super agent's tickets.
    ticketDetailId.value = "";
    riskAction.value = undefined;
    confirming.value = undefined;
    endedLine.value = "";
    batchOutcome.value = [];
    actionErrors.value = {};
    ticks.value = {};
    inline.value = undefined;
    inlineError.value = "";
    currentId.value = undefined;
    currentAt = 0;
    // Nothing of it stays held; an answer that still comes finds its way by itself.
    releaseAction();
    void refresh();
  },
);

function refreshApprovals() {
  void refresh();
  void refreshBrains().catch(() => undefined);
}

/** Asked again once an action is answered: is the super agent it was sent for still the one shown? */
function sameBrain() {
  const brain = props.brainSessionId;
  return () => props.brainSessionId === brain;
}
/** What is on its way for one ticket or plan: it holds back that one, not the page. */
const {
  pending,
  waits,
  run: runAction,
  listed: actionsListed,
  look: lookAction,
  resend: resendAction,
  release: releaseAction,
} = createLedgerActions({
  views,
  fullViews,
  invalidate: () => {
    refreshRevision++;
    fullRevision++;
  },
  refresh,
  read: getRequirement,
});
/** Gone unanswered for long: it is still held, but nothing says that anything goes on. */
const unanswered = (id: string) => {
  const wait = waits.value.get(id);
  return !!wait && wait.state !== "checking";
};
const pendingLabel = (id: string) => {
  const kind = pending.value.get(id);
  return kind && (unanswered(id) ? NO_ANSWER : PENDING_LABEL[kind]);
};
/** Something turns for it. Being held back (`locked`) is another thing, and turns nothing. */
const turning = (id: string, ...kinds: PendingKind[]) => {
  const kind = pending.value.get(id);
  return !!kind && !unanswered(id) && (!kinds.length || kinds.includes(kind));
};
/** The same, for a button that shows a spinner in place of its words. */
const said = (id: string) => {
  const label = turning(id) ? pendingLabel(id) : undefined;
  return label && t(label);
};
const locked = (id: string) => pending.value.has(id);
/** For an action on several tickets at once: one of them on its way holds it back. */
const anyLocked = (tickets: readonly Ticket[]) => tickets.some(ticket => pending.value.has(ticket.id));
/** Why the last action on a ticket or plan was refused, kept until it is tried again or dismissed. */
const actionErrors = ref<Record<string, string>>({});
function setActionError(id: string, text = "") {
  const { [id]: _, ...rest } = actionErrors.value;
  actionErrors.value = text ? { ...rest, [id]: text } : rest;
}
/** What an open page says of a ticket, or of a requirement's own condition, is not said behind it as well. */
const onOpenPage = (id: string) =>
  id === ticketDetail.value?.id || (!!selected.value && id.startsWith(conditionKey(selected.value.requirement.id, "")));
/** Each refusal with the name of what it is about, for the lines above the conversation. */
const actionErrorLines = computed(() =>
  Object.entries(actionErrors.value)
    .filter(([id]) => !onOpenPage(id))
    .map(([id, text]) => ({ id, text, name: nameOf(id) })),
);
/** What an action is about, as the lines above the conversation call it. */
function nameOf(id: string) {
  const ticket = allTickets.value.find(item => item.id === id);
  if (ticket) return ticket.key;
  for (const { requirement } of views.value) {
    if (requirement.id === id) return requirement.title;
    const condition = requirement.acceptance.find((_, index) => conditionKey(requirement.id, index) === id);
    if (condition) return `${requirement.title} · ${condition.label}`;
  }
  return "";
}
const waitLines = computed(() =>
  [...waits.value]
    .filter(([id]) => nameOf(id) && !onOpenPage(id))
    .map(([id, wait]) => ({ id, wait, name: nameOf(id) })),
);
/** The condition last ticked, by ticket or `conditionKey`: its spinner and its refusal are shown there. */
const ticks = shallowRef<Record<string, { requirementId: string; index: number; checked: boolean }>>({});
const tickOf = (ticket: Ticket, index: number) => {
  const tick = ticks.value[ticket.id];
  return tick?.index === index ? tick : undefined;
};
/**
 * Run an action on one ticket, plan or condition; its answer, unless it was
 * refused or is already on its way. A refusal is told by `tell` where the
 * person asked for it, and otherwise (that has been closed) by its name.
 */
async function actOn<T extends RequirementView | void>(
  target: LedgerActionTarget,
  action: () => Promise<T>,
  tell?: (reason: string) => boolean,
) {
  if (locked(target.id)) return;
  const shown = sameBrain();
  setActionError(target.id);
  const { [target.id]: _, ...rest } = ticks.value;
  ticks.value = rest;
  try {
    const answer = await runAction(target, action);
    if (answer?.codex_fast_note) showToast(serverText(answer.codex_fast_note, t), { tone: "warn", duration: 10000 });
    return answer;
  } catch (error) {
    const reason = errorMessage(error);
    if (shown() && !tell?.(reason))
      setActionError(
        target.id,
        t("“{action}” did not go through: {reason}", {
          action: t(PENDING_NAME[target.kind]),
          reason: serverText(reason, t),
        }),
      );
  }
}
const approvePlan = (id: string) => void actOn(approving(id), () => approveRequirement(id));
const ticketDetailId = ref("");
const restartingTicket = ref(false);
const ticketDetailError = ref("");
/** The requirement the open ticket's page is in. */
const ticketDetailView = computed(() =>
  ticketDetailId.value
    ? views.value.find(view => view.tickets.some(ticket => ticket.id === ticketDetailId.value))
    : undefined,
);
const ticketDetail = computed(() =>
  fullOf(ticketDetailView.value)?.tickets.find(ticket => ticket.id === ticketDetailId.value),
);
/** The requirements a page is open on, read in full; others are let go. */
const fullNeeded = computed(() =>
  [
    ...new Set(
      [detailId.value, ticketDetailView.value?.requirement.id].filter(
        (id): id is string => !!id && !!views.value.find(view => view.requirement.id === id)?.brief,
      ),
    ),
  ].sort(),
);
let fullRevision = 0;
async function loadFullViews() {
  const ids = fullNeeded.value;
  const revision = ++fullRevision;
  const loaded = await Promise.all(ids.map(id => getRequirement(id).catch(() => fullViews.value[id])));
  if (revision !== fullRevision) return;
  const next: Record<string, RequirementView> = {};
  ids.forEach((id, index) => {
    const view = loaded[index];
    if (view) next[id] = view;
  });
  fullViews.value = next;
}
watch(
  () => fullNeeded.value.join(","),
  () => void loadFullViews(),
);
const destinations = computed(() => swapDestinations(props.profiles, endpointHolds.value));
function showTicket(id: string, restart = false) {
  ticketDetailId.value = id;
  restartingTicket.value = restart;
  ticketDetailError.value = "";
}
/** Refusals stay on the ticket's page while it is open. */
const onTicketPage = (id: string) => {
  const shown = sameBrain();
  return (reason: string) => {
    if (!shown() || ticketDetailId.value !== id) return false;
    ticketDetailError.value = serverText(reason, t);
    return true;
  };
};
async function saveTicketConfiguration(configuration: TicketConfiguration) {
  const ticket = ticketDetail.value;
  if (!ticket) return;
  const shown = sameBrain();
  const restart = restartingTicket.value;
  ticketDetailError.value = "";
  const saved = await actOn(
    restart ? restarting(ticket) : configuring(ticket, configuration),
    () => (restart ? restartTicket : setExecutor)(ticket.id, configuration),
    onTicketPage(ticket.id),
  );
  if (saved && shown() && ticketDetailId.value === ticket.id) ticketDetailId.value = "";
}
function restartTicketNow(ticket: Ticket) {
  ticketDetailError.value = "";
  return actOn(restarting(ticket), () => restartTicket(ticket.id), onTicketPage(ticket.id));
}
/** Send the ticket of another machine out anew: there, on another one, or here (an empty `machine`). */
function sendOutAnew(ticket: Ticket, configuration: TicketConfiguration, machine: string) {
  ticketDetailError.value = "";
  return actOn(
    restarting(ticket),
    () => restartTicket(ticket.id, configuration, undefined, machine),
    onTicketPage(ticket.id),
  );
}
function continueThere(ticket: Ticket, resend?: string) {
  ticketDetailError.value = "";
  return actOn(goingOn(ticket), () => continueTicket(ticket.id, resend), onTicketPage(ticket.id));
}
/** Sessions by id: every row looks its worker up, and a brain can have thousands. */
const sessionById = computed(() => new Map(props.sessions.map(session => [session.id, session])));
const sessionOf = (ticket: Ticket) => (ticket.session_id ? sessionById.value.get(ticket.session_id) : undefined);
const opensThere = (ticket: Ticket) => !!ticket.remote?.can_open && !!ticket.remote.session_id;
/** Whether its worker has a session to open from here, on this machine or its own. */
const opens = (ticket: Ticket) => (ticket.machine ? opensThere(ticket) : !!sessionOf(ticket));
/** A session opens beside the drawer: the requirement's page, a modal, steps aside for it. */
function openTicket(ticket: Ticket) {
  // What is bound to it here only stands in for the worker there.
  if (ticket.machine) {
    if (!opensThere(ticket)) return;
    detailId.value = undefined;
    emit(
      "openRemoteSession",
      { id: ticket.machine, name: machineName(ticket, t) },
      { id: ticket.remote!.session_id!, title: `${ticket.key} · ${ticket.title}`, provider: ticket.provider },
    );
    return;
  }
  const session = sessionOf(ticket);
  if (!session) return;
  detailId.value = undefined;
  emit("openSession", session);
}
function openVerifier(id: string) {
  const session = sessionById.value.get(id);
  if (!session) return;
  detailId.value = undefined;
  emit("openSession", session);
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
// action. One item at a time: there is no "approve everything". While the
// drawer is open the items are its rows; shut, those of the list at the top.
const currentId = ref<string>();
/** Where that was: once it is dealt with, the next one stands in its place. */
let currentAt = 0;
const MOVE_KEYS = `${formatChord({ key: "↑", alt: true })} ${formatChord({ key: "↓", alt: true })}`;
const attRows = new Map<string, HTMLElement>();
const attRow = (id: string) => (row: unknown) => {
  const element = (row as { $el?: HTMLElement } | null)?.$el ?? (row as HTMLElement | null);
  if (element) attRows.set(id, element);
  else attRows.delete(id);
};
function markCurrent(id: string) {
  currentId.value = id;
  currentAt = Math.max(0, waitingIds.value.indexOf(id));
}
function stepWaiting(step: 1 | -1) {
  const ids = waitingIds.value;
  if (!ids.length) return;
  const at = ids.indexOf(currentId.value ?? "");
  const next = at >= 0 ? at + step : step > 0 ? currentAt : currentAt - 1;
  const id = ids[(next + ids.length) % ids.length]!;
  markCurrent(id);
  if (drawerOpen.value) void showInDrawer(id);
  else {
    attOpen.value = true;
    void nextTick(() => attRows.get(id)?.focus());
  }
}
function moveAttention(event: KeyboardEvent) {
  if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
  if (!waitingCount.value) return;
  event.preventDefault();
  stepWaiting(event.key === "ArrowDown" ? 1 : -1);
}
const acceptBlocked = ref<string | null>(null);
function recheck(ticket: Ticket) {
  void actOn(rechecking(ticket), () => recheckTicket(ticket.id));
}
function switchReview(ticket: Ticket) {
  void actOn(switchingReview(ticket), () => switchReviewEndpoint(ticket.id));
}
type RiskAction =
  | { kind: "edit" | "force" | "settle"; ticket: Ticket }
  | { kind: "emergency"; view: RequirementView; tickets: Ticket[] };
const riskAction = ref<RiskAction>();
const riskError = ref("");
function openRiskAction(action: RiskAction) {
  riskError.value = "";
  riskAction.value = action;
}
const riskTarget = computed(() => {
  const action = riskAction.value;
  return action?.kind === "emergency" ? action.view.requirement.id : action?.ticket.id;
});
async function submitRiskAction(reason: string, tier?: RiskTier) {
  const action = riskAction.value;
  if (!action) return;
  const tell = (text: string) => {
    if (riskAction.value !== action) return false;
    riskError.value = text;
    return true;
  };
  riskError.value = "";
  let view: RequirementView | undefined;
  if (action.kind === "emergency") {
    const tickets = action.tickets.map(ticket => ticket.id);
    const id = action.view.requirement.id;
    view = await actOn(releasing(id, tickets), () => emergencyRelease(id, reason, tickets), tell);
  } else if (action.kind === "force") {
    view = await actOn(accepting(action.ticket), () => acceptTicket(action.ticket, true, reason), tell);
  } else if (action.kind === "settle") {
    view = await actOn(settling(action.ticket), () => settleTicket(action.ticket.id, reason), tell);
  } else if (tier) {
    view = await actOn(changingRisk(action.ticket, tier), () => setTicketRisk(action.ticket.id, tier, reason), tell);
  }
  // Unless another was opened since, for the super agent shown now.
  if (view && riskAction.value === action) riskAction.value = undefined;
}
/**
 * Settle a finished ticket: R0/R1 once `confirmed` on its page; R2/R3 ask for a
 * reason first, in the same dialog as an override. A delivered ticket has its
 * review ended.
 */
async function handleSettle(ticket: Ticket, confirmed = false) {
  if (locked(ticket.id)) return;
  if (reviewEndable(ticket)) {
    void endTicketReviews([ticket]);
    return;
  }
  if (!settleable(ticket)) return;
  if (ticket.settle?.confirm) {
    openRiskAction({ kind: "settle", ticket });
    return;
  }
  if (!confirmed) {
    askOnPage(ticket, "settle");
    return;
  }
  await actOn(settling(ticket), () => settleTicket(ticket.id));
  void nextTick(keepFocusOnPage);
}
/** End the reviews going on after delivery; what was left out shows in the drawer's line. */
async function endTicketReviews(tickets: readonly Ticket[]) {
  const asked = tickets.filter(ticket => !locked(ticket.id));
  if (!asked.length) return;
  const ids = asked.map(ticket => ticket.id);
  const shown = sameBrain();
  for (const id of ids) setActionError(id);
  let result: EndReviewResult | undefined;
  try {
    await runAction(endingReviews(asked), async () => {
      result = await endReviews(ids);
    });
  } catch (error) {
    if (shown()) for (const id of ids) setActionError(id, errorMessage(error));
    return;
  }
  // Without an answer of its own, the list has shown them ended.
  if (!result || !shown()) return;
  endedLine.value = [
    result.ended.length ? t("Review ended for {keys}", { keys: result.ended.map(entry => entry.key).join(", ") }) : "",
    ...result.skipped.map(entry => `${entry.key}: ${t(entry.reason)}`),
  ]
    .filter(Boolean)
    .join(" · ");
  clearTimeout(endedTimer);
  endedTimer = setTimeout(() => (endedLine.value = ""), 8000);
  const ended = new Set(result.ended.map(entry => entry.ticket_id));
  picked.value = new Set([...picked.value].filter(id => !ended.has(id)));
  // It answers with keys, not with the ledger: what can no longer be ended is not offered until the list is read.
  views.value = views.value.map(view =>
    view.tickets.some(ticket => ended.has(ticket.id))
      ? {
          ...view,
          tickets: view.tickets.map(ticket => (ended.has(ticket.id) ? { ...ticket, settle: undefined } : ticket)),
        }
      : view,
  );
}
const endedLine = ref("");
let endedTimer: ReturnType<typeof setTimeout> | undefined;
onBeforeUnmount(() => clearTimeout(endedTimer));
function openEmergency(view: RequirementView) {
  const tickets = emergencyCandidates(view);
  if (tickets.length) openRiskAction({ kind: "emergency", view, tickets });
}
async function handleAccept(ticket: Ticket, force = false) {
  if (locked(ticket.id) || !ticketAcceptanceActions(ticket)) return;
  if (force && !forceOffered(ticket)) return;
  if (force && forcePolicy(ticket) === "needs_reason") {
    openRiskAction({ kind: "force", ticket });
    return;
  }
  const shown = sameBrain();
  const switches = brainSwitches;
  const view = await actOn(accepting(ticket), () => acceptTicket(ticket, force));
  if (force) void nextTick(keepFocusOnPage);
  if (!shown()) return;
  const updated = view?.tickets.find(item => item.id === ticket.id);
  if (!updated) return;
  if (updated.stage !== "delivered") {
    acceptBlocked.value = updated.id;
    // Its page shows what is left, unless the person has gone on to something else meanwhile.
    const stayed = switches === brainSwitches;
    if (stayed && !ticketDetailId.value && !detailId.value && !riskAction.value && !confirming.value)
      showTicket(updated.id);
  } else if (acceptBlocked.value === ticket.id) {
    acceptBlocked.value = null;
  }
}
/**
 * "Accept anyway" and "Settle as done" are never one press in a list or a menu:
 * the ticket's page opens with its conditions, and asks below them. The press
 * there is what does it, or takes the reason a tier wants first. One question
 * at a time: asking the other takes its place.
 */
type Question = "force" | "settle";
const asked = ref<{ id: string; kind: Question }>();
const askedBox = ref<HTMLElement>();
const askable = (ticket: Ticket, kind: Question) =>
  kind === "force" ? forceOffered(ticket) : settleable(ticket) && !ticket.settle?.confirm;
function askOnPage(ticket: Ticket, kind: Question) {
  if (!askable(ticket, kind)) return;
  showTicket(ticket.id);
  asked.value = { id: ticket.id, kind };
  // Asked again while it is open: the menu that had the focus has closed.
  void nextTick(focusQuestion);
}
/** The question the open page asks. */
const question = computed(() => {
  const ticket = ticketDetail.value;
  const { id, kind } = asked.value ?? {};
  return ticket && kind && ticket.id === id && askable(ticket, kind) ? kind : undefined;
});
const focusQuestion = () => askedBox.value?.querySelector<HTMLElement>("[data-cancel]")?.focus();
watch(askedBox, box => (box ? focusQuestion() : void nextTick(keepFocusOnPage)));
// Answered, or not to be asked any more: it does not come back by itself.
watch([ticketDetailId, question], () => {
  if (!question.value) asked.value = undefined;
});
/** A button that was busy or is gone has lost the focus: the question takes it, or else the page's menu. */
function keepFocusOnPage() {
  if (!ticketDetail.value) return;
  const page = document.querySelector<HTMLElement>("dialog.ticket-details[open]");
  if (!page || (document.activeElement && document.activeElement !== document.body)) return;
  const next =
    askedBox.value?.querySelector<HTMLElement>("button:not([data-cancel], :disabled)") ??
    page.querySelector<HTMLElement>(".td-menu > button") ??
    page.querySelector<HTMLElement>(".td-tools > button:last-child");
  next?.focus();
}
/** What a ticket that cannot be delivered yet still lacks, for the one line under it. */
const unmetHint = (ticket: Ticket) => acceptanceHint(ticket.acceptance, t);
const unmetText = (ticket: Ticket) => {
  const { failed, rest } = unmetHint(ticket);
  return [failed, rest].filter(Boolean).join(" · ");
};
const settleAsked = computed(() => (ticketDetail.value ? settleQuestion(ticketDetail.value, t) : undefined));
function primary(item: AttentionItem) {
  if (item.kind === "plan") approvePlan(item.requirement.id);
  else if (item.ticket) {
    // A row with no main action of its own (waiting on an approval) opens its session.
    const main = rowActions(item.ticket).primary;
    if (main) perform(item.ticket, main.id, "att");
    else openTicket(item.ticket);
  }
}

// A row's one main action and its menu follow the ticket's state; the same
// ones in the drawer, on the requirement's page and in the waiting list.
const rowActions = (ticket: Ticket): RowActions => ticketRowActions(ticket, { session: opens(ticket) });
/** The one thing a list row still shows as a button: answering, accepting or restarting, the person's to do. */
function rowPill(ticket: Ticket) {
  const actions = rowActions(ticket);
  const primary = actions.primary;
  if (primary && isPillAction(primary)) return primary;
  const opens = primary?.id === "open" || actions.menu.some(action => action.id === "open");
  return approvalPill(ticket) && opens ? { id: "open" as const, label: "Approve…" } : undefined;
}
/** An approval its row cannot decide inline (no request card below it) is opened in its session. */
const approvalPill = (ticket: Ticket) => ticketAttention(ticket)?.kind === "approval" && !ticket.approvals?.length;
/** What the pill leads to, so a missing worker reads honestly instead of promising delivery. */
function pillHint(ticket: Ticket) {
  const pill = rowPill(ticket);
  if (pill?.id === "restart") return t("Restart a worker in the same worktree");
  if (pill?.id === "end_review")
    return t("Stop the review still going on after delivery: no more retries or failure notices");
  if (pill?.id === "decide") return t("Open the details to choose how it goes on");
  if (pill?.id === "answer")
    return ticket.activity === "stopped"
      ? t("Its worker session is no longer running; answering will prompt to restart and deliver")
      : isWorking(ticket)
        ? t("Answer its question")
        : t("Send your answer to the worker");
  if (pill?.id === "open") return t("Its worker waits for your approval; open its session to decide");
  if (pill?.id === "conditions") return t("Open the details to see what failed");
  return pill?.id === "accept" ? t("Open the details to check the work and accept it") : "";
}
type Place = "drawer" | "att" | "req" | "details";
/** Where a row opened its one line to answer, nudge or move a ticket, if one is open. */
const inline = ref<{
  place: Place;
  ticketId: string;
  kind: "swap" | "message" | "answer";
  parked?: boolean;
  /** The stopped worker the parked reply is to be taken over from. */
  stopped?: string;
  /** What has been written in it so far: it goes along when the line moves. */
  text?: string;
}>();
const inlineError = ref("");
/** The line a ticket's details opened goes with them. */
watch(ticketDetailId, () => {
  if (inline.value?.place === "details") inline.value = undefined;
});
const inlineOf = (place: Place, ticket: Ticket) =>
  inline.value?.place === place && inline.value.ticketId === ticket.id ? inline.value.kind : undefined;
const inlineParked = (place: Place, ticket: Ticket) =>
  inline.value?.place === place && inline.value.ticketId === ticket.id && !!inline.value.parked;
const inlineText = (ticket: Ticket) => inline.value?.text ?? nudge(ticket);
function keepText(text: string) {
  if (inline.value) inline.value.text = text;
}
/** A row's line is in the drawer or in the list at the top, whichever is up now. */
const placeNow = (place: Place, id: string): Place =>
  place === "att" && drawerOpen.value
    ? "drawer"
    : place === "drawer" && !drawerOpen.value && waitingTickets.value.has(id)
      ? "att"
      : place;
const workerStopped = (ticket: Ticket) => !ticket.machine && !!ticket.session_id && ticket.activity === "stopped";
const swapChoices = () => swapDestinations(props.profiles, endpointHolds.value);
const swapStart = (ticket: Ticket) =>
  swapDefault(ticket, swapChoices(), preferenceFor(ticket.provider)?.last_endpoint_profile_id);
const nudge = (ticket: Ticket) =>
  (ticket.unreported && !isWorking(ticket)) || ticket.watchdog_warning ? t("Please report your progress") : "";
/** Asks the worker to fix what failed: the usual message to it, written out and still the person's to change. */
const fixRequest = (ticket: Ticket) =>
  t("{failed}. Please find out why, fix it and report again when it passes.", { failed: unmetHint(ticket).failed });
/** What is asked before it is done: only what cannot be undone, or stops a turn in progress. */
const confirming = ref<
  | { kind: "ticket"; ticket: Ticket }
  | { kind: "requirement"; view: RequirementView }
  | { kind: "interrupt"; ticket: Ticket }
  | { kind: "swap"; ticket: Ticket; configuration: TicketConfiguration }
>();
const confirmError = ref("");
/** The question asked is about a ticket (or a requirement with one) that has an action on its way. */
/** The kind the question asked would send, to tell it on its way from another action that holds it back. */
const CONFIRMS = { ticket: "cancel", requirement: "cancel", interrupt: "interrupt", swap: "restart" } as const;
const confirmTurning = computed(() => {
  const choice = confirming.value;
  if (!choice) return false;
  return turning(choice.kind === "requirement" ? choice.view.requirement.id : choice.ticket.id, CONFIRMS[choice.kind]);
});
const confirmLocked = computed(() => {
  const choice = confirming.value;
  if (choice?.kind !== "requirement") return anyLocked(choice ? [choice.ticket] : []);
  return locked(choice.view.requirement.id) || anyLocked(choice.view.tickets);
});

/**
 * Ask before doing. The requirement's page is a native modal dialog in the top
 * layer, with the rest of the document inert, so it steps aside first: the
 * question would otherwise open behind it, out of reach.
 */
function ask(choice: NonNullable<typeof confirming.value>) {
  detailId.value = undefined;
  confirmError.value = "";
  confirming.value = choice;
}

/** The same from the ticket's own page, a modal as well. */
function cancelFromPage(ticket: Ticket) {
  ticketDetailId.value = "";
  ask({ kind: "ticket", ticket });
}
function perform(ticket: Ticket, id: RowActionId, place: Place) {
  if (locked(ticket.id)) return;
  switch (id) {
    case "retry":
      void actOn(retrying(ticket), () => retryTicket(ticket.id));
      break;
    case "restart":
      void actOn(restarting(ticket), () => restartTicket(ticket.id));
      break;
    case "swap":
    case "executor":
      // Who runs a planned ticket is chosen on its page: its row has no line for it.
      if (ticket.stage === "draft") {
        showTicket(ticket.id);
        break;
      }
    // falls through
    case "message":
    case "answer": {
      // The one line opens in the drawer's row when asked from the requirement's page, which steps aside.
      const where: Place = place === "req" ? "drawer" : place;
      if (place === "req") {
        detailId.value = undefined;
        drawerOpen.value = true;
        collapsed.value.delete(ticket.requirement_id);
      }
      const kind = id === "executor" ? "swap" : id;
      const same = inline.value?.place === where && inline.value.ticketId === ticket.id && inline.value.kind === kind;
      inlineError.value = "";
      inline.value = same ? undefined : { place: where, ticketId: ticket.id, kind };
      if (place === "req")
        void nextTick(() =>
          drawerScroll.value?.querySelector(`[data-ticket="${ticket.id}"]`)?.scrollIntoView({ block: "nearest" }),
        );
      break;
    }
    case "open":
      openTicket(ticket);
      break;
    // A list never accepts: the details show what was delivered, and the button that accepts it.
    case "decide":
    case "accept":
    case "conditions":
      showTicket(ticket.id);
      break;
    // Nor does it accept anyway: what failed is read there, and the question about it answered.
    case "force":
      askOnPage(ticket, "force");
      break;
    case "recheck":
      recheck(ticket);
      break;
    case "adopt":
      void actOn(adopting(ticket), () => adoptReport(ticket.id));
      break;
    case "settle":
    case "end_review":
      handleSettle(ticket);
      break;
    case "interrupt":
      if (isWorking(ticket) || inTurn(ticket)) ask({ kind: "interrupt", ticket });
      else void interrupt(ticket);
      break;
    case "mention":
      detailId.value = undefined;
      mention({ kind: "ticket", id: ticket.id });
      break;
    case "cancel":
      ask({ kind: "ticket", ticket });
      break;
  }
}
/** The menu of a requirement, on its row and on its page: referencing it in the chat steps out of the page. */
function performRequirement(view: RequirementView, id: RowActionId) {
  if (id === "recheck") void actOn(recheckingRequirement(view), () => recheckRequirement(view.requirement.id));
  if (id === "mention") {
    detailId.value = undefined;
    mention({ kind: "requirement", id: view.requirement.id });
  }
  if (id === "cancel") ask({ kind: "requirement", view });
}
const referenceRequests = ref<ObjectRef[]>([]);
watch(
  () => props.brainSessionId,
  () => {
    referenceRequests.value = [];
  },
);
function mention(reference: ObjectRef) {
  referenceRequests.value = [...referenceRequests.value, reference];
}
const requirementActions = (view: Pick<RequirementView, "requirement">): RowActions =>
  withMentionAction(requirementRowActions(view.requirement));
const ticketMenu = (ticket: Ticket) => withMentionAction(rowActions(ticket));
async function interrupt(ticket: Ticket) {
  const shown = sameBrain();
  const outcome: BatchOutcome[] = [];
  await actOn(interrupting(ticket), async () => {
    outcome.push(...(await runBatch(batchPlan("interrupt", [ticket]), "")));
  });
  if (shown() && outcome.length) showBatchOutcome(outcome);
}
/** What is said in a ticket's line stays with it: another may have been opened there meanwhile. */
const inlineOn = (ticket: Ticket) => !inline.value || inline.value.ticketId === ticket.id;
/** A refusal under the line it was written in, while that is still open. */
const onInline = (ticket: Ticket) => {
  const shown = sameBrain();
  return (reason: string) => {
    if (!shown() || inline.value?.ticketId !== ticket.id) return false;
    inlineError.value = reason;
    return true;
  };
};
/** Said to one worker: sent when it is between turns, steered while it is in one. */
async function sendInline(ticket: Ticket, text: string, place?: Place) {
  const shown = sameBrain();
  const say = onInline(ticket);
  const refuse = (reason: string) => say(reason) || setActionError(ticket.id, reason);
  inlineError.value = "";
  const targetPlace = place ?? inline.value?.place ?? "drawer";
  const targetKind = inline.value?.kind === "message" ? "message" : "answer";
  let step: BatchOutcome | undefined;
  await actOn(sending(ticket), async () => {
    [step] = await runBatch(batchPlan(inTurn(ticket) ? "steer" : "send", [ticket]), text);
  });
  if (!step || !shown()) return;
  if (step.error) refuse(step.error);
  else if (step.skip) refuse(t("It has no running worker to tell"));
  else if (step.parked) {
    if (!inlineOn(ticket)) return;
    inline.value = {
      place: placeNow(targetPlace, ticket.id),
      ticketId: ticket.id,
      kind: targetKind,
      parked: true,
      stopped: ticket.session_id ?? undefined,
    };
    inlineError.value = t(
      "The worker session is no longer running; your reply was parked and has not been delivered yet.",
    );
  } else {
    if (inlineOn(ticket)) inline.value = undefined;
    if (step.queued) showBatchOutcome([step]);
  }
}
/** Park the reply if not sent yet, then restart the ticket so the new worker receives it. */
async function restartAndDeliverInline(ticket: Ticket, text?: string, place?: Place) {
  if (locked(ticket.id)) return;
  const shown = sameBrain();
  const say = onInline(ticket);
  inlineError.value = "";
  const targetPlace = place ?? inline.value?.place ?? "drawer";
  const targetKind = inline.value?.kind === "message" ? "message" : "answer";
  const stopped = inline.value?.stopped ?? ticket.session_id ?? undefined;
  let step: BatchOutcome | undefined;
  /** Only a kept message gets as far as the restart, so it stays there to try again. */
  let kept = text === undefined;
  let answered = false;
  await actOn(
    restarting(ticket),
    async () => {
      if (text !== undefined) {
        [step] = await runBatch(batchPlan("send", [ticket]), text);
        if (step.error) throw Error(step.error);
        if (step.skip) throw Error(t("It has no running worker to tell"));
        // A worker is there after all and has it: nothing to restart.
        if (!step.parked) {
          answered = true;
          return undefined;
        }
        kept = true;
      }
      const view = await restartTicket(ticket.id, undefined, stopped);
      answered = true;
      return view;
    },
    reason => {
      if (!kept) return say(reason);
      if (!shown() || !inlineOn(ticket)) return false;
      const place = placeNow(targetPlace, ticket.id);
      inline.value = { place, ticketId: ticket.id, kind: targetKind, parked: true, stopped };
      return say(t("The worker was not restarted; your message is kept. {reason}", { reason: serverText(reason, t) }));
    },
  );
  if (!answered || !shown()) return;
  if (inlineOn(ticket)) inline.value = undefined;
  if (step?.queued) showBatchOutcome([step]);
}
async function swapInline(ticket: Ticket, configuration: TicketConfiguration) {
  if (ticket.stage === "running" && isWorking(ticket)) {
    ask({ kind: "swap", ticket, configuration });
    return;
  }
  await moveTicket(ticket, configuration);
}
async function moveTicket(ticket: Ticket, configuration: TicketConfiguration) {
  const shown = sameBrain();
  inlineError.value = "";
  const restart = ticket.stage === "running";
  const moved = await actOn(
    restart ? restarting(ticket) : configuring(ticket, configuration),
    () => (restart ? restartTicket : setExecutor)(ticket.id, configuration),
    onInline(ticket),
  );
  if (moved && shown() && inlineOn(ticket)) inline.value = undefined;
}
async function confirmed() {
  const choice = confirming.value;
  if (!choice || confirmLocked.value) return;
  const shown = sameBrain();
  confirmError.value = "";
  const tell = (reason: string) => {
    if (confirming.value !== choice) return false;
    confirmError.value = reason;
    return true;
  };
  if (choice.kind === "interrupt") await interrupt(choice.ticket);
  else {
    const view =
      choice.kind === "ticket"
        ? await actOn(cancelling(choice.ticket), () => cancelTicket(choice.ticket.id), tell)
        : choice.kind === "requirement"
          ? await actOn(
              cancellingRequirement(choice.view.requirement.id),
              () => cancelRequirement(choice.view.requirement.id),
              tell,
            )
          : await actOn(restarting(choice.ticket), () => restartTicket(choice.ticket.id, choice.configuration), tell);
    if (!view) return;
    if (choice.kind === "swap") {
      if (shown() && inlineOn(choice.ticket)) inline.value = undefined;
    } else {
      const name = choice.kind === "ticket" ? choice.ticket.key : choice.view.requirement.title;
      showToast(t("Cancelled {name}", { name }));
    }
  }
  // Unless another was asked since, for the super agent shown now.
  if (confirming.value === choice) confirming.value = undefined;
}
/** A dialog does not stay up over an answer that does not come: the ticket itself says so, and offers what to do. */
watch(waits, now => {
  if (riskTarget.value && now.has(riskTarget.value)) riskAction.value = undefined;
  const choice = confirming.value;
  if (choice && now.has(choice.kind === "requirement" ? choice.view.requirement.id : choice.ticket.id))
    confirming.value = undefined;
});

// The drawer's batch bar: pick tickets, then send, steer or interrupt their workers at once.
const picked = ref(new Set<string>());
/** Pickable: a ticket with a worker to talk to, or a delivered one whose review can be ended. */
const pickable = (ticket: Ticket) => reachable(ticket) || reviewEndable(ticket);
const pickedTickets = computed(() =>
  views.value.flatMap(view => view.tickets).filter(ticket => picked.value.has(ticket.id) && pickable(ticket)),
);
const pickedWorkers = computed(() => pickedTickets.value.filter(reachable));
const pickedReviews = computed(() => pickedTickets.value.filter(reviewEndable));
/** Those already ending are left out of the request, so only when all are is there nothing to ask for. */
const endReviewLocked = computed(() => pickedReviews.value.every(ticket => pending.value.has(ticket.id)));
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
function showBatchOutcome(outcome: BatchOutcome[]) {
  batchOutcome.value = outcome;
  clearTimeout(outcomeTimer);
  outcomeTimer = setTimeout(() => (batchOutcome.value = []), 8000);
}
/** Each ticket's message is its own: what happened to one shows without waiting for the others. */
async function batch(action: BatchAction) {
  const content = batchText.value.trim();
  if ((action !== "interrupt" && !content) || anyLocked(pickedWorkers.value)) return;
  const shown = sameBrain();
  const steps: BatchOutcome[] = batchPlan(action, pickedWorkers.value);
  const ended = steps.map(step => !step.call);
  const show = () => {
    showBatchOutcome(steps.filter((_, index) => ended[index]));
    const left = new Set(picked.value);
    // Done with those that worked; one that was refused stays picked, to try again.
    steps.forEach((step, index) => ended[index] && !step.error && left.delete(step.ticket.id));
    picked.value = left;
  };
  await Promise.all(
    steps.map(async (step, index) => {
      if (!step.call) return;
      await actOn(step.call === "interrupt" ? interrupting(step.ticket) : sending(step.ticket), async () => {
        [steps[index]] = await runBatch([step], content);
        ended[index] = true;
      });
      if (!shown() || !ended[index]) return;
      if (action !== "interrupt" && !steps[index].error && batchText.value.trim() === content) batchText.value = "";
      show();
    }),
  );
  if (shown() && steps.every(step => !step.call)) show();
}
/** One line for what the last batch did: who got it, who did not and why. */
const batchLine = computed(() => {
  const keys = (steps: BatchOutcome[]) => steps.map(step => step.ticket.key).join(", ");
  const done = batchOutcome.value.filter(step => step.call && !step.error && !step.queued && !step.parked),
    queued = batchOutcome.value.filter(step => step.queued && !step.error),
    parked = batchOutcome.value.filter(step => step.parked && !step.error),
    idle = batchOutcome.value.filter(step => step.skip === "idle"),
    failed = batchOutcome.value.filter(step => step.error);
  return [
    done.length ? t("Reached {keys}", { keys: keys(done) }) : "",
    queued.length ? t("Queued for {keys}", { keys: keys(queued) }) : "",
    parked.length ? t("Waiting for {keys} to resume", { keys: keys(parked) }) : "",
    idle.length ? t("{keys} was not running", { keys: keys(idle) }) : "",
    ...failed.map(step => `${step.ticket.key}: ${step.error}`),
  ]
    .filter(Boolean)
    .join(" · ");
});

// The brain's conversation reads the ledger too: plans as tables, reports folded.
const conversationOnly = ref(false);
const restartSlot = ref<HTMLElement>();
provide(ORCHESTRATOR_CHAT, {
  restartSlot,
  views,
  focusedRequirement: detailId,
  workspaceLabel,
  matchesWorkspace,
  conversationOnly,
  profiles: computed(() => props.profiles),
  showTicket,
  showRequirement,
  referenceRequests,
  editRisk: ticket => openRiskAction({ kind: "edit", ticket }),
  openBrain: session => {
    emit("changed");
    emit("brainCreated", session);
  },
  approve: approvePlan,
  pendingLabel,
  rowActions: ticketMenu,
  perform: (ticket, id) => perform(ticket, id, "req"),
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
  release: "Release or production",
};
/** What a waiting item is called in one line. */
const itemTitle = (item: AttentionItem) =>
  item.ticket ? `${item.ticket.key} ${item.ticket.title}` : item.requirement.title;
const itemText = (item: AttentionItem) => (item.ticket ? attentionText(item.ticket, item, t) : item.text);
/** Its state in words: what its mark stands for. */
const itemState = (item: AttentionItem) =>
  item.kind === "plan"
    ? t("Plan to approve: {count} tickets", { count: Number(item.text) })
    : item.kind === "watchdog"
      ? itemText(item)
      : t(
          item.kind === "held" && item.ticket?.base_error
            ? "Base unavailable"
            : item.kind === "stuck" && item.ticket?.stall?.kind === "exited"
              ? "Stuck (worker exited)"
              : ATTENTION[item.kind].label,
        );
/** What a waiting row says under its title. */
const itemLine = (item: AttentionItem) => attentionLine(item, t);
/** The line in full with its state, and what the client itself said behind a reason that sums it up. */
const itemTip = (item: AttentionItem) =>
  [
    ...new Set([
      itemState(item),
      item.ticket && item.kind === "ready" ? unmetText(item.ticket) : "",
      ...(item.kind === "plan" ? [] : [itemText(item), item.text]),
      item.ticket ? stallDetail(item.ticket) : "",
    ]),
  ]
    .filter(Boolean)
    .join("\n");
/** A waiting row's title in full, its requirement and, with several about, its workspace. */
const whoTip = (item: AttentionItem) =>
  item.ticket
    ? [item.ticket.title, item.requirement.title, workspaceLabel(item.ticket.workspace_id)].filter(Boolean).join(" · ")
    : item.requirement.title;
/** What a queued ticket still waits on, as secondary text. */
function afterOf(ticket: Ticket) {
  const blockers = ticket.stage === "queued" ? waitingOn(ticket, allTickets.value) : [];
  return blockers.length ? t("after {keys}", { keys: blockers.join(", ") }) : "";
}
/** A row's hover: its task, what it delivers and where it works; none of it needs a column. */
const ticketTip = (ticket: Ticket) =>
  [
    `${ticket.key} ${ticket.title}`,
    executorLine(ticket),
    rowHint(ticket),
    "",
    ticket.task,
    `${t("Deliverable")}: ${t(DELIVERABLE[ticket.deliverable])}`,
    branchOf(ticket),
    ticketBranches(ticket, t),
    // In full: the row's hint is one line of it.
    ...[ticket.start_error, ticket.stall?.reason].map(reason => heldText(ticket, reason, t)),
    ticket.remote && remoteText(ticket, t, now.value),
    stallDetail(ticket),
    workerAsleep(ticket) && serverText(ticket.worker_stop_reason, t),
    ticket.verifier_activity === "stopped" && serverText(ticket.verifier_stop_reason, t),
  ]
    .filter(Boolean)
    .join("\n");
/**
 * The word at a row's end. A review is told short (its round, its minutes); the
 * sentence it stands for and how many repairs it took are the word's own hover.
 */
function rowState(ticket: Ticket) {
  const state = ticketStatusBrief(ticket, t, now.value);
  const attempts = reviewRepair(ticket)?.repair_attempts;
  const repair = attempts ? t("Repair {round}", { round: String(attempts) }) : "";
  const budget = state.review ? latestReviewBudget(ticket) : undefined;
  const budgetNote = budget ? t("Review budget: {summary}", { summary: reviewBudgetSummary(budget, t) }) : "";
  return {
    ...state,
    repair,
    tip: state.review ? [state.full, repair, budgetNote].filter(Boolean).join(" · ") : undefined,
  };
}
function automaticSwitchNote(ticket: Ticket) {
  const move = ticketSwitches(ticket).at(-1);
  if (!move) return "";
  const endpoint = props.profiles.find(profile => profile.id === move.endpoint_id)?.name ?? move.endpoint_id;
  return t("Automatically switched to {endpoint}: {reason}", { endpoint, reason: serverText(move.reason, t) });
}
/** The row's hover. */
function rowTip(ticket: Ticket) {
  const moved = automaticSwitchNote(ticket);
  return [ticketTip(ticket), moved !== rowHint(ticket) && moved, ...rowExtras(ticket)].filter(Boolean).join("\n");
}
/** What a row leaves out to give its title room: the ordinary risk tier, and what the ticket has spent. */
const rowExtras = (ticket: Ticket) =>
  [
    riskBadge(ticket) === "R1" ? `${t("Risk tier {tier}", { tier: "R1" })} · ${t(RISK_TIER_LABEL.R1)}` : "",
    tokensSummary(ticketTokens.value[ticket.id], t),
  ].filter(Boolean);
/** A cancelled ticket's worker is stopped; where the work it left stays. */
function cancelledNote(ticket: Ticket) {
  if (ticket.stage !== "cancelled" || !ticket.session_id) return "";
  if (ticket.machine) return "";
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
  if (ticket.stall?.pending_failover) return ticketNote(ticket, t);
  if (ticket.stage === "delivered" && reviewEndable(ticket)) {
    const review = ticketReviewState(ticket, t, now.value);
    if (review && (review.kind === "failed" || review.kind === "waiting")) return review.tip;
  }
  const need = ticketAttention(ticket);
  if (need?.kind === "ready" || checksUnderWay(ticket)) {
    return unmetText(ticket);
  }
  return (
    cancelledNote(ticket) ||
    serverText(ticket.held_endpoint?.reason, t) ||
    oneLine(heldText(ticket, ticket.start_error, t) || attentionText(ticket, need, t)) ||
    (ticket.stage === "queued" && ticket.waiting_for ? waitingText(ticket.waiting_for, t, ticket) : "") ||
    automaticSwitchNote(ticket) ||
    afterOf(ticket)
  );
}
/** The one line under a row: why it is held up, what it asks, what it waits on; not only in a hover. */
function rowNote(ticket: Ticket) {
  if (ticket.stage === "review" && ticket.approvals?.length) return t("Accept after the pending approval is decided");
  const recovery = ticket.stall_recoveries?.at(-1);
  const deferred = reviewDeferredText(ticket, t);
  const hint = rowHint(ticket);
  const there = remoteNote(ticket, t, now.value);
  // Why it does not get on comes before that it does not.
  const refused = codeRefusedText(ticket, t);
  return [refused, hint, there !== hint && there, deferred, recovery && recoveryText(recovery, t)]
    .filter(Boolean)
    .join(" · ");
}

/** What waits for the person is read here, not in a hover: a question in full unless very long, else two lines. */
const noteRoom = (ticket: Ticket) =>
  waitingTickets.value.has(ticket.id) && (ticketAttention(ticket)?.kind === "question" ? "question" : "waits");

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
type ReviewFilter = "review_running" | "review_attention" | "review_waiting";
type Filter = "all" | "waiting" | "running" | ReviewFilter;
const filter = ref<Filter>("all");
const reviewMatch = (ticket: Ticket, kind: "running" | "failed" | "waiting") => {
  const state = ticketReviewState(ticket, t, now.value);
  if (!state || state.kind !== kind) return false;
  return ticket.stage === "review" || !!state.postDelivery || reviewEndable(ticket);
};
function visible(ticket: Ticket) {
  if (!matchesWorkspace(ticket)) return false;
  if (filter.value === "waiting") return waitingTickets.value.has(ticket.id);
  if (filter.value === "running") return ticketStatus(ticket).running;
  if (filter.value === "review_running") return reviewMatch(ticket, "running");
  if (filter.value === "review_attention") return reviewMatch(ticket, "failed");
  if (filter.value === "review_waiting") return reviewMatch(ticket, "waiting");
  return true;
}
function toggleReviewFilter(next: ReviewFilter) {
  filter.value = filter.value === next ? "all" : next;
  if (filter.value !== "all") {
    for (const view of open.value) {
      if (view.tickets.some(visible)) collapsed.value.delete(view.requirement.id);
    }
  }
}
/** The word names something only the person can move on. */
const isYours = (ticket: Ticket) => {
  const { waiting, tone } = ticketStatus(ticket);
  return waiting && (tone === "wait" || tone === "ask");
};
const showRowState = (ticket: Ticket) => {
  const review = ticketReviewState(ticket, t, now.value);
  if (reviewHidesRowWord(review)) return false;
  return !runChipSaysRunning(ticket) && !rowPill(ticket);
};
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
// The drawer's one menu: what it shows, how many run at once, and pausing dispatch.
const drawerMenu = ref<HTMLElement>();
const drawerMenuOpen = ref(false);
function closeDrawerMenu(event: PointerEvent) {
  if (drawerMenuOpen.value && !drawerMenu.value?.contains(event.target as Node)) drawerMenuOpen.value = false;
}
onMounted(() => document.addEventListener("pointerdown", closeDrawerMenu, true));
onBeforeUnmount(() => document.removeEventListener("pointerdown", closeDrawerMenu, true));
const reviewCounts = computed(() => reviewSummaryCounts(allTickets.value, now.value));
const filters = computed((): { value: Filter; label: string; count: number }[] => {
  const base: { value: Filter; label: string; count: number }[] = [
    { value: "all", label: t("All"), count: ticketCount.value },
    { value: "waiting", label: t("For you"), count: waitingCount.value },
    { value: "running", label: t("Running"), count: runningCount.value },
  ];
  const reviewFilters: { value: ReviewFilter; label: string; count: number }[] = [
    { value: "review_running", label: t("Under review"), count: reviewCounts.value.running },
    { value: "review_attention", label: t("Review needs attention"), count: reviewCounts.value.attention },
    { value: "review_waiting", label: t("Waiting for review endpoint"), count: reviewCounts.value.waiting },
  ];
  return [...base, ...reviewFilters.filter(choice => choice.count > 0 || filter.value === choice.value)];
});
/** What the list is narrowed to, beside the title: nothing when it shows everything. */
const drawerScope = computed(() =>
  [
    filter.value === "all" ? "" : filters.value.find(choice => choice.value === filter.value)?.label,
    workspaceFilter.value ? workspaceName(workspaceFilter.value) : "",
  ]
    .filter(Boolean)
    .join(" · "),
);
/**
 * A notice about an approval opens its whole card, not only the row that waits
 * for it. So does a session that stands in for a worker on another machine:
 * the card is all there is of it here.
 */
async function showApproval() {
  const asked = detailTicketId.value;
  const waits = () => {
    const ticket = selected.value?.tickets.find(own => own.id === asked);
    return !!asked && detailTicketId.value === asked && (!!ticket?.machine || !!ticket?.approvals?.length);
  };
  if (!asked || !selected.value) return;
  // The list on screen may be from before the approval.
  if (!waits()) await refresh();
  if (waits()) showTicket(asked);
}
useRequirementNotice(
  () => ({ brain: props.brainSessionId, requirement: props.requirementId, ticket: props.ticketId }),
  {
    show: (id, ticket) => {
      drawerOpen.value = true;
      showDetail(id, ticket);
    },
    hide: () => (detailId.value = undefined),
    // After the mount settles: the canvas that holds the pane may not be bound yet.
    taken: () => {
      void nextTick(() => emit("requirementTaken"));
      void showApproval();
    },
    rendered: () => selected.value?.requirement.id,
    asked: () => detailId.value,
    requested: () => refreshRevision,
    listed: () => listedRevision.value,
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
  [
    () =>
      [...brainPermissions.value, ...waiting.value.flatMap(item => item.ticket?.approvals ?? [])].map(permissionKey),
    drawerOpen,
  ] as const,
  ([next, inDrawer], [before, wasInDrawer]) => {
    const fresh = next.filter(id => !before.includes(id));
    if (!inDrawer) {
      // A request shows by itself, one the closing drawer held too.
      if (fresh.length || (wasInDrawer && next.length)) attOpen.value = true;
      return;
    }
    for (const { ticket } of waiting.value)
      if (ticket?.approvals?.some(request => fresh.includes(permissionKey(request))))
        collapsed.value.delete(ticket.requirement_id);
  },
);
// A line being written goes where its row goes.
watch(drawerOpen, () => {
  const line = inline.value;
  if (!line) return;
  const place = placeNow(line.place, line.ticketId);
  if (place === line.place) return;
  line.place = place;
  if (place === "drawer") uncover(line.ticketId);
  else attOpen.value = true;
});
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
// The list at the top shows a few rows at a time: how many are further down is said under it.
const attScroll = ref<HTMLElement>();
const attList = ref<HTMLElement>();
const attMore = ref<HTMLButtonElement>();
/** Rows below the edge; 0 with `attGoesOn` when only the last one's own replies are. */
const attBelow = ref(0);
const attGoesOn = ref(false);
function measureAtt() {
  const scroll = attScroll.value;
  if (!scroll) return;
  const edge = scroll.getBoundingClientRect().bottom + 1;
  const items = [...attRows.values()];
  const goesOn = scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight > 2;
  attBelow.value = goesOn ? items.filter(row => row.getBoundingClientRect().bottom > edge).length : 0;
  // The button goes at the end: the focus it had is the last row's.
  if (!goesOn && attMore.value && document.activeElement === attMore.value)
    attRows.get(waitingIds.value.at(-1) ?? "")?.focus({ preventScroll: true });
  attGoesOn.value = goesOn;
}
const attSizes = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(measureAtt);
watch(
  [attScroll, attList],
  elements => {
    attSizes?.disconnect();
    for (const element of elements) if (element) attSizes?.observe(element);
  },
  { flush: "post" },
);
onBeforeUnmount(() => attSizes?.disconnect());
function pageAtt() {
  const scroll = attScroll.value;
  // Not a whole page: the row cut at the edge is read from its start.
  scroll?.scrollBy({ top: scroll.clientHeight * 0.8 });
}
const drawerScroll = ref<HTMLElement>();
/** Undo what keeps a waiting item out of the drawer: its requirement folded, a filter, another workspace. */
function uncover(id: string) {
  const view = views.value.find(item => item.requirement.id === id || item.tickets.some(ticket => ticket.id === id));
  if (!view) return;
  if (filter.value !== "waiting") filter.value = "all";
  const about = view.tickets.filter(ticket => ticket.id === id || view.requirement.id === id);
  if (!about.some(matchesWorkspace)) workspaceFilter.value = "";
  collapsed.value.delete(view.requirement.id);
}
/** The row the number led to: marked while it has the focus, which a mouse press does not show by itself. */
const jumpedTo = ref<string>();
async function showInDrawer(id: string) {
  uncover(id);
  await nextTick();
  const scroll = drawerScroll.value;
  const name = CSS.escape(id);
  const item = scroll?.querySelector<HTMLElement>(
    `[data-ticket="${name}"], [data-requirement="${name}"], [data-approval="${name}"]`,
  );
  if (!scroll || !item) return;
  const row = item.querySelector<HTMLElement>("[data-menu-focus]") ?? item;
  row.focus({ preventScroll: true });
  jumpedTo.value = id;
  // A third down: what it asks and its buttons are under it. Only the drawer scrolls, no box around it.
  const frame = scroll.getBoundingClientRect();
  scroll.scrollTop += row.getBoundingClientRect().top - frame.top - frame.height / 3;
}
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
/** The super agent's own menu: a session's, with what this pane adds. */
const brainMenu = (): MaybeEntry[] => {
  const session = brain.value;
  if (!session) return [];
  const items = sessionActions
    ? sessionMenu(
        session,
        {
          ...appSessionActions(session, sessionActions, true),
          open: undefined,
          environment: undefined,
          rename: () => emit("renameRequest", session.id),
        },
        t,
      )
    : [{ id: "rename", label: t("Rename session"), icon: "edit", run: () => emit("renameRequest", session.id) }];
  return [
    {
      id: "conversation-only",
      label: t("Conversation only"),
      checked: conversationOnly.value,
      title: t("{keys} to move · no approve-all", { keys: MOVE_KEYS }),
      run: () => (conversationOnly.value = !conversationOnly.value),
    },
    ...items,
  ];
};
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
    if (isNarrow !== narrow.value) drawerOpen.value = !isNarrow || !!detailId.value;
    narrow.value = isNarrow;
  });
  observer.observe(root.value);
});
onBeforeUnmount(() => observer?.disconnect());

function toggleCondition(
  item: { requirementId: string; index: number } | { ticket: Ticket; index: number },
  checked: boolean,
) {
  const { index } = item;
  // By the condition: the requirement's others, and its tickets, go on.
  const requirementId = "ticket" in item ? item.ticket.requirement_id : item.requirementId;
  const target =
    "ticket" in item ? ticking(item.ticket, index, checked) : tickingRequirement(requirementId, index, checked);
  if (locked(target.id)) return;
  void actOn<RequirementView>(
    target,
    () =>
      "ticket" in item ? checkTicket(item.ticket, index, checked) : checkRequirement(requirementId, index, checked),
    reason => {
      setActionError(target.id, t("Not saved, so it is back as it was: {reason}", { reason: serverText(reason, t) }));
      return true;
    },
  );
  ticks.value = { ...ticks.value, [target.id]: { requirementId, index, checked } };
}
/** A tick said to be refused that the server has after all (it failed only in answering) is no refusal. */
watch([views, fullViews], () => {
  for (const [id, { requirementId, index, checked }] of Object.entries(ticks.value)) {
    if (!actionErrors.value[id]) continue;
    const view = fullOf(views.value.find(item => item.requirement.id === requirementId));
    const about =
      id === conditionKey(requirementId, index) ? view?.requirement : view?.tickets.find(item => item.id === id);
    if (about?.acceptance[index]?.met === checked) setActionError(id);
  }
});
/**
 * A row leaves the list, or its button goes, while it has the focus (a ticket
 * accepted a moment after its page was closed): what is beside it takes over.
 */
let focused: HTMLElement | undefined;
let beside: HTMLElement[] = [];
onBeforeUpdate(() => {
  const now = document.activeElement as HTMLElement | null;
  focused = now && root.value?.contains(now) && now.closest("[data-menu-row]") ? now : undefined;
  beside = surroundings(focused);
});
onUpdated(() => {
  if (focused && !focused.isConnected) returnFocusToOpener(focused, beside);
});

// Every agent client can be the brain.
const brainClients = AGENT_CLIENTS;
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
/** Holds the whole form, which is all the page shows then: sent twice, it would make two super agents. */
const settingUp = ref(false);
async function setUp() {
  if (!setupEndpointValid.value || settingUp.value) return;
  settingUp.value = true;
  setupError.value = "";
  try {
    const created = await createBrain(setupClient.value, setupEndpoint.value, setupName.value);
    // The server remembered this endpoint as the client's last used.
    void loadPreferences(true);
    emit("brainCreated", created);
  } catch (error) {
    setupError.value = errorMessage(error);
  } finally {
    settingUp.value = false;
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
        <input
          v-model="setupName"
          :placeholder="t('Super agent')"
          maxlength="60"
          @keydown.enter="isComposingKey($event) || setUp()"
      /></label>
      <div class="orch-seg" role="radiogroup" :aria-label="t('Client')">
        <button
          v-for="client in brainClients"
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
          :disabled="settingUp"
          @update:model-value="
            id => {
              setupEndpoint = id;
              setupTouched = true;
            }
          "
          @manage="emit('profiles')"
        />
      </div>
      <ActionButton
        class="primary-button"
        :busy="settingUp"
        :busy-label="t('Starting…')"
        :disabled="!setupEndpointValid"
        @click="setUp"
      >
        {{ t("Start the super agent") }}
      </ActionButton>
      <p v-if="setupError" class="orch-error">{{ setupError }}</p>
    </div>

    <template v-else>
      <div class="orch-main">
        <!-- One line: what waits for the person (folds on a phone), the drawer when it is shut, and a menu. -->
        <div class="orch-top">
          <button
            v-if="waitingCount"
            type="button"
            class="att-toggle"
            :aria-expanded="drawerOpen ? undefined : attOpen"
            :title="
              drawerOpen
                ? t('Go to the next one in the tickets ({keys})', { keys: MOVE_KEYS })
                : t('{keys} to move · no approve-all', { keys: MOVE_KEYS })
            "
            @click="drawerOpen ? stepWaiting(1) : (attOpen = !attOpen)"
          >
            <i class="att-toggle-dot" aria-hidden="true" />
            <span class="att-toggle-label">{{ t("Waiting for you") }}</span>
            <b class="att-toggle-count">{{ waitingCount }}</b>
            <span v-if="!drawerOpen && !attOpen && brainPermissions[0]" class="att-peek">
              · {{ permissionTarget(brainPermissions[0]) || t(approvalTitle(brainPermissions[0].title)) }}
            </span>
            <span v-else-if="!drawerOpen && !attOpen && waiting[0]" class="att-peek">
              ·
              {{
                waiting[0].kind === "approval"
                  ? [waiting[0].ticket?.key, waiting[0].text].filter(Boolean).join(" ")
                  : itemTitle(waiting[0])
              }}
            </span>
            <Icon :class="['att-chevron', { open: attOpen, aside: drawerOpen }]" name="chevron" :size="14" />
          </button>
          <span v-else class="orch-calm">{{ t("Nothing waits for you") }}</span>
          <span class="orch-spacer" />
          <!-- The brain's conversation puts its restart here (SessionRestartEntry). -->
          <div ref="restartSlot" class="orch-restart" />
          <button
            v-if="!drawerOpen && !narrow"
            type="button"
            class="orch-quiet"
            :title="t('Show tickets')"
            @click="drawerOpen = true"
          >
            {{ t("Tickets") }} <span class="orch-quiet-count">{{ ticketCount }}</span>
          </button>
          <RowMore class="orch-icon" :items="brainMenu" :label="brain.title" :size="16" />
        </div>

        <!-- Only while the drawer is shut: open, it lists them itself. -->
        <section v-if="attOpen && !drawerOpen && waitingCount" class="orch-att" :aria-label="t('Waiting for you')">
          <div ref="attScroll" class="att-scroll" @scroll.passive="measureAtt">
            <div ref="attList">
              <PermissionRequest
                v-for="request in brainPermissions"
                :ref="attRow(permissionKey(request))"
                :key="permissionKey(request)"
                class="orch-permission"
                tabindex="-1"
                :request="request"
                :ticket-key="t('Super agent')"
                @decided="refreshApprovals"
              />
              <template v-for="item in waiting" :key="`${item.kind}:${waitingId(item)}`">
                <div v-if="item.ticket?.approvals?.length" :ref="attRow(waitingId(item))" tabindex="-1">
                  <PermissionRequest
                    v-for="request in item.ticket.approvals"
                    :key="permissionKey(request)"
                    class="orch-permission"
                    :request="request"
                    :ticket-key="item.ticket.key"
                    @decided="refreshApprovals"
                  />
                </div>
                <div
                  v-else
                  :ref="attRow(waitingId(item))"
                  class="att-row"
                  data-menu-row
                  tabindex="0"
                  @focus="markCurrent(waitingId(item))"
                  @keydown.enter.self.prevent="primary(item)"
                >
                  <span
                    :class="['att-mark', ATTENTION[item.kind].tone]"
                    role="img"
                    :title="itemState(item)"
                    :aria-label="itemState(item)"
                    >{{ ATTENTION[item.kind].mark }}</span
                  >
                  <span class="att-who" :title="whoTip(item)">
                    <template v-if="item.ticket"
                      ><ProviderIcon :provider="item.ticket.provider" :size="13" /><span class="att-who-text"
                        ><b>{{ item.ticket.key }}</b> {{ item.ticket.title }}</span
                      ></template
                    ><span v-else class="att-who-text"
                      ><b>{{ t("Plan") }}</b> {{ item.requirement.title }}</span
                    >
                  </span>
                  <span class="att-actions">
                    <template v-if="item.kind === 'plan'">
                      <button
                        class="orch-btn ok"
                        :disabled="locked(item.requirement.id)"
                        @click="approvePlan(item.requirement.id)"
                      >
                        {{ t(pendingLabel(item.requirement.id) ?? "Approve start") }}
                      </button>
                      <button class="orch-btn" @click="showRequirement(item.requirement.id)">
                        {{ t("Plan") }}
                      </button>
                      <TicketRowActions
                        requirement
                        :ticket-key="item.requirement.title"
                        :title="item.requirement.title"
                        :actions="requirementActions(item)"
                        :disabled="locked(item.requirement.id)"
                        @details="showDetail(item.requirement.id)"
                        @act="
                          id => {
                            const view = views.find(entry => entry.requirement.id === item.requirement.id);
                            if (view) performRequirement(view, id);
                          }
                        "
                      />
                    </template>
                    <TicketRowActions
                      v-else-if="item.ticket"
                      :ticket-key="item.ticket.key"
                      :title="item.ticket.title"
                      :actions="ticketMenu(item.ticket)"
                      @details="showTicket(item.ticket!.id)"
                      :disabled="locked(item.ticket.id)"
                      :pending="pendingLabel(item.ticket.id)"
                      @act="id => perform(item.ticket!, id, 'att')"
                    />
                  </span>
                  <span :class="['att-what', { question: item.kind === 'question' }]" :title="itemTip(item)">
                    <template v-for="line in [itemLine(item)]" :key="item.kind"
                      ><span v-if="line.state" :class="['att-state', ATTENTION[item.kind].tone]">{{
                        itemState(item)
                      }}</span
                      ><span v-if="line.failed" class="att-failed">{{ line.failed }}</span
                      ><template v-if="line.text && (line.state || line.failed)"> · </template
                      ><InlineFileText v-if="line.text" :text="line.text" :open-file="refFor(item.ticket)"
                    /></template>
                  </span>
                </div>
                <TicketAsk
                  v-if="item.ticket && item.kind === 'question'"
                  class="att-ask"
                  :ticket="item.ticket"
                  :busy="locked(item.ticket.id)"
                  @reply="text => sendInline(item.ticket!, text, 'att')"
                />
                <TicketInline
                  v-if="item.ticket && inlineOf('att', item.ticket)"
                  :key="`inline:${item.ticket.id}:${inlineOf('att', item.ticket)}`"
                  :ticket="item.ticket"
                  :kind="inlineOf('att', item.ticket)!"
                  :destinations="swapChoices()"
                  :initial="swapStart(item.ticket)"
                  :steer="inTurn(item.ticket)"
                  :worker-stopped="workerStopped(item.ticket)"
                  :parked="inlineParked('att', item.ticket)"
                  :prefill="inlineText(item.ticket)"
                  :busy="locked(item.ticket.id)"
                  :error="inlineError"
                  @close="inline = undefined"
                  @send="text => sendInline(item.ticket!, text, 'att')"
                  @swap="configuration => swapInline(item.ticket!, configuration)"
                  @restart-and-deliver="text => restartAndDeliverInline(item.ticket!, text, 'att')"
                  @draft="keepText"
                />
              </template>
            </div>
          </div>
          <button v-if="attGoesOn" ref="attMore" type="button" class="att-more" @click="pageAtt">
            {{ attBelow ? t("{count} more below", { count: attBelow }) : t("More below") }}
            <Icon class="att-chevron" name="chevron" :size="12" />
          </button>
        </section>
        <p v-if="loadError && !ticketDetail" class="orch-error">{{ loadError }}</p>
        <p v-for="line in actionErrorLines" :key="line.id" class="orch-error" role="alert">
          <b v-if="line.name">{{ line.name }}: </b>{{ line.text }}
          <button type="button" class="ac-dismiss" :aria-label="t('Dismiss')" @click="setActionError(line.id)">
            ×
          </button>
        </p>

        <ActionWait
          v-for="line in waitLines"
          :key="`wait:${line.id}`"
          class="orch-wait"
          :wait="line.wait"
          :name="line.name"
          @look="lookAction(line.id)"
          @resend="resendAction(line.id)"
          @release="releaseAction(line.id)"
        />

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
        @keydown.esc="narrow && !isComposingKey($event) && (drawerOpen = false)"
        :aria-label="t('Tickets')"
      >
        <!-- One line: the title, what it is narrowed to, and one menu for the rest. -->
        <header class="dh" @touchstart.passive="onSheetTouchStart" @touchend.passive="onSheetTouchEnd($event, false)">
          <b class="dh-title">{{ t("Tickets") }}</b>
          <span v-if="filter !== 'all' || workspaceFilter" class="dh-scope">{{ drawerScope }}</span>
          <span v-if="paused" class="dh-paused">{{ t("Dispatch paused") }}</span>
          <span ref="drawerMenu" class="dh-menu">
            <button
              type="button"
              class="dh-icon"
              :title="t('More actions')"
              :aria-label="t('More actions')"
              aria-haspopup="menu"
              :aria-expanded="drawerMenuOpen"
              @click="drawerMenuOpen = !drawerMenuOpen"
            >
              <Icon name="more" :size="15" />
            </button>
            <div v-show="drawerMenuOpen" class="dh-menu-list" role="menu" @keydown.esc.stop="drawerMenuOpen = false">
              <button
                v-for="choice in filters"
                :key="choice.value"
                type="button"
                role="menuitemradio"
                :aria-checked="filter === choice.value"
                @click="((filter = choice.value), (drawerMenuOpen = false))"
              >
                <Icon class="dh-check" name="check" :size="13" />{{ choice.label
                }}<span class="dh-n">{{ choice.count }}</span>
              </button>
              <template v-if="ticketWorkspaces.length > 1">
                <span class="dh-gap" />
                <button
                  v-for="id in ['', ...ticketWorkspaces]"
                  :key="id || 'all'"
                  type="button"
                  role="menuitemradio"
                  :aria-checked="workspaceFilter === id"
                  @click="((workspaceFilter = id), (drawerMenuOpen = false))"
                >
                  <Icon class="dh-check" name="check" :size="13" />{{ id ? workspaceName(id) : t("All workspaces") }}
                </button>
              </template>
              <span class="dh-gap" />
              <button
                type="button"
                role="menuitem"
                :disabled="pausing || schedulerSaving || !schedulerReady"
                :aria-pressed="paused"
                :title="
                  paused
                    ? t('Queued tickets start again as slots allow')
                    : t('Start no new workers; those running go on and still report')
                "
                @click="((drawerMenuOpen = false), togglePause())"
              >
                <span class="dh-check" />{{ paused ? t("Resume dispatch") : t("Pause dispatch") }}
              </button>
            </div>
          </span>
          <button
            :class="['dh-icon', 'dh-close', { 'mobile-surface-button': narrow }]"
            :aria-label="t('Hide tickets')"
            :title="t('Hide tickets')"
            @click="drawerOpen = false"
          >
            <Icon :name="narrow ? 'close' : 'chevron'" :size="14" />
          </button>
        </header>

        <TicketPanelSummary
          v-if="brainSessionId"
          :tickets="allTickets"
          :tokens="ticketTokens"
          :now="now"
          :profiles="profiles"
          :active-filter="filter"
          @filter="toggleReviewFilter"
        />
        <div ref="drawerScroll" class="drawer-scroll" @focusout="jumpedTo = undefined">
          <PermissionRequest
            v-for="request in brainPermissions"
            :key="permissionKey(request)"
            :class="['drawer-permission', 'own', { here: jumpedTo === permissionKey(request) }]"
            :data-approval="permissionKey(request)"
            tabindex="-1"
            :request="request"
            :ticket-key="t('Super agent')"
            @decided="refreshApprovals"
          />
          <p v-if="endedLine && !pickedTickets.length" class="orch-bar-line loose" role="status">
            {{ endedLine }}<button type="button" :aria-label="t('Dismiss')" @click="endedLine = ''">×</button>
          </p>
          <p v-if="batchLine && !pickedTickets.length" class="orch-bar-line loose" role="status">
            {{ batchLine }}<button type="button" :aria-label="t('Dismiss')" @click="batchOutcome = []">×</button>
          </p>

          <section
            v-for="view in open.filter(groupVisible)"
            :key="view.requirement.id"
            :class="['grp', { folded: collapsed.has(view.requirement.id) }]"
            :data-requirement="view.requirement.id"
          >
            <!-- A requirement is one line: its title, how far it is, and its page behind the icon. -->
            <div :class="['gh-row', { here: jumpedTo === view.requirement.id }]" data-menu-row>
              <button
                class="gh"
                data-menu-focus
                :aria-expanded="!collapsed.has(view.requirement.id)"
                :title="view.requirement.title"
                @click="toggleGroup(view.requirement.id)"
              >
                <span class="gh-title">{{ view.requirement.title }}</span>
                <span
                  v-if="
                    collapsed.has(view.requirement.id) &&
                    view.requirement.status !== 'draft' &&
                    waitingIn.get(view.requirement.id)
                  "
                  class="gh-wait"
                  :title="t('{count} waiting for you', { count: waitingIn.get(view.requirement.id)! })"
                  >{{ waitingIn.get(view.requirement.id) }}</span
                >
                <span v-if="view.requirement.status === 'draft'" class="gh-pct">{{ t("Draft") }}</span>
                <span
                  v-else
                  class="gh-pct"
                  :title="
                    t('{done} of {total} tickets delivered', {
                      done: view.progress.delivered,
                      total: view.progress.tickets,
                    })
                  "
                  >{{ view.progress.delivered }}/{{ view.progress.tickets }}</span
                >
              </button>
              <button
                v-if="view.requirement.status !== 'draft'"
                type="button"
                :class="['gh-info', { on: detailId === view.requirement.id }]"
                :title="t('Requirement')"
                :aria-label="t('Requirement')"
                @click="toggleDetail(view.requirement.id)"
              >
                <Icon name="info" :size="14" />
              </button>
              <ActionButton
                v-else
                class="small-button primary gh-approve"
                :busy="turning(view.requirement.id)"
                :busy-label="said(view.requirement.id)"
                :disabled="locked(view.requirement.id)"
                @click="approvePlan(view.requirement.id)"
              >
                {{ t("Approve start") }}
              </ActionButton>
              <TicketRowActions
                class="gh-more-actions"
                requirement
                :ticket-key="view.requirement.title"
                :title="view.requirement.title"
                @details="showDetail(view.requirement.id)"
                :actions="requirementActions(view)"
                :disabled="locked(view.requirement.id)"
                :pending="view.requirement.status === 'draft' ? undefined : pendingLabel(view.requirement.id)"
                @act="id => performRequirement(view, id)"
              />
            </div>
            <StageBar
              v-if="view.requirement.status !== 'draft'"
              class="gh-line"
              :segments="segments(view.progress)"
              :working="stageAtWork(view.tickets)"
              :enter="`list:${view.requirement.id}`"
              aria-hidden="true"
            />
            <!-- A plan to approve shows its tickets, and who will run each can be changed first. -->
            <Transition name="fold" :css="view.tickets.length <= LEAVE_MOST">
              <div v-if="!collapsed.has(view.requirement.id)">
                <OrchestratorPlan
                  v-if="view.requirement.status === 'draft'"
                  :requirement-id="view.requirement.id"
                  compact
                />
                <template v-else>
                  <template v-for="ticket in rows(view)" :key="ticket.id">
                    <!-- A ticket is one line: its worker's icon with the stage as a badge, its title, and a word or its one action. -->
                    <div
                      :data-ticket="ticket.id"
                      data-menu-row
                      :class="[
                        'tr-line',
                        {
                          faded:
                            (ticket.stage === 'delivered' &&
                              !workingAfterDelivery(ticket) &&
                              !reviewEndable(ticket) &&
                              !reviewInProgress(ticket)) ||
                            ticket.stage === 'cancelled',
                          picking: pickedTickets.length > 0,
                          reveal: freshTickets.has(ticket.id),
                          here: jumpedTo === ticket.id,
                        },
                      ]"
                    >
                      <div
                        role="button"
                        tabindex="0"
                        class="tr openable"
                        data-menu-focus
                        :title="rowTip(ticket)"
                        @click="showTicket(ticket.id)"
                        @keydown.enter.self="showTicket(ticket.id)"
                        @keydown.space.self.prevent="showTicket(ticket.id)"
                      >
                        <TicketStateIcon class="dt-icon" :ticket="ticket" :size="14" />
                        <span class="nm"
                          ><span class="tr-key">{{ ticket.key }}</span
                          ><span class="tr-title">{{ ticket.title }}</span>
                          <RiskBadge quiet :ticket="ticket" />
                        </span>
                        <!-- The state word always shows (ACT-DES §三-1); the chip beside the actions
                         reports the turn itself, so when it is saying the worker is on one the word
                         would repeat it and stands down (ACT-DES §7.4). -->
                        <!-- Review state is carried by TicketReviewBadge with StatusBadge + tooltip. -->
                        <span class="tr-tail">
                          <TicketReviewBadge :ticket="ticket" :now="now" />
                          <span
                            v-if="showRowState(ticket)"
                            :class="['tr-st', { review: rowState(ticket).review, yours: isYours(ticket) }]"
                            :title="rowState(ticket).tip"
                            :aria-label="rowState(ticket).tip"
                            ><Icon v-if="rowState(ticket).accepted" class="tr-st-mark" name="check" :size="11" />{{
                              rowState(ticket).text
                            }}</span
                          >
                          <span v-if="rowState(ticket).repair && !rowState(ticket).review" class="tr-st">
                            {{ rowState(ticket).repair }}
                          </span>
                        </span>
                        <!-- The keyboard has no hover: focus spells out what the row leaves to its tooltip. -->
                        <span v-if="rowExtras(ticket).length" class="tr-extras">{{
                          rowExtras(ticket).join(" · ")
                        }}</span>
                      </div>
                      <input
                        v-if="pickable(ticket)"
                        type="checkbox"
                        class="tr-pick"
                        :checked="picked.has(ticket.id)"
                        :aria-label="t('Select {key}', { key: ticket.key })"
                        @change="pick(ticket, ($event.target as HTMLInputElement).checked)"
                      />
                      <TicketRowActions
                        quiet
                        :approval="approvalPill(ticket)"
                        :hint="pillHint(ticket)"
                        :ticket-key="ticket.key"
                        :title="ticket.title"
                        :actions="ticketMenu(ticket)"
                        @details="showTicket(ticket.id)"
                        :disabled="locked(ticket.id)"
                        :pending="pendingLabel(ticket.id)"
                        @act="id => perform(ticket, id, 'drawer')"
                      >
                        <!-- The badge slot picks up whatever the chip found: the activity of a running
                         worker and what the ticket has spent, the one answer to both rows. -->
                        <template #badge>
                          <TicketRunChip compact :dot="false" :ticket="ticket" :tokens="ticketTokens[ticket.id]" />
                        </template>
                      </TicketRowActions>
                    </div>
                    <p
                      v-if="actionErrors[ticket.id] && !onOpenPage(ticket.id)"
                      class="tr-note refused"
                      :title="actionErrors[ticket.id]"
                    >
                      {{ actionErrors[ticket.id] }}
                    </p>
                    <p v-else-if="rowNote(ticket)" :class="['tr-note', noteRoom(ticket)]" :title="rowNote(ticket)">
                      {{ rowNote(ticket) }}
                    </p>
                    <TicketAsk
                      v-if="!ticket.machine || remoteTrouble(ticket)?.kind !== 'interrupted'"
                      :ticket="ticket"
                      :busy="locked(ticket.id)"
                      @reply="text => sendInline(ticket, text, 'drawer')"
                    />
                    <TicketInline
                      v-if="inlineOf('drawer', ticket)"
                      :key="`inline:${ticket.id}:${inlineOf('drawer', ticket)}`"
                      :ticket="ticket"
                      :kind="inlineOf('drawer', ticket)!"
                      :destinations="swapChoices()"
                      :initial="swapStart(ticket)"
                      :steer="inTurn(ticket)"
                      :worker-stopped="workerStopped(ticket)"
                      :parked="inlineParked('drawer', ticket)"
                      :prefill="inlineText(ticket)"
                      :busy="locked(ticket.id)"
                      :error="inlineError"
                      @close="inline = undefined"
                      @send="text => sendInline(ticket, text, 'drawer')"
                      @swap="configuration => swapInline(ticket, configuration)"
                      @restart-and-deliver="text => restartAndDeliverInline(ticket, text, 'drawer')"
                      @draft="keepText"
                    />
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
              </div>
            </Transition>
          </section>
          <p
            v-if="
              filter !== 'all' &&
              views.length &&
              !open.some(groupVisible) &&
              !(filter === 'waiting' && brainPermissions.length)
            "
            class="drawer-empty"
          >
            {{
              filter === "waiting"
                ? t("Nothing waits for you")
                : filter === "running"
                  ? t("Nothing is running")
                  : t("No matching tickets")
            }}
          </p>
          <!-- Finished requirements stay folded: one quiet line each, the latest first, by day. -->
          <details v-if="closed.length && filter === 'all'" class="grp closed">
            <summary class="gh">
              <span class="gh-title">{{ t("Finished") }}</span><span class="gh-pct">{{
                closed.filter(groupVisible).length
              }}</span>
            </summary>
            <template v-for="section in finished.sections" :key="section.day">
              <p class="fin-day">{{ t(FINISHED_DAY[section.day]) }}</p>
              <template v-for="item in section.items" :key="item.view.requirement.id">
                <div class="tr-line fin" data-menu-row>
                  <button
                    type="button"
                    class="tr openable"
                    data-menu-focus
                    :title="item.view.requirement.title"
                    :aria-expanded="finishedOpen.has(item.view.requirement.id)"
                    @click="toggleFinished(item.view.requirement.id)"
                  >
                    <span class="dt idle" />
                    <span class="nm">{{ item.view.requirement.title }}</span>
                    <span class="fin-meta">{{ finishedMeta(item.view, item.at) }}</span>
                  </button>
                  <TicketRowActions
                    quiet
                    requirement
                    :ticket-key="item.view.requirement.title"
                    :title="item.view.requirement.title"
                    :actions="requirementActions(item.view)"
                    :disabled="locked(item.view.requirement.id)"
                    :pending="pendingLabel(item.view.requirement.id)"
                    @details="showDetail(item.view.requirement.id)"
                    @act="id => performRequirement(item.view, id)"
                  />
                </div>
                <!-- Its tickets only when asked for, as quiet as the line above; its page is one more click. -->
                <div v-if="finishedOpen.has(item.view.requirement.id)" class="fin-tickets">
                  <div
                    v-for="ticket in ticketOrder(item.view.tickets)"
                    :key="ticket.id"
                    class="tr-line fin-line"
                    data-menu-row
                  >
                    <button
                      type="button"
                      class="fin-ticket"
                      data-menu-focus
                      :title="ticket.title"
                      @click="showTicket(ticket.id)"
                    >
                      <TicketStateIcon :ticket="ticket" :size="12" /><span class="tr-key">{{ ticket.key }}</span
                      ><span class="tr-title">{{ ticket.title }}</span>
                    </button>
                    <TicketRowActions
                      quiet
                      :ticket-key="ticket.key"
                      :title="ticket.title"
                      :actions="ticketMenu(ticket)"
                      :disabled="locked(ticket.id)"
                      :pending="pendingLabel(ticket.id)"
                      @details="showTicket(ticket.id)"
                      @act="id => perform(ticket, id, 'drawer')"
                    />
                  </div>
                  <button type="button" class="gh-more fin-page" @click="showDetail(item.view.requirement.id)">
                    {{ t("Requirement") }} ›
                  </button>
                </div>
              </template>
            </template>
            <button v-if="finished.hidden" type="button" class="gh-more" @click="finishedLimit += FINISHED_PAGE">
              {{ t("Show more ({count} left)", { count: finished.hidden }) }}
            </button>
          </details>
          <Skeleton v-if="!views.length && listedFor !== brainSessionId" kind="rows" :count="4" />
          <p v-else-if="!views.length" class="drawer-empty">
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
            <div v-if="pickedReviews.length" class="orch-bar-act">
              <span class="orch-bar-note">{{
                t("{count} delivered with a review still open", { count: pickedReviews.length })
              }}</span>
              <button type="button" :disabled="endReviewLocked" @click="endTicketReviews(pickedReviews)">
                {{ t("End review") }}
              </button>
            </div>
            <div v-if="pickedWorkers.length" class="orch-bar-act">
              <input
                v-model="batchText"
                :placeholder="t('To the selected workers…')"
                @keydown.enter.exact.prevent="isComposingKey($event) || batch('send')"
              />
              <button type="button" :disabled="anyLocked(pickedWorkers) || !batchText.trim()" @click="batch('send')">
                {{ t("Send") }}
              </button>
              <button type="button" :disabled="anyLocked(pickedWorkers) || !batchText.trim()" @click="batch('steer')">
                {{ t("Steer") }}
              </button>
              <button type="button" class="danger" :disabled="anyLocked(pickedWorkers)" @click="batch('interrupt')">
                {{ t("Interrupt") }}
              </button>
            </div>
          </template>
        </footer>
      </aside>
    </template>
  </section>
  <Teleport to="body">
    <RequirementDetails
      v-if="selected"
      :key="selected.requirement.id"
      :view="selected"
      :profiles="profiles"
      :busy="locked(selected.requirement.id)"
      :pending="pendingLabel"
      :now="now"
      :focus-id="detailTicketId"
      :actions="requirementActions(selected)"
      :after="afterOf"
      :row-actions="ticketMenu"
      @close="detailId = undefined"
      @open-ticket="showTicket"
      @edit-risk="ticket => openRiskAction({ kind: 'edit', ticket })"
      @emergency="openEmergency(selected)"
      @act="(ticket, id) => perform(ticket, id, 'req')"
      @act-requirement="id => performRequirement(selected!, id)"
      @approve="approvePlan(selected.requirement.id)"
    >
      <template #summary>
        <TicketPanelSummary
          :tickets="allTickets"
          :tokens="ticketTokens"
          :now="now"
          :profiles="profiles"
          :active-filter="filter"
          @filter="
            value => {
              detailId = undefined;
              drawerOpen = true;
              toggleReviewFilter(value);
            }
          "
        />
      </template>
      <template #acceptance>
        <AcceptanceCondition
          v-for="(condition, index) in selected.requirement.acceptance"
          :key="index"
          :condition="condition"
          :editable="selected.requirement.status === 'active'"
          :busy="locked(conditionKey(selected.requirement.id, index))"
          :saving="turning(conditionKey(selected.requirement.id, index))"
          :asked="ticks[conditionKey(selected.requirement.id, index)]?.checked"
          :error="actionErrors[conditionKey(selected.requirement.id, index)]"
          :now="now"
          :open-file="refFor(undefined, condition.workspace)"
          @check="toggleCondition({ requirementId: selected.requirement.id, index }, $event)"
          @open-verifier="openVerifier"
        >
          <ActionWait
            v-if="waits.get(conditionKey(selected.requirement.id, index))"
            :wait="waits.get(conditionKey(selected.requirement.id, index))!"
            @look="lookAction(conditionKey(selected.requirement.id, index))"
            @resend="resendAction(conditionKey(selected.requirement.id, index))"
            @release="releaseAction(conditionKey(selected.requirement.id, index))"
          />
        </AcceptanceCondition>
      </template>
    </RequirementDetails>
    <TicketDetails
      v-if="ticketDetail"
      :tokens="ticketTokens[ticketDetail.id]"
      :key="`${ticketDetail.id}:${restartingTicket}`"
      :ticket="ticketDetail"
      :profiles="profiles"
      :destinations="destinations"
      :restarting="restartingTicket"
      :busy="locked(ticketDetail.id)"
      :working="turning(ticketDetail.id, 'restart', 'executor')"
      :error="ticketDetailError || (ticks[ticketDetail.id] ? '' : actionErrors[ticketDetail.id]) || loadError"
      :asking="!!question"
      :now="now"
      :checkout="checkoutOf(ticketDetail)"
      :branch="branchOf(ticketDetail)"
      @close="ticketDetailId = ''"
      @save="saveTicketConfiguration"
      @restart="showTicket(ticketDetail.id, true)"
      @restart-now="restartTicketNow(ticketDetail)"
      @open-worker="
        openTicket(ticketDetail);
        ticketDetailId = '';
      "
    >
      <template #there>
        <TicketRemoteActions
          :key="`${ticketDetail.remote?.run_id}:${ticketDetail.stage}`"
          :ticket="ticketDetail"
          :destinations="destinations"
          :busy="locked(ticketDetail.id)"
          :doing="turning(ticketDetail.id) ? pending.get(ticketDetail.id) : undefined"
          @continue="resend => continueThere(ticketDetail!, resend)"
          @restart="(configuration, machine) => sendOutAnew(ticketDetail!, configuration, machine)"
          @cancel="cancelFromPage(ticketDetail)"
        />
      </template>
      <template #permissions>
        <ActionWait
          v-if="waits.get(ticketDetail.id)"
          :wait="waits.get(ticketDetail.id)!"
          @look="lookAction(ticketDetail.id)"
          @resend="resendAction(ticketDetail.id)"
          @release="releaseAction(ticketDetail.id)"
        />
        <PermissionRequest
          v-for="request in ticketDetail.approvals"
          :key="permissionKey(request)"
          :request="request"
          :ticket-key="ticketDetail.key"
          @decided="refreshApprovals"
        />
        <TicketInline
          v-if="inlineOf('details', ticketDetail)"
          class="orch-fix"
          :ticket="ticketDetail"
          kind="message"
          :destinations="[]"
          initial=""
          :steer="inTurn(ticketDetail)"
          :worker-stopped="workerStopped(ticketDetail)"
          :parked="inlineParked('details', ticketDetail)"
          :prefill="fixRequest(ticketDetail)"
          :busy="locked(ticketDetail.id)"
          :error="inlineError"
          @close="inline = undefined"
          @send="text => sendInline(ticketDetail!, text, 'details')"
          @restart-and-deliver="text => restartAndDeliverInline(ticketDetail!, text, 'details')"
        />
      </template>
      <template #acceptance>
        <p v-if="ticketDetail.follow_up_to">
          {{
            t("Follow-up to {ticket}", {
              ticket: ticketDetail.depends_on_keys[0] || ticketDetail.follow_up_to,
            })
          }}
        </p>
        <p v-if="reviewRepair(ticketDetail)?.repair_stopped">{{ reviewRepair(ticketDetail)?.repair_stopped }}</p>
        <p v-for="note in settleNotes(ticketDetail)" :key="note.text">
          {{ t(note.text) }}<template v-if="note.reason"> · {{ note.reason }}</template>
        </p>
        <AcceptanceCondition
          v-for="(condition, index) in ticketDetail.acceptance"
          :key="index"
          :condition="condition"
          :editable="condition.kind === 'person' && ticketAcceptanceActions(ticketDetail) !== undefined"
          :busy="locked(ticketDetail.id)"
          :saving="!!tickOf(ticketDetail, index) && turning(ticketDetail.id, 'check')"
          :asked="tickOf(ticketDetail, index)?.checked"
          :error="tickOf(ticketDetail, index) && actionErrors[ticketDetail.id]"
          :now="now"
          :open-file="refFor(ticketDetail, condition.workspace)"
          :can-switch-endpoint="ticketDetail.stage === 'review' || ticketDetail.stage === 'delivered'"
          @switch-endpoint="switchReview(ticketDetail)"
          @check="toggleCondition({ ticket: ticketDetail, index }, $event)"
          @open-verifier="
            openVerifier($event);
            ticketDetailId = '';
          "
        />
        <div
          v-if="question"
          :key="question"
          ref="askedBox"
          class="td-ask"
          role="group"
          :aria-label="t(question === 'settle' ? 'Settle as done' : 'Accept anyway')"
        >
          <p v-if="question === 'force'">{{ t("Deliver it with this unmet?") }} {{ unmetText(ticketDetail) }}</p>
          <div v-else class="td-ask-settle">
            <p>{{ settleAsked?.ask }}</p>
            <p v-if="settleAsked?.unmet" class="td-ask-unmet">{{ settleAsked.unmet }}</p>
            <p v-if="settleAsked?.rest">{{ settleAsked.rest }}</p>
          </div>
          <div class="td-ask-answers">
            <button
              type="button"
              class="small-button"
              data-cancel
              :disabled="turning(ticketDetail.id, 'accept', 'settle')"
              @click="asked = undefined"
            >
              {{ t("Back") }}
            </button>
            <ActionButton
              v-if="question === 'settle'"
              class="small-button"
              :busy="turning(ticketDetail.id, 'settle')"
              :busy-label="said(ticketDetail.id)"
              :disabled="locked(ticketDetail.id)"
              @click="handleSettle(ticketDetail, true)"
            >
              {{ t("Settle as done") }}
            </ActionButton>
            <TicketAcceptanceButton
              v-else
              :ticket="ticketDetail"
              :disabled="locked(ticketDetail.id)"
              :pending="turning(ticketDetail.id, 'accept') ? pendingLabel(ticketDetail.id) : undefined"
              force
              @accept="handleAccept(ticketDetail, true)"
            />
          </div>
        </div>
      </template>
      <template #actions>
        <template v-if="fixable(ticketDetail)">
          <button
            v-if="!inlineOf('details', ticketDetail)"
            type="button"
            class="small-button primary"
            :disabled="locked(ticketDetail.id)"
            :title="t('Tell the worker what failed')"
            @click="perform(ticketDetail, 'message', 'details')"
          >
            {{ t("Have it fixed") }}
          </button>
        </template>
        <TicketAcceptanceButton
          v-else
          :ticket="ticketDetail"
          :disabled="locked(ticketDetail.id)"
          :pending="turning(ticketDetail.id, 'accept') ? pendingLabel(ticketDetail.id) : undefined"
          @accept="handleAccept(ticketDetail)"
        />
        <ActionButton
          v-if="reviewEndable(ticketDetail)"
          class="small-button primary"
          :busy="turning(ticketDetail.id)"
          :busy-label="said(ticketDetail.id)"
          :disabled="locked(ticketDetail.id)"
          :title="t('Stop the review still going on after delivery: no more retries or failure notices')"
          @click="handleSettle(ticketDetail)"
        >
          {{ t("End review") }}
        </ActionButton>
      </template>
      <template #menu>
        <button
          v-if="settleable(ticketDetail)"
          type="button"
          role="menuitem"
          :disabled="locked(ticketDetail.id)"
          @click="handleSettle(ticketDetail)"
        >
          {{ t(ticketDetail.settle?.confirm ? "Settle as done…" : "Settle as done") }}
        </button>
        <TicketAcceptanceButton
          :ticket="ticketDetail"
          :disabled="locked(ticketDetail.id)"
          force
          role="menuitem"
          @accept="askOnPage(ticketDetail, 'force')"
        />
        <button
          v-if="ticketAcceptanceActions(ticketDetail) && hasAutoChecks(ticketDetail.acceptance)"
          type="button"
          role="menuitem"
          :disabled="locked(ticketDetail.id)"
          @click="recheck(ticketDetail)"
        >
          {{ t("Recheck") }}
        </button>
      </template>
    </TicketDetails>
  </Teleport>
  <RiskDialog
    v-if="riskAction"
    :title="
      t(
        riskAction.kind === 'edit'
          ? 'Change risk tier'
          : riskAction.kind === 'force'
            ? 'Accept anyway'
            : riskAction.kind === 'settle'
              ? 'Settle as done'
              : 'Emergency release',
      )
    "
    :subject="
      riskAction.kind === 'emergency'
        ? riskAction.tickets.map(ticket => ticket.key).join(', ')
        : riskAction.ticket.title
    "
    :current="riskAction.kind === 'edit' ? riskAction.ticket.risk?.tier : undefined"
    :emergency="riskAction.kind === 'emergency'"
    :submit-label="riskAction.kind === 'settle' ? 'Settle as done' : undefined"
    :note="
      riskAction.kind === 'settle'
        ? t(
            'A {tier} ticket: its unmet conditions are overridden and kept on record, and any review still open is ended.',
            { tier: riskAction.ticket.risk?.tier ?? '' },
          )
        : undefined
    "
    :error="riskError"
    :busy="!!riskTarget && locked(riskTarget)"
    @close="riskAction = undefined"
    @submit="submitRiskAction"
  />
  <ModalDialog
    v-if="confirming"
    :title="
      t(
        confirming.kind === 'ticket'
          ? 'Cancel this ticket?'
          : confirming.kind === 'requirement'
            ? 'Cancel this requirement?'
            : 'Its worker is working now',
      )
    "
    @close="confirming = undefined"
  >
    <p class="form-description">
      <strong>{{
        confirming.kind === "requirement"
          ? confirming.view.requirement.title
          : `${confirming.ticket.key} ${confirming.ticket.title}`
      }}</strong>
    </p>
    <p v-if="confirming.kind === 'ticket'">
      {{
        t(
          "Its worker is stopped and its pending approvals withdrawn. The worktree, branch and uncommitted work are kept.",
        )
      }}
    </p>
    <p v-else-if="confirming.kind === 'requirement'">
      {{
        t(
          "Every ticket not yet delivered is cancelled and its worker stopped. Delivered work, worktrees, branches and uncommitted work are kept.",
        )
      }}
    </p>
    <p v-else-if="confirming.kind === 'interrupt'">{{ t("Interrupting stops the turn it is in.") }}</p>
    <p v-else>{{ t("Moving it stops the turn it is in and continues in the same worktree on the new endpoint.") }}</p>
    <p v-if="confirmError" role="alert">{{ confirmError }}</p>
    <div class="orch-confirm-actions">
      <button type="button" class="secondary-button" data-cancel @click="confirming = undefined">
        {{ t("Back") }}
      </button>
      <ActionButton
        :class="['secondary-button', { danger: confirming.kind === 'ticket' || confirming.kind === 'requirement' }]"
        data-confirm
        :busy="confirmTurning"
        :disabled="confirmLocked"
        @click="confirmed"
      >
        {{
          t(
            confirming.kind === "ticket"
              ? "Cancel ticket"
              : confirming.kind === "requirement"
                ? "Cancel requirement"
                : confirming.kind === "interrupt"
                  ? "Interrupt"
                  : "Continue on another endpoint",
          )
        }}
      </ActionButton>
    </div>
  </ModalDialog>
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
  background: var(--overlay);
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
/* The list is beside, not below. */
.att-chevron.aside {
  transform: none;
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
.orch-permission {
  padding: var(--space-2) var(--space-3);
}
.drawer-permission.own {
  margin: 0 0 var(--space-3);
}
/* Where the number at the top has just led. */
.here {
  border-radius: var(--radius-sm);
  outline: 2px solid var(--focus);
  outline-offset: -2px;
}
.here :focus-visible,
.here:focus-visible {
  outline-offset: -2px;
}
.gh-wait {
  flex: none;
  min-width: 16px;
  padding: 0 5px;
  border-radius: var(--radius-full);
  background: var(--warn-soft);
  color: var(--warn-ink);
  font-size: var(--text-xs);
  line-height: 16px;
  text-align: center;
  font-variant-numeric: tabular-nums;
}
.drawer-permission {
  margin: 0 var(--space-1) var(--space-2) var(--space-6);
  padding: var(--space-2);
  border-radius: var(--radius-sm);
  background: var(--surface);
}
/* waiting for you, opened out: a row each, what it asks on its own line under the title */
/* A block in the column, not a card over the conversation: the conversation
   starts below it, and no shadow suggests it floats. */
.orch-att {
  display: flex;
  flex: none;
  flex-direction: column;
  max-height: 36%;
  overflow: hidden;
  margin: 0 12px 8px;
  padding: 2px;
  border-radius: var(--radius-lg);
  background: var(--sunken);
}
.narrow .orch-att {
  max-height: 46%;
  margin: 0 8px 4px;
}
.att-scroll {
  min-height: 0;
  overflow: auto;
}
.att-more {
  display: flex;
  flex: none;
  align-items: center;
  justify-content: center;
  gap: 4px;
  min-height: 28px;
  border: 0;
  border-top: 1px solid var(--line);
  background: transparent;
  color: var(--muted);
  font: inherit;
  font-size: var(--text-xs);
  cursor: pointer;
}
.att-more:hover {
  color: var(--ink);
}
.att-more:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: -2px;
}
.att-more .att-chevron {
  color: inherit;
}
.narrow .att-more {
  min-height: 40px;
}
.att-row:focus-visible,
.att-scroll [tabindex="-1"]:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}
.att-row {
  display: grid;
  grid-template-columns: 20px minmax(0, 1fr) auto;
  align-items: center;
  column-gap: 8px;
  padding: 6px 8px;
  border-radius: var(--radius-md);
  font-size: var(--text-sm);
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
  white-space: nowrap;
}
.att-who-text > b {
  font-weight: 600;
}
.att-who-text {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
/* Read in place: a question in full unless it runs very long, any other reason in two lines. */
.att-what {
  display: -webkit-box;
  grid-column: 2 / -1;
  min-width: 0;
  overflow: hidden;
  color: var(--muted);
  line-height: 1.45;
  overflow-wrap: anywhere;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
}
.att-what.question {
  color: var(--ink);
  -webkit-line-clamp: 6;
}
.att-failed {
  color: var(--danger-ink);
}
/* In the details it lines up with the head it opens in. */
.orch-fix {
  margin: 0;
}
/* Its quick replies line up with the question above them. */
.att-ask {
  margin: 2px 8px 8px 36px;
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
  border-radius: var(--composer-radius) var(--composer-radius) 0 0;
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
  --badge-ground: var(--sunken);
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
  padding: 6px 6px 6px 8px;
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
.orch-seg {
  display: flex;
  padding: 2px;
  border-radius: var(--radius-sm);
  background: var(--fill);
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
.drawer-scroll {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding-bottom: 10px;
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
.orch-bar-note {
  flex: 1;
  min-width: 0;
  align-self: center;
  color: var(--ink-soft);
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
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
.tr-line.faded {
  opacity: 0.6;
}
.narrow .tr {
  min-height: 40px;
}
.nm {
  grid-column: 2 / 4;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.tr-key {
  margin-right: 6px;
  color: var(--muted);
  font-variant-numeric: tabular-nums;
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
  transition: border-color var(--duration-fast, 0.12s);
}
.orch-setup input::placeholder {
  color: var(--faint);
}
.orch-setup select:hover,
.orch-setup input:hover {
  border-color: var(--line-strong);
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
/*
 * The drawer, quiet: one header line, a requirement per line with a 2px
 * progress line under it, a ticket per line. Groups part by space; color is
 * only on state dots and a main button. Titles share one left edge (26px).
 */
.dh {
  min-height: 44px;
  gap: var(--space-2);
  padding: var(--space-1) var(--space-2) var(--space-1) var(--space-5);
}
.dh-title {
  font-size: var(--text-sm);
  font-weight: 600;
}
.dh-scope {
  min-width: 0;
  overflow: hidden;
  color: var(--muted);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.dh-scope::before {
  content: "·";
  margin-right: var(--space-2);
  color: var(--faint);
}
.dh-paused {
  flex: none;
  color: var(--warn-ink);
  font-size: var(--text-xs);
}
.dh-menu {
  position: relative;
  margin-left: auto;
}
.dh-icon {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  padding: 0;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--muted);
  cursor: pointer;
}
.dh-icon:hover,
.dh-icon[aria-expanded="true"] {
  background: var(--fill);
  color: var(--ink);
}
.dh-menu-list {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 6;
  display: grid;
  min-width: 220px;
  padding: var(--space-1);
  border-radius: var(--radius-md);
  background: var(--surface);
  box-shadow: var(--shadow-md);
}
.dh-menu-list > button {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  min-height: 32px;
  padding: 0 var(--space-3) 0 var(--space-2);
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--ink);
  font: inherit;
  font-size: var(--text-sm);
  text-align: left;
  white-space: nowrap;
  cursor: pointer;
}
.dh-menu-list > button:hover:not(:disabled),
.dh-menu-list > button[aria-expanded="true"] {
  background: var(--fill);
}
.dh-menu-list > button:disabled {
  color: var(--faint);
  cursor: default;
}
.dh-check {
  flex: none;
  width: 13px;
  visibility: hidden;
}
[aria-checked="true"] > .dh-check {
  visibility: visible;
}
.dh-n {
  margin-left: auto;
  padding-left: var(--space-4);
  color: var(--faint);
  font-variant-numeric: tabular-nums;
}
.dh-gap {
  height: 1px;
  margin: var(--space-1) var(--space-2);
  background: var(--line);
}
.drawer-scroll {
  padding: var(--space-1) var(--space-3) var(--space-5);
}
.grp {
  padding: 0;
}
.grp + .grp {
  margin-top: var(--space-5);
}
.gh-row {
  gap: 2px;
  min-height: 32px;
  border-radius: var(--radius-sm);
}
.gh {
  gap: var(--space-2);
  min-height: 32px;
  padding: 0 var(--space-2);
  border-radius: var(--radius-sm);
  font-weight: 600;
}
@media (hover: hover) {
  .gh:hover {
    background: var(--fill);
  }
}
.grp.folded .gh,
.grp.closed:not([open]) .gh {
  color: var(--muted);
}
.gh-pct {
  min-width: 0;
  color: var(--faint);
  font-size: var(--text-xs);
  font-weight: 400;
}
/* The requirement's page: there when the pointer is, always on a touch screen. */
.gh-info {
  display: grid;
  flex: none;
  place-items: center;
  width: 26px;
  height: 26px;
  padding: 0;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--faint);
  opacity: 0;
  cursor: pointer;
}
.gh-row:hover .gh-info,
.gh-row[data-menu-open] .gh-info,
.gh-info:focus-visible,
.gh-info.on {
  opacity: 1;
}
.gh-info:hover {
  background: var(--fill);
  color: var(--ink);
}
@media (hover: none) {
  .gh-info {
    opacity: 1;
  }
}
.gh-approve {
  margin-right: var(--space-1);
  min-height: 26px;
  padding: 0 var(--space-3);
  font-size: var(--text-xs);
}
.gh-line {
  --stage-delivered: var(--ok);
  --stage-review: color-mix(in srgb, var(--ok) 45%, var(--line));
  /* Under way is not done: a tint of the line, well short of the delivered green. */
  --stage-running: color-mix(in srgb, var(--accent) 32%, var(--line));
  display: block;
  height: 2px;
  margin: 0 var(--space-2) var(--space-1);
  border-radius: var(--radius-full);
  background: var(--line);
}
.tr-line {
  align-items: center;
  gap: 0;
  border-radius: var(--radius-sm);
}
.tr {
  grid-template-columns: 14px minmax(0, 1fr) auto;
  align-items: center;
  gap: 0 var(--space-2);
  min-height: 32px;
  padding: 0 var(--space-2) 0 var(--space-1);
}
@media (hover: hover) {
  .tr.openable:hover {
    --badge-ground: color-mix(in srgb, var(--fill), var(--sunken));
    background: var(--fill);
  }
}
.tr .dt {
  justify-self: center;
  width: 8px;
  height: 8px;
}
.tr .nm {
  grid-column: 2;
}
/* The key is how a ticket is named, so it stays whole; the title gives way. */
.tr .nm {
  display: flex;
  align-items: center;
  min-width: 0;
}
.tr-key {
  flex: none;
  color: var(--faint);
}
.tr-title {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
/* "⋯" shows on the row under the pointer or holding focus; a touch screen always shows it. */
@media (hover: hover) and (pointer: fine) {
  .tr-line:not(:hover):not(:focus-within) :deep(.tr-end.quiet .tr-more-btn:not([aria-expanded="true"])) {
    opacity: 0;
  }
}
.tr-tail {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  justify-self: end;
}
.tr-st {
  max-width: 10em;
  overflow: hidden;
  color: var(--muted);
  font-size: var(--text-xs);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.tr-st.yours {
  color: var(--warn-ink);
}
.tr-extras {
  display: none;
}
/* Over the row below, not between: a press takes the focus away, and what it
   aims at must not move before the button is let go. */
.tr:focus-visible > .tr-extras {
  position: absolute;
  z-index: 2;
  top: 100%;
  right: 0;
  left: 0;
  display: block;
  padding: var(--space-1) var(--space-2) var(--space-1) 26px;
  border-radius: var(--radius-sm);
  box-shadow: var(--shadow-md);
  background: var(--surface);
  pointer-events: none;
  color: var(--muted);
  font-size: var(--text-xs);
  line-height: 1.5;
}
/* A review's round and minutes are short and are the point: never cut. */
.tr-st.review {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 3px;
  max-width: none;
  font-variant-numeric: tabular-nums;
}
.tr-st-mark {
  flex: none;
  color: var(--ok-ink);
}
.tr-line.faded {
  opacity: 0.55;
}
/* One line under a row for what holds it up; it lines up with the title. */
.tr-note {
  margin: -3px var(--space-2) var(--space-1) 26px;
  overflow: hidden;
  color: var(--muted);
  font-size: var(--text-xs);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.tr-note.waits,
.tr-note.question {
  display: -webkit-box;
  white-space: normal;
  overflow-wrap: anywhere;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
}
.tr-note.question {
  color: var(--ink);
  -webkit-line-clamp: 6;
}
.tr-note.refused {
  color: var(--danger-ink);
}
.orch-wait {
  margin: 4px 16px;
}
.orch-confirm-actions {
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  gap: var(--space-2);
  margin-top: var(--space-4);
}
.td-ask {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: var(--space-3);
  padding: var(--space-3);
  border: 1px solid var(--warn-line);
  border-radius: var(--radius-sm);
}
.td-ask > p,
.td-ask-settle {
  flex: 1 1 260px;
  min-width: 0;
  margin: 0;
  overflow-wrap: anywhere;
}
.td-ask-settle > p {
  margin: 0;
}
/* All of them are listed in full right above. */
.td-ask-unmet {
  display: -webkit-box;
  overflow: hidden;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
}
.td-ask-answers {
  display: flex;
  gap: var(--space-2);
}
.td-ask .small-button {
  border: 1px solid var(--line-strong);
}
.orch-confirm-actions .danger {
  color: var(--danger-ink);
  border-color: var(--danger-line);
}
/* Picking sits where the dot is: shown on the pointer, or once anything is picked. */
.tr-pick {
  position: absolute;
  top: 50%;
  left: 4px;
  width: 14px;
  height: 14px;
  margin: 0;
  transform: translateY(-50%);
  opacity: 0;
}
.tr-line.picking .tr-pick,
.tr-pick:checked,
.tr-pick:focus-visible {
  opacity: 1;
}
@media (hover: hover) {
  .tr-line:hover .tr-pick {
    opacity: 1;
  }
  .tr-line:hover:has(.tr-pick) .dt-icon {
    visibility: hidden;
  }
}
.tr-line.picking:has(.tr-pick) .dt-icon,
.tr-line:has(.tr-pick:checked) .dt-icon,
.tr-line:has(.tr-pick:focus-visible) .dt-icon {
  visibility: hidden;
}
.narrow .tr {
  min-height: 40px;
}
.gh-more {
  margin: 2px 0 0 26px;
}
.grp.closed .tr-line {
  opacity: 1;
}
.grp.closed .tr {
  color: var(--muted);
}
/* Finished work recedes: a smaller, fainter, tighter line than a requirement under way. */
.fin-day {
  margin: var(--space-2) 0 0;
  padding: 0 var(--space-2) 0 26px;
  color: var(--faint);
  font-size: var(--text-xs);
  line-height: 20px;
}
.grp.closed .fin .tr {
  min-height: 24px;
  color: var(--faint);
  font-size: var(--text-xs);
}
.grp.closed .fin .dt {
  width: 6px;
  height: 6px;
}
@media (hover: hover) {
  .grp.closed .fin .tr.openable:hover {
    color: var(--ink-soft);
  }
}
.fin-tickets {
  display: flex;
  flex-direction: column;
  margin: 0 0 var(--space-1) 26px;
  padding-left: var(--space-2);
  border-left: 1px solid var(--line);
}
.fin-line {
  border-radius: var(--radius-sm);
}
.fin-line :deep(.tr-more-btn) {
  height: 22px;
}
.fin-ticket {
  display: flex;
  flex: 1;
  align-items: center;
  gap: var(--space-2);
  min-width: 0;
  min-height: 22px;
  padding: 0 var(--space-1);
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--faint);
  font: inherit;
  font-size: var(--text-xs);
  text-align: left;
  cursor: pointer;
}
@media (hover: hover) {
  .fin-ticket:hover {
    background: var(--fill);
    color: var(--ink-soft);
  }
}
.fin-ticket .tr-title {
  white-space: nowrap;
}
.grp.closed .fin-page {
  margin: 0;
  align-self: flex-start;
}
.fin-meta {
  flex: none;
  justify-self: end;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.narrow .grp.closed .fin .tr {
  min-height: 32px;
}
.drawer-empty {
  padding: var(--space-8) var(--space-5);
  color: var(--faint);
  font-size: var(--text-sm);
  line-height: 1.6;
  text-align: center;
}
@media (max-width: 760px) {
  .gh-row,
  .gh,
  .tr {
    min-height: 40px;
  }
  .gh-info {
    width: 40px;
    height: 40px;
  }
}
</style>
