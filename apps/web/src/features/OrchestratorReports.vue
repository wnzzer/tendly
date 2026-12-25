<script setup lang="ts">
/**
 * A batch Tendly handed the brain, folded to one line that opens to a row each:
 * the workers' reports, then its other updates (a requirement delivered, a
 * failed check), then the recent progress it gave for context.
 */
import { computed, inject } from "vue";
import { ORCHESTRATOR_CHAT, REPORT_STATE_LABEL, batchSummary, batchTitle, parseReportBatch } from "./orchestrator-chat";
import { InlineFileText } from "./MarkdownContent";
import Icon from "./Icon.vue";
import { useI18n } from "../i18n";

const props = defineProps<{ text: string }>();
const chat = inject(ORCHESTRATOR_CHAT, undefined);
const { t } = useI18n();
const batch = computed(() => parseReportBatch(props.text) ?? { reports: [], notices: [] });
const decisions = computed(() => batch.value.reports.filter(report => !report.context));
const progress = computed(() => batch.value.reports.filter(report => report.context));
const openFile = (ticketId: string, checkout?: string) =>
  chat ? (reference: { path: string; line?: number }) => chat.openTicketFile(ticketId, reference, checkout) : undefined;
const stateLabel = (state: string) => (REPORT_STATE_LABEL[state] ? t(REPORT_STATE_LABEL[state]) : state);
const TONE: Record<string, string> = { waiting: "q", ready: "r", blocked: "d", failed: "d", progress: "run" };
const openNotice = (notice: { ticketId?: string; requirementId?: string }) => {
  if (!chat) return undefined;
  if (notice.ticketId) return () => chat.openTicket(notice.ticketId!);
  const showRequirement = chat.showRequirement;
  if (notice.requirementId && showRequirement) return () => showRequirement(notice.requirementId!);
  return undefined;
};
</script>

<template>
  <details class="orch-batch">
    <summary>
      <Icon class="orch-batch-mark" name="chevron" :size="12" /><span class="orch-batch-count">{{
        batchTitle(batch, t)
      }}</span
      ><small>{{ batchSummary(batch, stateLabel) }}</small>
    </summary>
    <div
      v-for="report in [...decisions, ...progress]"
      :key="report.reportId ?? report.ticketId + report.summary"
      class="orch-batch-row"
    >
      <span :class="['orch-batch-dot', TONE[report.state] ?? 'i']" />
      <span class="orch-batch-client">{{ report.client }}</span>
      <span class="orch-batch-what"
        ><b>{{ report.key }}</b> {{ report.title }} · <em>{{ stateLabel(report.state) }}</em>:
        <InlineFileText
          :text="report.question ?? report.summary"
          :open-file="openFile(report.ticketId, report.checkout)"
      /></span>
      <button v-if="chat" type="button" class="orch-batch-open" @click="chat.openTicket(report.ticketId)">
        {{ t("Open") }}
      </button>
    </div>
    <div v-for="(notice, index) in batch.notices" :key="'notice-' + index" class="orch-batch-row">
      <span class="orch-batch-dot i" />
      <span class="orch-batch-client">Tendly</span>
      <span class="orch-batch-what" :title="notice.detail ? `${notice.text}\n${notice.detail}` : notice.text">{{
        notice.text
      }}</span>
      <button v-if="openNotice(notice)" type="button" class="orch-batch-open" @click="openNotice(notice)?.()">
        {{ t("Open") }}
      </button>
    </div>
  </details>
</template>

<style scoped>
/* A quiet line in the conversation, like a tool call: no box of its own. */
.orch-batch {
  margin: 2px 0;
  color: var(--muted);
  font-size: var(--text-xs);
}
.orch-batch summary {
  display: flex;
  align-items: center;
  gap: 6px;
  width: fit-content;
  max-width: 100%;
  min-height: 26px;
  padding: 0 6px;
  margin-left: -6px;
  border-radius: var(--radius-sm);
  cursor: pointer;
  list-style: none;
}
.orch-batch summary:hover {
  background: var(--fill);
}
.orch-batch-count {
  flex: none;
  color: var(--ink-soft);
}
.orch-batch summary::-webkit-details-marker {
  display: none;
}
.orch-batch[open] .orch-batch-mark {
  transform: rotate(90deg);
}
.orch-batch-mark {
  flex: none;
  color: var(--faint);
  transition: transform var(--duration-fast, 0.12s);
}
.orch-batch small {
  min-width: 0;
  overflow: hidden;
  font-size: inherit;
  color: var(--faint);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.orch-batch-row {
  display: grid;
  grid-template-columns: 8px 88px 1fr auto;
  align-items: center;
  gap: 8px;
  padding: 3px 0 3px 18px;
}
.orch-batch-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--faint);
}
.orch-batch-dot.q {
  background: var(--warn);
}
.orch-batch-dot.r {
  background: var(--ok);
}
.orch-batch-dot.run {
  background: var(--accent);
}
.orch-batch-dot.d {
  background: var(--danger);
}
.orch-batch-client {
  color: var(--faint);
}
.orch-batch-what {
  overflow: hidden;
  color: var(--ink-soft);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.orch-batch-what em {
  font-style: normal;
  color: var(--muted);
}
.orch-batch-what :deep(.chat-file-ref) {
  padding: 0 4px;
  line-height: 1.25;
}
.orch-batch-open {
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--accent-ink);
  font: inherit;
  padding: 2px 6px;
  cursor: pointer;
}
.orch-batch-open:hover {
  background: var(--fill);
}
@media (max-width: 760px) {
  .orch-batch summary,
  .orch-batch-row:has(button) {
    min-height: 40px;
  }
}
</style>
