<script setup lang="ts">
/**
 * A ticket's speed, in its details: kept by the form until it is saved, or the
 * worker's own once it has one. The composer has its Fast in ChatEffortChip.
 */
import { computed } from "vue";
import { useI18n } from "../i18n";
import { fastRefusal, speedRequested, useCodexSpeed } from "./codex-speed";
import Icon from "./Icon.vue";

const props = defineProps<{
  sessionId?: string;
  ticketId: string;
  /** The ticket form edits locally until the person saves it. */
  draft?: boolean;
  supported?: boolean;
  unstated?: boolean;
  unknownModel?: boolean;
  unread?: boolean;
  disabled?: boolean;
  refresh?: number;
}>();
const emit = defineEmits<{ pick: [fast: boolean] }>();
const { t } = useI18n();
const { live, saving, error, choose } = useCodexSpeed({
  sessionId: () => props.sessionId,
  ticketId: () => props.ticketId,
  refresh: () => props.refresh,
});
const fast = computed(() => (props.sessionId ? live.value?.fast : props.draft));
const available = computed(() => (props.sessionId ? live.value?.supported : props.supported));
const unstated = computed(() => available.value && (props.sessionId ? live.value?.unstated : props.unstated));
const problem = computed(() => !!error.value || (fast.value && (available.value === false || live.value?.failed)));
const reason = computed(() =>
  t(fastRefusal(props.sessionId ? { unknownModel: live.value?.unknown_model, unread: live.value?.unread } : props)),
);
const requested = computed(() => t(speedRequested(live.value)));
function pick(fast: boolean) {
  if (props.sessionId) void choose(fast);
  else emit("pick", fast);
}
</script>

<template>
  <div class="ticket-speed">
    <div class="speed-body">
      <div role="group" :aria-label="t('Codex speed')" class="speed-options">
        <button
          v-for="choice in [false, true]"
          :key="String(choice)"
          type="button"
          :disabled="disabled || saving || fast === undefined || (choice && !available)"
          :aria-pressed="choice === fast && !problem && (!choice || !!available)"
          @click="pick(choice)"
        >
          <Icon v-if="choice" name="bolt" :size="13" />{{ choice ? "Fast" : "Standard" }}
        </button>
      </div>
      <p v-if="error" role="alert">{{ t(error) }}</p>
      <template v-else>
        <p v-if="requested" class="speed-requested" role="status">{{ requested }}</p>
        <p v-if="available === false" role="status">
          {{ reason }} {{ sessionId ? t("The next turn uses Standard.") : t("Using Standard.") }}
        </p>
        <p v-else-if="available == null">{{ t("Checking Fast support…") }}</p>
        <p v-else-if="problem" role="alert">
          {{ t("Fast request failed. Choose Standard or check access before retrying.") }}
        </p>
        <p v-else-if="live?.busy" role="status">{{ t("Changes apply next turn.") }}</p>
        <p v-else-if="fast && live && !live.sent_fast" role="status">{{ t("Next turn · Fast") }}</p>
      </template>
      <p v-if="unstated">
        {{ t("This endpoint does not say whether it supports Fast. It decides whether Fast takes effect.") }}
      </p>
      <p>{{ t("Fast uses more allowance or credits. Thinking depth stays the same.") }}</p>
    </div>
  </div>
</template>

<style scoped>
.speed-body {
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--ink-soft);
  white-space: normal;
}
.speed-options {
  display: flex;
  gap: 3px;
  background: var(--fill);
  padding: 3px;
  border-radius: var(--radius-md);
}
.speed-options button {
  min-width: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 4px;
  color: var(--ink-soft);
  flex: 1;
  font: inherit;
  font-weight: 500;
  min-height: 30px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
}
.speed-options button:hover:enabled {
  background: var(--fill-hover);
}
.speed-options button[aria-pressed="true"] {
  background: var(--surface);
  color: var(--accent-ink);
  box-shadow: var(--shadow-sm);
  font-weight: 600;
}
.speed-options button:disabled {
  opacity: 0.55;
}
.speed-body p {
  margin: 6px 0 0;
}
.speed-body [role="alert"] {
  color: var(--danger-ink);
}
.speed-body [role="status"] {
  color: var(--ink);
}
@media (pointer: coarse) {
  .speed-options button {
    min-height: 40px;
  }
}
</style>
