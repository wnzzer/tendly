<script setup lang="ts">
import { computed } from "vue";
import Icon from "./Icon.vue";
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
      <Icon name="minus" :size="18" />
    </button>
    <output>{{ schedulerReady ? schedulerSettings.slots : "–" }}</output>
    <button
      type="button"
      :aria-label="t('Increase worker slots')"
      :disabled="disabled || schedulerSettings.slots >= MAX_WORKER_SLOTS"
      @click="step(1)"
    >
      <Icon name="plus" :size="18" />
    </button>
  </div>
</template>

<style scoped>
.slot-stepper {
  display: inline-flex;
  align-items: stretch;
  flex-shrink: 0;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--sunken);
  color: var(--ink);
}
.slot-stepper button {
  --icon-color: currentColor;
  display: grid;
  place-items: center;
  min-width: 36px;
  min-height: 36px;
  padding: 0;
  border: 0;
  background: transparent;
  color: inherit;
  cursor: pointer;
}
.slot-stepper button:first-child {
  border-radius: var(--radius-md) 0 0 var(--radius-md);
}
.slot-stepper button:last-child {
  border-radius: 0 var(--radius-md) var(--radius-md) 0;
}
.slot-stepper button:hover:enabled {
  background: var(--fill-hover);
}
.slot-stepper button:disabled {
  color: var(--faint);
  cursor: default;
}
.slot-stepper output {
  display: grid;
  place-items: center;
  min-width: 36px;
  padding-inline: 6px;
  border-inline: 1px solid var(--line);
  background: var(--surface);
  font-family: var(--mono);
  font-size: var(--text-md);
  font-weight: 600;
  text-align: center;
}
@media (pointer: coarse), (max-width: 600px) {
  .slot-stepper button {
    min-width: 44px;
    min-height: 44px;
  }
}
</style>
