<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "../i18n";
import {
  MAX_WORKER_SLOTS,
  schedulerReady,
  schedulerSaving,
  schedulerSettings,
  stepSlots,
  updateSchedulerSettings,
} from "./orchestrator";
import { showToast } from "./toasts";

const { t } = useI18n();
const disabled = computed(() => !schedulerReady.value || schedulerSaving.value);
function step(delta: number) {
  void updateSchedulerSettings(current => ({ slots: stepSlots(current.slots, delta) })).catch(() =>
    showToast(t("Could not save worker slots"), { tone: "error" }),
  );
}
</script>

<template>
  <div class="slot-stepper" role="group" :aria-label="t('Concurrent workers')">
    <button
      type="button"
      :aria-label="t('Decrease worker slots')"
      :disabled="disabled || schedulerSettings.slots <= 1"
      @click="step(-1)"
    >
      −
    </button>
    <output>{{ schedulerReady ? schedulerSettings.slots : "–" }}</output>
    <button
      type="button"
      :aria-label="t('Increase worker slots')"
      :disabled="disabled || schedulerSettings.slots >= MAX_WORKER_SLOTS"
      @click="step(1)"
    >
      +
    </button>
  </div>
</template>

<style scoped>
.slot-stepper {
  display: inline-flex;
  align-items: center;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  color: var(--ink);
}
.slot-stepper button {
  min-width: 34px;
  min-height: 34px;
  border: 0;
  background: transparent;
  color: inherit;
  cursor: pointer;
}
.slot-stepper button:hover:enabled {
  background: var(--surface);
}
.slot-stepper button:disabled {
  color: var(--muted);
  opacity: 0.5;
  cursor: default;
}
.slot-stepper output {
  min-width: 2ch;
  text-align: center;
  font-variant-numeric: tabular-nums;
}
</style>
