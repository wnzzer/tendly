<script setup lang="ts">
import { useModalDialog } from "./modal-layer";
import { isLongText, serverText } from "./server-text";
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";
import { errorMessage, providerLabel, request } from "./api";
import CodexSpeed from "./CodexSpeed.vue";
import ChatEffortChip from "./ChatEffortChip.vue";
import ChatModelChip from "./ChatModelChip.vue";
import type { NativeModel } from "./chat-model";
import { copyText } from "./clipboard";
import Icon from "./Icon.vue";
import ActionButton from "./ActionButton.vue";
import { REPORT_STATE_LABEL } from "./orchestrator-chat";
import {
  acceptanceSummary,
  attentionText,
  hasAutoChecks,
  RISK_TIER_LABEL,
  latestReviewBudget,
  pushTargets,
  recoveryText,
  reviewBudgetSummary,
  reviewDeferredText,
  since,
  stallDetail,
  ticketAcceptanceActions,
  ticketAttention,
  ticketFallbacks,
  ticketSwitches,
  ticketStatus,
  ticketStatusText,
  reviewWaiting,
  heldText,
  waitingText,
  type ProgressNote,
  type Ticket,
  type TicketConfiguration,
} from "./orchestrator";
import { ticketExecutor } from "./ticket-executor";
import {
  codeRefused,
  codeRefusedText,
  isRemoteTicket,
  keptText,
  lastHeard,
  machineName,
  openHint,
  remoteDetail,
  remoteKind,
  remoteText,
  workspaceChoice,
} from "./ticket-remote";
import MachineProblem from "./MachineProblem.vue";
import type { TicketTokens } from "./ticket-run";
import TicketRunChip from "./TicketRunChip.vue";

const props = defineProps<{
  ticket: Ticket;
  tokens?: TicketTokens;
  profiles: readonly EndpointProfile[];
  destinations: readonly EndpointProfile[];
  restarting: boolean;
  busy: boolean;
  /** Its restart or its configuration is on its way: the button that sent it shows so. */
  working?: boolean;
  error: string;
  /** A question about it is to be answered below its conditions, even if it has none. */
  asking?: boolean;
  now: number;
  /** Where its worker works: its worktree, else the workspace directory. */
  checkout?: string;
  branch?: string;
}>();
const emit = defineEmits<{
  close: [];
  save: [configuration: TicketConfiguration];
  restart: [];
  restartNow: [];
  openWorker: [];
}>();
const { t } = useI18n();
const dialog = ref<HTMLDialogElement>();
const modelChip = ref<InstanceType<typeof ChatModelChip>>();
const elsewhere = computed(() => isRemoteTicket(props.ticket));
// The endpoints here do not run a ticket of another machine.
const editable = computed(
  () => !elsewhere.value && (props.ticket.stage === "draft" || props.ticket.stage === "queued"),
);
const configuring = computed(() => editable.value || props.restarting);
const endpoint = ref(
  props.destinations.some(profile => profile.id === props.ticket.endpoint_id) ? (props.ticket.endpoint_id ?? "") : "",
);
const model = ref(endpoint.value ? (props.ticket.model ?? "") : "");
/** The speed the person chose here. Without one the ticket's own goes on, with its endpoint only, and is not sent. */
const chosenFast = ref<boolean>();
const fast = computed(
  () =>
    chosenFast.value ?? (!!endpoint.value && endpoint.value === props.ticket.endpoint_id && !!props.ticket.codex_fast),
);
const effort = ref(endpoint.value ? (props.ticket.effort ?? "") : "");
const profile = computed(() => props.destinations.find(profile => profile.id === endpoint.value));
const selected = computed(() => props.profiles.find(profile => profile.id === props.ticket.endpoint_id));
const options = ref<{
  models: NativeModel[];
  default_model?: string | null;
  efforts: string[];
  catalog_error?: string;
  /** For a model the list does not name. */
  codex_fast_unstated?: boolean;
  /** Its list could not be read, so Fast would not be sent. */
  codex_fast_unread?: boolean;
}>();
const catalogError = ref("");
const loading = ref(false);
const defaultModel = computed(() => options.value?.default_model || profile.value?.model || undefined);
const models = computed(() => [
  {
    id: "",
    name: defaultModel.value ? `${t("Endpoint model")} · ${defaultModel.value}` : t("Endpoint model"),
    isDefault: true,
  },
  ...(options.value?.models ?? []),
]);
const efforts = computed(
  () =>
    options.value?.models.find(entry => entry.id === (model.value || defaultModel.value))?.efforts ??
    options.value?.efforts ??
    [],
);
const fastModel = computed(
  () => options.value?.models.find(entry => entry.id === (model.value || defaultModel.value)) ?? options.value,
);
const fastUnstated = computed(() => fastModel.value?.codex_fast_unstated === true);
const fastUnknown = computed(
  () => !!fastModel.value && "codex_fast_unknown" in fastModel.value && !!fastModel.value.codex_fast_unknown,
);
const offersFast = computed(
  () => fastUnstated.value || (!!fastModel.value && "codex_fast" in fastModel.value && !!fastModel.value.codex_fast),
);
/** Fast was on, and the model just picked is without it. */
const fastDropped = ref(false);
const speedRefresh = ref(0);
watch(
  () => props.ticket,
  () => {
    speedRefresh.value++;
  },
);
const staleModel = computed(() => !!model.value && !models.value.some(entry => entry.id === model.value));
watch(
  () => profile.value?.id,
  async (id, previous, clean) => {
    let active = true;
    clean(() => {
      active = false;
    });
    options.value = undefined;
    catalogError.value = "";
    loading.value = !!id;
    if (previous) {
      model.value = "";
      effort.value = "";
      chosenFast.value = undefined;
      fastDropped.value = false;
    }
    if (!id) return;
    try {
      const result = await request<NonNullable<typeof options.value>>(`/endpoint-profiles/${id}/ticket-options`);
      if (active) options.value = result;
    } catch (error) {
      if (active) catalogError.value = errorMessage(error);
    } finally {
      if (active) loading.value = false;
    }
  },
  { immediate: true },
);

function pickModel(id: string) {
  if (model.value !== id) effort.value = "";
  model.value = id;
  fastDropped.value = (fast.value || fastDropped.value) && !offersFast.value;
  // The form says so, and picking the first model again does not bring it back.
  if (fast.value && !offersFast.value) chosenFast.value = false;
  modelChip.value?.close(true);
}

function save() {
  if (!profile.value || loading.value || staleModel.value || props.busy) return;
  emit("save", {
    provider: profile.value.provider,
    endpointId: profile.value.id,
    model: model.value,
    effort: effort.value,
    codex_fast: chosenFast.value && offersFast.value,
  });
}

// What the sections show: all of it read from the ticket, none of it editable here.
const status = computed(() => ticketStatus(props.ticket));
const statusLabel = computed(() => ticketStatusText(props.ticket, t, props.now));
const minutesSince = (time: string) => Math.max(0, Math.floor((props.now - Date.parse(time)) / 60000));
const executor = computed(() => ticketExecutor(props.ticket, props.profiles, t));
const conditions = computed(() => acceptanceSummary(props.ticket.acceptance));
const acceptance = computed(() => ticketAcceptanceActions(props.ticket));
/** Worker exited or disappeared: one-click restart on its current configuration leads. */
const restartNowFirst = computed(
  () => !elsewhere.value && props.ticket.stage === "running" && props.ticket.stall?.kind === "exited",
);
/** Running on a worker that stopped or ran short: moving it is what to do, so it is the one loud button. */
const restartFirst = computed(
  () =>
    !elsewhere.value &&
    !restartNowFirst.value &&
    ["stuck", "reserve"].includes(ticketAttention(props.ticket)?.kind ?? "") &&
    props.ticket.stage === "running",
);
const restartInMenu = computed(() => !elsewhere.value && props.ticket.stage === "running" && !restartFirst.value);
const restartNowInMenu = computed(
  () =>
    !elsewhere.value &&
    props.ticket.stage === "running" &&
    !restartNowFirst.value &&
    ticketAttention(props.ticket)?.kind === "stuck",
);
const hasMenu = computed(
  () =>
    !configuring.value &&
    (!!acceptance.value?.force ||
      (!!acceptance.value && hasAutoChecks(props.ticket.acceptance)) ||
      restartNowInMenu.value ||
      restartInMenu.value),
);
/** Why it is held up or what it asks, once each: the report it handed over is shown further down. */
const notes = computed(() => {
  const ticket = props.ticket;
  const need = ticketAttention(ticket);
  const reserve = ticket.quota_reserve;
  const slotWait = reviewWaiting(ticket);
  const server = (text: string | null | undefined) => serverText(text, t);
  const plain = (text: string) => ({ text });
  // A reason is one line and may be clipped; what the client said in full is behind it.
  const stalled = (reason: string) => ({ text: server(reason), original: stallDetail(ticket) });
  // What is wrong with its endpoint reads as one line that says whose problem it is.
  const endpointState = [
    server(selected.value?.usable === false ? selected.value.reason_text : ""),
    !reserve?.message && reserve?.unknown ? t("Quota unknown") : "",
  ].filter(Boolean);
  const said: { text: string; original?: string }[] = [
    plain(heldText(ticket, ticket.start_error, t)),
    plain(ticket.stage === "queued" && ticket.waiting_for ? waitingText(ticket.waiting_for, t, ticket) : ""),
    plain(slotWait ? waitingText(slotWait, t) : ""),
    stalled(ticket.stall?.pending_failover ? ticket.stall.reason : ""),
    plain(server(ticket.stall?.pending_failover ? ticket.blocked : "")),
    need && need.kind !== "ready" && !(need.kind === "approval" && ticket.approvals?.length)
      ? need.text === ticket.stall?.reason
        ? stalled(need.text)
        : plain(attentionText(ticket, need, t))
      : plain(""),
    plain(
      endpointState.length
        ? [t("Endpoint {name}", { name: executor.value.endpoint }), ...endpointState].join(" · ")
        : "",
    ),
    plain(server(reserve?.message)),
    plain(ticket.effort_ignored ? t("The worker ignored the requested thinking depth.") : ""),
    ...(ticket.stall_recoveries ?? []).map(recovery => plain(recoveryText(recovery, t))),
  ];
  // Once each, by what it says; how it stands on another machine is the section below.
  const below = ticket.remote ? remoteText(ticket, t) : "";
  return said.filter(
    (note, index) => note.text && note.text !== below && said.findIndex(other => other.text === note.text) === index,
  );
});
/** Where it runs, when that is another machine: how it stands there, and what this machine can do about it. */
const there = computed(() => {
  const ticket = props.ticket;
  if (!elsewhere.value) return undefined;
  const run = ticket.remote ?? undefined;
  const kind = run && remoteKind(run);
  return {
    machine: machineName(ticket, t),
    status: remoteText(ticket, t, props.now) || t("Not sent there yet"),
    detail: run ? remoteDetail(run) : "",
    heard: run ? lastHeard(run.updated_at, t, props.now) : "",
    heardAt: run?.updated_at ? new Date(run.updated_at).toLocaleString() : "",
    workspace: run?.workspace ?? undefined,
    choice: workspaceChoice(ticket, t),
    opens: !!run?.can_open && !!run.session_id,
    hint: openHint(ticket, t),
    kept: keptText(ticket, t),
    /** What a client said when it stopped is shown whole; of the machine, what is known has words here. */
    itsWords: kind === "failed",
    code: ticket.deliverable !== "conclusion",
    refused: codeRefused(ticket, t),
  };
});
/** One quiet list of label and value; what is empty is left out. */
const properties = computed(() => {
  const ticket = props.ticket;
  const who = executor.value;
  const reviewer = ticket.reviewer;
  return [
    ...(configuring.value
      ? []
      : [
          [t("Client"), who.client],
          [t("Endpoint"), who.endpoint],
          [t("Model"), who.model],
          [t("Thinking depth"), who.effort],
        ]),
    [t("Risk tier"), ticket.risk ? `${ticket.risk.tier} · ${t(RISK_TIER_LABEL[ticket.risk.tier])}` : ""],
    [
      t("Reviewer"),
      reviewer
        ? [providerLabel(reviewer.provider), reviewer.endpoint, reviewer.model ?? t("Client default")]
            .filter(Boolean)
            .join(" · ")
        : "",
    ],
    [t("Integration ticket"), ticket.integration ? t("Unified cross-review for R0/R1 constituents") : ""],
    [
      t("Cross-review"),
      ticket.review_deferred_to ? `${reviewDeferredText(ticket, t)} (${ticket.review_deferred_to.title})` : "",
    ],
  ].filter(([, value]) => value);
});
const reviewBudget = computed(() => latestReviewBudget(props.ticket));
const latestReviewNote = computed(() => {
  const review = props.ticket.acceptance.find(condition => condition.kind === "review");
  return review?.review_retry?.rounds?.at(-1) ?? review?.verifier ?? null;
});
const switches = computed(() =>
  ticketSwitches(props.ticket)
    .reverse()
    .map(move => ({
      at: move.at,
      text: t("Automatically switched to {endpoint}: {reason}", {
        endpoint: endpointName(move.endpoint_id),
        reason: serverText(move.reason, t),
      }),
    })),
);
const fallbackList = computed(() => ticketFallbacks(props.ticket));
function endpointName(id: string) {
  return props.profiles.find(profile => profile.id === id)?.name ?? id;
}
const branches = computed(() => {
  const ticket = props.ticket;
  return [
    [t("Branch"), props.branch ?? ""],
    [t("Base branch"), ticket.base ?? ""],
    [t("Push targets"), pushTargets(ticket).branches.join(", ")],
    [t("New tags allowed"), pushTargets(ticket).tags.join(", ")],
  ].filter(([, value]) => value);
});
const permissions = computed(() =>
  props.ticket.permission_mode === "full_trust" ? t("Full trust") : (props.ticket.permission_mode ?? ""),
);
/** What full trust means for this worker: the task, not the panel, limits it. */
const permissionHint = computed(() =>
  props.ticket.permission_mode === "full_trust"
    ? t("Runs every command without asking; read-only and production limits come from the task.")
    : "",
);
const report = computed(() => {
  const { stage, delivery_report, last_report } = props.ticket;
  return (stage === "review" ? (delivery_report ?? last_report) : (last_report ?? delivery_report)) ?? undefined;
});
/** The progress note: what is done, where it is and what comes next lead; the rest is a click away. */
const noteMain = computed(() => noteFields(props.ticket.progress_note, ["done", "current", "next"]));
const noteMore = computed(() => noteFields(props.ticket.progress_note, ["findings", "uncommitted"]));
const noteOpen = ref(false);
function noteFields(note: ProgressNote | null | undefined, keys: readonly (keyof ProgressNote)[]) {
  const labels: Record<string, string> = {
    done: "Done so far",
    current: "Current step",
    next: "Next steps",
    findings: "Findings and decisions",
    uncommitted: "Uncommitted changes",
  };
  return keys
    .map(key => ({ key, label: labels[key], text: String(note?.[key] ?? "").trim() }))
    .filter(field => field.text);
}
const reportState = computed(() =>
  report.value
    ? REPORT_STATE_LABEL[report.value.state]
      ? t(REPORT_STATE_LABEL[report.value.state])
      : report.value.state
    : "",
);
/** The task reads as text: a few lines, the rest a click away. */
const TASK_LINES = 6;
const taskOpen = ref(false);
const taskLong = computed(() => props.ticket.task.split("\n").length > TASK_LINES || props.ticket.task.length > 360);
const reportOpen = ref(false);
/** A long path keeps its end: the start gives way first. */
const PATH_TAIL = 22;
const path = computed(() => {
  const full = props.checkout ?? "";
  return full.length > PATH_TAIL * 2
    ? { head: full.slice(0, -PATH_TAIL), tail: full.slice(-PATH_TAIL) }
    : { head: full, tail: "" };
});
const copied = ref(false);
async function copyPath() {
  if (!props.checkout) return;
  try {
    await copyText(props.checkout);
    copied.value = true;
    setTimeout(() => (copied.value = false), 1500);
  } catch {
    /* The path stays selectable. */
  }
}

// The "···" menu: closes on a pick, a pointer outside it or Escape.
const menuOpen = ref(false);
const menu = ref<HTMLElement>();
function outside(event: PointerEvent) {
  if (menuOpen.value && !menu.value?.contains(event.target as Node)) menuOpen.value = false;
}
function cancel() {
  if (menuOpen.value) menuOpen.value = false;
  else emit("close");
}
/** Once the body scrolls, a hairline keeps the head apart from what passes under it. */
const scrolled = ref(false);

useModalDialog(dialog, () => `[data-menu-row][data-ticket="${props.ticket.id}"]`);
/** What the next turn will use also depends on the endpoint's list, which changes without the ticket. */
const SPEED_EVERY = 3000;
let speedTimer: ReturnType<typeof setInterval> | undefined;
onMounted(() => {
  document.addEventListener("pointerdown", outside, true);
  speedTimer = setInterval(() => {
    if (!document.hidden) speedRefresh.value++;
  }, SPEED_EVERY);
});
onBeforeUnmount(() => {
  document.removeEventListener("pointerdown", outside, true);
  clearInterval(speedTimer);
});
</script>

<template>
  <dialog
    ref="dialog"
    class="ticket-details"
    :aria-label="t('Ticket details')"
    @cancel.prevent="cancel"
    @keydown.esc="menuOpen && !isComposingKey($event) && ($event.preventDefault(), (menuOpen = false))"
  >
    <!-- The head: what it is, where it stands and the one thing to do about it. -->
    <header :class="['td-head', { scrolled }]">
      <div class="td-bar">
        <span class="td-key">{{ ticket.key }}</span>
        <TicketRunChip class="td-run" :ticket="ticket" :tokens="tokens" />
        <span class="td-tools">
          <button
            v-if="there ? there.opens : ticket.session_id"
            type="button"
            class="td-icon"
            :title="t(there ? 'Open its session there' : 'Worker session')"
            :aria-label="t(there ? 'Open its session there' : 'Worker session')"
            @click="emit('openWorker')"
          >
            <Icon name="terminal" :size="15" />
          </button>
          <span v-if="hasMenu" ref="menu" class="td-menu">
            <button
              type="button"
              class="td-icon"
              :title="t('More actions')"
              :aria-label="t('More actions')"
              aria-haspopup="menu"
              :aria-expanded="menuOpen"
              @click="menuOpen = !menuOpen"
            >
              <Icon name="more" :size="15" />
            </button>
            <div v-show="menuOpen" class="td-menu-list" role="menu" @click="menuOpen = false">
              <slot name="menu" />
              <button v-if="restartNowInMenu" type="button" role="menuitem" @click="emit('restartNow')">
                {{ t("Restart") }}
              </button>
              <button v-if="restartInMenu" type="button" role="menuitem" @click="emit('restart')">
                {{ t("Continue on another endpoint") }}
              </button>
            </div>
          </span>
          <button type="button" class="td-icon" :aria-label="t('Close')" @click="emit('close')">
            <Icon name="close" :size="15" />
          </button>
        </span>
      </div>
      <h2>{{ ticket.title }}</h2>
      <div class="td-status">
        <span :class="['td-dot', status.tone]" />
        <span :class="['td-st', status.tone]">{{ statusLabel }}</span>
        <span class="td-ago">
          <template v-if="ticket.last_progress_at && !ticket.watchdog_warning">
            {{
              minutesSince(ticket.last_progress_at)
                ? t("Last progress {n} min ago", { n: String(minutesSince(ticket.last_progress_at)) })
                : t("Last progress just now")
            }}
          </template>
          <template v-else>{{ since(ticket.last_report?.created_at ?? ticket.updated_at, now) }}</template>
        </span>
        <span class="td-primary">
          <ActionButton
            v-if="configuring"
            type="submit"
            form="td-configuration"
            class="small-button primary"
            :busy="working"
            :disabled="!profile || loading || staleModel || busy"
          >
            {{ t(restarting ? "Continue on another endpoint" : "Save") }}
          </ActionButton>
          <ActionButton
            v-else-if="restartNowFirst"
            class="small-button primary"
            :busy="working"
            :busy-label="t('Restarting…')"
            :disabled="busy"
            @click="emit('restartNow')"
          >
            {{ t("Restart") }}
          </ActionButton>
          <button
            v-else-if="restartFirst"
            type="button"
            class="small-button primary"
            :disabled="busy"
            @click="emit('restart')"
          >
            {{ t("Continue on another endpoint") }}
          </button>
          <slot v-else name="actions" />
        </span>
      </div>
      <template v-for="note in notes" :key="note.text">
        <details v-if="isLongText(note.text)" class="td-note td-long">
          <summary>
            <span class="td-clamp">{{ note.text }}</span><span class="td-more"
              ><span class="td-closed">{{ t("Expand") }}</span
              ><span class="td-opened">{{ t("Collapse") }}</span></span
            >
          </summary>
        </details>
        <p v-else class="td-note">{{ note.text }}</p>
        <details v-if="note.original" class="td-note td-original" open>
          <summary>{{ t("Original message") }}</summary>
          <pre>{{ note.original }}</pre>
        </details>
      </template>
      <slot name="permissions" />
      <p v-if="error" class="inline-error" role="alert">{{ error }}</p>
    </header>

    <div class="td-body" @scroll.passive="scrolled = ($event.target as HTMLElement).scrollTop > 0">
      <section v-if="there" class="td-sec" data-there>
        <h3>
          {{ t("On another machine") }}<span :title="there.heardAt">{{ there.heard }}</span>
        </h3>
        <dl class="td-props">
          <dt>{{ t("Machine") }}</dt>
          <dd>{{ there.machine }}</dd>
          <dt>{{ t("State there") }}</dt>
          <dd>
            {{ there.status }}
            <p v-if="there.detail && there.itsWords" class="td-there-note td-there-detail">{{ there.detail }}</p>
            <MachineProblem v-else-if="there.detail" class="td-there-note td-there-detail" :problem="there.detail" />
          </dd>
          <template v-if="there.refused">
            <dt>{{ t("Code") }}</dt>
            <dd data-code-refused>
              {{ codeRefusedText(ticket, t) }}
              <ul v-if="there.refused.files.length" class="td-there-files">
                <li v-for="file in there.refused.files" :key="file">{{ file }}</li>
                <li v-if="there.refused.more">{{ t("and {n} more", { n: String(there.refused.more) }) }}</li>
              </ul>
              <p class="td-there-note">{{ t("Its worker was told what to put right.") }}</p>
              <details v-if="!there.refused.why" class="td-there-note">
                <summary>{{ t("Original message") }}</summary>
                {{ there.refused.original }}
              </details>
            </dd>
          </template>
          <template v-if="there.workspace">
            <dt>{{ t("Workspace there") }}</dt>
            <dd>
              {{ there.workspace.name }}
              <p v-if="there.workspace.path" class="td-there-note td-mono">{{ there.workspace.path }}</p>
              <p v-if="there.choice" class="td-there-note">{{ there.choice }}</p>
            </dd>
          </template>
          <template v-if="there.opens || there.hint">
            <dt>{{ t("Session there") }}</dt>
            <dd>
              <button v-if="there.opens" type="button" class="small-button td-there-open" @click="emit('openWorker')">
                {{ t("Open its session there") }}
              </button>
              <p v-else class="td-there-hint">{{ there.hint }}</p>
            </dd>
          </template>
          <template v-if="there.kept">
            <dt>{{ t("Left there") }}</dt>
            <dd class="td-there-note">{{ there.kept }}</dd>
          </template>
        </dl>
        <!-- Whether it goes on or is sent out anew when it does not simply go on is the person's to say. -->
        <slot name="there" />
      </section>

      <section v-if="ticket.acceptance.length || asking" class="td-sec">
        <h3 v-if="ticket.acceptance.length">
          {{ t("Acceptance conditions") }}<span>{{ conditions.met }}/{{ conditions.total }}</span>
        </h3>
        <p v-if="there?.code" class="td-there-note" data-code-from>
          {{ t("Code from {machine}, checked on this machine", { machine: there.machine }) }}
        </p>
        <div class="td-checklist"><slot name="acceptance" /></div>
      </section>

      <section v-if="switches.length" class="td-sec">
        <h3>{{ t("Endpoint switches") }}</h3>
        <template v-for="move in switches" :key="move.at">
          <details v-if="isLongText(move.text)" class="td-text td-long" :title="new Date(move.at).toLocaleString()">
            <summary>
              <span class="td-clamp">{{ move.text }}</span><span class="td-more"
                ><span class="td-closed">{{ t("Expand") }}</span
                ><span class="td-opened">{{ t("Collapse") }}</span></span
              >
            </summary>
          </details>
          <p v-else class="td-text" :title="new Date(move.at).toLocaleString()">{{ move.text }}</p>
        </template>
      </section>

      <section v-if="report" class="td-sec">
        <h3>
          {{ t("Latest report") }}<span>{{ reportState }} · {{ since(report.created_at, now) }}</span>
        </h3>
        <p class="td-text">{{ report.summary }}</p>
        <p v-if="report.question" class="td-text">{{ report.question }}</p>
        <template v-if="report.detail">
          <p v-if="reportOpen" class="td-text td-soft">{{ report.detail }}</p>
          <button type="button" class="td-more" :aria-expanded="reportOpen" @click="reportOpen = !reportOpen">
            {{ t("Details") }}<Icon class="td-chevron" name="chevron" :size="11" />
          </button>
        </template>
      </section>

      <section v-if="noteMain.length || noteMore.length" class="td-sec td-note-sec">
        <h3>
          {{ t("Progress note") }}<span>{{ since(ticket.progress_note?.updated_at ?? "", now) }}</span>
        </h3>
        <div v-for="field in noteMain" :key="field.key" class="td-note-field">
          <span class="td-label">{{ t(field.label) }}</span>
          <p class="td-text">{{ field.text }}</p>
        </div>
        <template v-if="noteMore.length">
          <template v-if="noteOpen">
            <div v-for="field in noteMore" :key="field.key" class="td-note-field">
              <span class="td-label">{{ t(field.label) }}</span>
              <p class="td-text td-soft">{{ field.text }}</p>
            </div>
          </template>
          <button type="button" class="td-more" :aria-expanded="noteOpen" @click="noteOpen = !noteOpen">
            {{ t("Findings and uncommitted changes") }}<Icon class="td-chevron" name="chevron" :size="11" />
          </button>
        </template>
      </section>

      <section class="td-sec">
        <h3>{{ t("Properties") }}</h3>
        <form v-if="configuring" id="td-configuration" class="td-props" @submit.prevent="save">
          <label for="td-endpoint">{{ t("Endpoint") }}</label>
          <div>
            <select id="td-endpoint" v-model="endpoint" :disabled="busy">
              <option value="" disabled>{{ t("Choose an endpoint") }}</option>
              <option v-for="destination in destinations" :key="destination.id" :value="destination.id">
                {{ providerLabel(destination.provider) }} · {{ destination.name }}
              </option>
            </select>
          </div>
          <template v-if="profile">
            <span class="td-label">{{ t("Model") }}</span>
            <div class="configuration">
              <ChatModelChip
                ref="modelChip"
                :session="profile"
                :models="models"
                :current="model"
                :endpoint-name="profile.name"
                :endpoint-catalog="options?.models ?? []"
                :from-endpoint="!!options"
                :pickable="!loading && !busy"
                tunable
                openable
                listed-only
                @pick="pickModel"
              />
              <ChatEffortChip
                v-if="efforts.length"
                inline-panel
                :choices="efforts"
                :live="effort"
                :inherited="profile.effort ?? undefined"
                :manual="!profile.native_config"
                :configurable="!busy"
                :adjustable="!busy"
                @pick="effort = $event"
              />
            </div>
          </template>
          <template v-if="profile?.provider === 'codex'">
            <span class="td-label">{{ t("Speed") }}</span>
            <CodexSpeed
              :ticket-id="ticket.id"
              :draft="fast"
              :supported="loading ? undefined : offersFast"
              :unstated="fastUnstated"
              :unknown-model="fastUnknown"
              :unread="options?.codex_fast_unread"
              :disabled="busy || loading"
              @pick="
                chosenFast = $event;
                fastDropped = false;
              "
            />
          </template>
          <p v-if="fastDropped" class="td-hint" role="status">
            {{ t("Fast was turned off: this model cannot use it.") }}
          </p>
          <p v-if="profile && options && !efforts.length" class="td-hint">
            {{ t("Thinking depth is unavailable for this model.") }}
          </p>
          <p v-if="staleModel && !loading" class="td-hint">{{ t("Choose an available model.") }}</p>
          <p v-if="catalogError || (options?.catalog_error && !options.models.length)" class="td-hint">
            {{ catalogError || options?.catalog_error }}
          </p>
        </form>
        <dl class="td-props">
          <template v-if="!there && !configuring && ticket.provider === 'codex' && ticket.session_id">
            <dt>{{ t("Speed") }}</dt>
            <dd><CodexSpeed :ticket-id="ticket.id" :session-id="ticket.session_id" :refresh="speedRefresh" /></dd>
          </template>
          <template v-if="fallbackList || ticket.fallback_endpoints?.length === 0">
            <dt>{{ t("Fallback endpoints") }}</dt>
            <dd>{{ fallbackList || t("Primary endpoint only") }}</dd>
          </template>
          <template v-if="ticket.providers?.length">
            <dt>{{ t("Allowed clients") }}</dt>
            <dd>{{ ticket.providers.map(providerLabel).join(", ") }}</dd>
          </template>
          <template v-for="[label, value] in properties" :key="label">
            <dt>{{ label }}</dt>
            <dd>{{ value }}</dd>
          </template>
          <template v-if="reviewBudget">
            <dt>{{ t("Review budget") }}</dt>
            <dd>
              <details class="td-budget-details">
                <summary>{{ reviewBudgetSummary(reviewBudget, t) }}</summary>
                <div class="td-budget-panel">
                  <p>
                    {{ t("Tool calls") }}: {{ reviewBudget.tool_calls }} / {{ reviewBudget.max_tool_calls }} ·
                    {{ t("Duration") }}: {{ reviewBudget.duration_secs }}s / {{ reviewBudget.max_duration_secs }}s
                  </p>
                  <p v-if="reviewBudget.timed_out">{{ t("Timed out without verdict") }}</p>
                  <p v-else-if="reviewBudget.limit_reached">{{ t("Budget limit reached") }}</p>
                  <p v-else-if="reviewBudget.warning_sent">{{ t("Approaching limit warning sent") }}</p>
                  <p v-if="latestReviewNote?.limited">{{ t("Limited conclusion") }}</p>
                  <ul v-if="latestReviewNote?.uncovered?.length" class="td-budget-uncovered">
                    <li v-for="(item, idx) in latestReviewNote.uncovered" :key="idx">{{ item }}</li>
                  </ul>
                </div>
              </details>
            </dd>
          </template>
          <template v-if="checkout">
            <dt>{{ t(there ? "Worktree here" : "Workspace") }}</dt>
            <dd class="td-path" :title="checkout">
              <span class="td-path-head">{{ path.head }}</span><span v-if="path.tail" class="td-path-tail">{{
                path.tail
              }}</span>
              <button
                type="button"
                class="td-copy"
                :title="t('Copy path')"
                :aria-label="t('Copy path')"
                @click="copyPath"
              >
                <Icon :name="copied ? 'check' : 'clipboard'" :size="13" />
              </button>
            </dd>
          </template>
          <template v-if="!ticket.isolated">
            <dt>{{ t("Worktree") }}</dt>
            <dd>{{ t("Shared") }}</dd>
          </template>
          <template v-for="[label, value] in branches" :key="label">
            <dt>{{ label }}</dt>
            <dd class="td-mono">{{ value }}</dd>
          </template>
          <template v-if="ticket.depends_on_keys.length">
            <dt>{{ t("Depends on") }}</dt>
            <dd>{{ ticket.depends_on_keys.join(", ") }}</dd>
          </template>
          <template v-if="permissions">
            <dt>{{ t("Permissions") }}</dt>
            <dd :title="permissionHint || undefined">{{ permissions }}</dd>
          </template>
        </dl>
      </section>

      <section class="td-sec">
        <h3>{{ t("Original task") }}</h3>
        <p :class="['td-text', 'td-task', { folded: taskLong && !taskOpen }]">{{ ticket.task }}</p>
        <button v-if="taskLong" type="button" class="td-more" :aria-expanded="taskOpen" @click="taskOpen = !taskOpen">
          {{ t(taskOpen ? "Collapse" : "Expand") }}<Icon class="td-chevron" name="chevron" :size="11" />
        </button>
      </section>
    </div>
  </dialog>
</template>

<style scoped>
/* Three sizes (title, text, small) and two weights; sections part by space, not by lines. */
.ticket-details {
  width: min(600px, calc(100vw - 24px));
  max-height: calc(100dvh - 48px);
  padding: 0;
  border: 0;
  border-radius: var(--radius-lg);
  background: var(--surface);
  box-shadow: var(--shadow-xl);
  color: var(--ink);
  font-size: var(--text-sm);
  line-height: 1.5;
  container-type: inline-size;
}
.ticket-details[open] {
  display: flex;
  flex-direction: column;
}
.ticket-details::backdrop {
  background: rgb(0 0 0 / 32%);
}
.td-head {
  display: grid;
  flex: none;
  gap: var(--space-2);
  padding: var(--space-4) var(--space-6) var(--space-5);
  border-bottom: 1px solid transparent;
  transition: border-color var(--duration-fast) var(--ease-out);
}
.td-head.scrolled {
  border-bottom-color: var(--line);
}
.td-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  min-height: 28px;
  margin-right: calc(-1 * var(--space-2));
}
.td-key {
  color: var(--muted);
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
}
.td-run {
  flex: 0 1 auto;
  min-width: 0;
  margin-left: auto;
  margin-right: var(--space-2);
}
.td-tools {
  display: flex;
  align-items: center;
  gap: 2px;
}
.td-icon {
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
.td-icon:hover,
.td-icon[aria-expanded="true"] {
  background: var(--fill);
  color: var(--ink);
}
.td-menu {
  position: relative;
}
.td-menu-list {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 2;
  display: grid;
  min-width: 168px;
  padding: var(--space-1);
  border-radius: var(--radius-md);
  background: var(--surface);
  box-shadow: var(--shadow-md);
}
/* Whatever the menu holds reads as a plain row, whichever button it came as. */
.td-menu-list > :deep(button) {
  justify-content: flex-start;
  min-height: 32px;
  padding: 0 var(--space-3);
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--ink);
  font: inherit;
  font-weight: 400;
  text-align: left;
  white-space: nowrap;
  cursor: pointer;
}
.td-menu-list > :deep(button:hover:not(:disabled)) {
  background: var(--fill);
}
.td-menu-list > :deep(button:disabled) {
  color: var(--faint);
  cursor: default;
}
h2 {
  margin: 0;
  font-size: var(--text-xl);
  font-weight: 600;
  line-height: 1.4;
  letter-spacing: -0.01em;
  overflow-wrap: anywhere;
}
.td-status {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  min-height: 34px;
  margin-top: var(--space-1);
}
.td-ago {
  color: var(--muted);
  font-variant-numeric: tabular-nums;
}
.td-ago::before {
  content: "·";
  margin-right: var(--space-2);
  color: var(--faint);
}
.td-primary {
  display: flex;
  gap: var(--space-2);
  margin-left: auto;
}
.td-primary:empty {
  display: none;
}
.td-dot {
  flex: none;
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--faint);
}
.td-dot.ok {
  background: var(--ok);
}
.td-dot.run {
  background: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-soft);
}
.td-dot.wait {
  background: var(--warn);
}
.td-dot.ask {
  background: var(--info);
}
.td-dot.danger {
  background: var(--danger);
}
.td-st {
  color: var(--ink-soft);
  font-weight: 600;
}
.td-st.wait {
  color: var(--warn-ink);
}
.td-st.ask {
  color: var(--info-ink);
}
.td-st.run {
  color: var(--accent-ink);
}
.td-st.ok {
  color: var(--ok-ink);
}
.td-st.danger {
  color: var(--danger-ink);
}
.td-note {
  margin: 0;
  color: var(--ink-soft);
  line-height: 1.6;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
/* A long reason shows its first lines and unfolds in place. */
.td-long > summary {
  display: block;
  white-space: normal;
  cursor: pointer;
}
.td-clamp {
  display: -webkit-box;
  overflow: hidden;
  white-space: pre-wrap;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 4;
}
.td-long[open] .td-clamp {
  display: block;
}
.td-more {
  color: var(--muted);
  font-size: var(--text-xs);
  text-decoration: underline;
}
.td-long:not([open]) .td-opened,
.td-long[open] .td-closed {
  display: none;
}
.td-original > summary {
  width: fit-content;
  color: var(--muted);
  font-size: var(--text-xs);
  cursor: pointer;
}
.td-original > pre {
  max-height: 12em;
  margin: var(--space-1) 0 0;
  overflow: auto;
  font: var(--text-xs) / 1.6 var(--mono);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.td-body {
  display: grid;
  align-content: start;
  gap: var(--space-7);
  flex: 1;
  min-height: 0;
  overflow: hidden auto;
  padding: var(--space-2) var(--space-6) var(--space-7);
}
.td-sec {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--space-3);
  min-width: 0;
}
h3 {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--space-2);
  margin: 0;
  color: var(--muted);
  font-size: var(--text-xs);
  font-weight: 600;
}
h3 span {
  color: var(--faint);
  font-weight: 400;
  font-variant-numeric: tabular-nums;
}
.td-checklist {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--space-3);
}
.td-text {
  margin: 0;
  line-height: 1.7;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.td-there-note,
.td-there-hint {
  margin: 0;
  color: var(--muted);
  overflow-wrap: anywhere;
}
.td-there-note {
  font-size: var(--text-xs);
  white-space: pre-line;
}
.td-there-files {
  margin: 2px 0;
  padding: 0;
  list-style: none;
  font: var(--text-xs) / 1.6 var(--mono);
}
/* A quiet button has no edge to line up by: its words do, with the values above it. */
.td-there-open {
  margin: -6px 0 -6px -9px;
}
.td-soft {
  color: var(--ink-soft);
}
.td-note-field {
  display: grid;
  gap: var(--space-1);
  min-width: 0;
}
.td-note-field .td-label {
  color: var(--muted);
  font-size: var(--text-xs);
}
.td-task {
  color: var(--ink-soft);
}
/* Folded, the task fades out after a few lines rather than ending on a cut word. */
.td-task.folded {
  max-height: calc(1.7em * 6);
  overflow: hidden;
  mask-image: linear-gradient(to bottom, #000 60%, transparent);
}
.td-more,
.td-copy {
  justify-self: start;
  padding: 0;
  border: 0;
  background: transparent;
  color: var(--muted);
  font: inherit;
  cursor: pointer;
}
.td-more {
  display: flex;
  align-items: center;
  gap: 2px;
  font-size: var(--text-xs);
}
.td-chevron {
  transition: transform var(--duration-fast) var(--ease-out);
}
.td-more[aria-expanded="true"] .td-chevron {
  transform: rotate(90deg);
}
.td-more:hover,
.td-copy:hover {
  color: var(--ink);
}
/* Label and value: the labels share one width, the values one left edge. */
.td-props {
  display: grid;
  grid-template-columns: 6em minmax(0, 1fr);
  align-items: baseline;
  gap: var(--space-2) var(--space-4);
  margin: 0;
}
.td-props dt,
.td-label,
.td-props > label {
  color: var(--muted);
}
.td-props dd {
  min-width: 0;
  margin: 0;
  overflow-wrap: anywhere;
}
.td-mono,
.td-path {
  font-family: var(--mono);
  font-size: var(--text-xs);
}
.td-path {
  display: flex;
  align-items: center;
  white-space: nowrap;
}
.td-path-head {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.td-path-tail {
  flex: none;
}
.td-copy {
  display: grid;
  flex: none;
  margin-left: var(--space-2);
}
.td-hint {
  grid-column: 2;
  margin: 0;
  color: var(--muted);
}
.td-budget-details summary {
  cursor: pointer;
  color: var(--ink-soft);
}
.td-budget-panel {
  margin-top: var(--space-2);
  padding: var(--space-2) var(--space-3);
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--fill);
  font-size: var(--text-xs);
  color: var(--muted);
}
.td-budget-panel p {
  margin: 0;
}
.td-budget-panel p + p {
  margin-top: 4px;
}
.td-budget-uncovered {
  margin: 4px 0 0;
  padding-left: 1.2em;
}
form.td-props {
  align-items: center;
}
select {
  min-width: 0;
  width: 100%;
  min-height: 32px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background-color: var(--surface);
  color: var(--ink);
  font: inherit;
  padding: 4px 8px;
}
.configuration {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-start;
  gap: var(--space-2);
  margin-left: -6px;
}
.configuration > :deep(.chip-menu) {
  max-width: 100%;
}
.configuration > :deep(.chip-menu[open]) {
  flex-basis: 100%;
}
.configuration > :deep(.chip-menu[open] .chip-menu-panel) {
  width: 100%;
  max-width: 100%;
}
.configuration > :deep(.chat-effort-body) {
  width: auto;
  max-width: none;
}
/* On a phone the details are the whole screen. */
@media (max-width: 640px) {
  .ticket-details {
    width: 100vw;
    max-width: 100vw;
    height: 100dvh;
    max-height: 100dvh;
    margin: 0;
    border-radius: 0;
    box-shadow: none;
  }
  .td-head {
    padding: max(var(--space-3), env(safe-area-inset-top)) var(--space-5) var(--space-4);
  }
  .td-body {
    padding: var(--space-2) var(--space-5) max(var(--space-7), env(safe-area-inset-bottom));
  }
}
@media (max-width: 760px) {
  .td-icon {
    width: 40px;
    height: 40px;
  }
}
</style>
