<script setup lang="ts">
/** Why a paired machine did not do something: a sentence, or the words it came with, folded, when it is not known. */
import { computed } from "vue";
import CopyButton from "./CopyButton.vue";
import { machineProblem } from "./machine-problem";
import { useI18n } from "../i18n";

const props = defineProps<{ problem: string }>();
const { t } = useI18n();
const said = computed(() => machineProblem(props.problem, t));
</script>

<template>
  <div class="machine-why">
    <span>{{ said.text }}</span>
    <!-- Another failure starts folded again. -->
    <details v-if="said.original" :key="said.original">
      <summary>{{ t("Original message") }}</summary>
      <div>
        <pre tabindex="0">{{ said.original }}</pre>
        <CopyButton compact :text="said.original" label="Copy original message" />
      </div>
    </details>
  </div>
</template>

<style scoped>
.machine-why {
  min-width: 0;
  font-size: var(--text-xs);
  overflow-wrap: anywhere;
}
.machine-why summary {
  width: fit-content;
  padding: 2px 0;
  cursor: pointer;
}
.machine-why details > div {
  display: flex;
  align-items: flex-start;
  gap: 8px;
}
.machine-why pre {
  flex: 1;
  min-width: 0;
  max-height: 7em;
  margin: 2px 0 0;
  overflow: auto;
  font: var(--text-xs) / 1.6 var(--mono);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
@media (pointer: coarse) {
  .machine-why summary {
    padding: 10px 12px 10px 0;
  }
}
</style>
