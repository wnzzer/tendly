<script setup lang="ts">
import {
  computed,
  h,
  inject,
  nextTick,
  onBeforeUnmount,
  onMounted,
  reactive,
  ref,
  shallowRef,
  watch,
  type Ref,
} from "vue";
import { WORKSPACE_GIT } from "./workspace-git";
import type { EndpointProfile, ProviderKind, Session, Workspace } from "@tendly/protocol";
import {
  ApiConnectionError,
  assetUrl,
  errorMessage,
  inCheckout,
  json,
  onAnotherMachine,
  onMachineOf,
  providerLabel,
  request,
  routedUrl,
  sessionPath,
  workspacePath,
} from "./api";
import { placeKey } from "./checkout-place";
import { backendCapabilities } from "./backend-capabilities";
import { agentClient, clientTone } from "./clients";
import { sessionConnections } from "./session-connection";
import { createSessionStream, type SessionStreamState } from "./session-stream";
import { onPageReturn } from "./page-return";
import { REMOTE_RETURNS } from "./remote-session";
import {
  acknowledgeDraft,
  appendChatEvents,
  canClearContext,
  chatDrafts,
  createChatDraftStore,
  conversationView,
  isChatEvent,
  parseConversationPage,
  parseConversationSnapshot,
  pendingMessageRetry,
  pruneChatEvents,
  restoreSent,
  movedSince,
  sameEndpoint,
  sentUnder,
  sessionConfigurationPayload,
  takeSent,
  type ChatDraft,
  type ChatEvent,
  type ChatItem,
  type ConversationSnapshot,
  type NativeModel,
  type SentMessage,
  type ToolItem,
  type ToolStats,
  type TurnUsage,
  SUBAGENT_TOOLS,
} from "./chat-model";
import ProviderIcon from "./ProviderIcon.vue";
import ChatReferenceEditor from "./ChatReferenceEditor.vue";
import { useChipFit } from "./chip-fit";
import { MOTION } from "./motion-time";
import { composerDocument, composerMentions, type ComposerReference } from "./composer-references";
import Icon from "./Icon.vue";
import RowMenu from "./RowMenu.vue";
import { keepsSystemMenu, openAt, type MaybeEntry } from "./row-menu";
import ChipMenu from "./ChipMenu.vue";
import CodexSpeed from "./CodexSpeed.vue";
import ChatEffortChip from "./ChatEffortChip.vue";
import ChatPermissionChip from "./ChatPermissionChip.vue";
import ChatEndpointChoices from "./ChatEndpointChoices.vue";
import { profileUsable, unusableReason } from "./profile-preferences";
import BrainTargetChip from "./BrainTargetChip.vue";
import {
  DELIVERY_LABEL,
  TOAST_MS,
  brainReceipts,
  deliveryToast,
  waitingForDelivery,
  withBrainReceipts,
  withdrawable,
  type BrainReceipt,
  type DeliveryToast,
} from "./brain-delivery";
import {
  brainCandidates,
  brainTargets,
  choiceStanding,
  closedTarget,
  hear,
  refKey,
  settleChoice,
  targetState,
  type BrainTarget,
  type ComposerChoice,
  type Heard,
} from "./brain-targets";
import { loadMessageDelivery, loadRecentRefs, withdrawBrainMessage } from "./orchestrator";
import { loadPreferences } from "./preferences";
import ChatModelChip from "./ChatModelChip.vue";
import ChatBranchChip from "./ChatBranchChip.vue";
import ChatFailure from "./ChatFailure.vue";
import ChatOutgoing from "./ChatOutgoing.vue";
import ChatApprovalDock from "./ChatApprovalDock.vue";
import { useApprovalAnswers } from "./approval-answers";
import TaskReviewDialog from "./TaskReviewDialog.vue";
import AgentToolsSwitch from "./AgentToolsSwitch.vue";
import {
  cancelRestart,
  loadRestartStatus,
  movesRestartStatus,
  requestRestart,
  restartBanner,
  restartChangeLabels,
  restartOffered,
  type RestartStatus,
} from "./session-restart";
import SessionRestartEntry from "./SessionRestartEntry.vue";
import { useMobile } from "./mobile";
import { describeModel, resolvedDefaultName } from "./model-description";
import ContextRing from "./ContextRing.vue";
import ContextTip from "./ContextTip.vue";
import BalanceBadge from "./BalanceBadge.vue";
import { accountFor, balanceFor, refreshBalanceIfStale } from "./balance-store";
import { contextMeter, measuredUsage, unreportedContext, type KnownWindow } from "./context-meter";
import { createEffortCommit } from "./effort-commit";
import { modelEfforts } from "./reasoning-effort";
import {
  attachmentError,
  canSendMessage,
  composeMessage,
  formatBytes,
  MAX_ATTACHMENTS_PER_MESSAGE,
  parseMessage,
  pastedFile,
  type Attachment,
} from "./attachment-state";
import { approvalChoices, approvalRecord, submitApproval, type ApprovalDecision } from "./chat-approvals";
import { lastFailure, retryMessage } from "./turn-failure";
import { applyCommand, matchCommands, moveHighlight, slashQuery, unsupportedCommand } from "./slash-commands";
import { MarkdownContent } from "./MarkdownContent";
import { handoffArrivals, handoffChoices as handoffChoicesFor, handoffTitle, type HandoffChoice } from "./handoff";
import {
  canHandOff,
  cancelBrainHandoff,
  cancelBrainSwitch,
  switchBrain,
  handBrainOff,
  loadBrainHandoff,
  type BrainHandoffStatus,
} from "./brain-handoff";
import { messageQueue, queuedContent, type HeldMessage, type QueuedMessage } from "./message-queue";
import { lastChatSeq } from "./chat-model";
import { attachedImagePaths } from "./markdown-model";
import { conversationCache } from "./conversation-cache";
import { createFrameBatch } from "./frame-batch";
import { createStableRows } from "./stable-items";
import { useConversationSearch } from "./conversation-search";
import { useOlderHistory } from "./older-history";
import { useSubagentDock } from "./subagent-dock";
import type { Virtualizer } from "@tanstack/vue-virtual";
import VirtualRows from "./VirtualRows.vue";
import { estimatePlanHeight, estimateRowHeight, rowHeights } from "./row-heights";
import { followsAfterScroll, keyHeading, PERSON_WINDOW_MS, type Heading } from "./scroll-follow";
import { filterModels, mergeModels, resolveModel, offeredModels, sessionModel } from "./model-choices";
import { openLightbox } from "./image-lightbox";
import {
  compactCount,
  descendants,
  inDock,
  lastLine,
  toolRuns,
  toolRunNames,
  toolIndicator,
  toolRunStatus,
  type DisplayItem,
  type ToolRun,
} from "./tool-runs";
import {
  statusLabel as chatStatusLabel,
  statsLine as formatStats,
  turnUsageLine as formatTurnUsage,
  turnUsageTitle as formatTurnUsageTitle,
} from "./chat-format";
import { mentionQuery, applyMention } from "./file-mentions";
import {
  MAX_MENTIONS,
  addMention,
  hashQuery,
  mentionLabel,
  mentionOf,
  mentionOptions,
  type MessageMention,
} from "./brain-mentions";
import { createFileSearch } from "./file-search";
import type { SearchHit } from "./file-search";
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";
import { pendingFind, takeFind } from "./conversation-finds";
import { managedTicketSessions, type ObjectRef, type RoutingReceipt } from "./orchestrator";
import { toolHint, toolName, toolTip } from "./tool-labels";
import { ORCHESTRATOR_CHAT, isConversation, parseReportBatch, plannedRequirement } from "./orchestrator-chat";
import OrchestratorReports from "./OrchestratorReports.vue";
import OrchestratorPlan from "./OrchestratorPlan.vue";
import { CHORDS, formatChord, matches } from "./shortcuts";
import { suggestionKey } from "./chat-keyboard";
import {
  MOVED_ON,
  after,
  cannotBeAsked,
  deliveryUncertain,
  forgetFailed,
  forgetSent,
  keepSent,
  outgoingMessages,
  parseFound,
  pendingMessage,
  putInComposer,
  refuseSent,
  refusedAsMoved,
  settleAccepted,
  settleFailed,
  settleFound,
  stageOf,
  step,
  turnStillGoing,
  uncertainMessages,
  unsettledMessages,
  withOutgoing,
  wordsOf,
  type Found,
} from "./message-delivery";
import { showToast } from "./toasts";
import { useSessionMenuPosition } from "./session-menu-position";
import { canReopenInTerminal, terminalReopen } from "./terminal-reopen";
import { randomId } from "./random-id";
import CopyButton from "./CopyButton.vue";
import Skeleton from "./Skeleton.vue";
import { copyText, preserveNativeContextMenu } from "./clipboard";
import { revealItem } from "./menu-fit";

const props = defineProps<{
  paneId?: string;
  session: Session;
  profiles: EndpointProfile[];
  previewSnapshot?: ConversationSnapshot;
  consumeOpenIntent?: boolean;
}>();
const emit = defineEmits<{
  changed: [];
  environment: [id: string];
  renameRequest: [id: string];
  legacy: [];
  profiles: [];
  openSession: [session: Session];
  openFile: [reference: { path: string; line?: number; checkout?: string | null; session?: string }];
}>();
const { t, locale } = useI18n();
const isPreview = computed(() => props.previewSnapshot !== undefined);
const capabilities = backendCapabilities as typeof backendCapabilities & {
  structuredChat?: boolean;
  sessionConfiguration?: boolean;
  sessionTerminalEscape?: boolean;
};
const supported = computed(() => isPreview.value || capabilities.structuredChat === true);
const mode = ref<"structured" | "pty" | undefined>(props.previewSnapshot?.mode),
  running = ref(props.previewSnapshot?.running ?? false),
  truncated = ref(!!props.previewSnapshot?.truncated),
  events = shallowRef<ChatEvent[]>(props.previewSnapshot?.events ?? []);
const legacyAvailable = computed(
  () =>
    !isPreview.value &&
    (mode.value === "pty" ||
      (mode.value === undefined &&
        (props.session as Session & { interaction_mode?: string }).interaction_mode !== "structured")),
);
// An escape hatch is only meaningful while structured mode is actually the
// surface in use, and only once the client has a conversation to reopen.
const terminalReopenAvailable = computed(
  () => !isPreview.value && mode.value === "structured" && canReopenInTerminal(props.session, capabilities),
);
// Shown before it can be used too, disabled, so it is found before it is needed.
const terminalReopenOffered = computed(
  () =>
    !isPreview.value &&
    // The super agent's conversation stays with its tools, not in a terminal.
    !orchestrator &&
    mode.value === "structured" &&
    capabilities.sessionTerminalEscape === true &&
    props.session.provider !== "terminal",
);
const mounted = ref(false),
  loading = ref(false),
  actionBusy = ref(false),
  error = ref(""),
  notice = ref("");
/**
 * Runs one of the pane's session actions with the pane marked busy. A failure
 * is shown only while the pane still shows the session it was for, and only
 * that session clears the busy mark, so switching sessions mid-request neither
 * shows a stale error nor unlocks the new one early.
 */
async function runAction(work: (id: string) => Promise<void>) {
  const id = props.session.id;
  actionBusy.value = true;
  error.value = "";
  try {
    await work(id);
  } catch (cause) {
    if (props.session.id === id && mounted.value) error.value = errorMessage(cause);
  } finally {
    if (props.session.id === id) actionBusy.value = false;
  }
}
const streamState = ref<SessionStreamState>(isPreview.value ? "connected" : "disconnected"),
  streamNotice = ref("");
const viewport = ref<HTMLElement>(),
  followBottom = ref(true),
  endpointConfirm = ref(false),
  selectedProfile = ref(props.session.endpoint_profile_id ?? "");
const confirmEnd = ref(false);
const sessionMenu = ref<HTMLDetailsElement>();
const composerInput = ref<HTMLTextAreaElement>();
const chipRow = ref<HTMLElement>(),
  chipStrip = ref<HTMLElement>();
useChipFit(chipRow, chipStrip);
const referenceEditor = ref<InstanceType<typeof ChatReferenceEditor>>();
const composing = ref(false);
const {
  tabStyle: tabMenuStyle,
  panelStyle: tabMenuPanelStyle,
  positionMenu,
} = useSessionMenuPosition(() => props.paneId, sessionMenu);
const approvalBusy = ref(""),
  approvalAnswers = useApprovalAnswers();
const previewDrafts = createChatDraftStore();
const draft = computed(() => reactive((isPreview.value ? previewDrafts : chatDrafts).get(props.session.id)));
// For completion queries, a chip is one space. Its position still matches the
// editor's caret, and a # or @ just after a chip can start a new query.
const composerText = computed(() => composerDocument(draft.value.text, draft.value.references, " "));
function focusComposer(options?: FocusOptions) {
  if (referenceEditor.value) referenceEditor.value.focus();
  else composerInput.value?.focus(options);
}
/**
 * Where the keyboard goes when an action takes away the control it was done
 * with: the composer, to type on. On a touch screen that would bring up the
 * keyboard, so there it is the conversation. Always done as the person acts,
 * never when the answer comes back: by then they may be somewhere else.
 */
function returnToComposer() {
  if (isPreview.value) return;
  if (touchFirst || composerDisabled.value) {
    viewport.value?.focus({ preventScroll: true });
    return;
  }
  returningFocus = true;
  focusComposer({ preventScroll: true });
  returningFocus = false;
}
let returningFocus = false;
/** Focus given back by an action is not yet an intent to use a stopped session; the first words typed are. */
const wakeOnInput = ref(false);
function composerFocused() {
  if (returningFocus) wakeOnInput.value = true;
  else void wake();
}
watch([() => props.session.id, () => draft.value.text], ([id], [before]) => {
  if (!wakeOnInput.value) return;
  wakeOnInput.value = false;
  if (id === before) void wake();
});
const inComposer = () => {
  const active = document.activeElement;
  return !!active && (active === composerInput.value || !!referenceEditor.value?.contains(active));
};
function focusComposerEnd() {
  if (referenceEditor.value) {
    referenceEditor.value.focusEnd();
    return;
  }
  const input = composerInput.value;
  if (!input) return;
  input.focus({ preventScroll: true });
  input.setSelectionRange(input.value.length, input.value.length);
  input.scrollTop = input.scrollHeight;
  caret.value = input.value.length;
}
function isComposerEvent(event: Event) {
  const target = event.target;
  return target instanceof Node && (target === composerInput.value || referenceEditor.value?.contains(target));
}
const view = computed(() => conversationView(events.value, running.value));
/** Tool calls made back to back read as one card; see tool-runs.ts. */
// A running subagent lives in the dock above the composer, not in the history;
// it takes its place there once it is done.
// Inside the super agent's pane, the brain's conversation can leave out reports and tool calls.
const orchestrator = inject(ORCHESTRATOR_CHAT, undefined);
const serverRouted = computed(() => !!orchestrator || managedTicketSessions.value.has(props.session.id));
const sentReceipts = computed(() => brainReceipts(draft.value));
/** The session whose conversation has been read. Until then an empty pane says nothing of what is in it. */
const readOf = ref("");
const conversationRead = computed(() => readOf.value === props.session.id);
const composerTargets = computed(() => brainTargets(orchestrator?.views.value ?? []));
/**
 * What the choice of a recipient is judged by (brain-targets.ts). It may reach
 * further back than the view: pages read only for that are not put in front of
 * what is being read.
 */
let heardOf: { session: string; heard: Heard } | undefined;
const heardFurther = ref(0);
const heard = computed(() => {
  void heardFurther.value;
  if (!orchestrator || isPreview.value || !conversationRead.value) return undefined;
  const session = readOf.value;
  heardOf = {
    session,
    heard: hear(heardOf?.session === session ? heardOf.heard : undefined, {
      events: events.value,
      older: older.value,
    }),
  };
  return heardOf.heard;
});
/** Whether the conversation is here up to now: not between a connection and the greeting that says what was missed. */
const caughtUp = ref(false);
const recipientStanding = computed(() => {
  const choice = draft.value.recipient;
  return choice && heard.value ? choiceStanding(choice, heard.value) : "stands";
});
/** Why it could not be found out whether that choice stands. */
const recipientLost = shallowRef<{ choice: ComposerChoice; why: "failed" | "limit" }>();
/** Until it is known whom the draft is for, it is still shown for whom it was written, and goes to no one. */
const recipientOpen = computed(
  () => !!orchestrator && !!draft.value.recipient?.value && (!caughtUp.value || recipientStanding.value === "unknown"),
);
const recipientDoubt = computed(() => {
  const choice = draft.value.recipient;
  if (!choice || recipientStanding.value !== "unknown") return undefined;
  const found = composerTargets.value.find(item => item.value === choice.value);
  return {
    why: recipientLost.value?.choice === choice ? recipientLost.value.why : "reading",
    value: choice.value,
    label: choice.label,
    name: found ? targetName(found) : choice.label || t("the target"),
  };
});
/** It takes the person to say whom it is for. */
const recipientStuck = computed(() => !!recipientDoubt.value && recipientDoubt.value.why !== "reading");
let settlingRecipient = false;
async function settleRecipient() {
  const choice = draft.value.recipient,
    id = props.session.id;
  if (settlingRecipient || !mounted.value || !choice || recipientDoubt.value?.why !== "reading") return;
  settlingRecipient = true;
  const current = () => mounted.value && props.session.id === id && draft.value.recipient === choice,
    outcome = await settleChoice({
      choice,
      current,
      heard: () => heard.value,
      put: further => {
        heardOf = { session: id, heard: further };
        heardFurther.value++;
      },
      page: async before =>
        parseConversationPage(await request<unknown>(`${sessionPath(id)}/conversation?before=${before}`)),
    });
  settlingRecipient = false;
  if (outcome === "failed" || outcome === "limit") {
    // Enter pressed meanwhile is let go of: what happens next is the person's to say.
    sendWhenReady.value = undefined;
    recipientLost.value = { choice, why: outcome };
  }
  // Another choice may have come to be open meanwhile.
  else void settleRecipient();
}
watch([recipientDoubt, mounted], () => void settleRecipient());
/** Whether the brain said the last word, so what is typed next answers it. */
const brainSpokeLast = computed(() => {
  if (!orchestrator) return false;
  const items = withBrainReceipts(view.value.items, sentReceipts.value);
  for (let index = items.length - 1; index >= 0; index--) {
    const item = items[index];
    if (item.type !== "message" || (item.role === "user" && parseReportBatch(item.text))) continue;
    return item.role === "assistant";
  }
  return false;
});
// The person's explicit choice of target, kept with the draft. Without one the
// composer sends to the super agent (a focused requirement is the super agent's too).
const composerTargetValue = computed(() =>
  draft.value.recipient && recipientStanding.value !== "lapsed"
    ? draft.value.recipient.value
    : orchestrator?.focusedRequirement?.value
      ? `requirement:${orchestrator.focusedRequirement?.value}`
      : "",
);
watch(
  [recipientStanding, () => draft.value.recipient, heard],
  ([standing, choice]) => {
    if (!heard.value || !choice?.value) return;
    // Chosen, or put back, before the conversation was here to say where it was.
    if (choice.at === undefined && choice.brainTurn === undefined) return void (choice.at = heard.value.last);
    if (standing !== "lapsed") return;
    draft.value.recipient = undefined;
    draft.value.passedOver = { value: choice.value, label: choice.label, why: "replied" };
  },
  { immediate: true },
);
function pickTarget(value: string) {
  address(draft.value, value);
}
/** Has a draft go to `value` from now on, by the person's choice or because it went there before. */
function address(target: ChatDraft, value: string, known?: string) {
  const found = composerTargets.value.find(item => item.value === value),
    held = target.redirected?.slice();
  target.recipient = {
    value,
    at: target === draft.value ? heard.value?.last : undefined,
    label: found ? targetName(found) : known,
    held,
  };
  target.passedOver = undefined;
}
const isEmptyDraft = (target: ChatDraft) =>
  !target.text.trim() && !target.references?.length && !target.attachments?.length;
/**
 * A message's words are back in the composer. Alone there, they go where they
 * went before, be it closed by now: that is said above the composer, and
 * nothing is sent. Below words for someone else, they go with those, and it
 * says so.
 */
function readdress(target: ChatDraft, ref: ObjectRef | undefined, alone: boolean) {
  if (!orchestrator) return;
  const value = ref ? refKey(ref) : "",
    now = target === draft.value ? composerTargetValue.value : (target.recipient?.value ?? "");
  if (value === now) return;
  if (alone) address(target, value);
  else {
    const found = composerTargets.value.find(item => item.value === value);
    target.passedOver = { value, label: found && targetName(found), why: "joined" };
  }
}
/** Whom the draft was written for, when it goes to someone else now: named, and offered back while it takes messages. */
const passedOver = computed(() => {
  const passed = orchestrator && draft.value.passedOver;
  if (!passed || passed.value === composerTargetValue.value) return undefined;
  const found = composerTargets.value.find(item => item.value === passed.value),
    open = passed.value === "" || (!!found && !closedTarget(found.state));
  // With nothing written, only a ticket that can still be written to is worth offering.
  if ((!open || passed.why === "joined") && isEmptyDraft(draft.value)) return undefined;
  return {
    ...passed,
    open,
    name: found ? targetName(found) : passed.value ? passed.label || t("the target") : t("Super agent"),
  };
});
const composerTarget = computed(() => composerTargets.value.find(target => target.value === composerTargetValue.value));
const composerTargetClosed = computed(
  () => composerTargetValue.value !== "" && (!composerTarget.value || closedTarget(composerTarget.value.state)),
);
/** What a chosen target that takes no message is called, and why it takes none; no reason yet while the list is on its way. */
const composerTargetGone = computed(() => {
  if (!orchestrator || !composerTargetClosed.value) return undefined;
  // A finished requirement that is only looked at says nothing until something is written to it.
  if (draft.value.recipient?.value !== composerTargetValue.value && isEmptyDraft(draft.value)) return undefined;
  const target = composerTarget.value,
    name = target ? targetName(target) : draft.value.recipient?.label || t("the target");
  return { name, why: target ? "closed" : composerTargets.value.length ? "missing" : "unread" };
});
/** The name a message to `target` is shown going to: a ticket with its requirement. */
function targetName(target?: BrainTarget) {
  if (!target) return t("Super agent");
  return target.ref.kind === "ticket" ? `${target.requirement} › ${target.label}` : target.label;
}
watch(
  () => props.session.id,
  () => {
    candidatesDismissed.value = "";
    deliveryNote.value = undefined;
    void loadRecentTargets();
  },
);

// What the person addressed lately from this brain, newest first: the
// candidates' "recently mentioned" and the picker's shortcuts.
const recentTargets = ref<string[]>([]);
async function loadRecentTargets() {
  if (!orchestrator || isPreview.value) return;
  const id = props.session.id;
  try {
    const refs = await loadRecentRefs(id);
    if (props.session.id === id) recentTargets.value = refs;
  } catch (cause) {
    // Candidates fall back to keys, titles and the focused requirement, but a
    // failure is said: a wrong path once hid this list for good.
    console.warn("Could not load the super agent's recently mentioned objects:", errorMessage(cause));
  }
}
onMounted(() => void loadRecentTargets());

// Rule-based candidates under the caret (docs/super-agent.md, 聊天框候选): at
// most three, offered and never bound on their own.
const candidatesDismissed = ref(""),
  candidateIndex = ref(0);
const composerCandidates = computed(() => {
  if (!orchestrator || isPreview.value || draft.value.pending) return [];
  return brainCandidates(
    draft.value.text,
    composerTargets.value,
    recentTargets.value,
    orchestrator.focusedRequirement?.value,
    brainSpokeLast.value,
  ).filter(target => target.value !== composerTargetValue.value);
});
const candidateKey = computed(() => composerCandidates.value.map(target => target.value).join(","));
const candidatesOpen = computed(
  () => composerCandidates.value.length > 0 && candidatesDismissed.value !== candidateKey.value,
);
watch(candidateKey, () => {
  candidateIndex.value = 0;
});
watch(
  () => draft.value.text.trim() === "",
  empty => {
    if (empty) candidatesDismissed.value = "";
  },
);
function bindCandidate(target: BrainTarget) {
  pickTarget(target.value);
  candidatesDismissed.value = "";
  void nextTick(() => focusComposer());
}
function dismissCandidates() {
  candidatesDismissed.value = candidateKey.value;
}

// Each message's delivery shows beside it. Only what is out of the ordinary
// also raises a short toast (docs/super-agent.md, 投递提示规则).
const deliveryNote = ref<DeliveryToast>();
let deliveryNoteTimer: ReturnType<typeof setTimeout> | undefined;
function showDeliveryNote(note?: DeliveryToast) {
  clearTimeout(deliveryNoteTimer);
  deliveryNote.value = note;
  if (note) deliveryNoteTimer = setTimeout(() => (deliveryNote.value = undefined), TOAST_MS);
}
const deliveryNoteText = computed(() => {
  const note = deliveryNote.value;
  if (!note) return "";
  return t(note.text, { target: sentReceipts.value.get(note.messageId)?.target ?? t("the target") });
});
function recordReceipt(messageId: string, receipt: BrainReceipt) {
  sentReceipts.value.set(messageId, receipt);
  showDeliveryNote(deliveryToast(messageId, receipt));
}
// A toast says what happened once: when the message moves on, it goes.
watch(
  () => deliveryNote.value && sentReceipts.value.get(deliveryNote.value.messageId)?.delivery,
  delivery => {
    if (deliveryNote.value && delivery !== deliveryNote.value.delivery) showDeliveryNote(undefined);
  },
);
// A queued or parked message is asked after until it is delivered or closed.
let deliveryPoll: ReturnType<typeof setInterval> | undefined;
const deliveryPollWarned = new Map<string, string>();
async function refreshWaiting() {
  const brain = props.session.id;
  for (const [id, receipt] of sentReceipts.value) {
    if (!receipt.targetRef || !waitingForDelivery(receipt.delivery)) continue;
    try {
      const message = await loadMessageDelivery(brain, id);
      const delivery = message?.delivery;
      if (delivery && delivery !== receipt.delivery) {
        receipt.delivery = delivery;
        if (message?.reason) receipt.reason = message.reason;
      }
    } catch (cause) {
      // Asked again on the next tick; a failure that repeats is said once.
      const why = errorMessage(cause);
      if (deliveryPollWarned.get(id) !== why) {
        deliveryPollWarned.set(id, why);
        console.warn(`Could not read the delivery of message ${id}:`, why);
      }
    }
  }
}
watch(
  () => [...sentReceipts.value.values()].some(receipt => receipt.targetRef && waitingForDelivery(receipt.delivery)),
  waiting => {
    clearInterval(deliveryPoll);
    deliveryPoll = waiting ? setInterval(() => void refreshWaiting(), 4000) : undefined;
  },
  { immediate: true },
);
onBeforeUnmount(() => {
  clearInterval(deliveryPoll);
  clearTimeout(deliveryNoteTimer);
});

// A message sent to a ticket by mistake: taken back while the server still
// holds it (queued or parked), or sent to the super agent instead. One the
// worker already has cannot be taken back; it can only be sent on as well.
const withdrawing = ref("");
async function takeBack(id: string): Promise<boolean> {
  const receipt = sentReceipts.value.get(id);
  if (!receipt || !withdrawable(receipt.delivery) || withdrawing.value) return false;
  withdrawing.value = id;
  error.value = "";
  try {
    const result = await withdrawBrainMessage(props.session.id, id);
    receipt.delivery = result.delivery;
    if (!result.withdrawn) error.value = t("The worker already has this message, so it cannot be withdrawn.");
    return result.withdrawn;
  } catch (cause) {
    error.value = t(errorMessage(cause));
    return false;
  } finally {
    withdrawing.value = "";
  }
}
/** Taken back, its words go in the box, but never among those of the next message: then they stay in the conversation. */
async function withdrawSent(id: string) {
  const receipt = sentReceipts.value.get(id),
    target = draft.value;
  if (!receipt || !(await takeBack(id))) return;
  await compositionOver(props.session.id);
  if (target.pending || !isEmptyDraft(target)) return;
  const { text, attachments } = parseMessage(receipt.text);
  const references = receipt.mentions?.map(({ ref }) => ({ offset: text.length, ref }));
  putInComposer(target, { id, text, attachments, references });
  readdress(target, receipt.targetRef, true);
}
/**
 * It goes from the conversation, as it went the first time, and never by way
 * of the box: what is being written there is the next message. From here on it
 * is the message on its way, so nothing else goes out while it is taken back.
 */
async function sendToBrainInstead(id: string) {
  const receipt = sentReceipts.value.get(id),
    target = draft.value;
  if (!receipt || target.pending || withdrawing.value || !canRetryDelivery.value) return;
  const { text } = receipt,
    pending = pendingMessage(randomId(), text, text, props.session, lastChatSeq(events.value) ?? 0);
  // Into the running turn, or a turn of its own when there is none.
  target.pending = { ...pending, again: true, steer: true, mentions: receipt.mentions?.map(({ ref }) => ref) };
  target.redirected = [...(target.redirected ?? []), pending.id];
  target.notice = undefined;
  forgetFailed(target);
  error.value = "";
  if (withdrawable(receipt.delivery) && !(await takeBack(id))) {
    step(target, pending.id, "refused");
    return;
  }
  receipt.resend = false;
  // Whom the next message was for already stays as well.
  if (target.recipient && !isEmptyDraft(target))
    target.recipient.held = [...new Set([...(target.recipient.held ?? []), pending.id])];
  showSent();
  await deliver(props.session.id, target);
  // Turned down, its words are only here: the button stays for another try.
  const ended = sentReceipts.value.get(pending.id)?.delivery;
  receipt.resend = receipt.delivery === "withdrawn" && (ended === "failed" || ended === "closed");
}
function restorePassedOver() {
  if (passedOver.value) address(draft.value, passedOver.value.value, passedOver.value.label);
  void nextTick(() => focusComposer());
}

async function copyComposerReference() {
  if (!composerTarget.value) return;
  try {
    await copyText(composerTarget.value.value);
  } catch {
    error.value = t("Could not copy to the clipboard in this browser.");
  }
}

const displayItems = computed(() => {
  let items = running.value
    ? view.value.items.filter(item => !(item.type === "tool" && inDock(item)))
    : view.value.items;
  if (orchestrator?.conversationOnly.value) items = items.filter(isConversation);
  if (orchestrator) items = withBrainReceipts(items, sentReceipts.value);
  return toolRuns(withOutgoing(items, outgoing.value, mentionsOf));
});
/** What was sent and the conversation does not have yet: shown at its end from the moment it leaves the composer. */
const outgoing = computed(() => outgoingMessages(draft.value));
const mentionsOf = (refs: readonly ObjectRef[]) =>
  refs
    .map(reference => mentionOf(composerTargets.value, reference))
    .filter((mention): mention is MessageMention => !!mention);
const conversationEmpty = computed(() => !view.value.items.length && !outgoing.value.length);
/** There is a conversation (the list has its last words), and it is not here yet: no welcome to a new one. */
const conversationUnread = computed(
  () => supported.value && conversationEmpty.value && !conversationRead.value && !!props.session.preview,
);
// The person sees what they just sent, wherever they were reading; what goes
// out by itself (the queue) only moves a view that follows the newest output.
function showSent() {
  void scrollToLatest(true);
}
watch(
  () => outgoing.value.map(message => message.id + message.state).join(),
  () => void scrollToLatest(),
);
const requirements = computed(() => orchestrator?.views.value.map(view => view.requirement) ?? []);
/** Changes when a requirement is added or renamed: a plan's card may only then be found (Codex; see plannedRequirement). */
const requirementNames = computed(() => requirements.value.map(({ id, title }) => `${id} ${title}`).join("\n"));
/** The requirements a run of tool calls planned, when this is a brain in the super agent's pane. */
const plannedIn = (run: ToolRun): string[] => {
  if (!orchestrator) return [];
  const planned = run.tools.map(tool => plannedRequirement(tool, requirements.value));
  return [...new Set(planned.filter(id => id !== undefined))];
};
/** The room the plan cards under a run take, before they are measured. */
const plansHeight = (item: DisplayItem) =>
  item.type === "tool_run"
    ? plannedIn(item).reduce((height, id) => {
        const view = orchestrator?.views.value.find(one => one.requirement.id === id);
        return height + estimatePlanHeight(view?.tickets.length ?? 0);
      }, 0)
    : 0;
const reportBatch = (item: { role: string; text: string }) =>
  !!orchestrator && item.role === "user" && !!parseReportBatch(item.text);
// Rows keep their identity while unchanged (stable-items.ts), so with v-memo a
// reply streaming into the last row re-renders that row, not the conversation.
const stabilize = createStableRows();
const rows = computed(() => stabilize(displayItems.value));
/**
 * The conversation is a window onto its rows, like OpenClaw's: only those near
 * the viewport are in the page, between two spacers sized from the heights the
 * others were measured at (or an estimate, until they are seen). Rows keep
 * their measured height by key, so older history put in front shifts nothing.
 */
const rowsMargin = ref(0),
  timelineWidth = ref(800);
// A row not yet seen is laid out at the height it was last measured at here
// (row-heights.ts), or an estimate from what it holds: the closer, the less
// the view is corrected as rows are measured while scrolling.
const knownRowHeight = (index: number) => {
  const key = rows.value.keys[index];
  return key ? rowHeights.get(props.session.id, key, timelineWidth.value) : undefined;
};
const rowHeight = (index: number) => {
  const item = rows.value.rows[index];
  return knownRowHeight(index) ?? (item ? estimateRowHeight(item, timelineWidth.value) + plansHeight(item) : 160);
};
const rememberRowHeight = (index: number, height: number) => {
  const key = rows.value.keys[index];
  if (key) rowHeights.remember(props.session.id, key, timelineWidth.value, height);
};
/** The window onto the rows (VirtualRows.vue): it re-renders as the view scrolls, this pane does not. */
const rowsList = ref<{ virtualizer: Virtualizer<HTMLElement, Element>; $el: HTMLElement }>();
const windowed = () => rowsList.value?.virtualizer;
/** Where the rows begin inside the scrolled timeline, under what sits above them. */
function measureRowsMargin() {
  const el = viewport.value,
    rowsEl = rowsList.value?.$el;
  if (el && rowsEl)
    rowsMargin.value = Math.round(rowsEl.getBoundingClientRect().top - el.getBoundingClientRect().top + el.scrollTop);
}
/** While a move still counts as the person's, one of ours would be taken for theirs. */
const viewHeld = () => !!pointerHeld || performance.now() - personAt < PERSON_WINDOW_MS;
// Rows measured while the view follows the newest output keep it at the bottom.
function onRowsResize() {
  if (followBottom.value) void scrollToLatest();
}

const { older, loadingOlder, olderSentinel, holds, loadOlder } = useOlderHistory({
  sessionId: () => props.session.id,
  preview: () => isPreview.value,
  mounted: () => mounted.value,
  generation: () => generation,
  events,
  viewport,
  windowed,
  rowKeys: () => rows.value.keys,
  searching: () => searchOpen.value,
  measured: measureRowsMargin,
  failed: message => {
    notice.value = message;
  },
});
const {
  searchOpen,
  searchQuery,
  searchHits,
  searchNotice,
  searchTools,
  searchInput,
  searchCount,
  openSearch,
  closeSearch,
  stepSearch,
  onRowsRange,
  searchKeydown,
} = useConversationSearch({
  sessionId: () => props.session.id,
  viewport,
  rows: () => rows.value.rows,
  windowed,
  holds,
  loadOlder,
  clearedAt: () => events.value.filter(event => event.type === "cleared").at(-1)?.seq,
  stopFollowing: () => {
    followBottom.value = false;
  },
  left: () => returnToComposer(),
  t,
});
// The search box floats over the top of the conversation. Its first rows cannot
// be scrolled out from under it, so while it is open they start below it
// (.is-searching); what is being read, further down, stays where it is.
watch(searchOpen, async () => {
  const el = viewport.value;
  if (!el) return;
  const room = () => parseFloat(getComputedStyle(el).paddingTop) || 0,
    before = room(),
    top = el.scrollTop,
    follows = followBottom.value;
  await nextTick();
  const more = room() - before;
  if (!more || viewport.value !== el) return;
  measureRowsMargin();
  if (top > 0 && !follows) el.scrollTop = top + more;
  else if (follows) void scrollToLatest();
});
// Opened from a search across conversations: find the same words here, once
// the conversation has loaded, and land on the newest match.
watch(
  [() => pendingFind(props.session.id), () => view.value.items.length],
  ([query, loaded]) => {
    if (!query || !loaded) return;
    takeFind(props.session.id);
    searchQuery.value = query;
    openSearch();
  },
  { immediate: true },
);
// A custom balance or an official allowance moves as turns are spent: read it
// again when one ends, and when this session first shows such an endpoint
// (both throttled).
watch(
  () => !!balanceFor(props.session.endpoint_profile_id) || !!accountFor(props.session.endpoint_profile_id),
  present => {
    if (present && !isPreview.value) refreshBalanceIfStale(props.session.endpoint_profile_id);
  },
  { immediate: true },
);
watch(
  () => view.value.turn,
  (turn, before) => {
    if (before === "running" && turn !== "running" && !isPreview.value)
      refreshBalanceIfStale(props.session.endpoint_profile_id);
  },
);
// What sits above the rows -- the trimmed notice, the older-history marker,
// the welcome -- moves where they begin.
watch([truncated, () => older.value !== undefined, () => rows.value.rows.length === 0], () => {
  void nextTick(measureRowsMargin);
});
onMounted(() => {
  void nextTick(measureRowsMargin);
});
let widthObserver: ResizeObserver | undefined;
/** The "latest message" button sits on the composer's top edge, straddling
 * where the timeline ends, so it never covers the conversation. Measured, as a
 * fixed offset from the pane's foot lands wrong whenever something grows the
 * composer -- a confirmation, a queue, a docked approval. */
const latestBottom = ref<number>();
/** Whether the timeline has more than it shows: with nothing to scroll there is no "latest" to go to. */
const overflowing = ref(false);
const measureOverflow = (el: HTMLElement) => (overflowing.value = el.scrollHeight > el.clientHeight + 1);
/**
 * How far below the timeline's end the button sits: of its 24px, only 4 overlap the timeline.
 * With a request docked right there it sits above that instead, so it never covers the card.
 */
const LATEST_DROP = 20;
watch(
  viewport,
  element => {
    widthObserver?.disconnect();
    widthObserver = undefined;
    if (!element || typeof ResizeObserver !== "function") return;
    widthObserver = new ResizeObserver(() => {
      measureOverflow(element);
      const width = element.clientWidth;
      if (width && Math.abs(width - timelineWidth.value) >= 8) timelineWidth.value = width;
      const pane = element.closest(".chat-pane");
      if (pane)
        latestBottom.value = Math.max(
          4,
          pane.getBoundingClientRect().bottom - element.getBoundingClientRect().bottom - LATEST_DROP,
        );
    });
    widthObserver.observe(element);
  },
  { immediate: true },
);
onBeforeUnmount(() => widthObserver?.disconnect());
/** Images load from this session's workspace, through the server, and nowhere else. */
/** A path the conversation names is the session's: in its worktree, if it works in one. */
const workspaceImage = (path: string) => assetUrl(props.session.workspace_id, path, props.session.checkout_path);
const attachmentImage = (path: string) =>
  orchestrator
    ? routedUrl(`/api${sessionPath(props.session.id)}/attachments?${new URLSearchParams({ path })}`)
    : workspaceImage(path);
const hostImage = (path: string) =>
  `/api${onMachineOf(props.session.id, `/host/raw?${new URLSearchParams({ path, session: props.session.id })}`)}`;
/** A file a message points at opens in the file pane; the shell resolves where. One
 * outside every workspace may still be read, because this conversation named it. */
const openReference = (reference: { path: string; line?: number }) =>
  emit("openFile", { ...reference, checkout: props.session.checkout_path, session: props.session.id });
/** While a run is going, its summary names the call in progress. */
function runningLine(run: ToolRun) {
  const current = [...run.tools].reverse().find(tool => tool.status === "running");
  return current ? (current.activity ? lastLine(current.activity) : toolName(current.name)) : shownTools(run);
}
const shownTools = (run: ToolRun) => toolRunNames(run, toolName);
const hintOf = (name: string) => toolHint(name, t);
const tipOf = (name: string) => toolTip(name, t);
const entry = computed(() => (isPreview.value ? { epoch: 0 } : sessionConnections.get(props.session.id)));
const matchingProfiles = computed(() => props.profiles.filter(profile => profile.provider === props.session.provider));
const endpointMenuProfiles = ref<EndpointProfile[]>();
const endpointChoices = computed(() =>
  (endpointMenuProfiles.value ?? props.profiles).filter(profile => profile.provider === props.session.provider),
);
async function refreshEndpointChoices() {
  if (isPreview.value) return;
  void refreshBrainHandoff();
  try {
    endpointMenuProfiles.value = await request<EndpointProfile[]>("/endpoint-profiles");
  } catch {
    endpointMenuProfiles.value = undefined;
  }
}
const activeProfile = computed(
  () =>
    props.session.endpoint_snapshot ??
    matchingProfiles.value.find(profile => profile.id === props.session.endpoint_profile_id),
);
/**
 * A session loaded from existing history resumes with the configuration it
 * was written with (native_history::resume_spec), not an isolated home: the
 * chip says so, as the terminal view does.
 */
const endpointName = computed(
  () =>
    activeProfile.value?.name ??
    t(props.session.native_source_id ? "Original client configuration" : "Blank configuration · separate sign-in"),
);
/**
 * Why this session's endpoint cannot run it, when it cannot: one it names
 * that is no longer usable, or none at all (a blank home needing its own
 * sign-in). Said in one line above the controls; clicking it opens the
 * endpoint menu to switch (docs/endpoint-profiles.md).
 */
const endpointProblem = computed(() => {
  if (isPreview.value || props.session.provider === "terminal") return "";
  if (!props.session.endpoint_profile_id)
    return props.session.native_source_id ? "" : t("No endpoint · blank configuration needs a separate sign-in");
  const profile = matchingProfiles.value.find(item => item.id === props.session.endpoint_profile_id);
  if (!profile || profileUsable(profile)) return "";
  return t("Endpoint unavailable: {reason}", { reason: t(unusableReason(profile)) });
});
function openEndpointChoices() {
  if (mobile.value) modelMenu.value?.toggle();
  else endpointMenu.value?.toggle();
}
/** What this client's headless mode does differently from its terminal, said before the first message. */
const chatNote = computed(() => agentClient(props.session.provider)?.chatNote);
/** Whether Enter reaches the running turn, or waits for the next one. */
const steers = computed(() => agentClient(props.session.provider)?.steers ?? true);
const workingMotion = computed(() => agentClient(props.session.provider)?.working ?? "hop");
const workingLabel = computed(() => {
  const agent = agentClient(props.session.provider)?.shortLabel;
  return agent ? t("{agent} is working", { agent }) : t("Agent is working");
});
const turnBusy = computed(() => view.value.turn === "running" || view.value.awaitingApproval || !!draft.value.pending);
// Kept with the draft, like the text, so switching tabs does not drop them.
const attachments = computed<Attachment[]>({
  get: () => draft.value.attachments ?? [],
  set: value => {
    draft.value.attachments = value;
  },
});
const uploading = ref(false);
const caret = ref(0),
  commandIndex = ref(0),
  commandsDismissed = ref(false);
/** Suggestions exist only while a command is being typed and the client
 * advertised some. A client with no commands never opens a menu. */
const commandQuery = computed(() =>
  commandsDismissed.value ? undefined : slashQuery(composerText.value, caret.value),
);
const commandMatches = computed(() =>
  commandQuery.value ? matchCommands(view.value.commands, commandQuery.value.term) : [],
);
const commandsOpen = computed(() => commandMatches.value.length > 0);
// A changed filter is a different list, so the highlight starts over instead of
// pointing at a stale row that may no longer exist.
watch(
  () => commandMatches.value.join("\u0000"),
  () => {
    commandIndex.value = 0;
  },
);
/**
 * `@path` completion, backed by the workspace index rather than this pane's
 * own knowledge — the composer has never loaded a file tree.
 *
 * Only one suggestion list is ever open: a slash command and a mention cannot
 * both be under the caret, and letting both claim the arrow keys would make
 * neither work.
 */
const mentionHits = ref<SearchHit[]>([]);
const mentionsDismissed = ref(false);
const mentionSearch = createFileSearch();
const mentionTarget = computed(() =>
  mentionsDismissed.value || commandsOpen.value ? undefined : mentionQuery(composerText.value, caret.value),
);
watch(
  () => mentionTarget.value?.term,
  term => {
    if (term === undefined) {
      mentionSearch.cancel();
      mentionHits.value = [];
      return;
    }
    mentionSearch.search(placeKey(props.session.workspace_id, props.session.checkout_path), term, results => {
      mentionHits.value = results?.files ?? [];
    });
  },
);
const mentionsOpen = computed(() => !!mentionTarget.value && mentionHits.value.length > 0);
const mentionIndex = ref(0);
/** The open command, file or reference list: the row the arrow keys are on stays in view. */
const suggestionList = ref<HTMLElement>();
watch(
  () => mentionHits.value.map(hit => hit.path).join("\u0000"),
  () => {
    mentionIndex.value = 0;
  },
);
watch(composerText, () => {
  mentionsDismissed.value = false;
});
onBeforeUnmount(() => mentionSearch.cancel());
/**
 * References: the tickets and requirements the next message to the super
 * agent is about. They never change whom it goes to (the target chip does);
 * the server names each from the ledger ahead of the text the brain reads.
 * Both # completion and the ledger's row menu insert into the editor.
 */
const mentionedRefs = computed(() => composerMentions(draft.value.references));
const hashDismissed = ref(false);
const hashTarget = computed(() =>
  !orchestrator || isPreview.value || hashDismissed.value || commandsOpen.value
    ? undefined
    : hashQuery(composerText.value, caret.value),
);
const hashOptions = computed(() =>
  hashTarget.value ? mentionOptions(composerTargets.value, hashTarget.value.query, mentionedRefs.value) : [],
);
const hashOpen = computed(() => hashOptions.value.length > 0);
const hashIndex = ref(0);
watch([commandIndex, mentionIndex, hashIndex], async () => {
  await nextTick();
  if (suggestionList.value) revealItem(suggestionList.value, suggestionList.value.querySelector(".highlighted"));
});
watch(
  () => hashOptions.value.map(option => option.value).join("\u0000"),
  () => {
    hashIndex.value = 0;
  },
);
watch(composerText, () => {
  hashDismissed.value = false;
});
const mentionsFull = () => {
  error.value = t("A message references at most {count} tickets or requirements.", { count: MAX_MENTIONS });
};
function chooseHash(option: BrainTarget | undefined) {
  const query = hashTarget.value;
  if (!query || !option) return;
  insertReference(option.ref, { from: query.start, to: caret.value });
}
function insertReference(reference: ObjectRef, range?: { from: number; to: number }) {
  const next = addMention(mentionedRefs.value, reference);
  if (next.full) return mentionsFull();
  if (next.list.length === mentionedRefs.value.length) return focusComposer();
  referenceEditor.value?.insertReference(reference, range);
}
/** A referenced object, shown where the ledger keeps it. */
function showMention(mention: Pick<MessageMention, "ref">) {
  if (isPreview.value) return;
  if (mention.ref.kind === "ticket") orchestrator?.showTicket(mention.ref.id);
  else orchestrator?.showRequirement?.(mention.ref.id);
}
const {
  slowNow,
  agentStats,
  dock,
  dockOpen,
  expandedAgent,
  dockAgents,
  dockRunning,
  dockHeading,
  dismissAgent,
  clearFinished,
  logScrolled,
  quietLine,
} = useSubagentDock({ sessionId: () => props.session.id, running, items: () => view.value.items, t });
const statsLine = (stats: ToolStats) => formatStats(stats, t);
/** Below this a result is too small to matter to the context, and a size on
 * every card would only be noise. */
const NOTABLE_RESULT = 1000;
/** What a native request Tendly granted for a trusted worker means. */
const AUTO_APPROVED_NOTE = "This worker runs fully trusted, so its client's request was granted without asking you.";
const sizeWorthShowing = (tool: ToolItem) => (tool.result_tokens ?? 0) >= NOTABLE_RESULT;
const turnUsageLine = (spent: TurnUsage) => formatTurnUsage(spent, t);
const turnUsageTitle = (spent: TurnUsage) => formatTurnUsageTitle(spent, t);
function chooseMention(hit: SearchHit | undefined) {
  const query = mentionTarget.value;
  if (!query || !hit) return;
  const next = applyMention(composerText.value, query, hit.path);
  replaceComposerText(query.start, query.end, next.text.slice(query.start, next.caret));
  mentionsDismissed.value = false;
  mentionIndex.value = 0;
  mentionHits.value = [];
}

const fileInput = ref<HTMLInputElement>();
const canSendIgnoringText = computed(
  () =>
    !isPreview.value &&
    supported.value &&
    mode.value === "structured" &&
    !loading.value &&
    !actionBusy.value &&
    !turnBusy.value &&
    streamState.value === "connected" &&
    !uploading.value,
);
/** The session would take a message now, whatever is in the composer. */
const canDeliver = computed(
  () =>
    !isPreview.value &&
    supported.value &&
    mode.value === "structured" &&
    !loading.value &&
    !actionBusy.value &&
    !turnBusy.value &&
    streamState.value === "connected",
);
const canSend = computed(
  () => canDeliver.value && !uploading.value && canSendMessage(draft.value.text, attachments.value),
);
const selectedEffort = ref("");
/** A launch flag for this session only; it never rewrites a shared host configuration. */
const canTuneModel = computed(() => props.session.provider !== "terminal");
/** A model chip with something to choose: the client has said which models it has, or which it runs. */
const tunableModel = computed(() => canTuneModel.value && (models.value.length > 0 || !!currentModel.value));
/** The client's own model list for this session, empty until it announces one. */
/**
 * The model catalog, from the live client when it has spoken and from its
 * endpoint profile before that.
 *
 * A client only publishes its models once it is running, so a session that has
 * not started had nothing to offer. Claude papered over this with a hardcoded
 * list of levels; Codex publishes them per model, so the same guess would have
 * been an invention — and the control simply did not appear, which is the
 * asymmetry this removes. The profile endpoint asks the same client for the
 * same catalog without a session, so the answer is observed either way.
 */
const profileCatalog = ref<NativeModel[]>([]);
let catalogFetched = "";
/** The endpoint has answered which models it has, or has none to ask. */
const catalogRead = ref(false);
watch(
  [() => view.value.ready, () => activeProfile.value?.id, () => props.session.endpoint_profile_id],
  async () => {
    const id = props.session.endpoint_profile_id;
    // Asked even once the client is ready: the client lists only the models it
    // knows, and an endpoint behind a gateway serves many it does not.
    if (!id) catalogRead.value = true;
    if (!id || catalogFetched === id) return;
    catalogFetched = id;
    try {
      profileCatalog.value =
        (await request<{ models?: NativeModel[] }>(`/endpoint-profiles/${id}/models`)).models ?? [];
    } catch {
      // Staying silent is right: this only ever adds a control, and failing to add
      // one is the behaviour that already existed.
      profileCatalog.value = [];
    } finally {
      catalogRead.value = true;
    }
  },
  { immediate: true },
);

// An official account's catalog is the client's own list; an endpoint's replaces it.
/**
 * The endpoint models the profile offers: the ones chosen in it, named as the
 * endpoint names them, or all it serves when none were chosen. Read from the
 * profile as it is now, so choosing more reaches sessions already open.
 */
/** The endpoint's models under the IDs this client runs them by. */
const endpointCatalog = computed(() => {
  const prefix = activeProfile.value?.native_config
    ? undefined
    : agentClient(props.session.provider)?.endpointModelPrefix;
  return prefix ? profileCatalog.value.map(entry => ({ ...entry, id: prefix + entry.id })) : profileCatalog.value;
});
const offeredCatalog = computed(() => {
  const prefix = activeProfile.value?.native_config
    ? ""
    : (agentClient(props.session.provider)?.endpointModelPrefix ?? "");
  return offeredModels(
    endpointCatalog.value,
    (
      matchingProfiles.value.find(profile => profile.id === props.session.endpoint_profile_id) ?? activeProfile.value
    )?.models?.map(id => prefix + id),
  );
});
const models = computed(() =>
  mergeModels(
    view.value.models,
    activeProfile.value?.native_config ? [] : offeredCatalog.value,
    view.value.model ?? activeProfile.value?.model ?? undefined,
  ),
);
/** The window the server knows for the model in use (context-meter.ts weighs it against the client's). */
const modelContext = ref<KnownWindow>();
// A restored session can retain a model unlike the profile or catalog default.
const currentModel = computed(() =>
  sessionModel(
    view.value.model,
    view.value.ready,
    !!props.session.provider_session_id,
    activeProfile.value?.model ?? undefined,
    models.value,
  ),
);
watch(
  [
    currentModel,
    () => props.session.id,
    () => props.session.endpoint_profile_id,
    () => props.session.configuration_revision,
    () => view.value.restartedAt,
    running,
  ],
  async ([model, sessionId, profileId], [previousModel, previousSession, previousProfile], onCleanup) => {
    let stale = false;
    onCleanup(() => {
      stale = true;
    });
    // Asked again for the same model (a restart, a new configuration), the last
    // answer stands until the next one: cleared, the ring went away under the pointer.
    if (model !== previousModel || sessionId !== previousSession || profileId !== previousProfile)
      modelContext.value = undefined;
    if (!model) return;
    try {
      // The session's own endpoint as it started, and its environment.
      const info = await request<KnownWindow>(
        onMachineOf(
          props.session.id,
          `/models/context?model=${encodeURIComponent(model)}&session=${encodeURIComponent(props.session.id)}`,
        ),
      );
      if (!stale) modelContext.value = info;
    } catch {
      // An older backend: the client's own figure stands.
      if (!stale) modelContext.value = undefined;
    }
  },
  { immediate: true },
);
/** How the keys work here, as the message box's tooltip rather than a line under it. */
const keyHint = computed(() =>
  [
    t(
      view.value.turn === "running"
        ? steers.value
          ? "Enter steers · ⌥/Alt+Enter after this turn · Shift+Enter for a new line"
          : "Enter sends after this turn · Shift+Enter for a new line"
        : "Enter to send · Shift+Enter for a new line · Esc to dismiss or cancel",
    ),
    t(
      "Ctrl / ⌘ Enter also sends. Esc closes menus first; in the message box it cancels the active reply, not the session.",
    ),
  ].join("\n"),
);
/** What the client says of its context when it gives no window to measure it against, or no reading to measure. */
const usageText = computed(() => {
  const usage = view.value.usage;
  if (unreportedContext(usage)) return t("Context not reported");
  if (usage.context_window !== undefined) return "";
  if (usage.context_tokens !== undefined) return t("{count} context tokens", { count: usage.context_tokens });
  if (usage.input_tokens !== undefined) return t("{count} input tokens", { count: usage.input_tokens });
  return "";
});
const ringUsage = computed(() => measuredUsage(view.value.usage, modelContext.value, props.session.provider));
const currentModelEntry = computed(() => models.value.find(entry => entry.id === currentModel.value));
const canPickModel = computed(
  () =>
    canTuneModel.value &&
    models.value.length > 0 &&
    !isPreview.value &&
    !actionBusy.value &&
    !turnBusy.value &&
    view.value.ready &&
    running.value,
);
const manualEffort = computed(() => !!activeProfile.value && !activeProfile.value.native_config);
const effortChoices = computed(() => {
  const provider = props.session.provider;
  if (!canTuneModel.value || provider === "terminal") return [];
  // Once the client has published its models, the levels come from the model
  // actually in use: one that supports none gets no depth control at all.
  const entry = currentModelEntry.value;
  if (entry && (entry.efforts?.length || !manualEffort.value)) return entry.efforts ?? [];
  return modelEfforts(
    provider,
    activeProfile.value?.model ?? undefined,
    undefined,
    selectedEffort.value || activeProfile.value?.effort || undefined,
    manualEffort.value,
  );
});
/** The depth in effect, as the client reports it; "" is the default. */
const reportedEffort = computed(() => (view.value.effortDefault ? "" : (view.value.effort ?? selectedEffort.value)));
/**
 * Thinking depth applies in place, exactly like the model. Routing it through
 * the endpoint change would restart the bridge — and an official account refuses
 * a model or depth on that path at all, because those belong to its own client.
 *
 * It does not mark the pane busy: that would lock the slider under the hand
 * that is still moving it. What is on its way is kept in order instead.
 */
const effortCommit = createEffortCommit({
  send: effort => request(`${sessionPath(props.session.id)}/conversation/model`, json("POST", { effort })),
  current: () => reportedEffort.value,
  done: stop => {
    selectedEffort.value = stop;
  },
  failed: cause => {
    if (!mounted.value) return;
    error.value =
      cause === undefined
        ? t("The client has not confirmed the new thinking depth. The depth shown is the last one it reported.")
        : t("Thinking depth was not changed: {reason}", { reason: errorMessage(cause) });
  },
});
/** What the endpoint sets now: the session's snapshot has the session's own depth in its place. */
const endpointEffort = computed(
  () => matchingProfiles.value.find(profile => profile.id === props.session.endpoint_profile_id)?.effort ?? undefined,
);
const liveEffort = computed(() => effortCommit.wanted.value ?? reportedEffort.value);
watch(reportedEffort, () => effortCommit.changed());
watch(
  () => props.session.id,
  () => effortCommit.reset(),
);
onBeforeUnmount(() => effortCommit.reset());
/** A level let go on in the depth chip (ChatEffortChip): "" takes the session back to the default. */
function pickEffort(stop: string) {
  if (!canPickModel.value) return;
  error.value = "";
  effortCommit.pick(stop);
}
const endpointMenu = ref<InstanceType<typeof ChipMenu>>();
const modelMenu = ref<InstanceType<typeof ChatModelChip>>();
/** Permission changes preserve the thread. Codex applies them at the next turn. */
const permissionChoices = computed(() => view.value.permissionModes ?? []);
const livePermission = computed(() => view.value.permissionMode ?? "");
/**
 * On a phone the composer keeps one row: attach, approval, model, depth and
 * send, each opening one card above the composer (ChipMenu). The endpoint is
 * chosen in the model's card, where its models are. The branch chip stays in
 * the row too, so the top bar keeps to the title.
 */
const mobile = useMobile();
/** A touch-first device: its keyboard has no Shift+Enter, and Enter is how a
 * phone writes a paragraph. Judged by the pointer, not the width, so a tablet
 * counts and a narrow desktop window does not. */
const touchFirst = typeof window !== "undefined" && !!window.matchMedia?.("(pointer: coarse)").matches;
/** A mode picked in the approval chip (ChatPermissionChip). */
async function pickPermission(mode: string) {
  if (!canChangePermission.value || mode === livePermission.value) return;
  await runAction(async session => {
    const ack = await request<{ pending?: boolean }>(
      `${sessionPath(session)}/conversation/permission`,
      json("POST", { mode }),
    );
    if (props.session.provider === "codex" && turnBusy.value)
      notice.value = "The permission change applies to the next turn.";
    // Not running (stopped, or exited after a failed turn): the server keeps
    // the choice for the next start rather than refusing it.
    if (ack?.pending && props.session.id === session && mounted.value)
      notice.value = "This permission mode applies when the session next starts.";
  });
}
async function pickModel(id: string) {
  modelMenu.value?.close(true);
  if (!canPickModel.value || id === currentModel.value) return;
  // Pi names a model provider/id and refuses anything else outright; that is
  // said here, rather than read as an endpoint that only takes it at launch.
  if (props.session.provider === "pi" && !/^[^/]+\/./.test(id)) {
    error.value = t("Name a Pi model as provider/id.");
    return;
  }
  await runAction(async session => {
    // Only send a depth when one was actually chosen; otherwise the client
    // keeps whatever it is already using.
    await request(
      `${sessionPath(session)}/conversation/model`,
      json("POST", selectedEffort.value ? { model: id, effort: selectedEffort.value } : { model: id }),
    );
    // The client answers on the event stream, not in this response: a refusal
    // arrives moments later as an error. Some endpoints reject the availability
    // probe a live switch makes, and for those the only way onto that model is
    // to start with it — which is offered rather than done silently, because it
    // begins a new context.
    await new Promise(resolve => setTimeout(resolve, 2500));
    if (props.session.id === session && mounted.value && view.value.model !== id) launchFallback.value = id;
  });
}
/**
 * Timeline context menu.
 *
 * Clearing is /clear, so it only appears when this client advertises it:
 * Claude Code's own command, which the server carries out for Codex and Pi
 * by starting them a new conversation.
 */
const timelineMenu = ref<{ x: number; y: number; label: string; items: MaybeEntry[]; row: Element | null }>();
const clearAvailable = computed(() =>
  canClearContext({
    preview: isPreview.value,
    running: running.value,
    ready: view.value.ready,
    busy: turnBusy.value || actionBusy.value,
    connected: streamState.value === "connected",
    commands: view.value.commands,
  }),
);
/** What was right-clicked, a tool call or a message, then what is always there. */
function openTimelineMenu(event: MouseEvent) {
  if (isPreview.value || preserveNativeContextMenu(event, mobile.value)) return;
  const target = event.target as Element | null,
    timeline = event.currentTarget as HTMLElement;
  // An image keeps the browser's menu, which copies and saves it.
  if (!target || target.closest("img")) return;
  const row = target.closest("[data-tool-id], [data-message-id]");
  if (keepsSystemMenu(target, row ?? timeline, window.getSelection())) return;
  const at = openAt(event, timeline.contains(document.activeElement) ? (document.activeElement as HTMLElement) : null);
  if (!at) return;
  timelineMenu.value = { ...at, row, ...rowMenuOf(row) };
}
function rowMenuOf(row: Element | null): { label: string; items: MaybeEntry[] } {
  const message = row?.getAttribute("data-message-id"),
    toolId = row?.getAttribute("data-tool-id");
  if (toolId && row instanceof HTMLDetailsElement) {
    const tool = findTool(toolId),
      output = tool?.text || tool?.activity;
    return {
      label: tool ? toolName(tool.name) : t("Conversation actions"),
      items: [
        {
          id: "toggle",
          label: t(row.open ? "Collapse" : "Expand"),
          icon: "chevron",
          run: () => (row.open = !row.open),
        },
        {
          id: "copy-output",
          label: t("Copy output"),
          icon: "clipboard",
          off: !output && t("The client did not provide tool output."),
          copy: output ?? "",
        },
      ],
    };
  }
  const item = message ? view.value.items.find(entry => entry.type === "message" && entry.id === message) : undefined;
  return {
    label: t("Conversation actions"),
    items: [item?.type === "message" && { id: "copy", label: t("Copy message"), icon: "clipboard", copy: item.text }],
  };
}
function findTool(id: string) {
  for (const entry of view.value.items) {
    if (entry.type !== "tool") continue;
    if (entry.id === id) return entry;
    const nested = descendants(entry).find(child => child.tool.id === id);
    if (nested) return nested.tool;
  }
  return undefined;
}
const timelineItems = computed<MaybeEntry[]>(() => [
  ...(timelineMenu.value?.items ?? []),
  "-",
  { id: "latest", label: t("Latest message"), icon: "arrow", run: () => scrollToLatest(true) },
  { id: "search", label: t("Search conversation"), icon: "search", keys: findKey, run: () => openSearch() },
  {
    id: "refresh",
    label: t("Refresh conversation"),
    icon: "refresh",
    off: loading.value && t("Loading…"),
    run: () => load(),
  },
  "-",
  clearAvailable.value && {
    id: "clear",
    label: t("Clear context"),
    icon: "trash",
    danger: true,
    off: actionBusy.value && t("Another action on it is still running."),
    title: t("Starts a new conversation: the transcript and the client's context are dropped together."),
    run: clearContext,
  },
]);
watch(timelineMenu, (now, before) => {
  before?.row?.removeAttribute("data-menu-open");
  now?.row?.setAttribute("data-menu-open", "");
});
/** Sends the client's own /clear rather than wiping the view locally: the
 * transcript and the client's context have to go together, and only the client
 * can drop its own. */
async function clearContext() {
  if (!clearAvailable.value) return;
  const messageId = randomId();
  await runAction(async id => {
    await request(`${sessionPath(id)}/conversation/message`, json("POST", { id: messageId, content: "/clear" }));
  });
}
/** A model the live switch could not reach, offered as a launch choice. */
const launchFallback = ref("");
const launchFallbackName = computed(
  () => models.value.find(entry => entry.id === launchFallback.value)?.name ?? launchFallback.value,
);
async function applyModelAtLaunch() {
  const model = launchFallback.value;
  if (!model || !canConfigure.value) return;
  await runAction(async id => {
    const payload = sessionConfigurationPayload(
      props.session,
      props.profiles,
      selectedProfile.value || null,
      true,
      {
        mode: mode.value,
        ready: view.value.ready,
        busy: view.value.turn === "running",
        awaitingApproval: view.value.awaitingApproval,
      },
      { model, effort: selectedEffort.value },
    );
    await request<Session>(`${sessionPath(id)}/configuration`, json("PATCH", payload));
    if (props.session.id === id && mounted.value) {
      launchFallback.value = "";
      notice.value =
        "Endpoint changed. The next message starts a new native context and takes the conversation so far with it.";
      emit("changed");
      await load();
    }
  });
}
/**
 * Ways to begin, for a conversation that has none yet.
 *
 * Each only fills the composer: what is sent is still the user's to read and
 * change first. Focusing the box is also what wakes the client, so choosing
 * one starts it the same way clicking into the box would.
 */
const STARTERS = [
  {
    icon: "folder",
    title: "Map out this project",
    note: "Structure, entry points and how the pieces fit",
    prompt: "Give me a tour of this project: its structure, entry points and how the main pieces fit together.",
  },
  {
    icon: "git",
    title: "Review my changes",
    note: "What changed, and what looks risky",
    prompt: "Review the uncommitted changes in this workspace and point out anything risky.",
  },
  {
    icon: "search",
    title: "Hunt for bugs",
    note: "Likely bugs and unhandled edge cases",
    prompt: "Look through the code for likely bugs or unhandled edge cases, and list the most important ones first.",
  },
  {
    icon: "check",
    title: "Add tests",
    note: "Find weak coverage and propose tests",
    prompt: "Find an important piece of code with weak test coverage and propose tests for it.",
  },
] as const;
// Hidden once there is a draft: choosing one replaces the composer's text, and
// that text may be a handed-over conversation.
const startersAvailable = computed(
  () => supported.value && structuredSession.value && !draft.value.pending && !draft.value.text.trim(),
);
function useStarter(prompt: string) {
  if (!startersAvailable.value) return;
  draft.value.text = t(prompt);
  void nextTick(focusComposerEnd);
}
/** Who wrote a reply: this session's client, or the one a carried-over reply came from. */
const authorOf = (item: { provider?: string }) => (item.provider ?? props.session.provider) as ProviderKind;
// A switch and a handoff have different effects even when the destination is identical.
const brainHandoff = ref<BrainHandoffStatus>();
let brainStatusRequest = 0;
async function refreshBrainHandoff() {
  if (!orchestrator || isPreview.value) return;
  const id = props.session.id,
    own = ++brainStatusRequest;
  try {
    const status = await loadBrainHandoff(id);
    if (own === brainStatusRequest && props.session.id === id) brainHandoff.value = status;
  } catch {
    // Keep a pending action visible through transient disconnects.
  }
}
const inPlace = computed(() => !!orchestrator && !!brainHandoff.value?.switch_supported);
const canSwitchBrain = computed(
  () =>
    inPlace.value &&
    canHandOff(brainHandoff.value) &&
    !isPreview.value &&
    !view.value.awaitingApproval &&
    !loading.value &&
    !actionBusy.value &&
    !draft.value.pending,
);
const endpointConfigurable = computed(() => (inPlace.value ? canSwitchBrain.value : canConfigure.value));
const handoffChoices = computed(() => {
  if (
    orchestrator &&
    (!brainHandoff.value || !canHandOff(brainHandoff.value) || (inPlace.value && !canSwitchBrain.value))
  )
    return [];
  const profiles = endpointMenuProfiles.value ?? props.profiles;
  return handoffChoicesFor(props.session.provider, orchestrator ? profiles.filter(profileUsable) : profiles, t);
});
const switchTarget = ref<HandoffChoice>();
async function confirmSwitch() {
  const choice = switchTarget.value;
  if (!choice || !canSwitchBrain.value) return;
  await runAction(async id => {
    const result = await switchBrain(props.session, choice);
    if (props.session.id !== id) return;
    switchTarget.value = undefined;
    if (result.error) error.value = result.error;
    emit("changed");
    await refreshBrainHandoff();
  });
}
async function cancelPendingSwitch() {
  await runAction(async id => {
    await cancelBrainSwitch(id);
    await refreshBrainHandoff();
    emit("changed");
  });
}
async function openSuccessor() {
  const id = brainHandoff.value?.handed_off_to;
  if (!id) return;
  await runAction(async () => {
    const successor = await request<Session>(sessionPath(id));
    if (orchestrator?.openBrain) orchestrator.openBrain(successor);
    else emit("openSession", successor);
  });
}
async function cancelPendingHandoff() {
  await runAction(async () => {
    await cancelBrainHandoff(props.session.id);
    await refreshBrainHandoff();
  });
}
const handoffTarget = ref<HandoffChoice>();
function pickHandoff(choice: HandoffChoice) {
  endpointMenu.value?.close(true);
  modelMenu.value?.close();
  if (isPreview.value) return;
  handoffTarget.value = undefined;
  switchTarget.value = undefined;
  if (canSwitchBrain.value) switchTarget.value = choice;
  else if (!inPlace.value) handoffTarget.value = choice;
}
async function confirmHandoff() {
  const choice = handoffTarget.value,
    source = props.session;
  if (!choice || actionBusy.value) return;
  if (orchestrator) {
    await runAction(async () => {
      const result = await handBrainOff(source.id, choice);
      handoffTarget.value = undefined;
      emit("changed");
      if (result.handoff === "done") {
        await refreshBrainHandoff();
        orchestrator.openBrain?.(result.session);
      } else await refreshBrainHandoff();
    });
    return;
  }
  await runAction(async () => {
    const created = await request<Session>(
      `${workspacePath(choice.workspaceId ?? source.workspace_id)}/sessions`,
      json("POST", {
        title: handoffTitle(source.title, choice, t),
        provider: choice.provider,
        endpoint_profile_id: choice.profileId,
        interaction_mode: "structured",
        handoff_source_id: source.id,
      }),
    );
    handoffTarget.value = undefined;
    handoffArrivals.add(created.id);
    emit("changed");
    emit("openSession", created);
  });
}
/**
 * The branch this session works on, and moving it to another.
 *
 * Each session has a checkout: the workspace directory, or a git worktree of
 * the same repository beside it. Choosing a branch moves this session -- and
 * only this one -- into that branch's worktree, made if it does not exist.
 * The client restarts there in a new native context, as with an endpoint
 * change; earlier messages stay on screen. Switching every session's branch
 * at once is the Git pane's job, which the menu links to.
 *
 * The workspace directory's branch is the one the shell polls, not what the
 * pane read when it opened: switched from the status bar, the chip follows,
 * and the list of branches is read again each time the menu opens.
 */
const repoState = ref<{ current?: string | null; branches: string[] }>();
const branchMenu = ref<InstanceType<typeof ChatBranchChip>>(),
  branchConfirm = ref("");
const repoAsked = ref(false);
/** The chips are drawn once, where they will stay: the branch comes first in the
 * row, and only its answer says whether there is one. No longer than this. */
const CHIPS_WAIT = 5000;
const chipsWaited = ref(false);
const chipsHeld = computed(
  () =>
    mounted.value && !isPreview.value && !chipsWaited.value && (loading.value || !(repoAsked.value || orchestrator)),
);
/**
 * How wide the model, the speed and the depth are is known once the client is up
 * and the endpoint has said its models; whether there is an approval, too. Until
 * then a mark stands where they will be, so that none is drawn and then pushed
 * aside. Drawn once, they stay: a client started later does not take them away.
 */
const speedChip = ref<InstanceType<typeof CodexSpeed>>();
const chipsDrawn = ref(false);
const chipsPending = computed(
  () =>
    mounted.value &&
    !isPreview.value &&
    !chipsDrawn.value &&
    (booting.value ||
      (!chipsWaited.value &&
        (loading.value || !catalogRead.value || (props.session.provider === "codex" && !speedChip.value?.known)))),
);
watch(
  () => mounted.value && !chipsHeld.value && !chipsPending.value,
  drawn => {
    if (drawn) chipsDrawn.value = true;
  },
);
let chipsTimer: ReturnType<typeof setTimeout> | undefined;
onMounted(() => {
  chipsTimer = setTimeout(() => (chipsWaited.value = true), CHIPS_WAIT);
});
onBeforeUnmount(() => clearTimeout(chipsTimer));
async function loadRepo() {
  if (orchestrator) return;
  try {
    repoState.value = await request(`${workspacePath(props.session.workspace_id)}/git/branches`);
  } catch {
    repoState.value = undefined;
  } finally {
    repoAsked.value = true;
  }
}
// After mount, never while rendering: a pane that is only drawn -- a preview,
// a server render -- asks nothing of the host.
onMounted(() => {
  if (!isPreview.value) void loadRepo();
});
watch(
  () => props.session.workspace_id,
  () => {
    repoState.value = undefined;
    if (mounted.value && !isPreview.value) void loadRepo();
  },
);
const workspaceGit = inject(WORKSPACE_GIT, null);
const directoryBranch = computed(
  () => workspaceGit?.branch(props.session.workspace_id) ?? repoState.value?.current ?? undefined,
);
const sessionBranch = computed(() =>
  props.session.checkout_path ? (props.session.checkout_branch ?? undefined) : directoryBranch.value,
);
function openWorkspaceGit() {
  branchMenu.value?.close(true);
  workspaceGit?.openGit(props.session.workspace_id);
}
const branchChoices = computed(() => repoState.value?.branches ?? []);
function pickBranch(name: string) {
  name = name.trim();
  branchMenu.value?.close(true);
  if (!name || name === sessionBranch.value || actionBusy.value) return;
  // Moving starts a new native context; with nothing said yet there is nothing to lose.
  if (view.value.items.some(item => item.type === "message")) branchConfirm.value = name;
  else void moveToBranch(name);
}
/** An isolated task's base: the branch it started from and goes back to. Finishing it is the review dialog's. */
const isolatedBase = computed(() => props.session.checkout_base ?? undefined);
const reviewing = ref(false);
function taskDone() {
  reviewing.value = false;
  emit("changed");
}
async function moveToBranch(branch: string) {
  branchConfirm.value = "";
  await runAction(async id => {
    await request<Session>(
      `${sessionPath(id)}/checkout`,
      json("POST", { branch, create: !branchChoices.value.includes(branch) }),
    );
    branchMenu.value?.clearTarget();
    if (props.session.id === id && mounted.value) {
      emit("changed");
      void loadRepo();
    }
  });
}
function pickEndpoint(id: string) {
  if (inPlace.value) {
    const profile = endpointChoices.value.find(p => p.id === id);
    if (profile && profileUsable(profile) && id !== props.session.endpoint_profile_id)
      pickHandoff({ provider: profile.provider, profileId: id, name: profile.name, note: "" });
    return;
  }
  if (!canConfigure.value) return;
  selectedProfile.value = id;
  chooseEndpoint();
  endpointMenu.value?.close(true);
  modelMenu.value?.close();
}
/** A busy brain can queue a change. An ordinary chat can open a new session. */
const canOpenEndpoint = computed(
  () => !isPreview.value && (endpointConfigurable.value || handoffChoices.value.length > 0),
);
const canChangePermission = computed(
  () =>
    canConfigure.value ||
    (!isPreview.value &&
      props.session.provider === "codex" &&
      capabilities.sessionConfiguration === true &&
      !loading.value &&
      !actionBusy.value &&
      running.value &&
      view.value.ready),
);
const canConfigure = computed(
  () =>
    !isPreview.value &&
    capabilities.sessionConfiguration === true &&
    !loading.value &&
    !actionBusy.value &&
    !turnBusy.value &&
    (["stopped", "failed"].includes(props.session.status) ||
      (mode.value === "structured" && running.value && view.value.ready)),
);
/**
 * The client is on its way up: a start was asked for, or the process is running
 * but has not finished its handshake. Its model list, permissions and commands
 * all arrive with that handshake, so until then the composer says it is
 * starting instead of looking half-built.
 */
const structuredSession = computed(
  () => mode.value === "structured" || (mode.value === undefined && props.session.interaction_mode === "structured"),
);
// Not while a message is on its way: a disabled field drops the focus, and the words typed next with it.
const composerDisabled = computed(() => !supported.value || !structuredSession.value);
const referenceRequests = orchestrator?.referenceRequests;
if (referenceRequests) {
  watch(
    [referenceRequests, referenceEditor, composerDisabled, composing],
    ([requests, editor, disabled, active]) => {
      if (!requests.length || !editor || disabled || active) return;
      referenceRequests.value = [];
      for (const reference of requests) insertReference(reference);
    },
    { flush: "post" },
  );
}
const booting = computed(
  () =>
    !isPreview.value &&
    supported.value &&
    structuredSession.value &&
    !view.value.ready &&
    !error.value &&
    (!!(entry.value as { pending?: unknown }).pending ||
      running.value ||
      (loading.value && ["starting", "running", "waiting"].includes(props.session.status))),
);
const composerPlaceholder = computed(() =>
  booting.value
    ? t("{provider} is starting — you can already type…", { provider: providerLabel(props.session.provider) })
    : view.value.turn === "running"
      ? steers.value
        ? t(mobile.value ? "Steer the agent…" : "Agent is working — Enter steers it, ⌥/Alt+Enter queues for after")
        : t("Agent is working — what you send goes after this turn")
      : orchestrator
        ? t("Tell the super agent… a new requirement, a change of priority, a question about a ticket")
        : mobile.value
          ? t("Message {provider}…", { provider: providerLabel(props.session.provider) })
          : t("Ask your agent to build, explore, or fix something…"),
);
const statusLabel = computed(() =>
  chatStatusLabel({
    preview: isPreview.value,
    booting: booting.value,
    loading: loading.value,
    awaitingApproval: view.value.awaitingApproval,
    working: view.value.turn === "running",
    disconnected: streamState.value === "error" || streamState.value === "disconnected",
    structured: mode.value === "structured",
  }),
);
let generation = 0,
  readController: AbortController | undefined,
  stream: ReturnType<typeof createSessionStream> | undefined,
  stopBatch = () => {};

// Whether the view keeps following the newest output (scroll-follow.ts): a
// person scrolling up stops it at once, coming back near the bottom resumes it.
let lastScrollTop = 0,
  personAt = -Infinity,
  heading: Heading | undefined,
  pointerHeld: AbortController | undefined;
const bottomGap = (el: HTMLElement) => el.scrollHeight - el.scrollTop - el.clientHeight;
/** The person's hand is on the view, heading `way` if their input says. */
function byPerson(way?: Heading) {
  personAt = performance.now();
  heading = way;
  const el = viewport.value;
  if (!el) return;
  // Decided before the scroll it causes lands, so a reply streaming in cannot
  // pull the view back down in between. Already at an end, no scroll will come.
  if (way === "up" && el.scrollTop > 0) stopFollowing();
  if (way === "down" && !followBottom.value && bottomGap(el) <= 1) followBottom.value = true;
}
function atBottom() {
  const el = viewport.value;
  if (!el) {
    followBottom.value = true;
    return;
  }
  measureOverflow(el);
  const moved = el.scrollTop - lastScrollTop,
    now = performance.now(),
    person = !!pointerHeld || now - personAt < PERSON_WINDOW_MS;
  lastScrollTop = el.scrollTop;
  // A flick coasts on long after the finger left: a scroll carries on as theirs.
  if (person && moved && !followBottom.value) personAt = now;
  const follows = followsAfterScroll({
    following: followBottom.value,
    moved,
    byPerson: person,
    heading,
    gap: bottomGap(el),
  });
  if (follows) followBottom.value = true;
  else if (followBottom.value) stopFollowing();
}
// The virtualizer keeps correcting a scroll to the last row for seconds while
// rows grow (its private scrollState); a person turning away ends that too, or
// a streaming reply pulls the view back down under the wheel.
function stopFollowing() {
  followBottom.value = false;
  const list = windowed() as unknown as { scrollState?: unknown } | undefined;
  if (list) list.scrollState = null;
}
function timelineWheel(event: WheelEvent) {
  // A pinch does nothing and a sideways wheel scrolls a wide block: neither moves the view.
  if (event.deltaY && !event.ctrlKey) byPerson(event.deltaY < 0 ? "up" : "down");
}
let touchY: number | undefined;
function timelineTouchStart(event: TouchEvent) {
  byPerson();
  touchY = event.touches[0]?.clientY;
}
function timelineTouchMove(event: TouchEvent) {
  // Two fingers are a pinch, which does nothing; the one left down after it starts afresh.
  const y = event.touches.length === 1 ? event.touches[0]!.clientY : undefined;
  if (y === undefined || touchY === undefined) touchY = y;
  if (y === undefined || touchY === undefined || Math.abs(y - touchY) <= 4) return;
  byPerson(y > touchY ? "up" : "down");
  touchY = y;
}
function timelineKeydown(event: KeyboardEvent) {
  const way = keyHeading(event);
  // Space on a control in the conversation presses it.
  if (way && (event.key !== " " || event.target === viewport.value)) byPerson(way);
}
/** A mouse held down may be dragging the scrollbar, for as long as it likes and either way. */
function timelinePointerDown(event: PointerEvent) {
  byPerson();
  if (event.pointerType === "touch") return;
  pointerHeld?.abort();
  const held = (pointerHeld = new AbortController());
  const release = () => {
    held.abort();
    if (pointerHeld === held) pointerHeld = undefined;
  };
  const options = { signal: held.signal, capture: true, passive: true };
  for (const type of ["pointerup", "pointercancel"]) window.addEventListener(type, release, options);
  // Letting go of a scrollbar may send no pointerup: the next move says the button is up.
  window.addEventListener("pointermove", move => !move.buttons && release(), options);
}
onBeforeUnmount(() => pointerHeld?.abort());
/** Whether the person is selecting text in the conversation: following new output would pull it away. */
function selectingInTimeline(el: HTMLElement) {
  const selection = window.getSelection();
  return !!selection && !selection.isCollapsed && !!selection.anchorNode && el.contains(selection.anchorNode);
}
// Asked once a frame while a reply streams: the selection is only looked at,
// never turned into text, which cost half the frame on a long conversation.
async function scrollToLatest(force = false) {
  await nextTick();
  const el = viewport.value;
  if (!el || !(force || followBottom.value) || (!force && selectingInTimeline(el))) return;
  // The virtualizer goes to the last row and keeps correcting as the rows it
  // brings in are measured; what follows the rows (the working line) is below.
  const count = rows.value.rows.length;
  if (count) windowed()?.scrollToIndex(count - 1, { align: "end" });
  el.scrollTop = el.scrollHeight;
  // Ours, not the person's: the next scroll is measured from here.
  lastScrollTop = el.scrollTop;
  followBottom.value = true;
}
/** What the conversation has is no longer on its way, wherever that was shown. */
function acknowledge(arrived: readonly ChatEvent[], whole = false) {
  acknowledgeDraft(draft.value, arrived, whole);
  forgetArrived(arrived);
}
/** A queued message can be in the conversation as well, when the server took it and then refused, or another tab sent it. */
function forgetArrived(arrived: readonly ChatEvent[]) {
  if (isPreview.value || !messageQueue.get(props.session.id).length) return;
  messageQueue.arrived(
    props.session.id,
    new Set(arrived.flatMap(event => (event.type === "message" && event.role === "user" ? [event.id] : []))),
  );
}
let settling = false;
/**
 * Asks the server, by id, after the messages that may have been sent and that
 * the page just read does not show. What it has is settled, and what it turned
 * down goes back to the person; the rest stays as it is, for it may still be
 * on its way. Only ever reads.
 */
async function settleUncertain() {
  const target = draft.value,
    id = props.session.id,
    own = generation;
  if (settling || isPreview.value) return;
  const ids = unsettledMessages(target);
  if (!ids.length) return;
  settling = true;
  const current = () => mounted.value && own === generation && props.session.id === id;
  try {
    for (const messageId of ids) {
      const found = parseFound(await request<unknown>(`${sessionPath(id)}/conversation/message/${messageId}`));
      if (!current()) break;
      const stage = stageOf(target, messageId);
      // Being sent again, or settled, since it was asked after.
      if (stage !== "unknown" && stage !== "aside") continue;
      if (found.state === "arrived") arrivedAfterAll(id, target, messageId, found);
      else if (found.state === "closed" && stage === "unknown") await turnedDown(id, target, messageId, found.reason);
    }
  } catch {
    // Still uncertain, and says so; the next read of the conversation asks again.
  } finally {
    settling = false;
  }
  // Another read of the conversation meanwhile found this one busy.
  if (mounted.value && own !== generation) void settleUncertain();
}
const speedRefresh = ref(0);
function updateSnapshot(raw: unknown) {
  speedRefresh.value++;
  const snapshot = parseConversationSnapshot(raw);
  // A resumed greeting carries only what follows the view's last event.
  const bounded = pruneChatEvents(
    snapshot.after === undefined ? snapshot.events : appendChatEvents(events.value, snapshot.events),
  );
  readOf.value = props.session.id;
  mode.value = snapshot.mode;
  running.value = snapshot.running;
  truncated.value = !!snapshot.truncated || bounded.truncated;
  events.value = bounded.events;
  // A latest page says where older history begins; a resumed greeting keeps the cursor the view had.
  if (snapshot.after === undefined) older.value = snapshot.older;
  if (bounded.dropped !== undefined) older.value = Math.max(older.value ?? 0, bounded.dropped + 1);
  acknowledge(snapshot.events, snapshot.after === undefined);
  caughtUp.value = true;
  // Read anew, it may be found out after all.
  if (recipientLost.value?.why === "failed") recipientLost.value = undefined;
  void settleUncertain();
  if (!snapshot.running) approvalAnswers.clear();
  for (const event of snapshot.events) if (event.type === "approval_resolved") approvalAnswers.clear(event.id);
  void scrollToLatest();
}
function attach(id: string, own: number) {
  stream?.dispose();
  const current = () => mounted.value && own === generation && props.session.id === id;
  // A reply streams dozens of pieces a second: they are applied once a frame,
  // in order, so the view is rebuilt once a frame rather than once a piece.
  const batch = createFrameBatch<ChatEvent>(messages => {
    if (!current()) return;
    const bounded = pruneChatEvents(appendChatEvents(events.value, messages));
    events.value = bounded.events;
    truncated.value ||= bounded.truncated;
    if (bounded.dropped !== undefined) older.value = Math.max(older.value ?? 0, bounded.dropped + 1);
    acknowledgeDraft(draft.value, events.value);
    forgetArrived(messages);
    for (const message of messages) {
      if (message.type === "ready") {
        running.value = true;
        emit("changed");
      }
      if (message.type === "exit") {
        running.value = false;
        emit("changed");
      }
      if (message.type === "error") effortCommit.refused(message.message);
      if (message.type === "error" && brainHandoff.value?.switch_pending) void refreshBrainHandoff();
      if (message.type === "approval_resolved") approvalAnswers.clear(message.id);
      if (message.type === "configuration" || message.type === "exit") approvalAnswers.clear();
      // Whether a restart is waiting, or would change anything, moves with
      // the client's life and its turns.
      if (movesRestartStatus(message)) void refreshRestart();
      // A turn starting is also worth reporting: the session takes its name from
      // the message that opened it, and the sidebar is where that name is read.
      if (message.type === "turn") emit("changed");
      if (["turn", "ready", "settings", "error", "exit"].includes(message.type)) speedRefresh.value++;
    }
    void scrollToLatest();
  });
  stopBatch = () => batch.clear();
  stream = createSessionStream({
    createSocket: url => new WebSocket(url),
    // A dropped view re-attaches on its own; the server greets every socket
    // with everything after the last event the view holds, so nothing missed
    // meanwhile is lost and nothing it already has is sent again.
    reconnect: true,
    hidden: () => document.hidden,
    onState: (state, detail) => {
      if (current()) {
        streamState.value = state;
        streamNotice.value = detail;
        if (state !== "connected") caughtUp.value = false;
      }
    },
    onMessage: raw => {
      if (!current() || typeof raw !== "string") return;
      if (new TextEncoder().encode(raw).byteLength > 16 * 1024 * 1024) throw Error("Invalid conversation response.");
      const message: unknown = JSON.parse(raw);
      // A snapshot replaces or extends what the queue builds on: what is
      // waiting goes first, so nothing is applied out of order.
      if (message && typeof message === "object" && (message as { type?: string }).type === "snapshot") {
        batch.flush();
        updateSnapshot(message);
        if (orchestrator && brainHandoff.value?.switch_pending) {
          emit("changed");
          void refreshBrainHandoff();
        }
        return;
      }
      if (message && typeof message === "object" && (message as { type?: string }).type === "codex_speed_changed") {
        speedRefresh.value++;
        return;
      }
      if (message && typeof message === "object" && (message as { type?: string }).type === "session_renamed") {
        emit("changed");
        return;
      }
      if (!isChatEvent(message)) throw Error("Invalid conversation response.");
      batch.push(message);
    },
  });
  const url = new URL(routedUrl(`/api${sessionPath(id)}/chat/ws`), window.location.href);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  stream.connect(() => {
    const after = lastChatSeq(events.value);
    if (after === undefined) url.searchParams.delete("after");
    else url.searchParams.set("after", String(after));
    return url.href;
  });
}
async function load(consumeOpenIntent = false) {
  const id = props.session.id,
    own = ++generation;
  readController?.abort();
  stream?.dispose();
  stopBatch();
  readController = new AbortController();
  if (!mounted.value || !supported.value) {
    loading.value = false;
    return;
  }
  if (props.previewSnapshot) {
    updateSnapshot(props.previewSnapshot);
    loading.value = false;
    streamState.value = "connected";
    streamNotice.value = "";
    error.value = "";
    return;
  }
  // A conversation shown before is shown again at once, and its socket
  // resumes after the last event it holds: what happened meanwhile, and the
  // session's state now, arrive in that greeting. No empty pane in between.
  const cached = conversationCache.get(id);
  if (cached) {
    readOf.value = id;
    events.value = cached.events;
    mode.value = cached.mode;
    running.value = cached.running;
    truncated.value = cached.truncated;
    older.value = cached.older;
    void scrollToLatest(true);
  }
  loading.value = !cached;
  error.value = "";
  streamNotice.value = "";
  streamState.value = "connecting";
  try {
    // ensure only consumes the parent shell's explicit open intent. A normal
    // stopped-session remount has no permission to start a process.
    if (consumeOpenIntent) {
      await sessionConnections.ensure(props.session);
      if (own !== generation) return;
      emit("changed");
    }
    if (cached) {
      attach(id, own);
      return;
    }
    const snapshot = await request<unknown>(`${sessionPath(id)}/conversation`, { signal: readController.signal });
    if (!mounted.value || own !== generation || props.session.id !== id) return;
    updateSnapshot(snapshot);
    // A legacy PTY session is rendered in this shell but its terminal stream
    // belongs to NativeSessionPane. Do not attach the structured socket or
    // turn a view mount into a start request; the user must explicitly enable
    // conversation mode first.
    if (mode.value === "structured") attach(id, own);
    else streamState.value = "disconnected";
  } catch (cause) {
    if (own === generation && mounted.value && !(cause instanceof Error && cause.name === "AbortError")) {
      error.value = t(errorMessage(cause));
      streamState.value = "error";
    }
  } finally {
    if (own === generation) loading.value = false;
  }
}
watch(
  [
    () => props.session.id,
    () => props.session.interaction_mode,
    () => props.session.configuration_revision,
    () => entry.value.epoch,
    () => props.previewSnapshot,
    mounted,
    supported,
  ],
  () => {
    approvalAnswers.clear();
    wakeAttempted = "";
    launchFallback.value = "";
    handoffTarget.value = undefined;
    switchTarget.value = undefined;
    brainHandoff.value = undefined;
    void refreshBrainHandoff();
    readOf.value = "";
    mode.value = undefined;
    events.value = [];
    older.value = undefined;
    endpointConfirm.value = false;
    confirmEnd.value = false;
    approvalBusy.value = "";
    actionBusy.value = false;
    notice.value = "";
    selectedProfile.value = props.session.endpoint_profile_id ?? "";
    followBottom.value = true;
    void load(props.consumeOpenIntent !== false && props.session.interaction_mode === "structured");
  },
);
watch(
  () => props.session.endpoint_profile_id,
  id => {
    if (!endpointConfirm.value) selectedProfile.value = id ?? "";
  },
);
// What this view shows is kept for when it is shown again (conversation-cache.ts).
// A handoff waiting for the turn happens when it ends.
watch([running, () => view.value.turn], () => {
  if (brainHandoff.value?.pending || brainHandoff.value?.switch_pending) void refreshBrainHandoff();
});
watch([events, mode, running, truncated, older], () => {
  if (!isPreview.value)
    conversationCache.remember(props.session.id, {
      events: events.value,
      mode: mode.value,
      running: running.value,
      truncated: truncated.value,
      older: older.value,
    });
});
onMounted(() => {
  mounted.value = true;
  if (!handoffArrivals.delete(props.session.id)) return;
  void nextTick(focusComposerEnd);
});
/**
 * Coming back to the page re-reads the conversation and re-attaches a view
 * that dropped meanwhile, or that may only look attached after a long absence.
 * `load()` without an open intent never starts a process or resends anything.
 */
let stopPageReturn = () => {};
/** The same when the machine a session is on comes back; its sockets from before are not to be trusted. */
const returns = inject(REMOTE_RETURNS, undefined);
watch(
  () => returns?.value,
  () => pageReturned(true),
);
function pageReturned(stale: boolean) {
  if (mounted.value) {
    void refreshRestart();
    void refreshBrainHandoff();
  }
  if (!mounted.value || isPreview.value || loading.value || actionBusy.value || mode.value !== "structured") return;
  // A view that gave up re-reads the conversation; a live or retrying one is
  // woken, which replaces a stale socket and probes one that looks open.
  if (streamState.value === "disconnected" || streamState.value === "error") void load();
  else stream?.wake(stale);
}
onMounted(() => {
  stopPageReturn = onPageReturn(pageReturned);
});
onBeforeUnmount(() => {
  stopPageReturn();
  mounted.value = false;
  generation++;
  readController?.abort();
  stream?.dispose();
  stopBatch();
});

/** Focusing the composer is an intent to use this session, unlike restoring a
 * layout. Waking here is what makes the model list and the client's own
 * commands available before the first message rather than after it: both are
 * announced at startup, and starting sends no prompt, so nothing is spent. */
let wakeAttempted = "";
const HELD_WAKE =
  "Dispatch is paused, so this session was not started on its own. Start it yourself, or resume dispatch.";
async function wake() {
  if (isPreview.value || !supported.value || running.value || loading.value) return;
  if (props.session.interaction_mode !== "structured" && mode.value !== "structured") return;
  const id = props.session.id;
  if (wakeAttempted === id || sessionConnections.get(id).pending) return;
  wakeAttempted = id;
  // Implied, not asked for: while dispatch is paused the server keeps a super
  // agent or worker stopped, and the pane says why instead of starting it.
  sessionConnections.requestOpen(id, { automatic: true });
  await load(true);
  if (props.session.id === id && sessionConnections.get(id).held) {
    notice.value = HELD_WAKE;
    // Focusing again asks again, so resuming dispatch is all it takes.
    wakeAttempted = "";
  }
}
/**
 * A message written while the agent works has three ways out, in order of
 * how often each is wanted:
 * - steer (Enter): into the running turn, read at its next step;
 * - queue (⌥/Alt+Enter): after the turn, as a turn of its own;
 * - interrupt and send: stop the turn and send it now.
 * Steering a turn that has just ended is simply sending; one the client
 * cannot take is queued rather than lost. See message-queue.ts for the queue.
 */
const queued = computed(() => messageQueue.get(props.session.id));
/** A message a supervising agent queued; `held` says why it waits (dispatch paused). */
const agentQueued = ref<{ id: string; text: string; held?: string } | null>(null);
watch(
  () => [props.session.id, mode.value, isPreview.value] as const,
  ([id, currentMode, preview], _, onCleanup) => {
    agentQueued.value = null;
    if (currentMode !== "structured" || preview) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const pending = await request<{ id: string; text: string; held?: string } | null>(
          `${sessionPath(id)}/conversation/agent-queue`,
        );
        if (active) agentQueued.value = pending;
      } catch {
        // The next read can recover from a disconnected server.
      } finally {
        if (active) timer = setTimeout(refresh, 2000);
      }
    }
    void refresh();
    onCleanup(() => {
      active = false;
      clearTimeout(timer);
    });
  },
  { immediate: true },
);
const canQueue = computed(
  () =>
    !isPreview.value &&
    supported.value &&
    mode.value === "structured" &&
    view.value.turn === "running" &&
    !uploading.value &&
    canSendMessage(draft.value.text, attachments.value),
);
/** The draft as a waiting message, taken out of the composer. */
function takeDraft(): QueuedMessage {
  const target = draft.value,
    item: QueuedMessage = {
      id: randomId(),
      text: target.text,
      targetRef: composerTarget.value?.ref,
      ...sentUnder(props.session),
      ...(target.attachments?.length ? { attachments: target.attachments } : {}),
      ...(target.references?.length ? { references: target.references } : {}),
    };
  target.text = "";
  target.references = undefined;
  target.attachments = [];
  forgetFailed(target);
  return item;
}
function queueDraft() {
  if (!canQueue.value) return;
  messageQueue.push(props.session.id, takeDraft());
}
const steering = ref(false);
/**
 * Sends `item` into the running turn. Refused, it goes back to the queue, at
 * the end of it for one just written. One that may have arrived does not: it
 * stays in the conversation under its own id, for the person to decide, and
 * comes by here again when they retry it.
 */
async function steer(item: QueuedMessage, justWritten = false) {
  const id = props.session.id,
    target = draft.value,
    // Already composed: any attachments are named in it.
    content = queuedContent(item, !!orchestrator),
    mentions = composerMentions(item.references);
  const requeue = (message: QueuedMessage, held?: HeldMessage) =>
    justWritten ? messageQueue.push(id, { ...message, held }) : messageQueue.putBack(id, message, held);
  const again = stageOf(target, item.id) === "unknown";
  if (!again) {
    if (steering.value) return requeue(item);
    if (movedSince(item, props.session)) return requeue(item, refusedFor(MOVED_ON));
  }
  steering.value = true;
  error.value = "";
  const message: SentMessage = { id: item.id, content, state: "sending", ...(mentions.length ? { mentions } : {}) };
  if (again) step(target, item.id, "retry");
  else keepSent(target, { ...message, request: { item, after: lastChatSeq(events.value) ?? 0 } });
  showSent();
  try {
    const receipt = await request<RoutingReceipt>(
      `${sessionPath(id)}/conversation/steer`,
      json("POST", {
        id: item.id,
        content,
        configuration_revision: item.configurationRevision ?? 0,
        ...(mentions.length ? { mentions } : {}),
        target_ref: item.targetRef,
      }),
    );
    if (receipt.delivery === "closed") return await closedBy(id, target, item.id, receipt.reason);
    // The conversation's own event takes over; it may have come first, and taken this off already.
    const shown = target.sent?.some(sent => sent.id === item.id);
    if (orchestrator || !shown) forgetSent(target, item.id);
    else keepSent(target, { ...message, state: "accepted" });
  } catch (cause) {
    const reason = errorMessage(cause),
      held = heldFor(cause),
      stage = step(target, item.id, deliveryUncertain(cause) ? "lost" : "refused", { reason });
    if (refusedAsMoved(reason)) sessionMoved(id);
    // It may have arrived, or its event came all the same.
    if (stage !== "returned") return;
    // It waits for the turn it could not join. With none running it would only be refused again,
    // and written for another endpoint it is never sent by itself.
    const waits = !refusedAsMoved(reason) && (props.session.id !== id || view.value.turn === "running");
    requeue(item, waits ? undefined : held);
    if (waits && props.session.id === id) error.value = reason;
  } finally {
    steering.value = false;
  }
}
/** The server knows of a change of configuration that this page has not heard of. */
function sessionMoved(id: string) {
  if (props.session.id === id && mounted.value) emit("changed");
}
const refusedFor = (reason: string): HeldMessage => ({ why: "refused", reason });
const heldFor = (cause: unknown): HeldMessage => {
  if (turnStillGoing(cause)) return { why: "busy" };
  const reason = errorMessage(cause);
  return refusedFor(refusedAsMoved(reason) ? MOVED_ON : reason);
};
/**
 * A message the server closed is over there: asked again under the same id it
 * only repeats that. It was not delivered, so trying again is a new message.
 */
const closedMessage = (item: QueuedMessage): QueuedMessage => ({ ...item, id: randomId() });
/** The answer to a try is that the message was closed. After one that got no answer, only the record says so. */
async function closedBy(id: string, target: ChatDraft, messageId: string, reason?: string | null) {
  const stage = stageOf(target, messageId);
  if (!stage) return;
  if (after(stage, "closed") === "returned") return turnedDown(id, target, messageId, reason);
  step(target, messageId, "closed", { reason: reason ?? "The target is closed" });
  await checkThen(id, target, messageId, found => turnedDown(id, target, messageId, found.reason ?? reason));
}
/** Known not to be delivered: its words go back where the person had them, to go out as another message. */
async function turnedDown(id: string, target: ChatDraft, messageId: string, why?: string | null) {
  const reason = why ?? "The target is closed",
    words = wordsOf(target, messageId);
  if (words?.queued) {
    step(target, messageId, "absent");
    forgetSent(target, messageId);
    if (target.pending?.id === messageId) target.pending = target.notice = undefined;
    messageQueue.putBack(id, closedMessage(words.item), refusedFor(reason));
    return;
  }
  await compositionOver(id);
  const pending = target.pending;
  if (pending?.id !== messageId) return;
  const alone = isEmptyDraft(target);
  restoreSent(target);
  refuseSent(target, reason);
  if (!pending.again) readdress(target, pending.targetRef, alone);
  if (!orchestrator) return;
  forgetSent(target, messageId);
  if (props.session.id === id) recordReceipt(messageId, { ...receiptOf(pending), delivery: "closed", reason });
}
/** What the super agent's pane shows of a message once the ledger has it. */
const receiptOf = (sent: Pick<SentMessage, "content" | "mentions"> & { targetRef?: ObjectRef }) => ({
  text: sent.content,
  target: sent.targetRef
    ? (composerTargets.value.find(item => item.ref.id === sent.targetRef?.id)?.label ?? t("Target unavailable"))
    : undefined,
  targetRef: sent.targetRef,
  after: view.value.items.at(-1)?.id,
  mentions: mentionsOf(sent.mentions ?? []),
});
/** The server has a message whose answer never came. */
function arrivedAfterAll(id: string, target: ChatDraft, messageId: string, { delivery, reason }: Found) {
  const message = settleFound(target, messageId, orchestrator ? undefined : delivery);
  if (message && orchestrator && props.session.id === id)
    recordReceipt(messageId, {
      ...receiptOf(message),
      delivery: delivery ?? "delivered",
      reason: reason ?? undefined,
    });
}
/** The message the server is being asked about, before its words may go under another id. */
const checking = ref("");
/**
 * Has the server settle a message that may have been sent: one it has is
 * shown as sent, and `gone` is for one it does not have and, asked this way,
 * will not take any more. With no answer nothing changes, and it says why.
 */
async function checkThen(
  id: string,
  target: ChatDraft,
  messageId: string,
  gone: (found: Found) => unknown,
): Promise<void> {
  if (checking.value) return;
  checking.value = messageId;
  try {
    const found = parseFound(
      await request<unknown>(`${sessionPath(id)}/conversation/message/${messageId}/release`, json("POST", {})),
    );
    const here = mounted.value && props.session.id === id;
    // Nothing of it left here: its own event came meanwhile.
    if (found.state !== "arrived" && stageOf(target, messageId)) return void (await gone(found));
    arrivedAfterAll(id, target, messageId, found);
    if (!here) return;
    showToast(t("This message was sent already, so it is not put back."));
    void load();
  } catch (cause) {
    uncheckedFor(target, messageId, cause);
  } finally {
    checking.value = "";
  }
}
function uncheckedFor(target: ChatDraft, messageId: string, cause: unknown) {
  const reason = cause instanceof ApiConnectionError ? "The server cannot be reached" : errorMessage(cause);
  step(target, messageId, "unchecked", { reason });
}
/**
 * Whether the other machine holds a steer to its configuration while a turn
 * runs, as one that can be asked after a message does. An older one would put
 * a retry into whatever endpoint runs by then. Not certain is no.
 */
async function machineTakesRetry(id: string, target: ChatDraft, messageId: string): Promise<boolean> {
  checking.value = messageId;
  try {
    parseFound(await request<unknown>(`${sessionPath(id)}/conversation/message/${messageId}`));
    return true;
  } catch (cause) {
    if (cannotBeAsked(cause)) step(target, messageId, "outdated");
    else uncheckedFor(target, messageId, cause);
    return false;
  } finally {
    checking.value = "";
  }
}
/** Back in the composer, below what is there, once it is certain that it was not sent. */
async function putBack(messageId: string) {
  const id = props.session.id,
    target = draft.value,
    words = wordsOf(target, messageId);
  if (!words) return;
  error.value = "";
  // Tried on a copy: an id is not given up for words that would not fit.
  if (!putInComposer({ ...target }, words.item)) return mentionsFull();
  await checkThen(id, target, messageId, async () => {
    await compositionOver(id);
    if (!stageOf(target, messageId)) return;
    const alone = isEmptyDraft(target),
      here = mounted.value && props.session.id === id;
    if (!putInComposer(target, words.item)) return here && mentionsFull();
    step(target, messageId, "absent");
    readdress(target, words.item.targetRef, alone);
    if (here) void nextTick(focusComposerEnd);
  });
}
/** Nothing waits for it any more. It stays where it is, with its words. */
function letGo(messageId: string) {
  step(draft.value, messageId, "letGo", { place: view.value.items.at(-1)?.id });
}
async function steerDraft() {
  if (canQueue.value) await steer(takeDraft(), true);
}
function interruptWithDraft() {
  if (!canQueue.value || composerTargetClosed.value || recipientOpen.value) return;
  if (composerTarget.value?.ref.kind === "ticket") return;
  messageQueue.get(props.session.id).unshift(takeDraft());
  steerMenu.value?.close(true);
  void interrupt();
}
async function steerQueued(id: string) {
  if (steering.value) return;
  const item = messageQueue.remove(props.session.id, id);
  if (item) await steer(freed(item));
}
const steerMenu = ref<InstanceType<typeof ChipMenu>>();
function editQueued(id: string) {
  const item = messageQueue.get(props.session.id).find(item => item.id === id);
  if (!item) return;
  const alone = isEmptyDraft(draft.value);
  if (!putInComposer(draft.value, item)) return mentionsFull();
  readdress(draft.value, item.targetRef, alone);
  messageQueue.remove(props.session.id, id);
  void nextTick(focusComposerEnd);
}
/**
 * By hand, a held message goes on. Told that the endpoint is another one now,
 * the person has it go there; otherwise it keeps the one it was written for.
 */
const freed = (item: QueuedMessage): QueuedMessage => ({
  ...item,
  ...(item.held?.reason === MOVED_ON ? sentUnder(props.session) : {}),
  held: undefined,
});
function sendQueuedNow(id: string) {
  const list = messageQueue.get(props.session.id),
    index = list.findIndex(item => item.id === id);
  if (index < 0) return;
  list[index] = freed(list[index]);
  if (index > 0) list.unshift(...list.splice(index, 1));
  void interrupt();
}
/** By hand: a message that stopped, sent again as the same one as soon as the agent is free. */
function retryQueued(id: string) {
  const index = queued.value.findIndex(item => item.id === id);
  if (index >= 0) queued.value[index] = freed(queued.value[index]);
}
/** A message may have been sent, and what is queued behind it waits for the person to settle that. */
const queueWaits = computed(() => uncertainMessages(draft.value).length > 0);
const SETTLE_FIRST = "Deal with the message that may have been sent first; these wait for it.";
watch(queueWaits, waits => {
  if (!waits && error.value === t(SETTLE_FIRST)) error.value = "";
});
const queuePaused = computed(() => queued.value.some(item => item.held?.why === "reloaded"));
const heldNote = (held: HeldMessage) =>
  held.why === "refused"
    ? t("Not sent: {reason}", { reason: t(held.reason ?? "") })
    : t("This turn is not over yet. It is sent once more when it ends.");
// The turn ending is what releases the next message. Checked against the same
// conditions a manual send is, so nothing goes out over an approval or while
// the previous message is still unconfirmed. One that is held, by a refusal or
// a reload, stops the queue there: nothing behind it goes past.
watch(
  () =>
    [
      canSendIgnoringText.value && !queueWaits.value,
      queued.value[0]?.id,
      !!queued.value[0]?.held,
      // One from the composer was on its way, and is not any more.
      draft.value.sent?.some(message => message.state === "failed"),
    ] as const,
  ([ready, head, held]) => {
    if (!ready || !head || held || draft.value.pending) return;
    // Never to an endpoint it was not written for: the person says so first.
    if (movedSince(queued.value[0], props.session)) {
      queued.value[0].held = refusedFor(MOVED_ON);
      return;
    }
    const next = messageQueue.shift(props.session.id);
    if (!next) return;
    const id = props.session.id,
      target = draft.value;
    target.pending = pendingMessage(
      next.id,
      queuedContent(next, !!orchestrator),
      next.text,
      props.session,
      lastChatSeq(events.value) ?? 0,
    );
    target.pending.targetRef = next.targetRef;
    target.pending.mentions = composerMentions(next.references);
    target.pending.fromQueue = true;
    target.pending.queued = next;
    target.notice = undefined;
    forgetFailed(target);
    error.value = "";
    void deliver(id, target);
  },
);
const turnGoing = computed(() => view.value.turn === "running" || view.value.awaitingApproval);
watch(
  [() => props.session.id, turnGoing],
  ([id, going], [before, was]) => {
    if (isPreview.value) return;
    if (id === before && was && !going) messageQueue.turnEnded(id);
    // A turn may have ended while nobody was looking.
    else if (id !== before) for (const item of messageQueue.get(id)) item.retried = undefined;
  },
  { immediate: true },
);
/** The server ends a turn for the page a moment before it takes the next message. */
const TURN_SETTLES = 1500;
// Told of a turn that this page does not see: it was just ending. One more try
// after a moment, and from then on only a turn seen to end brings another.
watch(
  () => {
    const [head] = queued.value;
    return canSendIgnoringText.value && head?.held?.why === "busy" && !head.retried ? head.id : undefined;
  },
  (id, _, onCleanup) => {
    if (!id) return;
    const timer = setTimeout(() => {
      const [head] = queued.value;
      if (head?.id !== id || head.held?.why !== "busy") return;
      head.retried = true;
      head.held = undefined;
    }, TURN_SETTLES);
    onCleanup(() => clearTimeout(timer));
  },
);
/**
 * Enter pressed while the client was still starting, or before it was known
 * whether the recipient still is one: sent once it can be, not dropped, but
 * only to whom it was then (its `composerTargetValue`).
 */
const sendWhenReady = ref<string>();
watch([canSend, () => !recipientOpen.value], ([can, known], [could, knew]) => {
  const to = sendWhenReady.value;
  if (to === undefined || !((can && !could) || (known && !knew))) return;
  sendWhenReady.value = undefined;
  if (to === composerTargetValue.value) void send();
});
// Editing the draft, another session or another endpoint withdraws it: only what Enter was pressed on goes.
watch(
  [
    () => props.session.id,
    () => props.session.configuration_revision,
    () => draft.value.text,
    mentionedRefs,
    composerTargetValue,
  ],
  () => {
    sendWhenReady.value = undefined;
  },
);
async function send(queue = false) {
  if (composing.value || composerTargetClosed.value) return;
  if (recipientOpen.value) {
    const coming = loading.value || ["connecting", "connected"].includes(streamState.value);
    if (coming && !recipientStuck.value && canSendMessage(draft.value.text, attachments.value))
      sendWhenReady.value = composerTargetValue.value;
    return;
  }
  if (canQueue.value && !serverRouted.value) {
    if (queue) queueDraft();
    else await steerDraft();
    return;
  }
  if (!canSend.value && !(serverRouted.value && canQueue.value && !draft.value.pending)) {
    if (
      (booting.value || loading.value || streamState.value === "connecting") &&
      canSendMessage(draft.value.text, attachments.value)
    )
      sendWhenReady.value = composerTargetValue.value;
    else if (draft.value.pending?.state === "unknown" && canSendMessage(draft.value.text, attachments.value))
      error.value = t(SETTLE_FIRST);
    return;
  }
  // This client exposes no commands, so a bare slash command would reach the
  // model as prose. Say so instead of sending something that cannot work.
  const unsupported = unsupportedCommand(draft.value.text, view.value.commands, view.value.commandsAnnounced);
  // Codex has no slash commands in its protocol at all; what its terminal
  // offers as /model and /approvals are the controls beside this box here.
  if (unsupported) {
    draft.value.notice = undefined;
    error.value = t(
      "{command} is not a command this client accepts. Model and thinking depth are the controls below; anything else belongs in the native terminal view.",
      { command: "/" + unsupported },
    );
    return;
  }
  const id = props.session.id,
    target = draft.value,
    messageId = randomId();
  // Attachment paths travel with the text, so an accepted receipt covers both.
  const typed = target.text;
  const content = composeMessage(typed, target.attachments ?? [], !!orchestrator);
  target.pending = pendingMessage(messageId, content, typed, props.session, lastChatSeq(events.value) ?? 0);
  target.pending.targetRef = composerTarget.value?.ref;
  if (orchestrator) target.pending.mentions = mentionedRefs.value;
  target.passedOver = undefined;
  if (!queue && (composerTarget.value?.ref.kind === "ticket" || canQueue.value)) {
    target.pending.steer = true;
  }
  takeSent(target);
  target.notice = undefined;
  forgetFailed(target);
  error.value = "";
  showSent();
  await deliver(id, target);
}
const failureId = computed(() => lastFailure(view.value.items, view.value.turn));
/** What the last turn was asked, when it failed before doing anything: the super agent's pane routes its own. */
const retryText = computed(() =>
  orchestrator ? undefined : retryMessage(view.value.items, view.value.turn, view.value.turnError),
);
const canRetry = computed(() => !!retryText.value && canDeliver.value);
/** Send the failed turn's message again, as a new one; what is being written in the composer stays. */
async function retryTurn() {
  const content = retryText.value;
  if (!content || !canRetry.value) return;
  const target = draft.value;
  target.pending = pendingMessage(randomId(), content, content, props.session, lastChatSeq(events.value) ?? 0);
  target.pending.again = true;
  target.notice = undefined;
  forgetFailed(target);
  error.value = "";
  showSent();
  await deliver(props.session.id, target);
}
async function pickAttachments(event: Event) {
  const input = event.target as HTMLInputElement;
  const files = [...(input.files ?? [])];
  input.value = "";
  await uploadFiles(files);
}
/**
 * Files dropped on, or pasted into, the composer.
 *
 * A pasted screenshot arrives as a file with no name of its own, so one is
 * built from its type rather than sending the browser's "image.png" for every
 * paste and overwriting the last one.
 */
async function pasteFiles(event: ClipboardEvent) {
  const files = [...(event.clipboardData?.files ?? [])];
  if (isPreview.value || !files.length) return;
  // Preserve native insertion (including the caret/selection and undo) for mixed
  // text + image clipboards; suppress only a file-only paste.
  if (!event.clipboardData?.getData("text/plain")) event.preventDefault();
  await uploadFiles(files.map(file => pastedFile(file, new Date())));
}
async function dropFiles(event: DragEvent) {
  const files = [...(event.dataTransfer?.files ?? [])];
  if (isPreview.value || !files.length) return;
  event.preventDefault();
  await uploadFiles(files);
}
async function uploadFiles(files: File[]) {
  if (isPreview.value || uploading.value || !supported.value || !files.length) return;
  uploading.value = true;
  error.value = "";
  // An upload that finishes after a tab switch still lands on its own session's draft.
  const target = draft.value;
  const session = props.session;
  try {
    for (const file of files) {
      const reason = attachmentError(file, target.attachments?.length ?? 0);
      if (reason) {
        error.value = t(reason, { count: MAX_ATTACHMENTS_PER_MESSAGE });
        break;
      }
      const saved = await request<Attachment>(
        orchestrator
          ? `${sessionPath(session.id)}/attachments?${new URLSearchParams({ name: file.name })}`
          : inCheckout(
              `${workspacePath(session.workspace_id)}/attachments?name=${encodeURIComponent(file.name)}`,
              session.checkout_path,
            ),
        {
          method: "POST",
          headers: { "Content-Type": "application/octet-stream", "X-Tendly-Client": "web" },
          body: file,
        },
      );
      target.attachments = [...(target.attachments ?? []), saved];
    }
  } catch (cause) {
    error.value = t(errorMessage(cause));
  } finally {
    uploading.value = false;
  }
}
/** Removing a chip only drops the reference; the uploaded file stays in the
 * workspace where the user can see and delete it. */
function removeAttachment(path: string) {
  attachments.value = attachments.value.filter(item => item.path !== path);
}

/** The state beside a message on its way; one just accepted has nothing to add. */
const saysOutgoing = (item: { outgoing?: { state: string; note?: string } }) =>
  !!item.outgoing && (item.outgoing.state !== "accepted" || !!item.outgoing.note);
const canRetryDelivery = computed(
  () => !isPreview.value && !loading.value && !actionBusy.value && streamState.value === "connected",
);
/** A message waits for this stopped session, which the person can start. */
const canResumeWorker = computed(
  () =>
    serverRouted.value && !orchestrator && !running.value && !isPreview.value && !loading.value && !actionBusy.value,
);
/** The same request again, by hand and under its own id: the server knows it if it has it, and answers so. */
async function retryDelivery(id: string) {
  const target = draft.value,
    session = props.session.id;
  const steered = target.pending?.id !== id && wordsOf(target, id);
  const ready = () =>
    canRetryDelivery.value &&
    !checking.value &&
    stageOf(target, id) === "unknown" &&
    !(steered && steering.value) &&
    mounted.value &&
    props.session.id === session;
  if (!ready()) return;
  if ((steered || target.pending?.steer) && onAnotherMachine(session)) {
    if (!(await machineTakesRetry(session, target, id)) || !ready()) return;
  }
  try {
    // Only ever to the endpoint it was sent to.
    if (steered) {
      sameEndpoint(steered.item, props.session);
      return await steer(steered.item);
    }
    pendingMessageRetry(target, props.session);
    step(target, id, "retry");
    await deliver(props.session.id, target);
  } catch (cause) {
    // Said where the button is: beside the message.
    const sent = target.sent?.find(message => message.id === id);
    if (sent) sent.note = errorMessage(cause);
    else target.notice = errorMessage(cause);
  }
}
/**
 * Putting text into a composer an input method is composing in would lose one
 * or the other, so a message that comes back waits for the word to be finished.
 */
async function compositionOver(id: string) {
  const busy = () => mounted.value && composing.value && props.session.id === id;
  if (!busy()) return;
  await new Promise<void>(done => {
    const stop = watch([mounted, composing, () => props.session.id], () => {
      if (busy()) return;
      stop();
      // The editor takes in the finished word just after the event that ends it.
      setTimeout(done);
    });
  });
}
/** A message released from the queue that is refused outright goes back where
 * the user put it rather than into the composer (which it was never in), and
 * stops there with the reason: sent again by itself it would only be refused
 * again. See `turnStillGoing` for the one kind that waits instead. */
async function deliver(id: string, target: ChatDraft) {
  const pending = target.pending;
  if (!pending || isPreview.value) return;
  const { id: messageId, content, queued: item } = pending;
  error.value = "";
  // In the super agent's pane each message keeps its own receipt (brain-delivery.ts).
  const routed = orchestrator ? receiptOf(pending) : undefined;
  try {
    // The turn runs at the depth the slider shows.
    await effortCommit.settled();
    const receipt = await request<RoutingReceipt>(
      `${sessionPath(id)}/conversation/${pending.steer ? "steer" : "message"}`,
      json("POST", {
        id: messageId,
        content,
        configuration_revision: pending.configurationRevision ?? 0,
        target_ref: pending.targetRef,
        ...(pending.mentions?.length ? { mentions: pending.mentions } : {}),
      }),
    );
    if (receipt.delivery === "closed") return await closedBy(id, target, messageId, receipt.reason);
    settleAccepted(target, messageId, content, receipt);
    if (routed) {
      // The receipt shows it from here on.
      forgetSent(target, messageId);
      recordReceipt(messageId, { ...routed, delivery: receipt.delivery ?? "delivered" });
      if (routed.targetRef) void loadRecentTargets();
      if (props.session.id === id && mounted.value) {
        emit("changed");
        void load();
      }
      return;
    }
    if (props.session.id === id && mounted.value) {
      emit("changed");
      void load();
    }
  } catch (cause) {
    // A refusal of the only try is final (the turn was still running, say); one
    // that may have landed stays pending to be resolved by hand, never
    // re-queued, lest it send twice.
    const reason = errorMessage(cause),
      happened = deliveryUncertain(cause) ? "lost" : "refused",
      stage = stageOf(target, messageId);
    if (refusedAsMoved(reason)) sessionMoved(id);
    // Its event came all the same: it is in the conversation, not refused.
    if (!stage) return;
    if (item) {
      if (step(target, messageId, happened, { reason }) === "returned") messageQueue.putBack(id, item, heldFor(cause));
      return;
    }
    if (after(stage, happened) === "returned") await compositionOver(id);
    const alone = isEmptyDraft(target);
    if (settleFailed(target, messageId, content, cause) === "returned" && routed) {
      if (!pending.again) readdress(target, pending.targetRef, alone);
      // Refused, it does not stay in the super agent's conversation (docs/super-agent.md): the toast says why.
      forgetSent(target, messageId);
      if (props.session.id === id) recordReceipt(messageId, { ...routed, delivery: "failed", reason });
    }
  }
}
async function explicitOpen() {
  if (
    isPreview.value ||
    actionBusy.value ||
    loading.value ||
    !supported.value ||
    (mode.value === "pty" && running.value)
  )
    return;
  await runAction(async id => {
    await request(`${sessionPath(id)}/conversation/open`, json("POST", {}));
    if (props.session.id === id && mounted.value) {
      emit("changed");
      await load();
    }
  });
}
/**
 * Open this conversation in a real terminal, for the interactive commands the
 * structured pipe cannot carry. The new session is a sibling, not a
 * replacement: this pane keeps its history and stays exactly where it is.
 */
async function openInTerminal() {
  if (isPreview.value || actionBusy.value || !terminalReopenAvailable.value) return;
  await runAction(async id => {
    const opened = await terminalReopen(props.session);
    if (props.session.id === id && mounted.value) {
      emit("changed");
      emit("openSession", opened);
    }
  });
}
async function interrupt() {
  if (isPreview.value || actionBusy.value || view.value.turn !== "running") return;
  if (!inComposer()) returnToComposer();
  await runAction(async id => {
    await request(`${sessionPath(id)}/conversation/interrupt`, json("POST", {}));
    if (props.session.id === id && mounted.value) {
      emit("changed");
      await load();
    }
  });
}
async function endSession() {
  if (isPreview.value || actionBusy.value || !confirmEnd.value) return;
  await runAction(async id => {
    await request(`${sessionPath(id)}/stop`, json("POST"));
    sessionConnections.ended(id);
    if (props.session.id === id && mounted.value) {
      confirmEnd.value = false;
      emit("changed");
      await load();
    }
  });
}
function closeSessionMenu(restoreFocus = false) {
  const menu = sessionMenu.value;
  if (!menu) return;
  menu.open = false;
  if (restoreFocus) menu.querySelector<HTMLElement>("summary")?.focus({ preventScroll: true });
}
function requestEnd() {
  closeSessionMenu();
  confirmEnd.value = true;
}
/** What a restart on the endpoint's current configuration would change (session-restart.ts). */
const restartStatus = ref<RestartStatus>();
let restartGeneration = 0;
async function refreshRestart() {
  const id = props.session.id,
    own = ++restartGeneration;
  if (isPreview.value || props.session.provider === "terminal") {
    restartStatus.value = undefined;
    return;
  }
  try {
    const status = await loadRestartStatus(id);
    if (own === restartGeneration && props.session.id === id) restartStatus.value = status;
  } catch {
    if (own === restartGeneration) restartStatus.value = undefined;
  }
}
watch(
  [() => props.session.id, () => props.session.status, () => props.session.updated_at, () => props.profiles, running],
  () => void refreshRestart(),
);
// Read once mounted, never while rendering on the server.
onMounted(() => void refreshRestart());
// The turn's own state is live; the server's `busy` is only as fresh as the
// last refresh, which a turn starting must not have to wait for.
const restartBusy = computed(
  () => !!restartStatus.value?.busy || view.value.turn === "running" || view.value.awaitingApproval,
);
const restartBannerKind = computed(() => restartBanner(restartStatus.value));
const restartChanges = computed(() =>
  restartChangeLabels(restartStatus.value?.changes ?? [])
    .map(label => t(label))
    .join(t(", ")),
);
/** Restart now when idle; while a turn runs, after it ends, or now with `immediate`. */
async function restartSession(immediate = false) {
  closeSessionMenu();
  if (isPreview.value || actionBusy.value) return;
  await runAction(async id => {
    await requestRestart(id, immediate);
    if (props.session.id !== id || !mounted.value) return;
    emit("changed");
    await refreshRestart();
  });
}
async function cancelPendingRestart() {
  if (isPreview.value || actionBusy.value) return;
  await runAction(async id => {
    const status = await cancelRestart(id);
    if (props.session.id === id && mounted.value) restartStatus.value = status;
  });
}
function restartedText(item: { by: string }) {
  if (item.by === "self") return t("The agent restarted its session on the latest endpoint settings");
  if (item.by === "agent") return t("Restarted by the agent that started it, on the latest endpoint settings");
  return t("Restarted on the latest endpoint settings");
}
function cancelEndpointChange() {
  endpointConfirm.value = false;
  selectedProfile.value = props.session.endpoint_profile_id ?? "";
}
/**
 * A key typed in the conversation but outside any field -- after Esc left the
 * composer, or a click in the timeline -- goes to the composer rather than
 * nowhere, and "/" there opens the commands as it would in the composer.
 */
function typeIntoComposer(event: KeyboardEvent): boolean {
  const target = event.target instanceof Element ? event.target : null;
  if (
    (!composerInput.value && !referenceEditor.value) ||
    composerDisabled.value ||
    isPreview.value ||
    event.defaultPrevented ||
    event.ctrlKey ||
    event.metaKey ||
    event.altKey
  )
    return false;
  if (
    !target ||
    isComposerEvent(event) ||
    target.closest('input, textarea, select, [contenteditable="true"], details, [role="menu"], [role="dialog"]')
  )
    return false;
  if (event.isComposing || event.key === "Process") {
    focusComposer({ preventScroll: true });
    return true;
  }
  if (event.key === "Enter" && !target.closest('button, a, summary, [role="button"], [role="option"]')) {
    event.preventDefault();
    focusComposer({ preventScroll: true });
    return true;
  }
  if (event.key.length !== 1 || event.key === " ") return false;
  event.preventDefault();
  const end = composerText.value.length;
  replaceComposerText(end, end, event.key);
  return true;
}
/**
 * The request in the dock answers to the conversation's verbs: confirm accepts
 * it, or submits the answers, and remove declines it -- from the composer too,
 * where remove still edits text while there is any.
 */
function answerFromKeys(event: KeyboardEvent): boolean {
  const item = dockedApproval.value;
  if (!item || isPreview.value || approvalBusy.value || composing.value || streamState.value !== "connected")
    return false;
  const choices = approvalChoices(item);
  const answer =
    matches(event, CHORDS.confirm) && choices.includes("accept") && !approvalAnswers.incomplete(item)
      ? "accept"
      : matches(event, CHORDS.remove) &&
          choices.includes("decline") &&
          !(isComposerEvent(event) && composerText.value.length)
        ? "decline"
        : undefined;
  if (!answer) return false;
  event.preventDefault();
  event.stopPropagation();
  void approve(item, answer);
  return true;
}
function paneKeydown(event: KeyboardEvent) {
  if (isComposerEvent(event) && (composing.value || event.isComposing || event.keyCode === 229)) return;
  if (typeIntoComposer(event)) return;
  // Find searches the whole conversation: the browser's own find sees only the rows in the page.
  if (matches(event, CHORDS.find) && !isPreview.value) {
    event.preventDefault();
    event.stopPropagation();
    openSearch();
    return;
  }
  if (answerFromKeys(event)) return;
  if (event.key !== "Escape" || event.defaultPrevented || composing.value || isComposingKey(event)) return;
  if (sessionMenu.value?.open) {
    event.preventDefault();
    event.stopPropagation();
    closeSessionMenu(true);
    return;
  }
  if (confirmEnd.value) {
    event.preventDefault();
    event.stopPropagation();
    confirmEnd.value = false;
    focusComposer({ preventScroll: true });
    return;
  }
  if (endpointConfirm.value) {
    event.preventDefault();
    event.stopPropagation();
    cancelEndpointChange();
    focusComposer({ preventScroll: true });
    return;
  }
  // Interrupting is the composer's Esc, as in the client's own terminal; from the timeline it would be too easy to do by accident.
  if (isComposerEvent(event) && !isPreview.value && view.value.turn === "running" && !view.value.awaitingApproval) {
    event.preventDefault();
    event.stopPropagation();
    void interrupt();
    return;
  }
  // Leaving the composer stays in the conversation, where the next key typed
  // comes back to it, rather than dropping focus on the page.
  if (isComposerEvent(event)) {
    event.preventDefault();
    event.stopPropagation();
    viewport.value?.focus({ preventScroll: true });
  }
}
/**
 * Requests waiting on you sit above the composer, where your attention already
 * is, one at a time; the timeline keeps a one-line record of each.
 */
const pendingApprovals = computed(() =>
  view.value.items.filter(
    (item): item is Extract<ChatItem, { type: "approval" }> => item.type === "approval" && !item.resolved,
  ),
);
const approvalIndex = ref(0);
const dockedIndex = computed(() => Math.max(0, Math.min(approvalIndex.value, pendingApprovals.value.length - 1)));
const dockedApproval = computed(() => pendingApprovals.value[dockedIndex.value]);
/** A turn stopped at a request is waiting for the person, not working. */
const waitingOnYou = computed(() =>
  !dockedApproval.value
    ? ""
    : dockedApproval.value.questions.length
      ? "Waiting for your answer"
      : "Waiting for your approval",
);
const approvalDock = ref<InstanceType<typeof ChatApprovalDock>>();
/** A request answered elsewhere took the focus with it. */
function approvalsLeft() {
  void nextTick(() => {
    if (!document.activeElement || document.activeElement === document.body) returnToComposer();
  });
}
const findKey = formatChord(CHORDS.find);
async function approve(item: Extract<ChatItem, { type: "approval" }>, decision: ApprovalDecision) {
  if (
    isPreview.value ||
    approvalBusy.value ||
    item.resolved ||
    !approvalChoices(item).includes(decision) ||
    (decision === "accept" && approvalAnswers.incomplete(item))
  )
    return;
  const id = props.session.id;
  // The card goes with its answer: on to the next request, or back to the composer.
  if (!inComposer()) {
    if (pendingApprovals.value.length > 1) approvalDock.value?.focus();
    else returnToComposer();
  }
  approvalBusy.value = item.id;
  error.value = "";
  const answers = decision === "accept" ? approvalAnswers.payload(item) : {};
  try {
    await submitApproval(id, item.id, decision, Object.keys(answers).length ? answers : undefined);
    if (props.session.id === id && mounted.value) {
      approvalAnswers.clear(item.id);
      await load();
    }
  } catch (cause) {
    if (props.session.id === id && mounted.value) error.value = errorMessage(cause);
  } finally {
    if (props.session.id === id) approvalBusy.value = "";
  }
}
async function configure() {
  if (!canConfigure.value || !endpointConfirm.value) return;
  await runAction(async id => {
    const payload = sessionConfigurationPayload(
      props.session,
      props.profiles,
      selectedProfile.value || null,
      true,
      {
        mode: mode.value,
        ready: view.value.ready,
        busy: view.value.turn === "running",
        awaitingApproval: view.value.awaitingApproval,
      },
      { effort: selectedEffort.value },
    );
    await request<Session>(`${sessionPath(id)}/configuration`, json("PATCH", payload));
    if (props.session.id === id && mounted.value) {
      endpointConfirm.value = false;
      selectedEffort.value = "";
      notice.value =
        "Endpoint changed. The next message starts a new native context and takes the conversation so far with it.";
      emit("changed");
      await load();
    }
  });
}
function chooseEndpoint() {
  endpointConfirm.value = selectedProfile.value !== (props.session.endpoint_profile_id ?? "") || !!selectedEffort.value;
}
function updateCaret(position: number) {
  caret.value = position;
  if (!composerText.value.startsWith("/")) commandsDismissed.value = false;
}
function syncCaret(event: Event) {
  const input = event.target as HTMLTextAreaElement;
  updateCaret(input.selectionStart ?? input.value.length);
}
function editReferenceDraft(edit: { text: string; references: ComposerReference[] }) {
  draft.value.text = edit.text;
  draft.value.references = edit.references;
}
function replaceComposerText(from: number, to: number, text: string) {
  if (referenceEditor.value) {
    referenceEditor.value.replace(from, to, text);
    return;
  }
  draft.value.text = draft.value.text.slice(0, from) + text + draft.value.text.slice(to);
  void nextTick(() => {
    const input = composerInput.value;
    if (!input) return;
    const position = from + text.length;
    input.focus({ preventScroll: true });
    input.setSelectionRange(position, position);
    updateCaret(position);
  });
}
function chooseCommand(command: string) {
  const query = commandQuery.value;
  if (!query) return;
  const next = applyCommand(composerText.value, query, command);
  replaceComposerText(0, query.length, next.text.slice(0, next.caret));
  commandsDismissed.value = false;
  commandIndex.value = 0;
}
/** A key for the open suggestion list; whether the list took it. */
function listKeydown(event: KeyboardEvent, index: Ref<number>, count: number, choose: () => void, dismiss: () => void) {
  const action = suggestionKey(event);
  if (!action) return false;
  event.preventDefault();
  if (action === "next" || action === "previous") {
    index.value = moveHighlight(index.value, count, action === "next" ? 1 : -1);
    return true;
  }
  event.stopPropagation();
  if (action === "choose") choose();
  else dismiss();
  return true;
}
function keydown(event: KeyboardEvent) {
  if (composing.value || event.isComposing || event.keyCode === 229) return;
  // Only one list is ever open: a command and a mention cannot both be under
  // the caret, so they never contend for the keys (chat-keyboard.ts).
  if (
    commandsOpen.value &&
    listKeydown(
      event,
      commandIndex,
      commandMatches.value.length,
      () => chooseCommand(commandMatches.value[commandIndex.value] ?? commandMatches.value[0]),
      () => {
        commandsDismissed.value = true;
      },
    )
  )
    return;
  if (
    mentionsOpen.value &&
    listKeydown(
      event,
      mentionIndex,
      mentionHits.value.length,
      () => chooseMention(mentionHits.value[mentionIndex.value] ?? mentionHits.value[0]),
      () => {
        mentionsDismissed.value = true;
      },
    )
  )
    return;
  if (
    hashOpen.value &&
    listKeydown(
      event,
      hashIndex,
      hashOptions.value.length,
      () => chooseHash(hashOptions.value[hashIndex.value] ?? hashOptions.value[0]),
      () => {
        hashDismissed.value = true;
      },
    )
  )
    return;
  if (answerFromKeys(event)) return;
  // Candidates take only keys that never send: Tab binds, Alt+arrows choose,
  // Esc closes. Enter still sends to the target already bound.
  if (candidatesOpen.value) {
    const count = composerCandidates.value.length;
    if (event.key === "Tab" && !event.shiftKey) {
      event.preventDefault();
      bindCandidate(composerCandidates.value[candidateIndex.value] ?? composerCandidates.value[0]);
      return;
    }
    if (event.altKey && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
      event.preventDefault();
      candidateIndex.value = (candidateIndex.value + (event.key === "ArrowDown" ? 1 : count - 1)) % count;
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      dismissCandidates();
      return;
    }
  }
  if (event.key !== "Enter") return;
  // Shift+Enter keeps the native newline behavior; plain Enter and Ctrl/⌘
  // Enter submit. Repeated keydown is suppressed to avoid duplicate turns.
  // On a phone plain Enter stays a newline: several paragraphs are typed far
  // more often than a turn is meant to leave by accident, and the send button
  // is under the thumb. Ctrl/⌘+Enter from a hardware keyboard still sends.
  if (event.shiftKey || event.repeat) return;
  if (touchFirst && !event.ctrlKey && !event.metaKey) return;
  event.preventDefault();
  event.stopPropagation();
  if (!sessionMenu.value?.open && !confirmEnd.value && !endpointConfirm.value) void send(event.altKey);
}
</script>

<template>
  <section
    :class="['chat-pane', { 'has-tab-menu': !!paneId, 'is-phone': mobile }]"
    :aria-label="t('Conversation with {provider}', { provider: providerLabel(session.provider) })"
    @keydown="paneKeydown"
  >
    <RowMenu
      v-if="timelineMenu"
      :key="`${timelineMenu.x}:${timelineMenu.y}`"
      :x="timelineMenu.x"
      :y="timelineMenu.y"
      :label="timelineMenu.label"
      :items="timelineItems"
      @close="timelineMenu = undefined"
    />
    <Teleport v-if="!isPreview" to="body" :disabled="!paneId"
      ><details
        :data-session-menu-pane="paneId"
        ref="sessionMenu"
        :style="tabMenuStyle"
        :class="['chat-menu', 'chat-floating-menu', { 'chat-tab-menu': !!paneId, 'is-phone': mobile }]"
        @toggle="positionMenu"
        @keydown.esc.stop.prevent="closeSessionMenu(true)"
      >
        <summary :aria-label="t('Session actions')" :title="t('Session actions')">
          <Icon name="more" :size="17" />
        </summary>
        <nav :style="tabMenuPanelStyle">
          <div class="chat-menu-status">
            <span class="chat-status-dot" :class="{ working: turnBusy }" />{{
              t(statusLabel, { provider: providerLabel(session.provider) })
            }}
          </div>
          <div class="chat-menu-session">
            <button
              @click="
                closeSessionMenu();
                load();
              "
            >
              <Icon name="refresh" :size="14" />{{ t("Refresh conversation") }}</button
            ><slot name="session-actions" :close-menu="closeSessionMenu"
              ><button
                @click="
                  closeSessionMenu();
                  emit('environment', session.id);
                "
              >
                <Icon name="settings" :size="14" />{{ t("Session environment") }}
              </button></slot
            >
          </div>
          <hr
            v-if="legacyAvailable || terminalReopenOffered || (capabilities.agentTools && !orchestrator)"
            class="chat-menu-divider"
          />
          <button
            v-if="legacyAvailable"
            @click="
              closeSessionMenu();
              emit('legacy');
            "
          >
            <Icon name="terminal" :size="14" />{{ t("Open native client view") }}</button
          ><button
            v-if="terminalReopenOffered"
            :disabled="actionBusy || !terminalReopenAvailable"
            :title="
              t(
                terminalReopenAvailable
                  ? 'For interactive commands such as /config, which the conversation view cannot display'
                  : 'Available once the conversation has started: send a first message',
              )
            "
            @click="
              closeSessionMenu();
              openInTerminal();
            "
          >
            <Icon name="terminal" :size="14" />{{ t("Open this session in a terminal") }}</button
          ><AgentToolsSwitch v-if="capabilities.agentTools && !orchestrator" :session-id="session.id" />
          <hr v-if="(running && !orchestrator) || restartOffered(restartStatus)" class="chat-menu-divider" />
          <button
            v-if="restartOffered(restartStatus)"
            class="chat-restart-button"
            :disabled="actionBusy"
            :title="t('Applies the latest endpoint settings; the conversation continues')"
            @click="restartSession(false)"
          >
            <Icon name="refresh" :size="14" />{{ t(restartBusy ? "Restart after this turn" : "Restart") }}</button
          ><button
            v-if="restartOffered(restartStatus) && restartBusy"
            class="chat-restart-now-button"
            :disabled="actionBusy"
            @click="restartSession(true)"
          >
            <Icon name="refresh" :size="14" />{{ t("Restart now (interrupts this reply)") }}
          </button>
          <button v-if="running && !orchestrator" class="chat-end-button" :disabled="actionBusy" @click="requestEnd">
            <Icon name="stop" :size="14" />{{ t("End session…") }}
          </button>
          <slot name="session-delete" :close-menu="closeSessionMenu" />
        </nav></details
    ></Teleport>
    <Teleport v-if="!isPreview && orchestrator?.restartSlot?.value" :to="orchestrator.restartSlot.value">
      <SessionRestartEntry
        :status="restartStatus"
        :busy="restartBusy"
        :working="actionBusy"
        @restart="restartSession"
        @cancel="cancelPendingRestart"
      />
    </Teleport>
    <div v-if="!supported" class="chat-notice">
      {{ t("Structured conversation requires an updated backend. Your native session is unchanged.")
      }}<button v-if="legacyAvailable" class="chat-link" @click="emit('legacy')">
        {{ t("Open native client view") }}
      </button>
    </div>
    <div v-if="error" class="chat-alert" role="alert">
      {{ error }}<button @click="load()">{{ t("Refresh conversation") }}</button>
    </div>
    <div v-if="streamNotice && !loading" class="chat-notice" role="status">
      {{ t(streamNotice) }}<button class="chat-link" @click="load()">{{ t("Reconnect view") }}</button>
    </div>
    <div v-if="notice" class="chat-notice">{{ t(notice) }}</div>
    <div v-if="restartBannerKind === 'changed'" class="chat-notice chat-restart-notice" role="status">
      {{ t("Endpoint settings changed; they take effect after a restart") }} · {{ restartChanges
      }}<button class="chat-link" :disabled="actionBusy" @click="restartSession(false)">
        {{ t(restartBusy ? "Restart after this turn" : "Restart") }}
      </button>
    </div>
    <!-- In the super agent's pane the top line says it and cancels it. -->
    <div
      v-else-if="restartBannerKind === 'pending' && !orchestrator"
      class="chat-notice chat-restart-notice"
      role="status"
    >
      {{ t("Restarts on the latest endpoint settings when this turn ends")
      }}<button class="chat-link" :disabled="actionBusy" @click="cancelPendingRestart">
        {{ t("Cancel restart") }}
      </button>
    </div>
    <div v-if="session.native_source_id" class="chat-notice">
      {{ t("Native history resumes in the client; earlier transcript is not yet displayed here.") }}
    </div>
    <div v-if="confirmEnd && !isPreview" class="chat-end-confirm" role="alertdialog" :aria-label="t('End session')">
      <p>{{ t("End this session? Its background process will stop; history remains.") }}</p>
      <div>
        <button :disabled="actionBusy" @click="endSession">{{ t("End session") }}</button><button
          :disabled="actionBusy"
          @click="confirmEnd = false"
        >
          {{ t("Keep connected") }}
        </button>
      </div>
    </div>
    <div v-if="searchOpen" class="chat-search field-box" role="search">
      <Icon name="search" :size="14" class="chat-search-icon" /><input
        ref="searchInput"
        v-model="searchQuery"
        class="chat-search-input"
        type="text"
        enterkeyhint="search"
        autocomplete="off"
        spellcheck="false"
        maxlength="200"
        :placeholder="t('Search this conversation')"
        :aria-label="t('Search this conversation')"
        @keydown="searchKeydown"
      /><span v-if="searchCount" class="chat-search-count" role="status">{{ searchCount }}</span
      ><button
        type="button"
        class="chat-search-tools"
        :aria-pressed="searchTools"
        :aria-label="t('Search tool calls too')"
        :title="t('Search tool calls too')"
        @click="searchTools = !searchTools"
      >
        {{ t("Tools") }}</button
      ><span class="chat-search-divider" aria-hidden="true" /><button
        type="button"
        class="chat-search-button"
        :aria-label="t('Earlier match')"
        :title="t('Earlier match') + ' (Enter)'"
        :disabled="!searchHits.length"
        @click="stepSearch(1)"
      >
        <Icon name="chevron" :size="14" class="chat-search-up" /></button
      ><button
        type="button"
        class="chat-search-button"
        :aria-label="t('Later match')"
        :title="t('Later match') + ' (Shift+Enter)'"
        :disabled="!searchHits.length"
        @click="stepSearch(-1)"
      >
        <Icon name="chevron" :size="14" class="chat-search-down" /></button
      ><button
        type="button"
        class="chat-search-button"
        :aria-label="t('Close search')"
        :title="t('Close search')"
        @click="closeSearch"
      >
        <Icon name="close" :size="13" />
      </button>
      <p v-if="searchNotice" class="chat-search-notice" role="status">{{ t(searchNotice) }}</p>
    </div>
    <div
      ref="viewport"
      tabindex="-1"
      :class="['chat-timeline', { 'is-empty': conversationEmpty && !conversationUnread, 'is-searching': searchOpen }]"
      @wheel.passive="timelineWheel"
      @touchstart.passive="timelineTouchStart"
      @touchmove.passive="timelineTouchMove"
      @keydown="timelineKeydown"
      @pointerdown="timelinePointerDown"
      role="log"
      :aria-label="t('Conversation messages')"
      aria-live="polite"
      :aria-busy="view.turn === 'running'"
      @contextmenu="openTimelineMenu"
      @scroll="atBottom"
    >
      <p v-if="truncated" class="chat-history-notice">
        {{ t("Earlier display history was trimmed. Native history remains managed by the official client.") }}
      </p>
      <template v-if="conversationUnread"><Skeleton v-if="loading" :count="5" /></template>
      <div v-else-if="conversationEmpty && orchestrator" class="chat-welcome orch-welcome">
        <h3>{{ t("Tell the super agent what you want done") }}</h3>
        <p>
          {{
            t(
              "It splits the work into tickets for you to approve; their reports fold into one line here, the tickets live in the drawer.",
            )
          }}
        </p>
      </div>
      <div v-else-if="conversationEmpty" class="chat-welcome">
        <span class="chat-welcome-mark"><ProviderIcon :provider="session.provider" :size="32" /></span>
        <h3>{{ t("What shall we build?") }}</h3>
        <p>{{ t("A real conversation with your native agent, with room for tools, changes and your next idea.") }}</p>
        <span
          class="chat-context-chip"
          :title="
            activeProfile
              ? activeProfile.native_config
                ? t('Uses the sign-in and settings in {path}', { path: activeProfile.native_config.config_dir })
                : undefined
              : session.native_source_id
                ? t('Loaded history uses the original client settings. It does not take over another running terminal.')
                : t(
                    'A blank home of its own, without the host\'s sign-in or settings. New sessions no longer start this way; switch it to an endpoint profile.',
                  )
          "
          ><ProviderIcon :provider="session.provider" :size="12" />{{ endpointName }}</span
        ><Transition name="chat-boot" :duration="MOTION.normal"
          ><p v-if="booting" class="chat-boot" role="status">
            <span class="chat-boot-bar"><i /></span
            >{{
              t("Starting {provider}… models and commands arrive with it.", {
                provider: providerLabel(session.provider),
              })
            }}
          </p></Transition
        >
        <div v-if="startersAvailable" class="chat-starters">
          <button
            v-for="(starter, index) in STARTERS"
            :key="starter.title"
            type="button"
            :style="{ '--starter-delay': index * 60 + 'ms' }"
            @click="useStarter(starter.prompt)"
          >
            <span class="chat-starter-icon" :data-tone="starter.icon"><Icon :name="starter.icon" :size="16" /></span
            ><span
              ><strong>{{ t(starter.title) }}</strong
              ><small>{{ t(starter.note) }}</small></span
            >
          </button>
        </div>
        <p v-if="chatNote" class="chat-trust-note">{{ t(chatNote) }}</p>
      </div>
      <div v-if="older !== undefined" ref="olderSentinel" class="chat-history-older" role="status">
        {{ loadingOlder ? t("Loading earlier messages…") : "" }}
      </div>
      <VirtualRows
        ref="rowsList"
        v-slot="{ row: item }"
        :rows="rows.rows"
        :keys="rows.keys"
        :scroll-element="viewport"
        :scroll-margin="rowsMargin"
        :estimate="rowHeight"
        :measured="rememberRowHeight"
        :known="knownRowHeight"
        :width="timelineWidth"
        :held="viewHeld"
        :memo="[
          running,
          slowNow,
          locale,
          requirementNames,
          failureId,
          view.turnError,
          canRetry,
          canOpenEndpoint,
          canRetryDelivery,
          canResumeWorker,
          checking,
        ]"
        @resize="onRowsResize"
        @range="onRowsRange"
      >
        <OrchestratorReports v-if="item.type === 'message' && reportBatch(item)" :text="item.text" />
        <article
          v-else-if="item.type === 'message'"
          :class="[
            'chat-message',
            item.role,
            {
              'has-sent': !!item.sent || (saysOutgoing(item) && item.outgoing?.state !== 'sending'),
              'is-outgoing': item.outgoing?.state === 'sending',
              'is-aside': item.outgoing?.state === 'aside',
            },
          ]"
          :data-message-id="item.id"
        >
          <div class="chat-message-label">
            <Icon
              v-if="item.role === 'assistant' && orchestrator"
              class="chat-super-agent-mark"
              name="superAgent"
              :size="15"
            /><ProviderIcon v-else-if="item.role === 'assistant'" :provider="authorOf(item)" :size="15" /><span>{{
              item.role === "user"
                ? t("You")
                : orchestrator
                  ? t("Super agent") + " · " + providerLabel(authorOf(item))
                  : providerLabel(authorOf(item))
            }}</span
            ><em
              v-if="item.steered"
              class="chat-steered"
              :title="t('Written while the agent worked, and read inside that turn')"
              >{{ t("Steer") }}</em
            >
          </div>
          <div v-if="item.role === 'user' && attachedImagePaths(item.text).length" class="chat-attached-images">
            <img
              v-for="path in attachedImagePaths(item.text)"
              :key="path"
              :src="attachmentImage(path)"
              :alt="path"
              :title="path"
              loading="lazy"
              @click="openLightbox(attachmentImage(path), path)"
            />
          </div>
          <ul
            v-if="item.role === 'user' && item.mentions?.length"
            class="chat-refs chat-message-refs"
            :aria-label="t('Referenced in this message')"
          >
            <li v-for="mention in item.mentions" :key="mention.ref.kind + ':' + mention.ref.id" class="chat-ref">
              <button
                type="button"
                :aria-disabled="!orchestrator || isPreview ? 'true' : undefined"
                :title="mentionLabel(mention) + ' · ' + t(targetState(mention.state))"
                @click="showMention(mention)"
              >
                <Icon :name="mention.ref.kind === 'requirement' ? 'layout' : 'ticket'" :size="12" /><span>{{
                  mentionLabel(mention)
                }}</span>
              </button>
            </li>
          </ul>
          <MarkdownContent
            :text="item.text"
            :image-url="workspaceImage"
            :host-image-url="hostImage"
            :open-file="openReference"
          />
          <div class="chat-message-foot">
            <div v-if="item.outgoing?.state !== 'sending'" class="chat-message-actions">
              <CopyButton :text="item.text" label="Copy message" compact />
            </div>
            <span v-if="item.sent" :class="['chat-sent-state', 'is-' + item.sent.delivery]"
              ><span v-if="item.sent.target" class="chat-sent-target" :title="item.sent.target"
                ><Icon name="arrow" :size="10" />{{ item.sent.target }}</span
              ><i aria-hidden="true" />{{ t(DELIVERY_LABEL[item.sent.delivery]) }}</span
            ><span v-if="item.sent?.ticket && orchestrator && !isPreview" class="chat-sent-actions"
              ><button
                v-if="withdrawable(item.sent.delivery)"
                type="button"
                :disabled="!!withdrawing"
                :title="t('The worker has not read it yet: take it back into the box')"
                @click="withdrawSent(item.id)"
              >
                {{ t("Withdraw") }}</button
              ><button
                v-if="item.sent.delivery === 'withdrawn' ? item.sent.resend : item.sent.delivery !== 'uncertain'"
                type="button"
                :disabled="!!withdrawing || !!draft.pending || !canRetryDelivery"
                :title="
                  item.sent.resend || withdrawable(item.sent.delivery)
                    ? t('Take it back from the ticket and send it to the super agent')
                    : t(
                        'The worker already read it and it cannot be taken back; send the same words to the super agent',
                      )
                "
                @click="sendToBrainInstead(item.id)"
              >
                {{
                  item.sent.resend || withdrawable(item.sent.delivery)
                    ? t("Send to the super agent instead")
                    : t("Also send to the super agent")
                }}
              </button></span
            >
            <ChatOutgoing
              v-if="item.outgoing && saysOutgoing(item)"
              :message="item.outgoing"
              :can-retry="canRetryDelivery"
              :can-resume="canResumeWorker"
              :checking="!!checking"
              :preview="isPreview"
              @refresh="load()"
              @retry="retryDelivery(item.id)"
              @resume="explicitOpen"
              @dismiss="forgetSent(draft, item.id)"
              @let-go="letGo(item.id)"
              @put-back="putBack(item.id)"
              @remove="step(draft, item.id, 'remove')"
            />
            <span
              v-if="item.role === 'assistant' && item.usage"
              class="chat-turn-usage"
              :title="turnUsageTitle(item.usage)"
              >{{ turnUsageLine(item.usage) }}</span
            >
          </div>
        </article>
        <template v-else-if="item.type === 'tool_run'">
          <component
            :is="item.tools.length > 1 ? 'details' : 'div'"
            :class="item.tools.length > 1 ? ['chat-tool-run', toolRunStatus(item)] : 'chat-tool-solo'"
            ><summary v-if="item.tools.length > 1">
              <span :class="['tool-indicator', toolRunStatus(item)]">{{
                toolIndicator({ status: toolRunStatus(item) })
              }}</span><strong>{{ t("{count} tool calls", { count: item.tools.length }) }}</strong
              ><small>{{ toolRunStatus(item) === "running" ? runningLine(item) : shownTools(item) }}</small
              ><Icon class="chat-tool-chevron" name="chevron" :size="14" />
            </summary>
            <details v-for="tool in item.tools" :key="tool.id" class="chat-tool" :data-tool-id="tool.id">
              <summary>
                <span :class="['tool-indicator', tool.status]">{{ toolIndicator(tool) }}</span><strong
                  :title="tipOf(tool.name)"
                  >{{ toolName(tool.name)
                  }}<span v-if="hintOf(tool.name)" class="sr-only"> {{ hintOf(tool.name) }} </span
                  ><template v-if="tool.label"> · {{ tool.label }}</template></strong
                ><small>{{
                  tool.activity && tool.status === "running"
                    ? lastLine(tool.activity)
                    : t(
                        tool.status === "running"
                          ? running && !tool.ended
                            ? "Working…"
                            : "Session ended"
                          : tool.status === "failed"
                            ? "Failed"
                            : "Completed",
                      )
                }}</small
                ><span v-if="tool.stats" class="chat-tool-stats">{{ statsLine(tool.stats) }}</span
                ><span
                  v-else-if="sizeWorthShowing(tool)"
                  class="chat-tool-stats"
                  :title="t('Its result added about {count} tokens to the context', { count: tool.result_tokens! })"
                  >≈ {{ t("{count} tokens", { count: compactCount(tool.result_tokens!) }) }}</span
                ><em v-if="quietLine(tool)" class="chat-tool-stalled">{{ quietLine(tool) }}</em
                ><Icon class="chat-tool-chevron" name="chevron" :size="14" />
              </summary>
              <pre v-if="tool.activity" class="tool-activity">{{ tool.activity }}</pre>
              <div v-if="tool.children?.length" class="chat-tool-children">
                <details
                  v-for="entry in descendants(tool)"
                  :key="entry.tool.id"
                  class="chat-tool-nested"
                  :style="{ '--depth': entry.depth }"
                  :data-tool-id="entry.tool.id"
                >
                  <summary>
                    <span :class="['tool-indicator', entry.tool.status]">{{ toolIndicator(entry.tool) }}</span><strong
                      :title="tipOf(entry.tool.name)"
                      >{{ toolName(entry.tool.name)
                      }}<span v-if="hintOf(entry.tool.name)" class="sr-only"> {{ hintOf(entry.tool.name) }} </span
                      ><template v-if="entry.tool.label"> · {{ entry.tool.label }}</template></strong
                    ><small>{{
                      entry.tool.activity && entry.tool.status === "running"
                        ? lastLine(entry.tool.activity)
                        : t(
                            entry.tool.status === "running"
                              ? running && !entry.tool.ended
                                ? "Working…"
                                : "Session ended"
                              : entry.tool.status === "failed"
                                ? "Failed"
                                : "Completed",
                          )
                    }}</small
                    ><span v-if="entry.tool.stats" class="chat-tool-stats">{{ statsLine(entry.tool.stats) }}</span
                    ><span
                      v-else-if="sizeWorthShowing(entry.tool)"
                      class="chat-tool-stats"
                      :title="
                        t('Its result added about {count} tokens to the context', { count: entry.tool.result_tokens! })
                      "
                      >≈ {{ t("{count} tokens", { count: compactCount(entry.tool.result_tokens!) }) }}</span
                    ><em v-if="quietLine(entry.tool)" class="chat-tool-stalled">{{ quietLine(entry.tool) }}</em>
                  </summary>
                  <pre v-if="entry.tool.activity" class="tool-activity">{{ entry.tool.activity }}</pre>
                  <div v-if="entry.tool.text" class="tool-output">
                    <CopyButton :text="entry.tool.text" label="Copy output" compact />
                    <pre>{{ entry.tool.text }}</pre>
                  </div>
                </details>
              </div>
              <div v-if="tool.text" class="tool-output">
                <CopyButton :text="tool.text" label="Copy output" compact />
                <pre>{{ tool.text }}</pre>
              </div>
              <p v-else-if="!tool.activity && !tool.children?.length">
                {{ t("The client did not provide tool output.") }}
              </p>
            </details>
          </component>
          <!-- Beside the fold, not in it: the person approves the plan here. -->
          <OrchestratorPlan v-for="id in plannedIn(item)" :key="id" class="chat-plan" :requirement-id="id" />
        </template>
        <p
          v-else-if="item.type === 'approval'"
          :class="['chat-approval-record', { pending: !item.resolved }]"
          :title="item.automatic ? t(AUTO_APPROVED_NOTE) : undefined"
        >
          <Icon :name="item.resolved ? 'check' : 'shield'" :size="13" /><span>{{ t(approvalRecord(item).label) }}</span
          ><code v-if="approvalRecord(item).target" :title="approvalRecord(item).target">{{
            approvalRecord(item).target
          }}</code
          ><small>{{
            t(item.automatic ? "Auto-approved" : item.resolved ? "Resolved" : "Waiting for you below")
          }}</small>
        </p>
        <div
          v-else-if="item.type === 'setup'"
          :class="['chat-boundary', 'chat-setup', item.status]"
          :role="item.status === 'failed' ? 'alert' : undefined"
        >
          <span>{{
            t(
              item.status === "running"
                ? "Preparing the worktree…"
                : item.status === "completed"
                  ? "Worktree prepared"
                  : "Worktree setup failed",
            )
          }}</span>
          <p v-if="item.copy?.length || item.command">
            <code v-for="path in item.copy ?? []" :key="path">{{ path }}</code><code v-if="item.command">{{
              item.command
            }}</code>
          </p>
          <p v-if="item.status === 'running'">{{ t("The session starts in the worktree when this is done.") }}</p>
          <p v-else-if="item.status === 'failed'">
            {{ t("The session starts all the same; the agent can finish what the setup did not.") }}
          </p>
          <details v-if="item.log">
            <summary>{{ t("Output") }}</summary>
            <pre>{{ item.log }}</pre>
          </details>
        </div>
        <div v-else-if="item.type === 'configuration'" class="chat-boundary">
          <span
            >{{ t("New native context")
            }}<template v-if="item.profile_name">
              ·
              {{
                item.profile_name === "Isolated configuration"
                  ? t("Blank configuration · separate sign-in")
                  : item.profile_name
              }}</template
            ></span
          >
          <p>{{ t(item.text) }}</p>
        </div>
        <div v-else-if="item.type === 'restarted'" class="chat-boundary chat-restarted">
          <span>{{ restartedText(item) }}</span>
          <p>
            {{
              item.changes.length
                ? t("Changed: {changes}", {
                    changes: restartChangeLabels(item.changes)
                      .map(label => t(label))
                      .join(t(", ")),
                  })
                : t("The conversation continues.")
            }}
          </p>
        </div>
        <ChatFailure
          v-else-if="item.type === 'error'"
          :text="item.text"
          :retry="item.id === view.turnError && canRetry"
          :endpoint="item.id === failureId && canOpenEndpoint"
          @retry="retryTurn"
          @endpoint="openEndpointChoices"
        />
      </VirtualRows>
      <p v-if="waitingOnYou" class="chat-waiting" role="status"><i aria-hidden="true" />{{ t(waitingOnYou) }}</p>
      <div
        v-else-if="view.turn === 'running'"
        class="chat-working"
        :data-motion="workingMotion"
        :style="clientTone(session.provider)"
      >
        <ProviderIcon
          class="chat-working-mark"
          :data-motion="workingMotion"
          :provider="session.provider"
          :size="15"
        /><span class="chat-working-label" :aria-label="workingLabel"
          ><span
            v-for="(letter, index) in [...workingLabel]"
            :key="index"
            class="chat-working-letter"
            aria-hidden="true"
            :data-letter="letter"
            :style="{ '--i': index }"
            >{{ letter }}</span
          ></span
        >
      </div>
      <div v-if="supported && !loading && conversationRead && mode !== 'structured'" class="chat-native-note">
        <p>
          {{
            t(
              running
                ? "This session is running in the native client. End it there before enabling chat; it will not be taken over automatically."
                : "Enable chat explicitly to continue this native session in a conversation view.",
            )
          }}
        </p>
        <button class="chat-primary" :disabled="isPreview || actionBusy || running" @click="explicitOpen">
          {{ t("Enable conversation view") }}</button><button
          v-if="legacyAvailable"
          class="chat-link"
          @click="emit('legacy')"
        >
          {{ t("Open native client view") }}
        </button>
      </div>
    </div>
    <section
      v-if="dockAgents.length"
      ref="dock"
      :class="['subagent-dock', { collapsed: !dockOpen }]"
      :aria-label="t('Subagents')"
    >
      <header>
        <button type="button" class="subagent-dock-head" :aria-expanded="dockOpen" @click="dockOpen = !dockOpen">
          <span :class="['subagent-dock-dot', { idle: !dockRunning }]" /><strong>{{ dockHeading }}</strong
          ><small v-if="!dockOpen && dockAgents[0]!.activity">{{ lastLine(dockAgents[0]!.activity!) }}</small
          ><Icon class="subagent-dock-chevron" name="chevron" :size="14" /></button
        ><button
          v-if="dockAgents.some(agent => agent.status !== 'running')"
          type="button"
          class="subagent-dock-clear"
          @click="clearFinished"
        >
          {{ t("Clear finished") }}
        </button>
      </header>
      <ul v-if="dockOpen">
        <li
          v-for="agent in dockAgents"
          :key="agent.id"
          :class="['subagent-item', agent.status, { open: expandedAgent === agent.id }]"
        >
          <div class="subagent-row">
            <button
              type="button"
              class="subagent-toggle"
              :aria-expanded="expandedAgent === agent.id"
              @click="expandedAgent = expandedAgent === agent.id ? null : agent.id"
            >
              <span :class="['tool-indicator', agent.status]">{{ toolIndicator(agent) }}</span><strong
                ><Icon v-if="!SUBAGENT_TOOLS.has(agent.name)" class="subagent-kind" name="terminal" :size="12" />{{
                  agent.label || agent.name
                }}</strong
              ><small>{{
                agent.activity
                  ? lastLine(agent.activity)
                  : t(agent.status === "running" ? "Working…" : agent.status === "failed" ? "Failed" : "Completed")
              }}</small
              ><span v-if="agentStats(agent)" class="chat-tool-stats">{{ statsLine(agentStats(agent)!) }}</span
              ><em v-if="quietLine(agent)" class="chat-tool-stalled">{{ quietLine(agent) }}</em
              ><Icon class="subagent-chevron" name="chevron" :size="14" /></button
            ><button
              v-if="agent.status !== 'running'"
              type="button"
              class="subagent-dismiss"
              :aria-label="t('Dismiss')"
              :title="t('Dismiss')"
              @click="dismissAgent(agent.id)"
            >
              ×
            </button>
          </div>
          <div v-if="expandedAgent === agent.id" class="subagent-preview">
            <pre v-if="agent.activity" class="tool-activity subagent-log" @scroll="logScrolled">{{
              agent.activity
            }}</pre>
            <div v-if="agent.children?.length" class="chat-tool-children">
              <details
                v-for="entry in descendants(agent)"
                :key="entry.tool.id"
                class="chat-tool-nested"
                :style="{ '--depth': entry.depth }"
              >
                <summary>
                  <span :class="['tool-indicator', entry.tool.status]">{{ toolIndicator(entry.tool) }}</span><strong
                    :title="tipOf(entry.tool.name)"
                    >{{ toolName(entry.tool.name)
                    }}<span v-if="hintOf(entry.tool.name)" class="sr-only"> {{ hintOf(entry.tool.name) }} </span
                    ><template v-if="entry.tool.label"> · {{ entry.tool.label }}</template></strong
                  ><small>{{
                    entry.tool.activity && entry.tool.status === "running"
                      ? lastLine(entry.tool.activity)
                      : t(
                          entry.tool.status === "running"
                            ? entry.tool.ended
                              ? "Session ended"
                              : "Working…"
                            : entry.tool.status === "failed"
                              ? "Failed"
                              : "Completed",
                        )
                  }}</small
                  ><span v-if="agentStats(entry.tool)" class="chat-tool-stats">{{
                    statsLine(agentStats(entry.tool)!)
                  }}</span>
                </summary>
                <pre v-if="entry.tool.activity" class="tool-activity">{{ entry.tool.activity }}</pre>
                <div v-if="entry.tool.text" class="tool-output">
                  <CopyButton :text="entry.tool.text" label="Copy output" compact />
                  <pre>{{ entry.tool.text }}</pre>
                </div>
              </details>
            </div>
            <template v-if="!agent.activity && !agent.children?.length">
              <pre v-if="agent.text" class="subagent-log">{{ agent.text }}</pre>
              <p v-else class="subagent-empty">{{ t("Nothing reported yet.") }}</p></template
            >
          </div>
        </li>
      </ul>
    </section>
    <button
      v-if="!mobile && !followBottom && overflowing"
      class="chat-latest"
      :style="
        latestBottom !== undefined
          ? { bottom: latestBottom + (dockedApproval ? LATEST_DROP + 6 : 0) + 'px' }
          : undefined
      "
      @click="scrollToLatest(true)"
    >
      ↓ {{ t("Latest message") }}
    </button>
    <ChatApprovalDock
      v-if="dockedApproval"
      ref="approvalDock"
      :session="session"
      :pending="pendingApprovals"
      :index="dockedIndex"
      :answers="approvalAnswers"
      :busy="approvalBusy"
      :connected="streamState === 'connected'"
      :preview="isPreview"
      :open-file="openReference"
      @update:index="approvalIndex = $event"
      @approve="approve"
      @left="approvalsLeft"
    />
    <div :class="['chat-composer-wrap', { 'has-dock': !!$slots['before-composer'], 'is-phone': mobile }]">
      <slot name="before-composer" />
      <div v-if="orchestrator" :class="['chat-delivery-anchor', { 'is-phone': mobile }]">
        <Transition name="chat-delivery-toast">
          <div
            v-if="orchestrator && deliveryNote"
            :key="deliveryNote.messageId + deliveryNote.delivery"
            :class="['chat-delivery-toast', 'is-' + deliveryNote.tone]"
            role="status"
          >
            <Icon :name="deliveryNote.tone === 'info' ? 'clock' : 'info'" :size="14" /><span>{{
              deliveryNoteText
            }}</span
            ><button type="button" :aria-label="t('Dismiss')" @click="showDeliveryNote(undefined)">
              <Icon name="close" :size="12" />
            </button>
          </div>
        </Transition>
      </div>
      <form :class="['chat-composer', 'field-box', { 'is-phone': mobile }]" @submit.prevent="send()">
        <div v-if="branchConfirm" class="chat-endpoint-confirm">
          <strong>{{ t("Move this session to {branch}?", { branch: branchConfirm }) }}</strong>
          <p>
            {{
              t(
                "It restarts in that branch's worktree with a new native context; the conversation so far goes with the next message.",
              )
            }}
          </p>
          <div>
            <button type="button" :disabled="actionBusy" @click="moveToBranch(branchConfirm)">
              {{ t("Move to {branch}", { branch: branchConfirm }) }}</button><button
              type="button"
              @click="branchConfirm = ''"
            >
              {{ t("Cancel") }}
            </button>
          </div>
        </div>
        <div v-if="orchestrator && brainHandoff?.handed_off_to" class="chat-endpoint-confirm chat-brain-handed-off">
          <strong>{{ t("This super agent was handed off") }}</strong>
          <p>
            {{
              t(
                "Its open requirements, tickets and inbox moved to the new super agent. This conversation is kept as it was.",
              )
            }}
          </p>
          <div>
            <button type="button" :disabled="actionBusy" @click="openSuccessor">
              {{ t("Open the new super agent") }}
            </button>
          </div>
        </div>
        <div v-else-if="orchestrator && brainHandoff?.pending" class="chat-endpoint-confirm chat-brain-handed-off">
          <strong>{{
            t("Hands off to {provider} when this turn ends", {
              provider: providerLabel(brainHandoff.pending.provider),
            })
          }}</strong>
          <div>
            <button type="button" :disabled="actionBusy" @click="cancelPendingHandoff">
              {{ t("Cancel handoff") }}
            </button>
          </div>
        </div>
        <div
          v-else-if="orchestrator && brainHandoff?.switch_pending"
          class="chat-endpoint-confirm chat-brain-handed-off"
        >
          <strong>{{
            t("Switch to {provider} after this turn", { provider: providerLabel(brainHandoff.switch_pending.provider) })
          }}</strong>
          <div>
            <button type="button" :disabled="actionBusy" @click="cancelPendingSwitch">{{ t("Cancel switch") }}</button>
          </div>
        </div>
        <div v-if="switchTarget && orchestrator" class="chat-endpoint-confirm chat-handoff-confirm">
          <strong>{{
            t("Switch this chat to {provider} · {endpoint}?", {
              provider: providerLabel(switchTarget.provider),
              endpoint: switchTarget.name,
            })
          }}</strong>
          <p>
            {{
              t(
                "The new client gets recent messages and open work after this turn. Tickets and the inbox stay here. Tool output and permissions are left behind.",
              )
            }}
          </p>
          <div>
            <button type="button" :disabled="!canSwitchBrain" @click="confirmSwitch">
              {{ t(view.turn === "running" ? "Switch after this turn" : "Switch in this chat") }}
            </button>
            <button
              v-if="switchTarget.provider !== session.provider"
              type="button"
              :disabled="!canSwitchBrain"
              @click="
                handoffTarget = switchTarget;
                switchTarget = undefined;
              "
            >
              {{ t("Hand off to a new super agent…") }}
            </button>
            <button type="button" @click="switchTarget = undefined">{{ t("Cancel") }}</button>
          </div>
        </div>
        <div v-else-if="handoffTarget && orchestrator" class="chat-endpoint-confirm chat-handoff-confirm">
          <strong>{{
            t("Hand this super agent off to {provider}?", { provider: providerLabel(handoffTarget.provider) })
          }}</strong>
          <p>
            {{
              t(
                "A new super agent on {provider} · {endpoint} takes over the open requirements, tickets and inbox, with the recent conversation. This one stops, marked handed off; a turn in progress is finished first.",
                { provider: providerLabel(handoffTarget.provider), endpoint: handoffTarget.name },
              )
            }}
          </p>
          <div>
            <button type="button" :disabled="actionBusy" @click="confirmHandoff">
              {{ t("Hand off") }}</button><button type="button" @click="handoffTarget = undefined">
              {{ t("Cancel") }}
            </button>
          </div>
        </div>
        <div v-else-if="handoffTarget" class="chat-endpoint-confirm chat-handoff-confirm">
          <strong>{{
            t("Continue this conversation in {provider}?", { provider: providerLabel(handoffTarget.provider) })
          }}</strong>
          <p>
            {{
              t(
                "A new {provider} session saves this conversation and includes it with your next message. Tool output and files it opened are not carried over.",
                { provider: providerLabel(handoffTarget.provider) },
              )
            }}
          </p>
          <div>
            <button type="button" :disabled="actionBusy" @click="confirmHandoff">
              {{ t("Open in {provider}", { provider: providerLabel(handoffTarget.provider) }) }}</button><button
              type="button"
              @click="handoffTarget = undefined"
            >
              {{ t("Cancel") }}
            </button>
          </div>
        </div>
        <div v-if="launchFallback" class="chat-endpoint-confirm">
          <strong>{{ t("{model} could not be switched to mid-conversation", { model: launchFallbackName }) }}</strong>
          <p>
            {{
              t(
                "This endpoint refuses the availability check the client makes when switching models live. Starting the session on this model works instead, but begins a new native context: the conversation so far goes with the next message, without tool output.",
              )
            }}
          </p>
          <div>
            <button type="button" :disabled="!canConfigure" @click="applyModelAtLaunch">
              {{ t("Start a new context on this model") }}</button><button type="button" @click="launchFallback = ''">
              {{ t("Cancel") }}
            </button>
          </div>
        </div>
        <div v-if="endpointConfirm" class="chat-endpoint-confirm">
          <strong
            >{{ t("Apply this configuration change?")
            }}<span v-if="selectedProfile !== (session.endpoint_profile_id ?? '')" class="chat-endpoint-target"
              >→
              {{
                selectedProfile
                  ? profiles.find(p => p.id === selectedProfile)?.name
                  : t("Blank configuration · separate sign-in")
              }}<BalanceBadge :profile-id="selectedProfile" /></span
          ></strong>
          <p>
            {{
              t(
                "Only an idle session can switch. Its current bridge will close, and the next message starts a new native context with the conversation so far written ahead of it. Tool output is not carried over.",
              )
            }}
          </p>
          <div>
            <button type="button" :disabled="!canConfigure" @click="configure">
              {{ t("Confirm endpoint change") }}</button><button
              type="button"
              @click="
                endpointConfirm = false;
                selectedProfile = session.endpoint_profile_id ?? '';
                selectedEffort = '';
              "
            >
              {{ t("Cancel") }}
            </button>
          </div>
        </div>
        <div
          v-if="mentionsOpen"
          ref="suggestionList"
          class="chat-commands chat-mentions"
          role="listbox"
          :aria-label="t('Workspace files')"
        >
          <button
            v-for="(hit, index) in mentionHits"
            :key="hit.path"
            type="button"
            role="option"
            :aria-selected="index === mentionIndex"
            :class="{ highlighted: index === mentionIndex }"
            @mousedown.prevent="chooseMention(hit)"
            @mouseenter="mentionIndex = index"
          >
            <strong>{{ hit.name }}</strong><small>{{ hit.path }}</small></button
          ><small>{{ t("Files in this workspace · Enter or Tab to insert") }}</small>
        </div>
        <div
          v-if="hashOpen"
          ref="suggestionList"
          class="chat-commands chat-mentions chat-ref-picker"
          role="listbox"
          :aria-label="t('Reference a ticket or requirement')"
        >
          <button
            v-for="(option, index) in hashOptions"
            :key="option.value"
            type="button"
            role="option"
            :aria-selected="index === hashIndex"
            :class="{ highlighted: index === hashIndex }"
            @mousedown.prevent="chooseHash(option)"
            @mouseenter="hashIndex = index"
          >
            <Icon :name="option.ref.kind === 'requirement' ? 'layout' : 'ticket'" :size="12" /><strong>{{
              option.label
            }}</strong
            ><small
              >{{ option.ref.kind === "ticket" ? option.requirement + " · " : ""
              }}{{ t(targetState(option.state)) }}</small
            ></button
          ><small>{{ t("Reference in this message · Enter or Tab to add · Esc to close") }}</small>
        </div>
        <div
          v-if="commandsOpen"
          ref="suggestionList"
          class="chat-commands"
          role="listbox"
          :aria-label="t('Native client commands')"
        >
          <button
            v-for="(command, index) in commandMatches"
            :key="command"
            type="button"
            role="option"
            :aria-selected="index === commandIndex"
            :class="{ highlighted: index === commandIndex }"
            @mousedown.prevent="chooseCommand(command)"
            @mouseenter="commandIndex = index"
          >
            /{{ command }}</button
          ><small>{{ t("From this client · Enter or Tab to complete") }}</small>
        </div>
        <div v-if="queued.length || agentQueued" class="chat-queue" role="list" :aria-label="t('Queued messages')">
          <div v-if="agentQueued" class="chat-queued" role="listitem">
            <span class="chat-queued-mark">{{ t("Queued by Super Agent") }}</span>
            <p :title="agentQueued.held ?? agentQueued.text">
              {{ agentQueued.text
              }}<small v-if="agentQueued.held" class="chat-queued-files"> · {{ t("Waits: dispatch is paused") }}</small>
            </p>
          </div>
          <div v-if="queuePaused" class="chat-queue-paused" role="status">
            <span>{{ t("Paused after the page was reloaded. Nothing is sent until you go on.") }}</span><button
              type="button"
              class="small-button"
              @click="messageQueue.resume(session.id)"
            >
              {{ t("Continue") }}
            </button>
          </div>
          <div
            v-for="(item, index) in queued"
            :key="item.id"
            :class="['chat-queued', { 'is-held': item.held && item.held.why !== 'reloaded' }]"
            role="listitem"
          >
            <span class="chat-queued-mark">{{ index === 0 ? t("Next") : index + 1 }}</span>
            <p :title="item.text">
              {{ item.text.trim() || item.attachments?.map(file => file.name).join(", ")
              }}<small v-if="item.text.trim() && item.attachments?.length" class="chat-queued-files">
                · {{ t("{count} attached", { count: item.attachments.length }) }}</small
              >
            </p>
            <button v-if="item.held && item.held.why !== 'reloaded'" type="button" @click="retryQueued(item.id)">
              {{ t("Retry") }}</button><button
              v-if="view.turn === 'running' && !item.held"
              type="button"
              :title="t('Hand this to the running turn; the agent reads it at its next step')"
              :disabled="steering"
              @click="steerQueued(item.id)"
            >
              {{ t("Steer") }}</button
            ><button
              v-if="!item.held"
              type="button"
              :title="t('Interrupt the agent and send this now')"
              :disabled="queueWaits"
              @click="sendQueuedNow(item.id)"
            >
              {{ t("Send now") }}</button
            ><button type="button" :title="t('Move back into the message box')" @click="editQueued(item.id)">
              {{ t("Edit") }}</button
            ><button
              type="button"
              class="chat-queued-remove"
              :aria-label="t('Remove from queue')"
              @click="messageQueue.remove(session.id, item.id)"
            >
              ×
            </button>
            <small v-if="item.held && item.held.why !== 'reloaded'" class="chat-queued-why">{{
              heldNote(item.held)
            }}</small>
          </div>
          <small v-if="queued.length && queueWaits" class="chat-queue-waits">{{
            t("Deal with the message that may have been sent first; these wait for it.")
          }}</small>
          <small v-else-if="!queuePaused && !queued[0]?.held">{{ t("Sent in order when the agent finishes.") }}</small>
        </div>
        <div v-if="!isPreview && composerTargetGone" class="chat-target-strip is-gone" role="status">
          <Icon name="ticket" :size="13" /><span class="chat-target-strip-name is-whole">{{
            composerTargetGone.why === "closed"
              ? t("{target} is closed and takes no more messages. Nothing is sent until you choose who gets this.", {
                  target: composerTargetGone.name,
                })
              : composerTargetGone.why === "missing"
                ? t("{target} cannot be found any more. Nothing is sent until you choose who gets this.", {
                    target: composerTargetGone.name,
                  })
                : t("Checking whether {target} still takes messages…", { target: composerTargetGone.name })
          }}</span
          ><button type="button" @click="pickTarget('')">
            <Icon name="superAgent" :size="12" />{{ t("Send to the super agent instead") }}
          </button>
        </div>
        <div
          v-else-if="!isPreview && recipientDoubt"
          :class="['chat-target-strip', { 'is-parked': recipientStuck }]"
          role="status"
        >
          <Icon name="ticket" :size="13" /><span class="chat-target-strip-name is-whole">{{
            recipientDoubt.why === "reading"
              ? t("Checking whether this still goes to {target}…", { target: recipientDoubt.name })
              : recipientDoubt.why === "failed"
                ? t(
                    "Earlier messages could not be read, so it is not certain that this still goes to {target}. Nothing is sent until you choose who gets this.",
                    { target: recipientDoubt.name },
                  )
                : t(
                    "Too much has happened since {target} was chosen to be certain that this still goes there. Nothing is sent until you choose who gets this.",
                    { target: recipientDoubt.name },
                  )
          }}</span
          ><template v-if="recipientStuck"
            ><button v-if="recipientDoubt.why === 'failed'" type="button" @click="recipientLost = undefined">
              {{ t("Retry") }}</button
            ><button type="button" @click="address(draft, recipientDoubt.value, recipientDoubt.label)">
              <Icon name="ticket" :size="12" />{{ t("Keep sending to {target}", { target: recipientDoubt.name }) }}
            </button></template
          ><button type="button" @click="pickTarget('')">
            <Icon name="superAgent" :size="12" />{{ t("Send to the super agent instead") }}
          </button>
        </div>
        <div
          v-else-if="orchestrator && !isPreview && composerTarget?.ref.kind === 'ticket'"
          :class="['chat-target-strip', { 'is-parked': !composerTarget.worker }]"
          role="status"
        >
          <Icon name="ticket" :size="13" /><span class="chat-target-strip-name"
            >{{ t("Sending to ticket") }} <strong>{{ targetName(composerTarget) }}</strong></span
          ><small>{{
            composerTarget.worker
              ? t(targetState(composerTarget.state))
              : t("No worker yet: the message waits until one starts")
          }}</small
          ><button type="button" @click="pickTarget('')">
            <Icon name="superAgent" :size="12" />{{ t("Send to the super agent instead") }}
          </button>
        </div>
        <div v-if="!isPreview && passedOver" class="chat-target-strip is-lapsed" role="status">
          <Icon :name="composerTargetValue ? 'ticket' : 'superAgent'" :size="13" /><span
            class="chat-target-strip-name is-whole"
            >{{
              passedOver.why === "joined"
                ? t("Part of this was written for {target}. All of it now goes to {now}.", {
                    target: passedOver.name,
                    now: composerTarget ? targetName(composerTarget) : t("Super agent"),
                  })
                : t("The super agent replied, so this now goes to the super agent.")
            }}<template v-if="!passedOver.open">
              {{ t("{target} takes no more messages.", { target: passedOver.name }) }}</template
            ></span
          ><button v-if="passedOver.open" type="button" @click="restorePassedOver">
            <Icon :name="passedOver.value ? 'ticket' : 'superAgent'" :size="12" />{{
              passedOver.why === "joined"
                ? t("Send all of it to {target}", { target: passedOver.name })
                : t("Keep sending to {target}", { target: passedOver.name })
            }}</button
          ><button
            type="button"
            class="chat-target-strip-close"
            :aria-label="t('Dismiss')"
            @click="draft.passedOver = undefined"
          >
            <Icon name="close" :size="11" />
          </button>
        </div>
        <ChatReferenceEditor
          v-if="orchestrator && !isPreview"
          ref="referenceEditor"
          :key="session.id"
          :text="draft.text"
          :references="draft.references"
          :targets="composerTargets"
          :label="t('Message your agent')"
          :title="keyHint"
          :placeholder="composerPlaceholder"
          :disabled="composerDisabled"
          :touch-first="touchFirst"
          :composing="composing"
          @edit="editReferenceDraft"
          @caret="updateCaret"
          @focus="composerFocused"
          @paste="pasteFiles"
          @drop="dropFiles"
          @composition="composing = $event"
          @keydown="keydown"
        />
        <textarea
          v-else
          ref="composerInput"
          data-pane-input
          :enterkeyhint="touchFirst ? 'enter' : undefined"
          v-model="draft.text"
          :aria-label="t('Message your agent')"
          :title="keyHint"
          :placeholder="composerPlaceholder"
          rows="2"
          :disabled="composerDisabled"
          @focus="composerFocused"
          @paste="pasteFiles"
          @dragover.prevent
          @drop="dropFiles"
          @compositionstart="composing = true"
          @compositionend="composing = false"
          @keydown="keydown"
          @keyup="syncCaret"
          @click="syncCaret"
          @input="syncCaret"
        />
        <button
          v-if="mobile && !followBottom && overflowing"
          type="button"
          class="chat-jump mobile-surface-button"
          :aria-label="t('Latest message')"
          :title="t('Latest message')"
          @click="scrollToLatest(true)"
        >
          <Icon name="arrow" :size="18" />
        </button>
        <ul v-if="attachments.length" class="chat-attachments" :aria-label="t('Attached files')">
          <li v-for="file in attachments" :key="file.path">
            <Icon name="file" :size="13" /><span class="chat-attachment-name" :title="file.path">{{ file.name }}</span
            ><small v-if="file.bytes">{{ formatBytes(file.bytes) }}</small
            ><button
              type="button"
              :aria-label="t('Remove {name}', { name: file.name })"
              @click="removeAttachment(file.path)"
            >
              <Icon name="close" :size="12" />
            </button>
          </li>
        </ul>
        <button
          v-if="endpointProblem"
          type="button"
          class="chat-endpoint-warning"
          :disabled="!canOpenEndpoint"
          @click="openEndpointChoices"
        >
          <Icon name="info" :size="13" /><span>{{ endpointProblem }}</span
          ><strong>{{ t("Switch endpoint") }}</strong>
        </button>
        <Transition name="chat-candidates">
          <div v-if="candidatesOpen" class="chat-candidates" role="listbox" :aria-label="t('Possible targets')">
            <span class="chat-candidates-lead"><Icon name="spark" :size="12" />{{ t("Did you mean") }}</span>
            <button
              v-for="(target, index) in composerCandidates"
              :key="target.value"
              type="button"
              role="option"
              :aria-selected="index === candidateIndex"
              :class="{ highlighted: index === candidateIndex }"
              :title="targetName(target) + ' · ' + t(targetState(target.state))"
              @mousedown.prevent="bindCandidate(target)"
              @mouseenter="candidateIndex = index"
            >
              <Icon :name="target.ref.kind === 'requirement' ? 'layout' : 'ticket'" :size="12" /><span>{{
                target.label
              }}</span
              ><small>{{ t(targetState(target.state)) }}</small>
            </button>
            <small class="chat-candidates-hint">{{
              t("Tab to bind · Esc to close · binding sends nothing")
            }}</small><button
              type="button"
              class="chat-candidates-close"
              :aria-label="t('Dismiss')"
              @mousedown.prevent="dismissCandidates"
            >
              <Icon name="close" :size="11" />
            </button>
          </div>
        </Transition>
        <div ref="chipRow" class="chat-composer-controls">
          <input
            ref="fileInput"
            class="sr-only"
            type="file"
            multiple
            :disabled="isPreview || uploading"
            @change="pickAttachments"
          /><button
            type="button"
            class="chat-attach"
            :aria-label="t(uploading ? 'Uploading…' : 'Attach files')"
            :title="t(orchestrator ? 'Attach files' : 'Attach files to this workspace')"
            :disabled="isPreview || uploading || !supported"
            @click="fileInput?.click()"
          >
            <Icon name="plus" :size="18" />
          </button>
          <div
            ref="chipStrip"
            :class="['chat-chip-strip', { held: chipsHeld, pending: chipsPending, waited: chipsWaited }]"
          >
            <BrainTargetChip
              v-if="orchestrator && !isPreview"
              :targets="composerTargets"
              :value="composerTargetValue"
              :recent="recentTargets"
              :gone="composerTargetGone"
              @pick="pickTarget"
              @copy="copyComposerReference"
            /><ChatBranchChip
              v-if="!orchestrator && repoState"
              ref="branchMenu"
              :session="session"
              :branch="sessionBranch"
              :directory-branch="directoryBranch"
              :choices="branchChoices"
              :busy="actionBusy || turnBusy"
              :isolated-base="isolatedBase"
              :can-open-git="!!workspaceGit && !isPreview"
              @opened="!isPreview && loadRepo()"
              @pick="pickBranch"
              @review="reviewing = true"
              @open-git="openWorkspaceGit"
            /><ChipMenu
              v-if="!mobile"
              ref="endpointMenu"
              class="chat-endpoint"
              :caption="t('Endpoint profile')"
              :label="endpointName"
              :disabled="!canOpenEndpoint"
              @opened="refreshEndpointChoices"
              ><template #mark><ProviderIcon :provider="session.provider" :size="14" /></template
              ><template #badge
                ><BalanceBadge v-if="!isPreview" :profile-id="session.endpoint_profile_id" compact
              /></template>
              <ChatEndpointChoices
                :session="session"
                :profiles="endpointChoices"
                :selected="selectedProfile"
                :configurable="endpointConfigurable"
                :name="endpointName"
                :handoffs="handoffChoices"
                :in-place="inPlace"
                :new-brain-only="!!orchestrator && !inPlace"
                :preview="isPreview"
                @pick="pickEndpoint"
                @handoff="pickHandoff"
                @manage="
                  endpointMenu?.close(true);
                  emit('profiles');
                " /></ChipMenu
            ><span v-if="booting" class="chat-boot-chip" role="status"
              ><ProviderIcon
                class="chat-working-mark"
                :data-motion="workingMotion"
                :provider="session.provider"
                :size="12"
              />{{ t("Starting…") }}</span
            ><span v-else-if="chipsPending" class="chat-chip-place" aria-hidden="true" /><ChatModelChip
              v-if="tunableModel || (mobile && !isPreview)"
              ref="modelMenu"
              :session="session"
              :models="models"
              :current="currentModel"
              :tunable="tunableModel"
              :pickable="canPickModel"
              :openable="canOpenEndpoint"
              :endpoint-name="endpointName"
              :endpoint-catalog="endpointCatalog"
              :from-endpoint="profileCatalog.length > 0"
              @pick="pickModel"
              @opened="mobile && refreshEndpointChoices()"
              ><ChatEndpointChoices
                v-if="mobile"
                card
                :session="session"
                :profiles="endpointChoices"
                :selected="selectedProfile"
                :configurable="endpointConfigurable"
                :name="endpointName"
                :handoffs="handoffChoices"
                :in-place="inPlace"
                :new-brain-only="!!orchestrator && !inPlace"
                :preview="isPreview"
                @pick="pickEndpoint"
                @handoff="pickHandoff"
                @manage="
                  modelMenu?.close();
                  emit('profiles');
                " /></ChatModelChip
            ><CodexSpeed
              v-if="session.provider === 'codex' && !isPreview"
              ref="speedChip"
              :key="session.id + '/' + session.configuration_revision"
              :session-id="session.id"
              :refresh="speedRefresh"
            /><ChatEffortChip
              v-if="effortChoices.length"
              :choices="effortChoices"
              :live="liveEffort"
              :inherited="endpointEffort"
              :resolved="view.effortDefault ? view.effort : undefined"
              :manual="manualEffort"
              :configurable="canConfigure"
              :adjustable="canPickModel"
              @pick="pickEffort"
            /><ChatPermissionChip
              v-if="permissionChoices.length"
              :choices="permissionChoices"
              :live="livePermission"
              :changeable="canChangePermission"
              @pick="pickPermission"
            />
          </div>
          <span class="chat-usage"
            ><ContextTip
              v-if="usageText || contextMeter(ringUsage)"
              :usage="ringUsage"
              :reported="view.usage.context_window"
              :configured="modelContext?.configured?.tokens"
              :text="usageText"
              ><ContextRing
                :usage="ringUsage"
                :reported="view.usage.context_window"
                :configured="modelContext?.configured?.tokens"
              /><span v-if="usageText" class="chat-usage-text"
                ><Icon name="chart" :size="14" /><span>{{ usageText }}</span></span
              ></ContextTip
            ></span
          ><template v-if="view.turn === 'running' && canQueue"
            ><button
              type="button"
              class="chat-send chat-steer-send"
              :aria-label="t('Steer the running turn')"
              :title="t('Steer the running turn (Enter)')"
              :disabled="steering || composerTargetClosed || recipientStuck"
              @mousedown.prevent
              @click="send()"
            >
              ↪</button
            ><ChipMenu ref="steerMenu" class="chat-steer-more" :label="''" :title="t('Other ways to send')"
              ><nav :aria-label="t('Other ways to send')">
                <button
                  type="button"
                  @click="
                    steerMenu?.close(true);
                    send();
                  "
                >
                  <strong>{{ t("Steer") }}</strong><small>{{
                    t("The agent reads it at its next step, without stopping. Enter")
                  }}</small></button
                ><button
                  type="button"
                  @click="
                    steerMenu?.close(true);
                    send(true);
                  "
                >
                  <strong>{{ t("After this turn") }}</strong><small>{{
                    t("Sent as its own turn when this one ends. ⌥/Alt+Enter")
                  }}</small></button
                ><button
                  v-if="composerTarget?.ref.kind !== 'ticket'"
                  type="button"
                  class="danger"
                  @click="interruptWithDraft"
                >
                  <strong>{{ t("Interrupt and send") }}</strong><small>{{
                    t("Stops the current turn; its unfinished work stops too.")
                  }}</small>
                </button>
              </nav></ChipMenu
            ></template
          ><button
            v-if="view.turn === 'running'"
            type="button"
            class="chat-send chat-stop"
            :aria-label="t('Cancel turn')"
            :disabled="isPreview || actionBusy"
            @click="interrupt"
          >
            ■</button
          ><button
            v-else
            class="chat-send"
            type="submit"
            :aria-label="t('Send message')"
            :disabled="!canSend || composerTargetClosed || recipientStuck"
            @mousedown.prevent
          >
            ↑
          </button>
        </div>
      </form>
    </div>
    <TaskReviewDialog v-if="reviewing" :session="session" @close="reviewing = false" @done="taskDone" />
  </section>
</template>

<style scoped>
/* In the super agent's pane the brain speaks as the super agent, under its mark. */
.chat-super-agent-mark {
  --icon-color: var(--accent);
}
.chat-pane {
  height: 100%;
  min-height: 0;
  min-width: 0;
  display: flex;
  flex-direction: column;
  position: relative;
  background: var(--surface);
  color: var(--ink);
  container-type: inline-size;
  /* The side margin the conversation, the composer and what docks between them
     share, so their edges line up at every width. */
  --chat-gutter: clamp(14px, 5cqw, 44px);
}
.chat-header {
  display: flex;
  align-items: center;
  gap: 11px;
  min-height: 58px;
  flex-shrink: 0;
  padding: 8px 18px;
  border-bottom: 1px solid var(--border);
  background: var(--surface);
}
.chat-provider {
  display: grid;
  place-items: center;
  width: 38px;
  height: 38px;
  border-radius: var(--radius-lg);
  background: var(--client-soft);
  color: var(--client-ink);
}
.chat-heading {
  flex: 1;
  min-width: 0;
}
.chat-heading strong {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--text-base);
  font-weight: 600;
}
.chat-heading small {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 5px;
  font-size: var(--text-xs);
  color: var(--muted);
}
.chat-status-dot {
  width: 6px;
  height: 6px;
  background: var(--focus);
  border-radius: 50%;
}
.chat-status-dot.working {
  background: #c9a351;
}
.chat-menu {
  position: relative;
}
.chat-menu summary {
  list-style: none;
  display: grid;
  place-items: center;
  width: 44px;
  height: 44px;
  font-size: var(--text-2xl);
  cursor: pointer;
  border-radius: var(--radius-md);
}
.chat-menu summary::-webkit-details-marker {
  display: none;
}
.chat-menu nav {
  position: absolute;
  right: 0;
  top: 44px;
  z-index: 20;
  min-width: 205px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  padding: 5px;
  box-shadow:
    var(--shadow-lg),
    inset 0 1px 0 var(--card-highlight);
} /* The same row as every other menu (ContextMenu, SessionCommonActions), at its type size. */
.chat-menu button {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  min-height: 30px;
  border: 0;
  background: none;
  text-align: left;
  padding: 6px 9px;
  font-size: var(--text-sm);
  color: var(--ink-soft);
  border-radius: var(--radius-sm);
  cursor: pointer;
}
.chat-menu button:hover,
.chat-menu summary:hover {
  background: var(--fill);
  color: var(--ink);
}
.chat-timeline {
  min-height: 0;
  flex: 1;
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 20px var(--chat-gutter);
}
.chat-welcome {
  max-width: 470px;
  text-align: center;
  margin: clamp(20px, 6cqh, 70px) auto 32px;
}
.chat-welcome-mark {
  display: grid;
  place-items: center;
  width: 64px;
  height: 64px;
  border-radius: var(--radius-xl);
  background: var(--teal-soft);
  color: var(--teal);
  margin: 0 auto 18px;
}
.chat-welcome h3 {
  font-size: var(--text-2xl);
  font-weight: 600;
  letter-spacing: -0.6px;
  margin: 0 0 10px;
}
.chat-welcome p {
  font-size: var(--text-md);
  line-height: 1.8;
  color: var(--ink-soft);
  max-width: 330px;
  margin: 0 auto;
}
.chat-context-chip {
  display: inline-block;
  max-width: 100%;
  overflow-wrap: anywhere;
  margin-top: 17px;
  border: 1px solid var(--border);
  background: var(--bg);
  border-radius: var(--radius-xl);
  padding: 7px 12px;
  font-size: var(--text-xs);
  color: var(--ink-soft);
}
.chat-message {
  max-width: 48rem;
  margin: 0 auto 12px;
  min-width: 0;
}
.chat-message.user {
  max-width: min(82%, 48rem);
  margin-left: auto;
  margin-right: 0;
  background: var(--sunken);
  border: 1px solid var(--border);
  border-radius: var(--radius-xl) var(--radius-xl) var(--radius-sm) var(--radius-xl);
  padding: 12px 16px;
  box-shadow: inset 0 1px 0 var(--card-highlight);
}
.chat-message-label {
  display: flex;
  align-items: center;
  gap: 7px;
  color: var(--ink-soft);
  font-size: var(--text-xs);
  margin-bottom: 6px;
  font-weight: 600;
  letter-spacing: 0;
}
.chat-message.user .chat-message-label {
  color: var(--muted);
}
.chat-message :deep(.chat-markdown) {
  font-family: var(--font-chat);
  font-size: var(--text-base);
  line-height: 1.6;
  letter-spacing: 0;
  overflow-wrap: anywhere;
}
.chat-message :deep(p) {
  margin: 0 0 10px;
  white-space: pre-wrap;
}
.chat-message :deep(p:last-child) {
  margin-bottom: 0;
}
.chat-tool {
  max-width: 48rem;
  margin: 0 auto 6px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--sunken);
  overflow: hidden;
}
.chat-tool summary {
  display: flex;
  align-items: center;
  gap: 9px;
  min-height: 46px;
  padding: 8px 13px;
  cursor: pointer;
  list-style: none;
}
.chat-tool summary::-webkit-details-marker {
  display: none;
}
.chat-tool strong {
  font: 400 var(--text-xs)/1.4 var(--mono);
  flex: 1;
  min-width: 0;
  overflow-wrap: anywhere;
}
.chat-tool small {
  font-size: var(--text-xs);
  color: var(--muted);
}
.tool-indicator {
  color: var(--teal);
}
.tool-indicator.failed {
  color: var(--danger);
}
.tool-indicator.running {
  color: var(--warn-ink);
}
.chat-tool pre {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font: var(--text-xs)/1.65 var(--mono);
  padding: 13px;
  margin: 0;
  max-height: 360px;
  overflow: auto;
  border-top: 1px solid var(--border);
}
.chat-tool p {
  padding: 12px;
  font-size: var(--text-sm);
  color: var(--ink-soft);
}
.chat-primary,
.chat-endpoint-confirm button {
  min-height: 44px;
  padding: 8px 15px;
  border-radius: var(--radius-md);
  border: 1px solid var(--line);
  background: var(--surface);
  color: var(--ink-soft);
  font-size: var(--text-sm);
  cursor: pointer;
}
.chat-primary,
.chat-endpoint-confirm button:first-child {
  background: var(--teal);
  color: var(--on-accent);
  border-color: var(--teal);
}
.chat-boundary {
  text-align: center;
  margin: 28px 0;
  border-block: 1px solid var(--border);
  padding: 17px;
  color: var(--ink-soft);
  font-size: var(--text-xs);
}
.chat-boundary > span {
  font-weight: 600;
  color: var(--teal);
}
.chat-boundary p {
  margin: 7px 0;
  overflow-wrap: anywhere;
}
.chat-boundary small {
  font-size: var(--text-xs);
}
.chat-setup code {
  display: inline-block;
  margin: 2px 3px;
  padding: 1px 6px;
  border-radius: var(--radius-sm);
  background: var(--fill);
  font: var(--text-xs) var(--mono);
  overflow-wrap: anywhere;
}
.chat-setup.failed > span {
  color: var(--danger-ink);
}
.chat-setup details {
  margin-top: 6px;
  text-align: left;
}
.chat-setup summary {
  text-align: center;
  cursor: pointer;
  color: var(--muted);
}
.chat-setup pre {
  max-height: 240px;
  overflow: auto;
  margin: 6px 0 0;
  padding: 8px 10px;
  border-radius: var(--radius-sm);
  background: var(--fill);
  font: var(--text-xs)/1.5 var(--mono);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.chat-notice,
.chat-alert,
.chat-history-notice,
.chat-native-note {
  padding: 10px 16px;
  font-size: var(--text-sm);
  line-height: 1.7;
  overflow-wrap: anywhere;
}
.chat-notice {
  flex-shrink: 0;
  background: var(--teal-soft);
  border-bottom: 1px solid var(--teal-line);
  color: var(--teal-deep);
}
.chat-alert {
  background: var(--danger-soft);
  color: var(--danger-ink);
  border-radius: var(--radius-md);
  margin: 8px 12px;
  flex-shrink: 0;
}
.chat-alert button {
  background: none;
  border: 0;
  color: inherit;
  text-decoration: underline;
  min-height: 44px;
  padding: 8px;
}
.chat-history-notice {
  text-align: center;
  color: var(--ink-soft);
  background: var(--bg);
  border-radius: var(--radius-md);
}
.chat-native-note {
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  text-align: center;
  margin: 18px 0;
}
.chat-link {
  min-height: 44px;
  padding: 8px;
  border: 0;
  background: none;
  color: var(--teal);
  font-size: var(--text-sm);
  text-decoration: underline;
  cursor: pointer;
} /* The client's own mark turning is the whole indicator: it says which agent
   is thinking as well as that it is, which three neutral dots never did. */
.chat-working {
  display: flex;
  align-items: center;
  gap: 8px;
  color: var(--ink-soft);
  font-size: var(--text-sm);
  margin: 12px auto;
  max-width: 48rem;
  animation: chat-working-in var(--duration-normal) var(--ease-out);
}
.chat-waiting {
  display: flex;
  align-items: center;
  gap: 8px;
  max-width: 48rem;
  margin: 8px auto 12px;
  color: var(--warn-ink);
  font-size: var(--text-sm);
}
.chat-waiting > i {
  flex: none;
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--warn);
}
@keyframes chat-working-in {
  from {
    opacity: 0;
    transform: translateY(4px);
  }
}
.chat-working-mark {
  animation: chat-spin 2.6s cubic-bezier(0.45, 0.05, 0.35, 1) infinite;
  transform-origin: 50% 50%;
  will-change: transform;
}
/* The words follow the mark. A lopsided mark hops (a turn would only tumble
   it) and, as it lands, the hop runs on through the words, letter by letter,
   each lifting in the client's colour; under a turning mark the same wave
   rides each surge. One beat for both, so they read as one movement. */
.chat-working {
  --beat: 2.2s;
}
.chat-working[data-motion="spin"] {
  --beat: 2.6s;
}
/* Small, and mostly still: a lift that eases out, a fall that eases in, a
   landing that gives a little and settles, then half the beat at rest. */
.chat-working-mark[data-motion="hop"] {
  animation: chat-mark-hop var(--beat, 2.2s) linear infinite;
  transform-origin: 50% 100%;
}
@keyframes chat-mark-hop {
  0% {
    transform: none;
    animation-timing-function: cubic-bezier(0.4, 0, 0.6, 1);
  }
  7% {
    transform: scale(1.05, 0.95);
    animation-timing-function: cubic-bezier(0.2, 0.6, 0.35, 1);
  }
  21% {
    transform: translateY(-3.5px) scale(0.98, 1.02);
    animation-timing-function: cubic-bezier(0.55, 0, 0.8, 0.4);
  }
  31% {
    transform: scale(1.04, 0.96);
    animation-timing-function: cubic-bezier(0.3, 0, 0.3, 1);
  }
  40% {
    transform: scale(0.99, 1.01);
    animation-timing-function: ease-in-out;
  }
  48%,
  100% {
    transform: none;
  }
}
.chat-working-label {
  display: inline-flex;
  white-space: pre;
}
/* Each letter's light overlaps a few of its neighbours', so the wave reads
   as a narrow band of colour passing through, not letters blinking one by
   one, nor the whole line flashing at once. */
.chat-working-letter {
  position: relative;
  display: inline-block;
  color: var(--ink-soft);
  animation: chat-wave var(--beat) ease-in-out infinite;
  animation-delay: calc(var(--beat) * 0.28 + var(--i) * 60ms);
}
/* The colour is a second letter over the first, which fades in: a letter that
   changes colour is painted again every frame, for as long as the turn runs. */
.chat-working-letter::after {
  content: attr(data-letter);
  position: absolute;
  inset: 0;
  color: color-mix(in srgb, var(--client-ink, var(--teal)) 78%, var(--ink));
  opacity: 0;
  animation: chat-wave-light var(--beat) ease-in-out infinite;
  animation-delay: inherit;
}
@keyframes chat-wave {
  0%,
  16%,
  100% {
    transform: none;
  }
  7% {
    transform: translateY(-1.5px);
  }
}
@keyframes chat-wave-light {
  0%,
  16%,
  100% {
    opacity: 0;
  }
  7% {
    opacity: 1;
  }
}
@keyframes chat-spin {
  0% {
    transform: rotate(0) scale(1);
    opacity: 0.75;
  }
  24% {
    transform: rotate(155deg) scale(1.09);
    opacity: 1;
  }
  46% {
    transform: rotate(183deg) scale(1);
    opacity: 0.8;
  }
  74% {
    transform: rotate(348deg) scale(1.06);
    opacity: 1;
  }
  100% {
    transform: rotate(360deg) scale(1);
    opacity: 0.75;
  }
}
@keyframes chat-breathe {
  0%,
  100% {
    opacity: 0.6;
  }
  50% {
    opacity: 1;
  }
}
.chat-latest {
  position: absolute;
  z-index: 3;
  bottom: 180px;
  align-self: center;
  height: 24px;
  border: 0;
  background: var(--elevated);
  color: var(--accent-ink);
  box-shadow: var(--shadow-sm);
  border-radius: var(--radius-full);
  padding: 0 10px;
  font-size: var(--text-xs);
  line-height: 24px;
}
/* A small pill, with a finger-sized target around it. */
.chat-latest::after {
  content: "";
  position: absolute;
  inset: -10px -4px;
}
/* Super agent's pane: where a message went and how it fared, quietly beside it. */
.chat-delivery-anchor {
  position: relative;
  height: 0;
  width: calc(100% - 32px);
  max-width: 48rem;
  margin: 0 auto;
}
.chat-delivery-anchor.is-phone {
  width: calc(100% - 20px);
}
.chat-sent-target {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  min-width: 0;
  max-width: 16em;
  margin-right: 4px;
  padding: 1px 7px;
  border-radius: var(--radius-full);
  background: var(--accent-soft);
  color: var(--accent-ink);
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.chat-sent-target svg {
  flex-shrink: 0;
}
.chat-sent-state {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  margin-left: 8px;
  font-size: var(--text-xs);
  color: var(--faint);
  vertical-align: middle;
  white-space: nowrap;
}
.chat-sent-state i {
  width: 6px;
  height: 6px;
  border-radius: var(--radius-full);
  background: var(--ok);
}
.chat-sent-state.is-queued i {
  background: var(--info);
  animation: chat-sent-pulse 1.6s ease-in-out infinite;
}
.chat-sent-state.is-parked,
.chat-sent-state.is-uncertain {
  color: var(--warn-ink);
}
.chat-sent-state.is-parked i,
.chat-sent-state.is-uncertain i {
  background: var(--warn);
}
.chat-sent-state.is-closed,
.chat-sent-state.is-failed {
  color: var(--danger-ink);
}
.chat-sent-state.is-closed i,
.chat-sent-state.is-failed i {
  background: var(--danger);
}
@keyframes chat-sent-pulse {
  50% {
    opacity: 0.35;
  }
}
.chat-pane.is-phone .chat-message.user:is(.has-sent, .is-outgoing) .chat-message-foot {
  display: block;
}
.chat-message.is-outgoing {
  position: relative;
}
/* Set aside, it is no part of the conversation that goes on around it. */
.chat-message.is-aside > .chat-markdown,
.chat-message.is-aside > .chat-attached-images {
  opacity: 0.6;
}
.chat-message.is-outgoing .chat-message-foot {
  min-height: 0;
  margin-top: 0;
}
.chat-pane.is-phone .chat-message.user.has-sent .chat-message-actions {
  display: none;
}
/* Only an out-of-the-ordinary result raises this, and it leaves on its own. */
.chat-delivery-toast {
  position: absolute;
  left: 50%;
  bottom: 10px;
  z-index: 5;
  display: flex;
  align-items: flex-start;
  gap: 8px;
  width: max-content;
  max-width: min(32rem, calc(100% - 16px));
  padding: 8px 8px 8px 12px;
  border: 1px solid var(--info-line);
  border-radius: var(--radius-lg);
  background: var(--elevated);
  box-shadow: var(--shadow-lg);
  color: var(--info-ink);
  font-size: var(--text-sm);
  line-height: 1.5;
  transform: translateX(-50%);
}
.chat-delivery-toast > svg {
  flex-shrink: 0;
  margin-top: 3px;
}
.chat-delivery-toast.is-warning {
  border-color: var(--warn-line);
  color: var(--warn-ink);
}
.chat-delivery-toast.is-danger {
  border-color: var(--danger-line);
  color: var(--danger-ink);
}
.chat-delivery-toast > span {
  color: var(--ink-soft);
}
.chat-delivery-toast > button {
  flex-shrink: 0;
  display: grid;
  place-items: center;
  width: 22px;
  height: 22px;
  border: 0;
  border-radius: var(--radius-full);
  background: none;
  color: var(--muted);
  cursor: pointer;
}
.chat-delivery-toast > button:hover {
  background: var(--fill);
  color: var(--ink);
}
.chat-delivery-toast-enter-active,
.chat-delivery-toast-leave-active {
  transition:
    opacity var(--duration-fast),
    transform var(--duration-fast);
}
/* Gone already: what it still covers takes the clicks. */
.chat-delivery-toast-leave-active {
  pointer-events: none;
}
.chat-delivery-toast-enter-from,
.chat-delivery-toast-leave-to {
  opacity: 0;
  transform: translate(-50%, 6px);
}
/* Rule-based candidates at the tail of the box: offered, never bound on their own. */
/* Where a message to a ticket goes, said above the box before it is sent. */
.chat-target-strip {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  margin: 2px 0 6px;
  padding: 5px 6px 5px 9px;
  border: 1px solid var(--accent-line);
  border-radius: var(--radius-md);
  background: var(--accent-soft);
  color: var(--accent-ink);
  font-size: var(--text-xs);
}
.chat-target-strip.is-parked,
.chat-target-strip.is-lapsed {
  border-color: var(--warn-line);
  background: var(--warn-soft);
  color: var(--warn-ink);
}
.chat-target-strip.is-gone {
  border-color: var(--danger-line);
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.chat-target-strip-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* What has changed is read to its end, however long the name in it is. */
.chat-target-strip-name.is-whole {
  flex: 1 1 14em;
  white-space: normal;
  overflow-wrap: anywhere;
}
.chat-target-strip > small {
  color: var(--muted);
}
.chat-target-strip > button:not(.chat-target-strip-close) {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  min-height: 24px;
  margin-left: auto;
  padding: 0 9px;
  border: 1px solid var(--line);
  border-radius: var(--radius-full);
  background: var(--surface);
  color: var(--ink);
  font-size: var(--text-xs);
  cursor: pointer;
}
.chat-target-strip > button:not(.chat-target-strip-close):hover {
  border-color: var(--accent);
}
.chat-target-strip-close {
  display: grid;
  place-items: center;
  width: 20px;
  height: 20px;
  border: 0;
  border-radius: var(--radius-full);
  background: none;
  color: var(--muted);
  cursor: pointer;
}
.chat-sent-actions {
  display: inline-flex;
  gap: 4px;
  margin-left: 6px;
  vertical-align: middle;
}
.chat-sent-actions button {
  padding: 0 7px;
  min-height: 20px;
  border: 1px solid var(--line);
  border-radius: var(--radius-full);
  background: var(--surface);
  color: var(--ink-soft);
  font-size: var(--text-xs);
  cursor: pointer;
}
.chat-sent-actions button:hover:not(:disabled) {
  border-color: var(--accent);
  color: var(--accent-ink);
}
.chat-sent-state.is-withdrawn {
  color: var(--muted);
}
.chat-sent-state.is-withdrawn i {
  background: var(--muted);
}
.chat-candidates {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 5px;
  margin: 2px 0 6px;
  padding: 5px 6px;
  border: 1px dashed var(--accent-line);
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--accent-soft) 55%, transparent);
  font-size: var(--text-xs);
}
.chat-candidates-lead {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--accent-ink);
  font-weight: 600;
}
.chat-candidates > button[role="option"] {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  max-width: 100%;
  min-height: 26px;
  padding: 0 9px;
  border: 1px solid var(--line);
  border-radius: var(--radius-full);
  background: var(--surface);
  color: var(--ink-soft);
  font-size: var(--text-xs);
  cursor: pointer;
  transition:
    background var(--duration-fast),
    border-color var(--duration-fast);
}
.chat-candidates > button[role="option"] > span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 18em;
}
.chat-candidates > button[role="option"] small {
  color: var(--muted);
}
.chat-candidates > button.highlighted {
  border-color: var(--accent);
  background: var(--accent-soft);
  color: var(--accent-ink);
}
.chat-candidates-hint {
  margin-left: auto;
  color: var(--muted);
}
.chat-candidates-close {
  display: grid;
  place-items: center;
  width: 20px;
  height: 20px;
  border: 0;
  border-radius: var(--radius-full);
  background: none;
  color: var(--muted);
  cursor: pointer;
}
.chat-candidates-close:hover {
  background: var(--fill);
}
.chat-composer.is-phone .chat-candidates-hint {
  display: none;
}
.chat-candidates-enter-active,
.chat-candidates-leave-active {
  transition:
    opacity var(--duration-fast),
    transform var(--duration-fast);
}
.chat-candidates-enter-from,
.chat-candidates-leave-to {
  opacity: 0;
  transform: translateY(4px);
}
/* The composer's box, all of it: its place, edge, corners and padding at every
   size. The wrap sets the numbers, because what docks above the composer (the
   ticket sheet's handle) is joined to it and takes the same edges. The focus
   colours the edge (styles.css, field-box). */
.chat-composer-wrap {
  --composer-width: min(48rem, calc(100% - 2 * var(--chat-gutter)));
  --composer-radius: var(--radius-md);
  --composer-padding: 8px;
  --composer-end: max(5px, env(safe-area-inset-bottom));
  --composer-gap: 8px;
}
@container (max-width:480px) {
  .chat-composer-wrap {
    --composer-width: calc(100% - 16px);
    --composer-radius: var(--radius-lg);
    --composer-padding: 10px;
    --composer-end: max(7px, env(safe-area-inset-bottom));
  }
}
/* On a phone, one rounded field. */
.chat-composer-wrap.is-phone {
  --composer-width: min(48rem, calc(100% - 20px));
  --composer-radius: var(--radius-xl);
  --composer-padding: 6px;
  --composer-end: max(6px, env(safe-area-inset-bottom));
}
/* With the keyboard up the home indicator is under it, not under the composer. */
:global(html[data-keyboard] .chat-composer-wrap.is-phone) {
  --composer-end: 6px;
  --composer-gap: 6px;
}
.chat-composer-wrap:not(.has-dock) {
  display: contents;
}
.chat-composer-wrap.has-dock {
  display: flex;
  flex-direction: column;
  flex: none;
  width: var(--composer-width);
  margin: 0 auto var(--composer-gap);
  background: var(--sunken);
  border-radius: var(--composer-radius);
  box-shadow: var(--shadow-sm);
}
.chat-composer {
  flex-shrink: 0;
  width: var(--composer-width);
  margin: 0 auto var(--composer-gap);
  padding: var(--composer-padding) var(--composer-padding) var(--composer-end);
  background: var(--glass-surface);
  backdrop-filter: var(--glass-blur);
  -webkit-backdrop-filter: var(--glass-blur);
  border: 1px solid var(--line);
  border-radius: var(--composer-radius);
  box-shadow:
    var(--shadow-lg),
    inset 0 1px 0 var(--card-highlight);
  transition: border-color var(--duration-fast) var(--ease-out);
}
.chat-composer-wrap.has-dock > .chat-composer {
  width: 100%;
  margin: 0;
}
.chat-composer > .chat-reference-editor,
.chat-composer > textarea {
  display: block;
  width: 100%;
  resize: vertical;
  min-height: 48px;
  max-height: 160px;
  border: 0;
  background: none;
  font-family: inherit;
  font-size: var(--text-md);
  line-height: 1.6;
  color: var(--ink);
  padding: 1px 2px 5px;
}
.chat-composer > textarea::placeholder {
  color: var(--muted);
}
.chat-composer > .chat-reference-editor {
  display: flex;
  flex-direction: column;
  resize: none;
}
.chat-composer-controls {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
} /* The chips themselves are ChipMenu; what stays here is only what goes
   inside their panels. */
.chat-endpoint > summary > .balance-badge {
  flex-shrink: 0;
}
/* Wide enough for the line it holds, not for the chip it hangs from: these
   panels shrink-to-fit inside a chip barely a hundred pixels across, which is
   how a description ended up wrapping three times with room to spare. */
.chat-endpoint :deep(.chip-menu-panel) {
  min-width: 190px;
  width: max-content;
  max-width: min(292px, 78cqw);
  max-height: min(340px, 66vh);
  overflow-y: auto;
  padding: 5px;
}
.chat-send {
  margin-left: auto;
  flex-shrink: 0;
  width: 40px;
  height: 40px;
  border: 0;
  border-radius: var(--radius-full);
  background: var(--accent);
  color: var(--on-accent);
  font-size: var(--text-2xl);
  cursor: pointer;
  box-shadow: 0 1px 3px var(--accent-glow);
  transition:
    background var(--duration-fast),
    box-shadow var(--duration-fast),
    transform var(--duration-fast) var(--ease-out);
}
.chat-send:hover:not(:disabled) {
  background: var(--accent-hover);
  box-shadow: var(--shadow-glow);
}
.chat-send:active:not(:disabled) {
  transform: scale(0.95);
}
.chat-send:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
.chat-stop {
  background: var(--danger);
  font-size: var(--text-xl);
}
.chat-endpoint-warning {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  margin: 0 0 6px;
  padding: 4px 8px;
  border: 1px solid var(--warn-line);
  border-radius: var(--radius-sm);
  background: var(--warn-soft);
  color: var(--warn-ink);
  font: inherit;
  font-size: var(--text-xs);
  text-align: left;
  cursor: pointer;
}
.chat-endpoint-warning > span {
  flex: 1;
  min-width: 0;
}
.chat-endpoint-warning > strong {
  flex: none;
  font-weight: 600;
  text-decoration: underline;
}
.chat-endpoint-confirm {
  padding: 12px;
  border: 1px solid var(--warn-line);
  background: #fffaee;
  border-radius: var(--radius-md);
  margin-bottom: 10px;
  font-size: var(--text-sm);
  color: #86713e;
}
.chat-endpoint-confirm p {
  line-height: 1.7;
  font-size: var(--text-xs);
}
.chat-endpoint-confirm > div {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.chat-pane button:disabled {
  cursor: not-allowed;
  opacity: 0.5;
}
.chat-pane button:focus-visible,
.chat-pane summary:focus-visible,
.chat-pane input:is([type="checkbox"], [type="radio"], [type="range"]):focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 3px;
}
.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  padding: 0;
  overflow: hidden;
  clip: rect(0, 0, 0, 0);
  white-space: nowrap;
  border: 0;
}
@container (max-width:480px) {
  .chat-header {
    padding: 8px 12px;
  }
  .chat-timeline {
    padding: 17px 13px;
  }
  .chat-message.user {
    max-width: 92%;
  }
  .chat-message :deep(.chat-markdown) {
    font-size: var(--text-base);
  }
  .chat-tool small {
    display: none;
  }
  .chat-welcome h3 {
    font-size: var(--text-2xl);
  }
  .chat-menu nav {
    min-width: 190px;
  }
}
@media (prefers-reduced-motion: reduce) {
  .chat-pane * {
    scroll-behavior: auto;
  }
  .chat-working-mark,
  .chat-working-mark[data-motion="hop"],
  .chat-working-letter,
  .chat-working-letter::after {
    animation: none;
  }
  .chat-sent-state.is-queued i {
    animation: none;
  }
}
.chat-welcome .chat-trust-note {
  font-size: var(--text-xs);
  color: var(--ink-soft);
  margin-top: 16px;
  line-height: 1.8;
}
.chat-tool small,
.chat-history-notice,
.chat-heading small {
  color: var(--ink-soft);
}
.chat-usage {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  margin-left: auto;
  font-size: var(--text-xs);
  color: var(--muted);
  white-space: nowrap;
}
.chat-composer-controls > .chat-usage:has(*) ~ .chat-send {
  margin-left: 0;
}
.chat-usage-text {
  display: inline-flex;
}
.chat-composer.is-phone .chat-usage {
  display: none;
}
.chat-commands {
  display: flex;
  flex-direction: column;
  gap: 1px;
  margin-bottom: 8px;
  padding: 5px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--surface);
  box-shadow: var(--shadow-lg);
  max-height: 216px;
  overflow-y: auto;
}
.chat-commands button {
  display: block;
  width: 100%;
  text-align: left;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  padding: 7px 9px;
  font: var(--text-sm) var(--mono);
  color: var(--ink-soft);
  cursor: pointer;
}
.chat-commands button.highlighted {
  background: var(--selected);
  color: var(--ink);
}
.chat-commands small {
  padding: 6px 9px 2px;
  font-size: var(--text-xs);
  color: var(--muted);
}
.chat-attach {
  flex-shrink: 0;
  width: 40px;
  height: 40px;
  display: grid;
  place-items: center;
  border: 0;
  border-radius: var(--radius-full);
  background: transparent;
  color: var(--ink-soft);
  cursor: pointer;
  transition:
    background var(--duration-fast),
    color var(--duration-fast);
}
.chat-attach:hover:not(:disabled) {
  background: var(--fill);
  color: var(--ink);
}
.chat-attachments {
  list-style: none;
  display: flex;
  flex-wrap: wrap;
  gap: 7px;
  margin: 0 0 9px;
  padding: 0;
}
.chat-attachments li {
  display: flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
  min-width: 0;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--sunken);
  padding: 5px 5px 5px 9px;
  font-size: var(--text-xs);
  color: var(--ink-soft);
}
.chat-attachment-name {
  min-width: 0;
  max-width: 190px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.chat-attachments small {
  color: var(--muted);
  font-size: var(--text-xs);
  white-space: nowrap;
}
.chat-attachments button {
  display: grid;
  place-items: center;
  width: 30px;
  height: 30px;
  flex-shrink: 0;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  color: var(--muted);
  cursor: pointer;
}
.chat-attachments button:hover {
  background: var(--fill);
  color: var(--ink-soft);
}
/* The visible control stays chip-sized while its touch area reaches 44px, so a
   thumb on a phone does not have to hit a 30px dot. */
.chat-attachments button {
  position: relative;
}
.chat-attachments button::after {
  content: "";
  position: absolute;
  inset: -7px;
}
@container (max-width:480px) {
  .chat-attachment-name {
    max-width: 140px;
  }
}
/* Subagent progress is a different kind of content from the tool's own input
   and result, so it reads as a distinct block rather than more of the same. */
.tool-activity {
  background: var(--violet-soft);
  color: var(--info-ink);
  border-bottom: 1px solid var(--border);
}
.chat-tool small {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 45%;
}
/* A mention row shows the file and where it is, since names repeat across a repo. */
.chat-mentions button {
  display: flex;
  align-items: baseline;
  gap: 8px;
}
.chat-mentions strong {
  font-weight: 600;
  flex-shrink: 0;
}
.chat-mentions small {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  direction: rtl;
  text-align: right;
  color: var(--muted);
}
.chat-refs {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin: 0 0 6px;
  padding: 0;
  list-style: none;
}
.chat-ref {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  max-width: 260px;
  min-height: 24px;
  padding: 0 4px 0 8px;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--fill);
  color: var(--ink-soft);
  font-size: var(--text-xs);
}
.chat-ref > span,
.chat-ref button > span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.chat-message-refs {
  margin: 0 0 4px;
}
/* As wide as the title needs, up to the bubble; past that the title is cut. */
.chat-message-refs .chat-ref {
  min-width: 0;
  max-width: 100%;
  padding: 0;
}
.chat-message-refs .chat-ref > button {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  width: auto;
  min-width: 0;
  max-width: 100%;
  min-height: 22px;
  padding: 0 8px;
  color: var(--ink-soft);
  font: inherit;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  cursor: pointer;
}
.chat-message-refs .chat-ref > button:hover {
  background: var(--surface);
}
.chat-message-refs .chat-ref > button > svg {
  flex: none;
}
.chat-message-refs .chat-ref > button[aria-disabled="true"] {
  cursor: default;
}
/* The keyboard has no hover to read a cut title from, so focus spells it out. */
.chat-message-refs .chat-ref > button:focus-visible > span {
  white-space: normal;
  overflow-wrap: anywhere;
  text-align: left;
}
.chat-ref-picker small {
  direction: ltr;
}
/* A subagent's own calls, indented by how deep they ran. */
.chat-tool-children {
  border-top: 1px solid var(--border);
}
.chat-tool-nested + .chat-tool-nested {
  border-top: 1px solid var(--border);
}
.chat-tool-nested > summary {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 32px;
  padding: 5px 13px 5px calc(13px + var(--depth, 1) * 16px);
  cursor: pointer;
  list-style: none;
}
.chat-tool-nested > summary::-webkit-details-marker {
  display: none;
}
.chat-tool-nested > summary strong {
  font: var(--text-xs) var(--mono);
  flex: 1;
  min-width: 0;
  overflow-wrap: anywhere;
}
.chat-tool-nested pre {
  padding-left: calc(13px + var(--depth, 1) * 16px);
}
.chat-message-foot {
  display: flex;
  align-items: center;
  gap: 6px;
  min-height: 18px;
  margin-top: 2px;
}
.chat-pane.is-phone .chat-message.user .chat-message-foot {
  display: none;
}
.chat-message.user .chat-message-foot {
  display: block;
}
.chat-turn-usage {
  margin: 0;
  font: var(--text-xs) var(--mono);
  color: var(--faint);
  font-variant-numeric: tabular-nums;
  cursor: default;
}
.chat-tool-stats {
  font: var(--text-xs) var(--mono);
  color: var(--muted);
  white-space: nowrap;
}
.chat-tool-stalled {
  font-style: normal;
  font-size: var(--text-xs);
  color: var(--warn-ink);
  background: var(--warn-soft);
  border: 1px solid var(--warn-line);
  border-radius: var(--radius-sm);
  padding: 1px 6px;
  white-space: nowrap;
}
.subagent-dock {
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  max-height: min(46vh, 420px);
  width: calc(100% - 32px);
  max-width: 48rem;
  margin: 0 auto 8px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  box-shadow:
    var(--shadow-md),
    inset 0 1px 0 var(--card-highlight);
  overflow: hidden;
}
.subagent-dock > header {
  display: flex;
  align-items: center;
  gap: 6px;
  padding-right: 8px;
}
.subagent-dock-head {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 36px;
  padding: 6px 12px;
  border: 0;
  background: none;
  font: inherit;
  font-size: var(--text-xs);
  color: var(--ink-soft);
  cursor: pointer;
  text-align: left;
}
.subagent-dock-head strong {
  font-weight: 600;
  color: var(--ink);
  white-space: nowrap;
}
.subagent-dock-head small {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--muted);
}
.subagent-dock-chevron {
  margin-left: auto;
  flex-shrink: 0;
  transform: rotate(270deg);
  color: var(--muted);
}
.subagent-dock.collapsed .subagent-dock-chevron {
  transform: rotate(90deg);
}
.subagent-dock-dot {
  flex-shrink: 0;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--teal);
  animation: chat-breathe 2.6s ease-in-out infinite;
}
.subagent-dock-dot.idle {
  background: var(--muted);
  animation: none;
}
.subagent-dock-clear {
  flex-shrink: 0;
  border: 0;
  background: none;
  padding: 4px 6px;
  font: inherit;
  font-size: var(--text-xs);
  color: var(--teal);
  cursor: pointer;
}
.subagent-dock > ul {
  list-style: none;
  margin: 0;
  padding: 0;
  overflow-y: auto;
  overscroll-behavior: contain;
  border-top: 1px solid var(--border);
}
.subagent-item + .subagent-item {
  border-top: 1px solid var(--border);
}
.subagent-row {
  display: flex;
  align-items: center;
}
.subagent-toggle {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 34px;
  padding: 5px 12px;
  border: 0;
  background: none;
  font: inherit;
  font-size: var(--text-xs);
  color: var(--ink-soft);
  cursor: pointer;
  text-align: left;
}
.subagent-toggle:hover {
  background: var(--fill);
}
.subagent-toggle strong {
  flex: 0 1 auto;
  max-width: 40%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-weight: 600;
  color: var(--ink);
}
.subagent-toggle small {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--muted);
  font-size: var(--text-xs);
}
.subagent-chevron {
  flex-shrink: 0;
  transform: rotate(90deg);
  color: var(--muted);
}
.subagent-item.open .subagent-chevron {
  transform: rotate(270deg);
}
.subagent-dismiss {
  flex-shrink: 0;
  width: 28px;
  height: 28px;
  margin-right: 6px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  color: var(--muted);
  font-size: var(--text-lg);
  cursor: pointer;
}
.subagent-dismiss:hover {
  background: var(--fill);
  color: var(--ink);
}
.subagent-item.completed .subagent-toggle strong,
.subagent-item.failed .subagent-toggle strong {
  color: var(--ink-soft);
}
.subagent-preview {
  border-top: 1px solid var(--border);
  background: var(--sunken);
}
.subagent-preview pre {
  margin: 0;
  padding: 10px 13px;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font: var(--text-xs)/1.7 var(--mono);
  max-height: 220px;
  overflow: auto;
}
.subagent-preview .chat-tool-nested pre {
  max-height: 180px;
  border-top: 1px solid var(--border);
}
.subagent-preview .chat-tool-nested small {
  flex-shrink: 1;
  min-width: 0;
  max-width: 45%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--text-xs);
  color: var(--muted);
}
.subagent-kind {
  vertical-align: -1px;
  margin-right: 5px;
  color: var(--muted);
}
.subagent-empty {
  margin: 0;
  padding: 10px 13px;
  font-size: var(--text-xs);
  color: var(--muted);
}
.chat-pane:not(.is-phone) .subagent-dock {
  margin-inline: max(var(--chat-gutter), calc((100% - 48rem) / 2));
}
.chat-pane.is-phone .subagent-dock {
  margin: 0 8px 6px;
}
@container (max-width:480px) {
  .subagent-dock {
    margin: 0 8px 6px;
  }
  .subagent-toggle .chat-tool-stats {
    display: none;
  }
  .subagent-toggle strong {
    max-width: 55%;
  }
}
@container (max-width:480px) {
  .chat-tool-stats {
    display: none;
  }
}
@media (prefers-reduced-motion: reduce) {
  .subagent-dock-dot {
    animation: none;
  }
}
.chat-tool-chevron {
  transform: rotate(90deg);
}
.chat-tool[open] .chat-tool-chevron {
  transform: rotate(270deg);
}
.chat-end-confirm {
  flex-shrink: 0;
  background: var(--danger-soft);
  color: var(--danger-ink);
  border-bottom: 1px solid var(--danger-line);
  padding: 11px 16px;
  font-size: var(--text-sm);
  line-height: 1.7;
}
.chat-end-confirm p {
  margin: 0 0 8px;
}
.chat-end-confirm > div {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
.chat-end-confirm button {
  min-height: 44px;
  padding: 8px 13px;
  border: 1px solid var(--danger-line);
  border-radius: var(--radius-md);
  background: var(--surface);
  color: var(--danger);
}
.chat-end-confirm button:first-child {
  background: var(--danger);
  color: var(--on-accent);
  border-color: var(--danger);
}
.chat-menu .chat-end-button {
  color: var(--danger);
}

.chat-message :deep(.chat-markdown) {
  font-size: var(--text-md);
  line-height: 1.7;
}

.chat-header {
  display: none;
}
.chat-floating-menu {
  position: absolute;
  top: 6px;
  right: 9px;
  z-index: 20;
}
.chat-floating-menu > summary {
  list-style: none;
  display: grid;
  place-items: center;
  width: 40px;
  height: 40px;
  border-radius: var(--radius-md);
  color: var(--ink-soft);
  font-size: var(--text-2xl);
  cursor: pointer;
}
.chat-floating-menu > summary::-webkit-details-marker {
  display: none;
}
.chat-floating-menu > summary:hover,
.chat-floating-menu[open] > summary {
  background: var(--fill);
  color: var(--ink);
}
.chat-floating-menu nav {
  top: 40px;
}
.chat-menu-status {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 8px 9px;
  border-bottom: 1px solid var(--border);
  font-size: var(--text-xs);
  color: var(--ink-soft);
}
.chat-timeline {
  padding-top: 52px;
}
.chat-pane.has-tab-menu .chat-timeline {
  padding-top: 24px;
}
@container (max-width:480px) {
  .chat-floating-menu {
    top: 4px;
    right: 5px;
  }
  .chat-floating-menu > summary {
    width: 44px;
    height: 44px;
  }
  .chat-timeline {
    padding-top: 49px;
  }
}
.chat-pane.has-tab-menu .chat-timeline {
  padding-top: 24px;
}
.chat-tab-menu {
  position: fixed;
  top: auto;
  right: auto;
  z-index: 60;
  display: inline-flex;
}
.chat-tab-menu > summary {
  width: 28px;
  height: 28px;
  font-size: var(--text-xl);
  border-radius: var(--radius-sm);
}
.chat-tab-menu nav {
  top: 32px;
  right: 0;
}
.chat-menu button > svg {
  flex: none;
}
.chat-menu-divider {
  border: 0;
  border-top: 1px solid var(--line);
  margin: 4px 6px;
}
.chat-menu summary:focus-visible,
.chat-menu button:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 2px;
}
@media (max-width: 520px) {
  .chat-tab-menu > summary {
    width: 32px;
    height: 32px;
    font-size: var(--text-xl);
  }
  .chat-tab-menu nav {
    top: 36px;
  }
}
/* Teleported to the body, outside this pane and the shell, so it carries its own phone class. */
.chat-tab-menu.is-phone > summary {
  width: 44px;
  height: 44px;
}

/* The composer is deliberately denser than the message timeline.  Keeping
 * the desktop controls compact makes the input feel like a tool bar instead
 * of a second card, while the mobile rule below restores comfortable touch
 * targets. */
.chat-composer .chat-attach {
  width: 30px;
  height: 30px;
  min-width: 30px;
  min-height: 0;
  border-radius: var(--radius-md);
}
.chat-send {
  width: 30px;
  height: 30px;
  min-width: 30px;
  min-height: 0;
  border-radius: var(--radius-md);
  font-size: var(--text-xl);
}
.chat-stop {
  font-size: var(--text-md);
}

/* Width controls layout; it does not decide how the controls are pointed at. A
   narrow pane on a desktop is still a mouse, so only spacing changes here. */
@container (max-width:480px) {
  .chat-composer > .chat-reference-editor,
  .chat-composer > textarea {
    min-height: 66px;
    max-height: 200px;
    padding: 3px 3px 10px;
  }

  /* A wrapped native hint can scroll inside an empty two-row field when
     the wheel crosses it. Fit the hint, leaving draft sizing and scrolling alone. */
  .chat-composer > textarea:placeholder-shown {
    field-sizing: content;
  }
}

/* Touch targets follow the pointing device, so a phone or tablet gets 44px at
   any pane width and a mouse keeps the compact tool bar. The 16px input font
   is here too: it stops iOS zooming the page on focus. */
@media (pointer: coarse) {
  .chat-menu button {
    min-height: 44px;
  }
  .chat-composer > .chat-reference-editor,
  .chat-composer > textarea {
    font-size: var(--input-text);
  }
  .chat-composer .chat-attach {
    width: 44px;
    height: 44px;
    min-width: 44px;
    min-height: 44px;
    border-radius: var(--radius-lg);
  }
  .chat-composer .chat-send {
    width: 44px;
    height: 44px;
    min-width: 44px;
    min-height: 44px;
    border-radius: var(--radius-lg);
    font-size: var(--text-2xl);
  }
  .chat-attachments button {
    width: 44px;
    height: 44px;
  }
}

/* Startup: the client announces its models, permissions and commands in its
   handshake, so until then the composer says it is starting and the chips
   arrive together instead of popping in one by one. */
.chat-boot {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
  margin-top: 18px;
  font-size: var(--text-xs);
  color: var(--ink-soft);
}
.chat-boot-bar {
  position: relative;
  display: block;
  width: 148px;
  height: 3px;
  border-radius: var(--radius-xs);
  background: var(--teal-soft);
  overflow: hidden;
}
.chat-boot-bar i {
  position: absolute;
  inset: 0 auto 0 0;
  width: 40%;
  border-radius: var(--radius-xs);
  background: var(--teal);
  animation: chat-boot-slide 1.6s cubic-bezier(0.45, 0.05, 0.35, 1) infinite;
}
@keyframes chat-boot-slide {
  0% {
    transform: translateX(-100%);
  }
  100% {
    transform: translateX(250%);
  }
}
.chat-boot-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  /* As tall as the chips beside it: it comes and goes, and the composer must not move with it. */
  height: 28px;
  padding: 0 12px;
  border-radius: var(--radius-md);
  font-size: var(--text-xs);
  color: var(--ink-soft);
  position: relative;
  isolation: isolate;
  /* `clip-path` would hide the light and still count it in how far the row
     scrolls, which is what its chips are fitted by. No border of its own, as
     that would stay unlit: the dashes lie over it. */
  overflow: hidden;
}
.chat-boot-chip::after {
  content: "";
  position: absolute;
  inset: 0;
  border: 1px dashed var(--line);
  border-radius: inherit;
}
/* The light is a strip two of its waves long that moves on by one of them. */
.chat-boot-chip::before {
  content: "";
  position: absolute;
  inset: 0 auto 0 -200%;
  z-index: -1;
  width: 400%;
  background: linear-gradient(90deg, var(--teal-soft) 0%, var(--surface) 50%, var(--teal-soft) 100%) 0 0/50% 100%;
  animation: chat-shimmer 1.6s linear infinite;
}
@keyframes chat-shimmer {
  to {
    transform: translateX(50%);
  }
}
/* The placeholder chip has no exit on purpose: it holds the place the real
   chips arrive in, and fading out beside them -- Vue waits out its endless
   shimmer, not the fade -- crowded the row and squeezed every chip for a
   moment in a narrow pane. The real chips bring their own entrance. */
.chat-boot-chip {
  animation: chat-chip-in var(--duration-normal) var(--ease-out) both;
}
.chat-boot-enter-active,
.chat-boot-leave-active {
  transition:
    opacity var(--duration-normal) var(--ease-out),
    transform var(--duration-normal) var(--ease-out);
}
.chat-boot-enter-from,
.chat-boot-leave-to {
  opacity: 0;
  transform: translateY(4px);
}
.chat-model,
.chat-permission,
.chat-effort {
  animation: chat-chip-in var(--duration-slow) var(--ease-out) backwards;
}
.chat-permission {
  animation-delay: 0.06s;
}
@keyframes chat-chip-in {
  from {
    opacity: 0;
    transform: translateY(5px) scale(0.96);
  }
  to {
    opacity: 1;
    transform: none;
  }
}
@media (prefers-reduced-motion: reduce) {
  .chat-boot-bar i,
  .chat-boot-chip,
  .chat-boot-chip::before,
  .chat-model,
  .chat-permission,
  .chat-effort {
    animation: none;
  }
}

/* The empty conversation is the screen seen most often, and it was a white
   page with a sentence in it. A little light behind it, and four ways in. */
.chat-timeline.is-empty {
  position: relative;
  isolation: isolate;
  overflow-x: hidden;
}
/* The virtualizer keeps the rows in view where they were as others are measured
   or put in front; the browser's own anchoring would correct the same shift twice. */
/* Rows come and go as the conversation scrolls. Contained, laying them out
   stays inside the conversation instead of the whole page relaying out each
   frame (149ms → 18ms at the 95th percentile on a slowed CPU). */
.chat-timeline {
  overflow-anchor: none;
  contain: strict;
  /* What scrolls out at the top fades instead of ending in a hard cut, so a
     half-visible bubble there reads as scrolled past, not pinned. */
  -webkit-mask-image: linear-gradient(to bottom, transparent 0, black 24px);
  mask-image: linear-gradient(to bottom, transparent 0, black 24px);
}
/* Clicked, the conversation takes focus, so ⌘/Ctrl+F and the arrow keys reach it; it shows no ring for that. */
.chat-timeline:focus {
  outline: none;
}
.chat-timeline.is-empty::before {
  content: "";
  position: absolute;
  inset: 0;
  z-index: -1;
  pointer-events: none;
  background-image: radial-gradient(circle, var(--line-strong) 1px, transparent 1.3px);
  background-size: 22px 22px;
  background-position: center 8px;
  -webkit-mask-image: radial-gradient(ellipse 70% 60% at 50% 32%, #000 10%, transparent 75%);
  mask-image: radial-gradient(ellipse 70% 60% at 50% 32%, #000 10%, transparent 75%);
}
.chat-welcome {
  position: relative;
  isolation: isolate;
  max-width: 560px;
}
.chat-welcome::before {
  content: "";
  position: absolute;
  z-index: -1;
  left: 50%;
  top: -40px;
  width: min(620px, 100cqw);
  height: 340px;
  transform: translateX(-50%);
  background:
    radial-gradient(closest-side at 38% 42%, color-mix(in srgb, var(--accent) 14%, transparent), transparent),
    radial-gradient(closest-side at 64% 52%, color-mix(in srgb, var(--violet) 12%, transparent), transparent);
  pointer-events: none;
}
.chat-welcome-mark {
  position: relative;
  background: linear-gradient(140deg, var(--surface) 0%, var(--accent-soft) 55%, var(--violet-soft) 100%);
  box-shadow:
    0 10px 30px var(--accent-glow),
    inset 0 0 0 1px #ffffffb0;
  animation: chat-float 6s ease-in-out infinite;
}
.chat-welcome-mark::after {
  content: "";
  position: absolute;
  inset: -7px;
  border-radius: 28px;
  border: 1px dashed color-mix(in srgb, var(--accent) 20%, transparent);
}
@keyframes chat-float {
  0%,
  100% {
    transform: translateY(0);
  }
  50% {
    transform: translateY(-4px);
  }
}
.chat-welcome h3 {
  background: linear-gradient(100deg, var(--ink) 30%, var(--teal) 75%, var(--violet));
  -webkit-background-clip: text;
  background-clip: text;
  color: transparent;
}
.chat-context-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  background: color-mix(in srgb, var(--surface) 85%, transparent);
  backdrop-filter: blur(4px);
  cursor: help;
}
.chat-starters {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
  margin: 24px auto 0;
  text-align: left;
}
/* Starters sit on a tier of their own, no edge or lift: a fill says "pick me". */
.chat-starters button {
  display: flex;
  align-items: flex-start;
  gap: 11px;
  padding: 12px 13px;
  border: 0;
  border-radius: var(--radius-lg);
  background: var(--sunken);
  color: var(--ink);
  cursor: pointer;
  font: inherit;
  text-align: left;
  transition: background var(--duration-fast);
  animation: chat-starter-in var(--duration-slow) var(--ease-out) both;
  animation-delay: var(--starter-delay);
}
.chat-starters button:hover {
  background: var(--fill);
}
.chat-starters strong {
  display: block;
  font-size: var(--text-md);
  font-weight: 600;
  margin-bottom: 3px;
}
.chat-starters small {
  display: block;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--ink-soft);
}
.chat-starter-icon {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 30px;
  height: 30px;
  border-radius: var(--radius-md);
  background: var(--teal-soft);
  color: var(--teal);
  --icon-color: var(--teal);
}
.chat-starter-icon[data-tone="git"] {
  background: var(--warn-soft);
  --icon-color: #c26a2d;
}
.chat-starter-icon[data-tone="search"] {
  background: var(--violet-soft);
  --icon-color: var(--violet);
}
.chat-starter-icon[data-tone="check"] {
  background: var(--info-soft);
  --icon-color: #3b74b8;
}
@keyframes chat-starter-in {
  from {
    opacity: 0;
    transform: translateY(6px);
  }
  to {
    opacity: 1;
    transform: none;
  }
}
@container (max-width:480px) {
  .chat-starters {
    grid-template-columns: 1fr;
  }
}
@media (prefers-reduced-motion: reduce) {
  .chat-welcome-mark,
  .chat-starters button {
    animation: none;
  }
}
:deep(.chat-menu-note) {
  margin: 6px 10px 6px;
  font-size: var(--text-xs);
  line-height: 1.45;
  color: var(--warn-ink);
}
.chat-endpoint-target {
  margin-left: 8px;
  font-weight: 400;
}
.chat-endpoint-target > .balance-badge {
  margin-left: 6px;
}
.chat-handoff-confirm {
  border-color: var(--faint);
  background: var(--violet-soft);
  color: var(--violet);
}
.chat-handoff-confirm > div button:first-child {
  background: var(--violet);
  color: var(--on-accent);
  border-color: var(--violet);
}

/* A run of tool calls: one card whose body is the calls themselves. */
.chat-tool-solo {
  display: contents;
}
/* A plan's card keeps the column of the calls it follows. */
.chat-pane .chat-plan {
  max-width: 48rem;
  margin-inline: auto;
}
/* One row of the conversation: its own margins stay inside it, so its measured
   height is the room it takes. Only the rows near the view are in the page (the
   virtualizer), so none needs skipping, and each is measured at its real size. */
.chat-history-older {
  min-height: 28px;
  text-align: center;
  color: var(--muted);
  font-size: var(--text-xs);
}
/* The box ends 46px down: the first rows, which no scroll brings further down, start under it. */
.chat-pane .chat-timeline.is-searching.is-searching {
  padding-top: 64px;
}
.chat-search {
  position: absolute;
  top: 8px;
  right: 12px;
  z-index: 25;
  display: flex;
  align-items: center;
  gap: 2px;
  width: min(400px, calc(100% - 24px));
  height: 38px;
  padding: 0 5px 0 12px;
  border: 1px solid var(--border);
  border-radius: var(--radius-full);
  background: var(--surface);
  box-shadow: var(--shadow-lg);
  transition: border-color var(--duration-fast);
}
/* The floating session menu sits in the corner when the pane has no tab of its own. */
.chat-pane:not(.has-tab-menu) .chat-search {
  right: 52px;
  width: min(400px, calc(100% - 64px));
}
.chat-search-icon {
  color: var(--muted);
  flex-shrink: 0;
  margin-right: 4px;
}
.chat-search .chat-search-input {
  flex: 1;
  min-width: 0;
  height: 100%;
  border: 0;
  border-radius: 0;
  background: none;
  font: inherit;
  font-size: var(--text-sm);
  color: var(--ink);
  padding: 0;
  appearance: none;
}
.chat-search-input::placeholder {
  color: var(--muted);
}
.chat-search-count {
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
  color: var(--muted);
  white-space: nowrap;
  padding: 0 6px;
}
.chat-search-tools {
  height: 24px;
  padding: 0 9px;
  flex-shrink: 0;
  border: 1px solid var(--border);
  border-radius: var(--radius-full);
  background: none;
  color: var(--muted);
  font: inherit;
  font-size: var(--text-xs);
  white-space: nowrap;
  cursor: pointer;
}
.chat-search-tools:hover {
  color: var(--ink);
}
.chat-search-tools[aria-pressed="true"] {
  border-color: var(--teal-line);
  background: var(--sunken);
  color: var(--ink);
}
.chat-search-divider {
  width: 1px;
  height: 18px;
  background: var(--line);
  margin: 0 3px;
  flex-shrink: 0;
}
.chat-search-button {
  display: inline-grid;
  place-items: center;
  width: 28px;
  height: 28px;
  flex-shrink: 0;
  border: 0;
  border-radius: var(--radius-full);
  background: none;
  color: var(--ink-soft);
  cursor: pointer;
}
.chat-search-button:hover:not(:disabled) {
  background: var(--sunken);
  color: var(--ink);
}
.chat-search-button:disabled {
  opacity: 0.35;
  cursor: default;
}
.chat-search-up {
  transform: rotate(-90deg);
}
.chat-search-down {
  transform: rotate(90deg);
}
.chat-search-notice {
  position: absolute;
  top: calc(100% + 6px);
  right: 8px;
  margin: 0;
  padding: 5px 10px;
  border-radius: var(--radius-md);
  background: var(--surface);
  box-shadow: var(--shadow-md);
  font-size: var(--text-xs);
  color: var(--muted);
  white-space: nowrap;
}
::highlight(chat-search) {
  background-color: #f5c54266;
  color: inherit;
}
::highlight(chat-search-current) {
  background-color: #f59e0bcc;
  color: #1a1a1a;
}
.chat-tool-run {
  max-width: 48rem;
  margin: 0 auto 6px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--sunken);
  overflow: hidden;
}
.chat-tool-run > summary {
  display: flex;
  align-items: center;
  gap: 9px;
  min-height: 46px;
  padding: 8px 13px;
  cursor: pointer;
  list-style: none;
}
.chat-tool-run > summary::-webkit-details-marker {
  display: none;
}
.chat-tool-run > summary strong {
  font-size: var(--text-sm);
  font-weight: 600;
  flex: 1;
  min-width: 0;
}
.chat-tool-run > summary small {
  font: var(--text-xs) var(--mono);
  color: var(--ink-soft);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 55%;
}
.chat-tool-run[open] > summary {
  border-bottom: 1px solid var(--border);
}
.chat-tool-run[open] > summary .chat-tool-chevron {
  transform: rotate(270deg);
}
.chat-tool-run > .chat-tool {
  margin: 0;
  border: 0;
  border-radius: 0;
  background: none;
}
.chat-tool-run > .chat-tool + .chat-tool {
  border-top: 1px solid var(--border);
}
.chat-tool-run > .chat-tool summary {
  min-height: 38px;
  padding-left: 22px;
}

/* Messages waiting for the turn to end. */
.chat-queue {
  display: flex;
  flex-direction: column;
  gap: 4px;
  margin: 0 0 8px;
}
.chat-queue > small {
  font-size: var(--text-xs);
  color: var(--muted);
  margin: 0 2px;
}
.chat-queued {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 6px 6px 8px;
  border: 1px dashed var(--teal-line);
  border-radius: var(--radius-md);
  background: var(--teal-soft);
}
/* One that stopped says why under its words, where a narrow pane has room for it. */
.chat-queued.is-held {
  flex-wrap: wrap;
  border-color: var(--warn-line, var(--teal-line));
}
.chat-queued-why {
  flex: 1 0 100%;
  color: var(--warn-ink);
  font-size: var(--text-xs);
  line-height: 1.5;
  overflow-wrap: anywhere;
}
.chat-queue-paused {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 4px 8px;
  margin: 0 2px;
  color: var(--warn-ink);
  font-size: var(--text-xs);
}
.chat-queue > small.chat-queue-waits {
  color: var(--warn-ink);
}
.chat-queued-mark {
  flex-shrink: 0;
  min-width: 34px;
  padding: 2px 6px;
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--teal);
  font-size: var(--text-xs);
  font-weight: 600;
  text-align: center;
}
.chat-queued p {
  flex: 1;
  min-width: 0;
  margin: 0;
  font-size: var(--text-md);
  color: var(--ink);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.chat-queued-files {
  font-size: var(--text-xs);
  color: var(--muted);
}
.chat-queued button {
  flex-shrink: 0;
  border: 0;
  background: none;
  padding: 3px 6px;
  border-radius: var(--radius-sm);
  font-size: var(--text-xs);
  color: var(--teal);
  cursor: pointer;
}
.chat-queued button:hover {
  background: var(--surface);
}
.chat-queued .chat-queued-remove {
  color: var(--muted);
  font-size: var(--text-lg);
  line-height: 1;
}
.chat-steer-send {
  margin-left: auto;
  background: var(--violet);
}
.chat-steered {
  font-style: normal;
  font-size: var(--text-xs);
  padding: 1px 6px;
  border-radius: var(--radius-sm);
  background: var(--violet-soft);
  color: var(--violet);
}
/* Steer and its other ways to send are one split button: the arrow is the
   same violet, joined to it, not a chip of its own beside it. */
/* Pulled over the row's gap so the two halves touch. */
.chat-steer-more {
  margin-left: -5px;
}
.chat-composer.is-phone .chat-steer-more {
  margin-left: -4px;
}
.chat-composer .chat-steer-send {
  border-top-right-radius: 0;
  border-bottom-right-radius: 0;
}
.chat-steer-more :deep(.chip-menu-label) {
  display: none;
}
.chat-steer-more > :deep(summary) {
  justify-content: center;
  width: 20px;
  height: 30px;
  min-height: 0;
  padding: 0;
  border: 0;
  border-left: 1px solid color-mix(in srgb, var(--on-accent) 35%, transparent);
  border-radius: 0 var(--radius-md) var(--radius-md) 0;
  background: var(--violet);
  color: var(--on-accent);
  box-shadow: 0 1px 3px #243b4c26;
}
.chat-steer-more > :deep(summary:hover) {
  background: color-mix(in srgb, var(--violet) 88%, black);
}
/* Hovered, each keeps its own colour rather than taking the send button's green. */
.chat-steer-send:hover:not(:disabled) {
  background: color-mix(in srgb, var(--violet) 88%, black);
}
.chat-stop:hover:not(:disabled) {
  background: color-mix(in srgb, var(--danger) 88%, black);
}
.chat-steer-more :deep(.chip-menu-panel) {
  min-width: 240px;
}
.chat-steer-more nav button {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 2px;
  width: 100%;
  padding: 7px 10px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  text-align: left;
  cursor: pointer;
}
.chat-steer-more nav button:hover {
  background: var(--fill);
}
.chat-steer-more nav strong {
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--ink);
}
.chat-steer-more nav small {
  font-size: var(--text-xs);
  color: var(--muted);
}
.chat-steer-more nav button.danger strong {
  color: var(--danger-ink);
}
.chat-steer-more + .chat-stop {
  margin-left: 8px;
}

.chat-attached-images {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin: 0 0 8px;
}
.chat-attached-images img {
  width: 96px;
  height: 72px;
  object-fit: cover;
  border-radius: var(--radius-md);
  border: 1px solid var(--teal-line);
  background: var(--surface);
  cursor: zoom-in;
}

/* The composer's controls sit in one row that scrolls sideways when the pane
   is too narrow even for their marks. Their menus are fixed to the window (ChipMenu), so the row's
   scrolling never clips them. */
.chat-chip-strip {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: 1;
  min-width: 0;
  overflow-x: auto;
  overflow-anchor: none;
  overscroll-behavior-x: contain;
  scrollbar-width: none;
  padding: 2px 0;
}
.chat-chip-strip.held {
  visibility: hidden;
}
/* What is not known yet is left out until it is, and room is kept for it: about
   what the marks of it take, with a long name. Where the others would have to
   give way to that (`data-fit`, from "caret" on), all of the row waits, as how
   far they are shortened is not known either. */
.chat-chip-strip.pending > :is(.chat-model, .chat-speed, .chat-effort, .chat-permission) {
  display: none;
}
.chat-chip-strip.pending::after {
  content: "";
  flex: none;
  width: 150px;
}
[data-fit~="caret"] > .chat-chip-strip.pending:not(.waited) > * {
  visibility: hidden;
}
[data-fit~="caret"] > .chat-chip-strip.pending:not(.waited, .held) > :is(.chat-boot-chip, .chat-chip-place) {
  order: -9;
  visibility: visible;
}
/* A client that starts under chips already drawn says so after them. */
.chat-chip-strip:not(.pending) > .chat-boot-chip {
  order: 9;
}
.chat-chip-place {
  width: 72px;
  height: 10px;
  align-self: center;
  margin: 0 10px;
  border-radius: var(--radius-xs);
  background: color-mix(in srgb, var(--ink) 9%, transparent);
  animation: chat-chip-place var(--duration-normal) 0.2s both;
}
@keyframes chat-chip-place {
  from {
    opacity: 0;
  }
}
.chat-chip-strip::-webkit-scrollbar {
  display: none;
}
.chat-chip-strip > * {
  flex: none;
}
/* Every chip says all it has to say while there is room. Where there is not,
   useChipFit takes the steps below one at a time, so the secondary controls
   become marks before the model or the client is shortened at all. */
.chat-composer .chat-chip-strip > * {
  max-width: none;
}
.chat-composer-controls[data-fit~="long"] .chat-chip-strip > :is(.brain-target, .chat-branch) {
  max-width: 160px;
}
.chat-composer-controls[data-fit~="usage"] .chat-usage :deep(.context-ring-scale),
.chat-composer-controls[data-fit~="usage"] .chat-usage-text > span,
.chat-composer-controls:not([data-fit~="usage"]) .chat-usage-text > svg,
.chat-composer-controls[data-fit~="usage"] .chat-usage :deep(.context-ring) ~ .chat-usage-text,
.chat-composer-controls[data-fit~="ring"] .chat-usage :deep(.context-ring-text),
.chat-composer-controls[data-fit~="ring"] .chat-endpoint :deep(.balance-badge),
.chat-composer-controls[data-fit~="caret"] .chat-chip-strip :deep(.chip-menu-caret),
.chat-composer-controls[data-fit~="effort"] .chat-effort :deep(:is(.chip-menu-label, .chip-menu-caret)),
.chat-composer-controls[data-fit~="speed"] .chat-speed :deep(:is(.chip-menu-label, .chip-menu-caret)),
.chat-composer-controls[data-fit~="permission"] .chat-permission :deep(:is(.chip-menu-label, .chip-menu-caret)),
.chat-composer-controls[data-fit~="context"] :is(.brain-target, .chat-branch) :deep(.chip-menu-label),
.chat-composer-controls[data-fit~="endpoint"] .chat-endpoint :deep(.chip-menu-label),
.chat-composer-controls[data-fit~="model"] .chat-model :deep(.chip-menu-label) {
  display: none;
}
.chat-composer-controls[data-fit~="caret"] .chat-chip-strip {
  gap: 2px;
}
@media (pointer: fine) {
  .chat-composer:not(.is-phone) .chat-composer-controls[data-fit~="ring"] .chat-chip-strip :deep(.chip-menu > summary) {
    padding-inline: 5px;
  }
}
/* Shortened, a name keeps about ten letters: enough to tell which it is. One
   shorter than that keeps its own width, where the browser can say so. */
.chat-composer-controls[data-fit~="names"] .chat-chip-strip > :is(.chat-endpoint, .chat-model) {
  --name-room: 100px;
  flex: 0 1 auto;
  min-width: var(--name-room);
  min-width: calc-size(max-content, min(size, var(--name-room)));
}
.chat-composer-controls[data-fit~="names"] .chat-chip-strip > .chat-endpoint:has(.balance-badge) {
  --name-room: 136px;
}
.chat-composer.is-phone .chat-composer-controls[data-fit~="names"] .chat-chip-strip > .chat-model {
  --name-room: 112px;
}
.chat-composer-controls[data-fit~="endpoint"] .chat-chip-strip > .chat-endpoint,
.chat-composer-controls[data-fit~="model"] .chat-chip-strip > .chat-model {
  flex: none;
  min-width: 0;
}
@container (max-width:480px) {
  .chat-composer-controls > .chat-send {
    margin-left: 0;
  }
}

/* Phone composer: one rounded field, a line of text that grows as you type,
   and one row beneath it -- attach, approval, model, depth, send -- like a
   phone chat app. Each control opens one card above the composer (ChipMenu);
   the branch is opened from the top bar. */
.chat-composer.is-phone:has(.chat-jump) {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  grid-auto-flow: row;
}
.chat-composer.is-phone:has(.chat-jump) > :not(textarea, .chat-reference-editor, .chat-jump) {
  grid-column: 1 / -1;
}
.chat-jump {
  position: relative;
  align-self: start;
}
.chat-jump svg {
  transform: rotate(90deg);
}
.chat-composer.is-phone > .chat-reference-editor,
.chat-composer.is-phone > textarea {
  min-height: 40px;
  max-height: 38vh;
  field-sizing: content;
  resize: none;
  padding: 8px 10px 4px;
  font-size: var(--input-text);
  line-height: 1.5;
}
.chat-composer.is-phone .chat-composer-controls {
  gap: 4px;
  align-items: center;
}
.chat-composer.is-phone .chat-attach {
  width: 40px;
  height: 40px;
  min-width: 40px;
  min-height: 40px;
  border-radius: 50%;
}
.chat-composer.is-phone .chat-send {
  width: 40px;
  height: 40px;
  min-width: 40px;
  min-height: 40px;
  border-radius: 50%;
  font-size: var(--text-2xl);
}
.chat-composer.is-phone .chat-send:not(.chat-steer-send) {
  margin-left: auto;
}
.chat-composer.is-phone .chat-steer-send {
  border-radius: var(--radius-full) 0 0 var(--radius-full);
}
.chat-composer.is-phone .chat-steer-more > :deep(summary) {
  width: 26px;
  height: 40px;
  border-radius: 0 var(--radius-full) var(--radius-full) 0;
}
.chat-composer.is-phone .chat-chip-strip {
  flex: 0 1 auto;
  gap: 2px;
}
/* The chips read as quiet controls in the row, not as filled pills. */
.chat-composer.is-phone .chat-chip-strip :deep(.chip-menu > summary) {
  min-height: 38px;
  padding: 0 9px;
  gap: 5px;
  border-radius: var(--radius-full);
  border-color: transparent;
  background: none;
  font-size: var(--text-md);
  font-weight: 400;
  color: var(--ink-soft);
}
.chat-composer.is-phone .chat-chip-strip :deep(.chip-menu[open] > summary) {
  background: var(--selected);
  color: var(--ink);
}
.chat-composer.is-phone .chat-chip-strip :deep(.chip-menu-caret) {
  width: 10px;
  height: 10px;
}

/* A control's card on a phone: the pane's width, choices at thumb height. Deep,
   because each chip's card is drawn by its own component (ChatEffortChip, …). */
.chat-composer.is-phone :deep(.chip-menu-panel.is-card) {
  padding: 6px;
}
.chat-composer.is-phone :deep(.chip-menu-panel nav button) {
  min-height: 52px;
  padding: 10px 12px;
  border-radius: var(--radius-lg);
  font-size: var(--text-lg);
  white-space: normal;
}
.chat-composer.is-phone :deep(.chip-menu-panel nav button strong) {
  font-size: var(--text-base);
}
.chat-composer.is-phone :deep(.chip-menu-panel nav button small) {
  font-size: var(--text-sm);
}
.chat-composer.is-phone :deep(.chip-menu-panel nav button.selected) {
  color: var(--ink);
}
.chat-composer.is-phone :deep(.chip-menu-panel nav button:disabled) {
  opacity: 0.5;
}
.chat-composer.is-phone :deep(.chat-menu-note) {
  margin: 6px 12px;
  font-size: var(--text-sm);
}
:deep(.chat-card-group) {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 10px 12px 4px;
  font-size: var(--text-xs);
  font-weight: 600;
  letter-spacing: 0.6px;
  color: var(--muted);
  text-transform: uppercase;
}
:deep(.chat-card-group > span) {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
:deep(.chat-card-group > em) {
  flex: none;
  font-style: normal;
  font-size: var(--text-xs);
  letter-spacing: 0;
  text-transform: none;
  color: var(--accent-ink);
  background: var(--accent-soft);
  padding: 1px 7px;
  border-radius: var(--radius-full);
}

/* Phone reading: a conversation, not a document. Your messages are compact
   bubbles on the right without a "You" label, replies run full width without
   a header, and tool calls shrink to one quiet line each that opens on tap. */
.chat-pane.is-phone .chat-timeline {
  padding: 16px 14px 12px;
}
.chat-pane.is-phone .chat-message {
  margin-bottom: 18px;
}
.chat-pane.is-phone .chat-message :deep(.chat-markdown) {
  font-size: var(--text-lg);
  line-height: 1.7;
}
.chat-pane.is-phone .chat-message.user {
  max-width: 86%;
  padding: 9px 14px;
  border: 0;
  border-radius: var(--radius-xl) var(--radius-xl) var(--radius-sm) var(--radius-xl);
  background: var(--fill);
}
.chat-pane.is-phone .chat-message.assistant > .chat-message-label {
  display: none;
}
.chat-pane.is-phone .chat-message.user > .chat-message-label {
  margin-bottom: 4px;
}
.chat-pane.is-phone .chat-message.user > .chat-message-label > span {
  display: none;
}
.chat-pane.is-phone .chat-message.user > .chat-message-label:not(:has(.chat-steered)) {
  display: none;
}
.chat-pane.is-phone .chat-tool,
.chat-pane.is-phone .chat-tool-run {
  margin: 0 0 4px;
  border: 0;
  border-radius: var(--radius-md);
  background: none;
}
.chat-pane.is-phone .chat-tool > summary,
.chat-pane.is-phone .chat-tool-run > summary {
  min-height: 36px;
  padding: 6px 4px;
  gap: 8px;
}
.chat-pane.is-phone .chat-tool > summary strong,
.chat-pane.is-phone .chat-tool-run > summary strong {
  font-size: var(--text-md);
  font-weight: 400;
  color: var(--ink-soft);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.chat-pane.is-phone .chat-tool-run > summary small {
  display: none;
}
.chat-pane.is-phone .chat-tool[open],
.chat-pane.is-phone .chat-tool-run[open] {
  margin: 4px 0 12px;
  background: var(--sunken);
}
.chat-pane.is-phone .chat-tool[open] > summary,
.chat-pane.is-phone .chat-tool-run[open] > summary {
  padding-left: 10px;
  padding-right: 10px;
}
.chat-pane.is-phone .chat-tool-run > .chat-tool {
  margin: 0;
  border-radius: 0;
}
.chat-pane.is-phone .chat-tool-run > .chat-tool > summary {
  padding-left: 22px;
}
.chat-pane.is-phone .chat-tool pre {
  font-size: var(--text-sm);
  max-height: 50vh;
}
.chat-pane.is-phone .chat-tool + .chat-message,
.chat-pane.is-phone .chat-tool-solo + .chat-message,
.chat-pane.is-phone .chat-tool-run + .chat-message {
  margin-top: 10px;
}
/* Desktop conversation, lightened to match the phone: a compact user bubble
   with no label, tool calls as quiet rows that open into a recessed panel,
   and a composer that sits on the same column as the messages. */
.chat-pane:not(.is-phone) .chat-message.user {
  width: fit-content;
  max-width: min(82%, 640px);
  padding: 10px 16px;
  border: 0;
  border-radius: var(--radius-xl) var(--radius-xl) var(--radius-sm) var(--radius-xl);
  background: var(--fill);
  box-shadow: inset 0 1px 0 var(--card-highlight);
}
.chat-pane:not(.is-phone) .chat-message.user > .chat-message-label {
  margin-bottom: 4px;
}
.chat-pane:not(.is-phone) .chat-message.user {
  margin-right: max(0px, calc((100% - 48rem) / 2));
}
@media (hover: hover) {
  .chat-pane:not(.is-phone) .chat-message-actions {
    opacity: 0;
  }
  .chat-pane:not(.is-phone) .chat-message:hover .chat-message-actions,
  .chat-pane:not(.is-phone) .chat-message-actions:focus-within {
    opacity: 1;
  }
  .chat-pane:not(.is-phone) .chat-message.user .chat-message-actions {
    /* Beside the bubble, not below it: a row paints nothing outside itself. */
    position: absolute;
    right: 100%;
    bottom: 4px;
    margin: 0;
    padding-right: 4px;
  }
  /* The copy button has left the foot, which holds nothing else until the
     message was sent somewhere. */
  .chat-pane:not(.is-phone) .chat-message.user:not(.has-sent) .chat-message-foot {
    min-height: 0;
    margin-top: 0;
  }
  .chat-pane:not(.is-phone) .chat-message.user {
    position: relative;
  }
}
.chat-pane:not(.is-phone) .chat-message.user > .chat-message-label > span {
  display: none;
}
.chat-pane:not(.is-phone) .chat-message.user > .chat-message-label:not(:has(.chat-steered)) {
  display: none;
}
.chat-pane:not(.is-phone) .chat-tool,
.chat-pane:not(.is-phone) .chat-tool-run {
  margin-bottom: 6px;
  border: 0;
  border-radius: var(--radius-md);
  background: none;
}
.chat-pane:not(.is-phone) .chat-tool > summary,
.chat-pane:not(.is-phone) .chat-tool-run > summary {
  min-height: 34px;
  padding: 6px 8px;
  border-radius: var(--radius-md);
  transition: background var(--duration-fast);
}
@media (hover: hover) {
  .chat-pane:not(.is-phone) .chat-tool > summary:hover,
  .chat-pane:not(.is-phone) .chat-tool-run > summary:hover {
    background: var(--fill);
  }
}
.chat-pane:not(.is-phone) .chat-tool > summary strong {
  font: var(--text-sm) var(--mono);
  color: var(--ink-soft);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.chat-pane:not(.is-phone) .chat-tool-run > summary strong {
  font-size: var(--text-sm);
  font-weight: 400;
  color: var(--ink-soft);
}
.chat-pane:not(.is-phone) .chat-tool[open],
.chat-pane:not(.is-phone) .chat-tool-run[open] {
  margin: 4px auto 12px;
  background: var(--sunken);
  box-shadow: inset 0 0 0 1px var(--border);
}
.chat-pane:not(.is-phone) .chat-tool-run[open] > summary {
  border-bottom: 1px solid var(--border);
  border-radius: var(--radius-md) var(--radius-md) 0 0;
}
.chat-pane:not(.is-phone) .chat-tool-run > .chat-tool {
  margin: 0;
  box-shadow: none;
  border-radius: 0;
}
.chat-pane:not(.is-phone) .chat-tool-run > .chat-tool > summary {
  padding-left: 22px;
}
.chat-pane:not(.is-phone) .chat-tool + .chat-message,
.chat-pane:not(.is-phone) .chat-tool-run + .chat-message {
  margin-top: 4px;
}
@container (min-width:480.02px) {
  .chat-pane:not(.is-phone) > .chat-alert {
    margin-inline: max(var(--chat-gutter), calc((100% - 48rem) / 2));
  }
}
/* The timeline's own padding is the gutter already. */
.chat-timeline .chat-alert {
  max-width: 48rem;
  margin-inline: auto;
}
.chat-native-note {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  align-items: center;
  gap: var(--space-2) var(--space-4);
  padding: var(--space-4);
  border: 0;
  border-radius: var(--radius-lg);
  background: var(--sunken);
  box-shadow: inset 0 0 0 1px var(--border);
}
.chat-native-note > p {
  flex-basis: 100%;
  margin: 0;
  color: var(--ink-soft);
}
.chat-pane:not(.is-phone) .chat-native-note > .chat-primary {
  min-height: 36px;
  padding: 0 16px;
  border-radius: var(--radius-md);
  font-weight: 600;
}
.chat-approval-record {
  display: flex;
  align-items: center;
  gap: 8px;
  max-width: 48rem;
  margin: 8px auto 14px;
  padding: 6px 10px;
  border-radius: var(--radius-md);
  background: var(--sunken);
  font-size: var(--text-sm);
  color: var(--muted);
}
.chat-approval-record > span {
  flex: none;
  max-width: 100%;
  color: var(--ink-soft);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.chat-approval-record > code {
  min-width: 0;
  overflow: hidden;
  color: var(--ink);
  font: var(--text-xs) var(--mono);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.chat-approval-record > small {
  margin-left: auto;
  flex: none;
  font-size: var(--text-xs);
}
.chat-approval-record.pending {
  background: var(--warn-soft);
  color: var(--warn-ink);
}
.chat-approval-record.pending > svg {
  color: var(--warn);
}
/* min-height:0 + a non-zero shrink let the dock give up height in a short
   pane (the canvas tile is often shorter than 58vh); it then scrolls its own
   overflow instead of pushing the composer and the Submit footer off the
   clipped tile. The timeline (flex:1, basis 0) yields its height first. */
.chat-approval-dock {
  flex: 0 1 auto;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
  max-height: min(58vh, 560px);
  overflow: auto;
  padding: 4px 6px 8px;
  /* Its cards sit 6px in from its own edge, and line up with the messages. */
  margin: 0 max(calc(var(--chat-gutter) - 6px), calc((100% - 48rem) / 2 - 6px)) 2px;
  animation: dock-in var(--duration-normal) var(--ease-out);
}
@keyframes dock-in {
  from {
    opacity: 0;
    transform: translateY(8px);
  }
}
@media (prefers-reduced-motion: reduce) {
  .chat-approval-dock {
    animation: none;
  }
}
</style>

<style scoped>
/* A message has no box of its own: the mark of its open menu gives it one. */
.chat-message[data-menu-open] {
  border-radius: var(--radius-sm);
  box-shadow: 0 0 0 6px var(--fill);
}
.tool-output {
  position: relative;
}
.tool-output > :deep(.copy-icon-button) {
  position: absolute;
  top: 4px;
  right: 4px;
  background: var(--surface);
}
.chat-message-actions {
  display: flex;
  margin: 0 0 0 -4px;
  opacity: 0.6;
  transition: opacity var(--duration-fast);
}
.chat-message.user .chat-message-actions {
  justify-content: flex-end;
  margin: 4px -8px -8px 0;
}
.chat-message:hover .chat-message-actions,
.chat-message-actions:focus-within {
  opacity: 1;
}
.chat-message :deep(.chat-markdown) {
  -webkit-user-select: text;
  user-select: text;
  -webkit-touch-callout: default;
}
.chat-composer > .chat-reference-editor,
.chat-composer > textarea {
  -webkit-user-select: text;
  user-select: text;
  -webkit-touch-callout: default;
}
@media (max-width: 760px) {
  /* A message paints nothing outside itself: at its edge, the button keeps all of its 40px. */
  .chat-message-actions {
    margin-left: 0;
  }
  /* Out in the body, yet under the drawers (.app-body, 40) and over the title bar (30). */
  .chat-tab-menu.is-phone:not([open]) {
    z-index: 35;
  }
}
</style>
