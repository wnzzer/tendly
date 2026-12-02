<script setup lang="ts">
/** A batch of worker reports Tendly handed the brain, folded to one line that opens to a row each. */
import { computed, inject } from "vue";
import { ORCHESTRATOR_CHAT, batchSummary, parseReportBatch } from "./orchestrator-chat";
import { InlineFileText } from "./MarkdownContent";
import { useI18n } from "../i18n";

const props = defineProps<{ text: string }>();
const chat = inject(ORCHESTRATOR_CHAT, undefined);
const { t } = useI18n();
const reports = computed(() => parseReportBatch(props.text) ?? []);
const openFile = (ticketId: string, checkout?: string) =>
  chat ? (reference: { path: string; line?: number }) => chat.openTicketFile(ticketId, reference, checkout) : undefined;
const TONE: Record<string, string> = { waiting: "q", ready: "r", blocked: "d", failed: "d", progress: "run" };
</script>

<template>
  <details class="orch-batch">
    <summary>
      <span class="orch-batch-mark">▸</span>{{ t("{count} reports", { count: reports.length })
      }}<small>{{ batchSummary(reports) }}</small>
    </summary>
    <div v-for="report in reports" :key="report.ticketId + report.summary" class="orch-batch-row">
      <span :class="['orch-batch-dot', TONE[report.state] ?? 'i']" />
      <span class="orch-batch-client">{{ report.client }}</span>
      <span class="orch-batch-what"
        ><b>{{ report.key }}</b> {{ report.title }} · <em>{{ report.state }}</em>:
        <InlineFileText
          :text="report.question ?? report.summary"
          :open-file="openFile(report.ticketId, report.checkout)"
      /></span>
      <button v-if="chat" type="button" class="orch-batch-open" @click="chat.openTicket(report.ticketId)">
        {{ t("Open") }}
      </button>
    </div>
  </details>
</template>

<style scoped>
.orch-batch {
  margin: 6px 0;
  border: 1px dashed var(--line);
  border-radius: var(--radius-md);
  background: var(--fill);
  padding: 5px 10px;
  color: var(--muted);
  font-size: var(--text-sm);
}
.orch-batch summary {
  display: flex;
  align-items: baseline;
  gap: 8px;
  cursor: pointer;
  list-style: none;
}
.orch-batch summary::-webkit-details-marker {
  display: none;
}
.orch-batch[open] .orch-batch-mark {
  transform: rotate(90deg);
}
.orch-batch-mark {
  display: inline-block;
  transition: transform 0.12s;
}
.orch-batch small {
  overflow: hidden;
  color: var(--faint);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.orch-batch-row {
  display: grid;
  grid-template-columns: 8px 88px 1fr auto;
  align-items: center;
  gap: 8px;
  padding: 4px 0 4px 14px;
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
.orch-batch-dot.r,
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
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--ink-soft);
  font: inherit;
  font-size: var(--text-xs);
  padding: 1px 8px;
  cursor: pointer;
}
</style>
