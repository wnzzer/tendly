<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import { useI18n } from "../i18n";
import AcceptanceMeta from "./AcceptanceMeta.vue";
import Icon from "./Icon.vue";
import Spinner from "./Spinner.vue";
import { returnFocusToOpener } from "./dialog-focus";
import { FileRefButton, InlineFileText } from "./MarkdownContent";
import {
  acceptanceDetail,
  acceptanceStatus,
  conditionJudge,
  reviewBudgetSummary,
  reviewFailure,
  reviewFailureReason,
  reviewSessionId,
  since,
  type Acceptance,
} from "./orchestrator";

const props = defineProps<{
  condition: Acceptance;
  ticketKey?: string;
  editable: boolean;
  canRecheck?: boolean;
  /** A review that failed can go to another endpoint: only a ticket's own page offers it. */
  canSwitchEndpoint?: boolean;
  /** Something is on its way that this would cross: it takes no tick, and turns nothing. */
  busy: boolean;
  /** Its own tick is on its way. */
  saving?: boolean;
  /** What its last tick asked for, kept while that is on its way or was refused. */
  asked?: boolean;
  /** Why its last tick was refused. */
  error?: string;
  now: number;
  openFile: (reference: { path: string; line?: number }) => void;
}>();
const emit = defineEmits<{
  check: [checked: boolean];
  recheck: [];
  openVerifier: [id: string];
  switchEndpoint: [];
}>();
const { t } = useI18n();
/**
 * The box shows what the person asked for while that is on its way, and
 * what the server holds otherwise: refused or unanswered, it goes back.
 */
const box = ref<HTMLInputElement>();
let pressed = false;
async function toggle(checked: boolean) {
  pressed = true;
  emit("check", checked);
  await nextTick();
  restore();
}
function restore() {
  if (box.value) box.value.checked = props.saving ? (props.asked ?? props.condition.met) : props.condition.met;
}
watch([() => props.saving, () => props.condition.met], restore, { flush: "post" });
/** It is disabled while its tick is on its way, which takes the focus from it: it has it back after. */
watch(
  () => props.busy,
  busy => {
    if (busy || !pressed) return;
    pressed = false;
    returnFocusToOpener(box.value);
  },
  { flush: "post" },
);
const state = computed(() => acceptanceStatus(props.condition));
const failure = computed(() => reviewFailure(props.condition));
const reviewSession = computed(() => reviewSessionId(props.condition));
/** One short line under a review that is running or has failed: what happened, and the way into its session. */
const reviewLine = computed(() => {
  const failed = failure.value;
  if (failed) {
    const reason = reviewFailureReason(failed);
    const text = t(reason.key, reason.params);
    return failed.endpoint_name
      ? t("Review failed on {endpoint}: {reason}", { endpoint: failed.endpoint_name, reason: text })
      : t("Review failed: {reason}", { reason: text });
  }
  return state.value === "running" && props.condition.kind === "review" ? t("The reviewer is working on it") : "";
});
/** The word beside it: none when the tick already says it passed. */
const badge = computed((): { tone: string; label: string } | undefined => {
  const condition = props.condition;
  switch (state.value) {
    case "running":
      return { tone: "run", label: condition.kind === "review" ? t("Under review") : t("Checking…") };
    case "skipped":
      return { tone: "idle", label: t("Skipped: no eligible reviewer endpoint") };
    case "failed":
      return { tone: "danger", label: t("Failed") };
    case "passed":
      return condition.manual ? { tone: "idle", label: t("Manual") } : undefined;
  }
  if (failure.value) return { tone: "danger", label: t("Review failed") };
  if (condition.kind === "review") return { tone: "idle", label: t("Waiting for review") };
  if (condition.kind === "person") return { tone: "idle", label: t("Waiting for confirmation") };
  return { tone: "idle", label: t("Pending") };
});
const JUDGE = { tendly: "Judged by Tendly", verifier: "Judged by the verifier", person: "Judged by you" } as const;
const judged = computed(() => {
  const judge = conditionJudge(props.condition);
  return judge ? t(JUDGE[judge]) : "";
});
/** One grey line under a failure: the verifier's conclusion, else the line of the output that says what broke. */
const conclusion = computed(() => {
  const condition = props.condition;
  if (condition.verifier?.summary) return condition.verifier.summary;
  if (state.value !== "failed" || !condition.output) return "";
  const lines = condition.output
    .split("\n")
    .map(line => line.trim())
    .filter(Boolean);
  const telling = [...lines].reverse().find(line => /\b(error|failed|panicked)\b/i.test(line));
  const line = telling ?? lines.at(-1) ?? "";
  return line.length > 160 ? `${line.slice(0, 159)}…` : line;
});
const output = computed(() => (props.condition.status !== "skipped" && props.condition.output) || "");
const budget = computed(
  () =>
    props.condition.review_retry?.budget ??
    props.condition.review_retry?.rounds?.at(-1)?.budget ??
    props.condition.verifier?.budget ??
    null,
);
const budgetText = computed(() => (budget.value ? reviewBudgetSummary(budget.value, t) : ""));
const more = computed(
  () =>
    !!(
      props.condition.verifier ||
      props.condition.run_as ||
      output.value ||
      budget.value ||
      props.condition.review_retry?.rounds?.some(round => round.budget || round.limited || round.uncovered?.length)
    ),
);
</script>

<template>
  <div :class="['ac-item', state]">
    <label v-if="editable" class="ac-tick"
      ><input
        ref="box"
        type="checkbox"
        class="ac-mark ac-check"
        :checked="condition.met"
        :disabled="busy"
        :aria-label="condition.label"
        :aria-busy="saving || undefined"
        @change="toggle(($event.target as HTMLInputElement).checked)"
    /></label>
    <span v-else :class="['ac-mark', state]" aria-hidden="true">
      <Icon v-if="state === 'passed'" name="check" :size="14" />
      <Icon v-else-if="state === 'failed'" name="close" :size="13" />
      <Spinner v-else-if="state === 'running'" :size="11" />
    </span>
    <div class="ac-main">
      <div class="ac-line">
        <span class="ac-label" :title="acceptanceDetail(condition)"
          ><InlineFileText
            :text="condition.label === 'Cross-review' ? t('Cross-review') : condition.label"
            :open-file="openFile"
          /><template v-if="condition.kind === 'file' && condition.path && !condition.label.includes(condition.path)">
            <FileRefButton :path="condition.path" :open-file="openFile" /></template
          ><template v-if="ticketKey"> ({{ ticketKey }})</template></span
        >
        <span class="ac-side">
          <span v-if="saving" class="ac-saving" role="status"><Spinner :size="11" />{{ t("Saving…") }}</span>
          <span v-else-if="badge" :class="['ac-word', badge.tone]">{{ badge.label }}</span>
          <span v-if="condition.met_at || condition.checked_at" class="ac-time" :title="judged">{{
            since(condition.met_at ?? condition.checked_at, now)
          }}</span>
          <button
            v-if="canRecheck"
            type="button"
            class="ac-recheck"
            :disabled="busy"
            :title="t('Recheck')"
            :aria-label="t('Recheck')"
            @click="emit('recheck')"
          >
            <Icon name="refresh" :size="13" />
          </button>
        </span>
      </div>
      <slot />
      <p v-if="error" class="ac-refused" role="alert">
        {{ error }}
        <button v-if="asked !== undefined" type="button" class="ac-link" :disabled="busy" @click="toggle(asked)">
          {{ t("Retry") }}
        </button>
      </p>
      <p v-if="reviewLine" class="ac-why">
        {{ reviewLine }}
        <button v-if="reviewSession" type="button" class="ac-link" @click="emit('openVerifier', reviewSession)">
          {{ t("Open review session") }}
        </button>
        <button
          v-if="failure && canSwitchEndpoint"
          type="button"
          class="ac-link"
          :disabled="busy"
          @click="emit('switchEndpoint')"
        >
          {{ failure.endpoint ? t("Retry on another endpoint") : t("Retry review") }}
        </button>
      </p>
      <p v-if="conclusion" class="ac-why">
        <span v-if="condition.verifier?.limited" class="ac-limited">{{ t("Limited conclusion") }}</span>
        {{ conclusion }}
      </p>
      <p v-else-if="budgetText" class="ac-why">{{ t("Review budget: {summary}", { summary: budgetText }) }}</p>
      <details v-if="more" class="ac-more">
        <summary>{{ t("Details") }}<Icon class="ac-chevron" name="chevron" :size="11" /></summary>
        <AcceptanceMeta :condition="condition" :judged="judged" @open-verifier="emit('openVerifier', $event)" />
        <pre v-if="output" class="ac-out">{{ output }}</pre>
      </details>
    </div>
  </div>
</template>

<style scoped>
/* A checklist row: a mark, one line of text, and only for a failure a grey line saying why. */
.ac-item {
  display: grid;
  grid-template-columns: 16px minmax(0, 1fr);
  column-gap: 10px;
  align-items: start;
  line-height: 1.5;
}
.ac-mark {
  display: grid;
  place-items: center;
  width: 16px;
  height: 1.5em;
  color: var(--faint);
}
/* Not yet decided: a hollow ring; running: the spinner. */
.ac-mark.pending::before,
.ac-mark.skipped::before {
  content: "";
  width: 10px;
  height: 10px;
  box-sizing: border-box;
  border: 1.5px solid var(--line-strong);
  border-radius: 50%;
}
.ac-mark.running {
  color: var(--accent);
}
.ac-mark.passed {
  color: var(--ok);
}
.ac-mark.failed {
  color: var(--danger);
}
.ac-tick {
  display: flex;
  align-items: flex-start;
}
.ac-check {
  width: 14px;
  height: 14px;
  margin: calc((1.5em - 14px) / 2) 1px 0;
  accent-color: var(--accent);
  cursor: pointer;
}
.ac-main {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 2px;
  min-width: 0;
}
.ac-line {
  display: flex;
  align-items: baseline;
  gap: var(--space-3);
  min-width: 0;
}
.ac-label {
  flex: 1;
  min-width: 0;
  overflow-wrap: anywhere;
}
.ac-item.passed .ac-label {
  color: var(--ink-soft);
}
/* A file in a condition is a quiet link, not a chip. */
.ac-label :deep(.chat-file-ref) {
  padding: 0;
  border: 0;
  background: transparent;
  color: inherit;
  font-size: var(--text-xs);
  line-height: inherit;
  text-underline-offset: 3px;
}
.ac-label :deep(.chat-file-ref:hover) {
  background: transparent;
  text-decoration: underline;
}
.ac-label :deep(.chat-file-ref svg) {
  display: none;
}
.ac-label :deep(.chat-file-name) {
  font-weight: 400;
}
.ac-side {
  display: flex;
  flex: none;
  align-items: baseline;
  gap: var(--space-2);
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
}
.ac-word {
  color: var(--faint);
  white-space: nowrap;
}
.ac-word.danger {
  color: var(--danger-ink);
}
.ac-word.run {
  color: var(--accent-ink);
}
.ac-saving {
  display: inline-flex;
  align-items: center;
  gap: var(--space-1);
  color: var(--muted);
  white-space: nowrap;
}
.ac-refused {
  margin: 0;
  color: var(--danger-ink);
  overflow-wrap: anywhere;
}
.ac-time {
  color: var(--faint);
}
.ac-recheck {
  display: grid;
  align-self: center;
  padding: 2px;
  border: 0;
  border-radius: var(--radius-xs);
  background: transparent;
  color: var(--muted);
  cursor: pointer;
}
.ac-recheck:hover:not(:disabled) {
  background: var(--fill);
  color: var(--ink);
}
.ac-recheck:disabled {
  opacity: 0.5;
  cursor: default;
}
.ac-why {
  margin: 0;
  color: var(--muted);
  overflow-wrap: anywhere;
}
.ac-link {
  margin-left: var(--space-2);
  padding: 0;
  border: 0;
  background: transparent;
  color: var(--accent-ink);
  font: inherit;
  cursor: pointer;
}
.ac-link:hover:not(:disabled) {
  text-decoration: underline;
}
.ac-link:disabled {
  opacity: 0.5;
  cursor: default;
}
.ac-limited {
  display: inline-block;
  margin-right: 6px;
  padding: 0 5px;
  border: 1px solid color-mix(in srgb, var(--warn) 45%, transparent);
  border-radius: var(--radius-xs);
  color: var(--warn-ink);
  font-size: var(--text-xs);
  line-height: 1.4;
}
.ac-more {
  min-width: 0;
  color: var(--muted);
  font-size: var(--text-xs);
}
.ac-more > summary {
  width: fit-content;
  cursor: pointer;
  list-style: none;
  user-select: none;
}
.ac-more > summary::-webkit-details-marker {
  display: none;
}
.ac-more > summary {
  display: flex;
  align-items: center;
  gap: 2px;
}
.ac-chevron {
  transition: transform var(--duration-fast) var(--ease-out);
}
.ac-more[open] .ac-chevron {
  transform: rotate(90deg);
}
.ac-more > summary:hover {
  color: var(--ink);
}
.ac-more[open] {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: var(--space-2);
}
/* Opened, the output is the page's one shaded block, and it scrolls inside itself. */
.ac-out {
  margin: 0;
  padding: var(--space-2) var(--space-3);
  max-height: 240px;
  overflow: auto;
  border-radius: var(--radius-sm);
  background: var(--fill);
  color: var(--ink-soft);
  font-family: var(--mono);
  font-size: var(--text-xs);
  line-height: 1.6;
  white-space: pre;
}
@media (max-width: 760px) {
  /* The box answers all around it; the next one stays clear of that. */
  .ac-item:has(> .ac-tick) {
    min-height: 40px;
  }
}
</style>
