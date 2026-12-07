<script setup lang="ts">
/**
 * Opened under an acceptance condition: what the verifier concluded (its
 * summary is the grey line above), what it found, the equivalent command it
 * had Tendly run instead, who decided, and a way to open its session.
 */
import { computed } from "vue";
import { useI18n } from "../i18n";
import { reviewBudgetSummary, type Acceptance, type Verdict } from "./orchestrator";

const props = defineProps<{ condition: Acceptance; judged?: string }>();
const emit = defineEmits<{ openVerifier: [sessionId: string] }>();
const { t } = useI18n();

const VERDICT: Record<Verdict, string> = {
  pass: "Verifier: no blocking issues",
  blocking: "Verifier: blocking issues",
  environment: "Verifier: environment problem",
  real_failure: "Verifier: real failure",
};
const note = computed(() => props.condition.verifier ?? null);
const rounds = computed(() => props.condition.review_retry?.rounds ?? []);
const notes = computed(() => (rounds.value.length ? rounds.value : note.value ? [note.value] : []));
const activeBudget = computed(() => props.condition.review_retry?.budget ?? null);
</script>

<template>
  <div class="acm">
    <p v-if="note || judged" class="acm-line">
      <span v-if="note">{{ t(VERDICT[note.verdict]) }}</span>
      <span v-else>{{ judged }}</span>
      <span v-if="condition.reruns"> · {{ t("reran {count} time(s)", { count: condition.reruns }) }}</span>
      <button v-if="note" type="button" class="acm-open" @click="emit('openVerifier', note.session_id)">
        {{ t("Open verifier") }}
      </button>
    </p>
    <p v-if="activeBudget" class="acm-line">
      {{ t("Review budget: {summary}", { summary: reviewBudgetSummary(activeBudget, t) }) }}
      <span v-if="activeBudget.timed_out"> · {{ t("Timed out without verdict") }}</span>
      <span v-else-if="activeBudget.limit_reached"> · {{ t("Limit reached") }}</span>
      <span v-else-if="activeBudget.warning_sent"> · {{ t("Warning sent") }}</span>
    </p>
    <div v-for="(entry, round) in notes" :key="round">
      <p v-if="rounds.length" class="acm-line">
        {{ t("Review round {round}", { round: String(round + 1) }) }} ·
        <span v-if="entry.limited">[{{ t("Limited conclusion") }}] </span>{{ entry.summary }}
      </p>
      <p v-if="entry.budget" class="acm-line">
        {{ t("Budget used: {summary}", { summary: reviewBudgetSummary(entry.budget, t) }) }}
      </p>
      <template v-if="entry.uncovered?.length">
        <p class="acm-line">{{ t("Uncovered areas") }}</p>
        <ul class="acm-issues">
          <li v-for="(area, index) in entry.uncovered" :key="index">{{ area }}</li>
        </ul>
      </template>
      <ul v-if="entry.issues?.length" class="acm-issues">
        <li v-for="(issue, index) in entry.issues" :key="index">{{ issue }}</li>
      </ul>
      <template v-if="entry.suggestions?.length">
        <p class="acm-line">{{ t("Non-blocking suggestions") }}</p>
        <ul class="acm-issues">
          <li v-for="(suggestion, index) in entry.suggestions" :key="index">{{ suggestion }}</li>
        </ul>
      </template>
    </div>
    <code v-if="condition.run_as" class="acm-run">{{
      t("Run as {command} (proposed by the verifier, instead of {original})", {
        command: condition.run_as,
        original: condition.run ?? "",
      })
    }}</code>
  </div>
</template>

<style scoped>
.acm {
  display: grid;
  gap: var(--space-1);
  color: var(--muted);
  font-size: var(--text-xs);
  line-height: 1.6;
}
.acm:empty {
  display: none;
}
.acm-line {
  margin: 0;
}
.acm-open {
  margin-left: var(--space-2);
  padding: 0;
  border: 0;
  background: transparent;
  color: var(--accent-ink);
  font: inherit;
  cursor: pointer;
}
.acm-open:hover {
  text-decoration: underline;
}
.acm-issues {
  margin: 0;
  padding-left: 1.2em;
  color: var(--ink-soft);
}
.acm-run {
  font-family: var(--mono);
  overflow-wrap: anywhere;
}
</style>
