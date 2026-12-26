<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "../i18n";
import { toolHint, toolName } from "./tool-labels";
import type { Ticket } from "./orchestrator";
import Icon from "./Icon.vue";
import { isRemoteTicket, machineName } from "./ticket-remote";
import { elapsedText, ticketRun, ticketTokensText, tokensSummary, type TicketTokens } from "./ticket-run";

/**
 * Whether a ticket's worker is running, and what it has spent: the top-right
 * of its row and of its details. The activity is the worker's own turn (how
 * long it has run, the *name* of the tool it is in -- never the command), the
 * tokens are what its clients reported across every worker the ticket has had.
 * A count no client reported shows "—" and says why; nothing is estimated.
 * A ticket on another machine is marked with that machine's name, whatever its
 * worker does; one of this machine has no such mark.
 */
const props = withDefaults(
  defineProps<{
    ticket: Ticket;
    tokens?: TicketTokens;
    compact?: boolean;
    /** Its own dot; a row whose icon already carries the state leaves it out. */
    dot?: boolean;
  }>(),
  { dot: true },
);
const { t } = useI18n();

const run = computed(() => ticketRun(props.ticket));
const machine = computed(() => (isRemoteTicket(props.ticket) ? machineName(props.ticket, t) : ""));
const spent = computed(() => ticketTokensText(props.tokens));

const now = ref(Date.now());
let timer: ReturnType<typeof setInterval> | undefined;
// Ticking is the browser's business: nothing starts while rendering on the server.
function tick(since: number | undefined) {
  clearInterval(timer);
  timer = undefined;
  if (since === undefined) return;
  now.value = Date.now();
  timer = setInterval(() => (now.value = Date.now()), 1000);
}
onMounted(() => {
  tick(run.value?.since);
  watch(() => run.value?.since, tick);
});
onBeforeUnmount(() => clearInterval(timer));

const what = computed(() => {
  switch (run.value?.kind) {
    case "working":
      return run.value.tool ? toolName(run.value.tool) : t("Turn in progress");
    case "starting":
      return t("Worker starting");
    case "approval":
      return t("Waits for approval");
    case "idle":
      return t("Worker idle");
    case "stopped":
      return t("Worker stopped");
    default:
      return "";
  }
});
const elapsed = computed(() => {
  const since = run.value?.since;
  return since === undefined ? "" : elapsedText(now.value - since);
});

const tokenTitle = computed(() => tokensSummary(props.tokens, t));
/**
 * A list row leaves its room to the title: it says only how long the turn in
 * progress has run, or what it is in when no time is known. The tokens and the
 * tool are in the row's tooltip and the ticket's details.
 */
const showRun = computed(() => !!run.value && (!props.compact || run.value.kind === "working"));
const showTokens = computed(() => !!spent.value && !props.compact);
/** The running tool in words: only in the hover and the accessible name. */
const hint = computed(() => (run.value?.kind === "working" && run.value.tool ? toolHint(run.value.tool, t) : ""));
const label = computed(() =>
  [
    machine.value && t("On {machine}", { machine: machine.value }),
    run.value && [what.value, hint.value, elapsed.value].filter(Boolean).join(" · "),
    tokenTitle.value,
  ]
    .filter(Boolean)
    .join(" — "),
);
</script>

<template>
  <span
    v-if="machine || showRun || showTokens"
    :class="['run-chip', run?.kind, { compact }]"
    role="group"
    :aria-label="label"
    :title="label"
  >
    <span v-if="machine" class="run-machine" aria-hidden="true"
      ><Icon name="monitor" :size="11" /><span>{{ machine }}</span></span
    >
    <template v-if="showRun">
      <i v-if="dot" class="run-dot" aria-hidden="true" />
      <span v-if="!compact || !elapsed" class="run-what" aria-hidden="true">{{ what }}</span>
      <span v-if="elapsed" class="run-time" aria-hidden="true">{{ elapsed }}</span>
    </template>
    <span v-if="showTokens && spent" class="run-tokens" aria-hidden="true"
      >{{ spent.text }}{{ spent.partial ? "+" : "" }}<small>{{ t("tok") }}</small></span
    >
  </span>
</template>

<style scoped>
.run-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  max-width: 100%;
  color: var(--muted);
  font-size: var(--text-xs);
  line-height: 18px;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.run-machine {
  display: inline-flex;
  flex: 0 1 auto;
  align-items: center;
  gap: 3px;
  min-width: 0;
  color: var(--muted);
}
.run-machine > span {
  min-width: 0;
  max-width: 14em;
  overflow: hidden;
  text-overflow: ellipsis;
}
.run-chip.compact .run-machine > span {
  max-width: 7em;
}
.run-dot {
  flex: none;
  box-sizing: border-box;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--faint);
}
.run-chip.working .run-dot {
  background: var(--focus);
  animation: dot-breathe 1.8s ease-out infinite;
}
.run-chip.working {
  color: var(--ink-soft);
}
.run-chip.starting .run-dot {
  background: transparent;
  box-shadow: inset 0 0 0 1.5px var(--muted);
}
.run-chip.approval .run-dot {
  background: var(--warn);
}
.run-chip.stopped .run-dot {
  background: transparent;
  box-shadow: inset 0 0 0 1.5px var(--faint);
}
.run-what {
  min-width: 0;
  max-width: 14em;
  overflow: hidden;
  text-overflow: ellipsis;
}
.run-time {
  color: var(--muted);
}
/* What it has spent is a note beside the row, not its state: the quietest text on it. */
.run-tokens {
  color: var(--muted);
}
.run-tokens small {
  margin-left: 2px;
  color: var(--faint);
  font-size: inherit;
}
.run-chip.compact .run-what {
  max-width: 7em;
}
@media (prefers-reduced-motion: reduce) {
  .run-chip.working .run-dot {
    animation: none;
  }
}
</style>
