<script setup lang="ts">
import { useI18n } from "../i18n";
import AcceptanceMeta from "./AcceptanceMeta.vue";
import { FileRefButton, InlineFileText } from "./MarkdownContent";
import { acceptanceDetail, acceptanceStatus, since, type Acceptance } from "./orchestrator";

defineProps<{
  condition: Acceptance;
  ticketKey?: string;
  editable: boolean;
  canRecheck?: boolean;
  busy: boolean;
  now: number;
  openFile: (reference: { path: string; line?: number }) => void;
}>();
const emit = defineEmits<{ check: [checked: boolean]; recheck: []; openVerifier: [id: string] }>();
const { t } = useI18n();
function conditionBadge(condition: Acceptance): { tone: string; label: string } {
  const status = acceptanceStatus(condition);
  if (status === "running")
    return { tone: "run", label: condition.kind === "review" ? t("Under review") : t("Checking…") };
  if (status === "skipped") return { tone: "idle", label: t("Skipped: no eligible reviewer endpoint") };
  if (status === "failed") return { tone: "danger", label: t("Failed") };
  if (status === "passed") return { tone: "ok", label: condition.manual ? t("Manual") : t("Passed") };
  if (condition.kind === "review") return { tone: "wait", label: t("Waiting for review") };
  if (condition.kind === "person") return { tone: "idle", label: t("Waiting for confirmation") };
  return { tone: "idle", label: t("Pending") };
}
</script>

<template>
  <div class="ac-item">
    <div class="ac-row">
      <label :class="{ met: condition.met }" :title="acceptanceDetail(condition)">
        <input
          v-if="editable || condition.met"
          type="checkbox"
          :checked="condition.met"
          :disabled="!!busy || !editable"
          @change="emit('check', ($event.target as HTMLInputElement).checked)"
        />
        <span class="ac-label"
          ><InlineFileText
            :text="condition.label === 'Cross-review' ? t('Cross-review') : condition.label"
            :open-file="openFile"
          /><template v-if="condition.kind === 'file' && condition.path && !condition.label.includes(condition.path)">
            <FileRefButton :path="condition.path" :open-file="openFile" /></template
          ><template v-if="ticketKey"> ({{ ticketKey }})</template></span
        >
      </label>
      <span :class="['st', conditionBadge(condition).tone]">{{ conditionBadge(condition).label }}</span>
      <button
        v-if="canRecheck"
        type="button"
        class="ac-recheck"
        :disabled="!!busy"
        :title="t('Recheck')"
        @click="emit('recheck')"
      >
        ↻
      </button>
      <span v-if="condition.met_at || condition.checked_at" class="ac-time">{{
        since(condition.met_at ?? condition.checked_at, now)
      }}</span>
    </div>
    <AcceptanceMeta :condition="condition" @open-verifier="emit('openVerifier', $event)" />
    <details v-if="condition.output && condition.status !== 'skipped'" class="ac-out-wrap">
      <summary>{{ t("View output") }}</summary>
      <pre class="ac-out">{{ condition.output }}</pre>
    </details>
  </div>
</template>

<style scoped>
.ac-item {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 3px;
}
.ac-row {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  flex-wrap: wrap;
}
.ac-item label {
  display: flex;
  flex: 1;
  min-width: 0;
  align-items: center;
  gap: 7px;
  color: var(--ink-soft);
}
.ac-label {
  overflow-wrap: anywhere;
}
.ac-item input {
  flex: none;
  width: 12px;
  height: 12px;
  margin: 0;
  accent-color: var(--accent);
}
.ac-label :deep(.chat-file-ref) {
  padding: 0 4px;
  line-height: 1.25;
}
.ac-time {
  flex: none;
  color: var(--faint);
  font-size: var(--text-xs);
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
.ac-out-wrap {
  min-width: 0;
  margin-left: 19px;
  color: var(--muted);
  font-size: var(--text-xs);
}
.ac-out-wrap summary {
  cursor: pointer;
  user-select: none;
}
/* Opened, the output scrolls inside its own box: it never widens what holds it. */
.ac-out {
  margin: 3px 0 0;
  padding: 6px 8px;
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
</style>
