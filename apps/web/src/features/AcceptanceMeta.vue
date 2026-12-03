<script setup lang="ts">
/**
 * Under an acceptance condition: who decided it (Tendly, the verifier or the
 * person), the equivalent command the verifier had Tendly run instead, and
 * what the verifier concluded, with a way to open its session.
 */
import { computed } from "vue";
import { useI18n } from "../i18n";
import { conditionJudge, type Acceptance, type Verdict } from "./orchestrator";

const props = defineProps<{ condition: Acceptance }>();
const emit = defineEmits<{ openVerifier: [sessionId: string] }>();
const { t } = useI18n();

const JUDGE = {
  tendly: "Judged by Tendly",
  verifier: "Judged by the verifier",
  person: "Judged by you",
} as const;
const VERDICT: Record<Verdict, string> = {
  pass: "Verifier: no blocking issues",
  blocking: "Verifier: blocking issues",
  environment: "Verifier: environment problem",
  real_failure: "Verifier: real failure",
};
const judge = computed(() => conditionJudge(props.condition));
const note = computed(() => props.condition.verifier ?? null);
</script>

<template>
  <div v-if="judge || condition.run_as || note" class="acm">
    <div v-if="judge || condition.run_as" class="acm-row">
      <span v-if="judge" :class="['acm-judge', judge]">{{ t(JUDGE[judge]) }}</span>
      <code v-if="condition.run_as" class="acm-run">{{
        t("Run as {command} (proposed by the verifier, instead of {original})", {
          command: condition.run_as,
          original: condition.run ?? "",
        })
      }}</code>
    </div>
    <div v-if="note" :class="['acm-note', note.verdict]">
      <b>{{ t(VERDICT[note.verdict]) }}</b>
      <span class="acm-sum">{{ note.summary }}</span>
      <span v-if="condition.reruns" class="acm-reruns"
        >· {{ t("reran {count} time(s)", { count: condition.reruns }) }}</span
      >
      <button type="button" class="acm-open" @click="emit('openVerifier', note.session_id)">
        {{ t("Open verifier") }}
      </button>
      <ul v-if="note.issues?.length" class="acm-issues">
        <li v-for="(issue, index) in note.issues" :key="index">{{ issue }}</li>
      </ul>
    </div>
  </div>
</template>

<style scoped>
.acm {
  margin-left: 19px;
  color: var(--muted);
  font-size: var(--text-xs);
}
.acm-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}
.acm-judge {
  padding: 0 5px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
}
.acm-judge.verifier {
  border-color: var(--line-strong);
  color: var(--ink-soft);
}
.acm-run {
  overflow: hidden;
  font-family: var(--font-mono, monospace);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.acm-note {
  margin-top: 2px;
  color: var(--ink-soft);
}
.acm-note b {
  margin-right: 4px;
}
.acm-open {
  margin-left: 6px;
  padding: 0 5px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--ink-soft);
  font: inherit;
  cursor: pointer;
}
.acm-open:hover {
  border-color: var(--line-strong);
  color: var(--ink);
}
.acm-issues {
  margin: 2px 0 0;
  padding-left: 16px;
}
</style>
