<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "../i18n";
import type { Ticket } from "./orchestrator";
import { elapsedText, formatTokens, ticketRun, ticketTokensText, tokensReason, type TicketTokens } from "./ticket-run";

/**
 * Whether a ticket's worker is running, and what it has spent: the top-right
 * of its row and of its details. The activity is the worker's own turn (how
 * long it has run, the *name* of the tool it is in -- never the command), the
 * tokens are what its clients reported across every worker the ticket has had.
 * A count no client reported shows "—" and says why; nothing is estimated.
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
      return run.value.tool ?? t("Turn in progress");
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

const tokenTitle = computed(() => {
  const view = spent.value;
  const tokens = props.tokens;
  if (!view || !tokens) return "";
  const reason = t(tokensReason(view.reason));
  if (!tokens.available) return t("Tokens unavailable: {reason}", { reason });
  const counted = t("Tokens: {input} in (of which {cached} cached) · {output} out · {sessions} session(s)", {
    input: formatTokens(tokens.input),
    cached: formatTokens(tokens.cached),
    output: formatTokens(tokens.output),
    sessions: tokens.sessions,
  });
  const review = tokens.review;
  const base = review?.sessions
    ? `${counted} · ${t("of which review {review} ({n} session(s))", { review: formatTokens(review.total), n: review.sessions })}`
    : counted;
  return view.partial
    ? `${base} · ${t("Excludes {n} session(s) with no count: {reason}", { n: tokens.unmeasured.length, reason })}`
    : base;
});
/**
 * A list row says only what moves and what was counted: the turn in progress
 * and a real sum. A worker between turns is the icon's to say, and a count no
 * client reported is left out (the row's tooltip says why) rather than a dash.
 */
const showRun = computed(() => !!run.value && (!props.compact || run.value.kind === "working"));
const showTokens = computed(() => !!spent.value && (!props.compact || !!props.tokens?.available));
const label = computed(() =>
  [run.value && [what.value, elapsed.value].filter(Boolean).join(" · "), tokenTitle.value].filter(Boolean).join(" — "),
);
</script>

<template>
  <span
    v-if="showRun || showTokens"
    :class="['run-chip', run?.kind, { compact }]"
    role="group"
    :aria-label="label"
    :title="label"
  >
    <template v-if="showRun">
      <i v-if="dot" class="run-dot" aria-hidden="true" />
      <span class="run-what" aria-hidden="true">{{ what }}</span>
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
/* A narrow row keeps the dot, the time and the count; the tool's name is in the tooltip and the details. */
.run-chip.compact .run-what {
  max-width: 7em;
}
@media (max-width: 640px) {
  .run-chip.compact .run-what {
    display: none;
  }
}
@media (prefers-reduced-motion: reduce) {
  .run-chip.working .run-dot {
    animation: none;
  }
}
</style>
