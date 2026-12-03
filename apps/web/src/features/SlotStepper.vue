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

const props = defineProps<{ reserve?: boolean }>();
const { t } = useI18n();
const value = computed(() =>
  props.reserve ? (schedulerSettings.value.quota_reserve_percent ?? 20) : schedulerSettings.value.slots,
);
const min = computed(() => (props.reserve ? 0 : 1));
const max = computed(() => (props.reserve ? 50 : MAX_WORKER_SLOTS));
const disabled = computed(() => !schedulerReady.value || schedulerSaving.value);
function step(delta: number) {
  void updateSchedulerSettings(current =>
    props.reserve
      ? { quota_reserve_percent: Math.max(0, Math.min(50, (current.quota_reserve_percent ?? 20) + delta)) }
      : { slots: stepSlots(current.slots, delta) },
  ).catch(() =>
    showToast(t(props.reserve ? "Could not save quota reserve" : "Could not save worker slots"), { tone: "error" }),
  );
}
</script>

<template>
  <div class="slot-stepper" role="group" :aria-label="t(reserve ? 'Quota reserve' : 'Concurrent workers')">
    <button
      type="button"
      :aria-label="t(reserve ? 'Decrease quota reserve' : 'Decrease worker slots')"
      :disabled="disabled || value <= min"
      @click="step(-1)"
    >
      <Icon name="minus" :size="18" />
    </button>
    <output>{{ schedulerReady ? (reserve ? `${value}%` : value) : "–" }}</output>
    <button
      type="button"
      :aria-label="t(reserve ? 'Increase quota reserve' : 'Increase worker slots')"
      :disabled="disabled || value >= max"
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
