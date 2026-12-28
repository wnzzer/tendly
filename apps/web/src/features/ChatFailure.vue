<script setup lang="ts">
/**
 * An error in the timeline: what went wrong in the person's language, the
 * client's own words a click away, and what can be done about it.
 */
import { computed } from "vue";
import { useI18n } from "../i18n";
import { endpointReason, endpointStatus } from "./turn-failure";

const props = defineProps<{ text: string; retry?: boolean; endpoint?: boolean }>();
const emit = defineEmits<{ retry: []; endpoint: [] }>();
const { t } = useI18n();
const status = computed(() => endpointStatus(props.text));
const summary = computed(() => {
  // Why Fast was not used has a translation; other errors are shown as said.
  if (!status.value) return /\bFast\b/.test(props.text) ? t(props.text) : props.text;
  const reason = endpointReason(props.text);
  return reason
    ? t("Request failed: the endpoint returned {status} ({reason})", { status: status.value, reason })
    : t("Request failed: the endpoint returned {status}", { status: status.value });
});
</script>

<template>
  <div class="chat-alert chat-failure" role="alert">
    <div class="chat-failure-line">
      <span class="chat-failure-text">{{ summary }}</span>
      <span v-if="retry || endpoint" class="chat-failure-actions">
        <button v-if="retry" type="button" class="small-button" @click="emit('retry')">{{ t("Retry") }}</button>
        <button v-if="endpoint" type="button" class="small-button" @click="emit('endpoint')">
          {{ t("Switch endpoint") }}
        </button>
      </span>
    </div>
    <details v-if="status" class="chat-failure-original">
      <summary>{{ t("Original message") }}</summary>
      <pre>{{ text }}</pre>
    </details>
  </div>
</template>

<style scoped>
.chat-failure-line {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 4px var(--space-3);
}
.chat-failure-text {
  flex: 1 1 140px;
  min-width: 0;
  white-space: pre-wrap;
}
.chat-failure-actions {
  display: flex;
  flex: none;
  gap: 6px;
}
.chat-failure-actions > .small-button {
  min-height: 28px;
  padding: 0 var(--space-3);
  border: 1px solid var(--line-strong);
  background: var(--surface);
  color: var(--ink);
  text-decoration: none;
}
.chat-failure-actions > .small-button:hover {
  background: var(--fill);
}
.chat-failure-original > summary {
  width: fit-content;
  font-size: var(--text-xs);
  cursor: pointer;
}
.chat-failure-original > pre {
  max-height: 12em;
  margin: var(--space-1) 0 0;
  overflow: auto;
  font: var(--text-xs) / 1.6 var(--mono);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
@media (pointer: coarse) {
  .chat-failure-actions > .small-button {
    min-height: 36px;
  }
}
</style>
