<script setup lang="ts">
import { computed } from "vue";
import { installPercent, lookingUp, megabytes, type InstallStep } from "./installs";
import { useI18n } from "../i18n";

/** How far a download has come, and that it is then being put in place. */
const props = defineProps<{ step?: InstallStep }>();
const { t } = useI18n();
const percent = computed(() => props.step && installPercent(props.step));
const label = computed(() => {
  const step = props.step;
  if (!step || lookingUp(step)) return t("Looking for the package…");
  if (!step.downloading) return t("Checking and installing…");
  const received = megabytes(step.received);
  return step.total
    ? t("Downloading {received} of {total} MB", { received, total: megabytes(step.total) })
    : t("Downloading, {received} MB so far", { received });
});
</script>

<template>
  <div class="install-progress">
    <progress max="100" :value="percent" :aria-label="label" />
    <small>{{ label }}</small>
  </div>
</template>

<style scoped>
.install-progress {
  margin-top: 10px;
}
.install-progress progress {
  display: block;
  width: 100%;
  height: 6px;
  accent-color: var(--accent);
}
.install-progress small {
  display: block;
  margin-top: 5px;
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
  color: var(--muted);
}
</style>
