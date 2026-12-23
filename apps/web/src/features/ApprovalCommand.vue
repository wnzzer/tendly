<script setup lang="ts">
/**
 * What a permission request would run or touch. It is what the answer is about,
 * so anything of it that is out of sight is said: a command longer than the box,
 * or one the request does not hold whole.
 */
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "../i18n";

const props = defineProps<{ text: string; clipped?: boolean }>();
const { t } = useI18n();
const box = ref<HTMLElement>();
const overflows = ref(false);
const measure = () => {
  if (box.value) overflows.value = box.value.scrollHeight > box.value.clientHeight + 1;
};
let observer: ResizeObserver | undefined;
onMounted(() => {
  measure();
  // Also when a folded card is opened, or its pane gets narrower.
  observer = new ResizeObserver(measure);
  if (box.value) observer.observe(box.value);
});
onBeforeUnmount(() => observer?.disconnect());
watch(() => props.text, measure, { flush: "post" });
</script>

<template>
  <div class="scope-command">
    <pre ref="box" :tabindex="overflows ? 0 : undefined">{{ text }}</pre>
    <p v-if="clipped" class="scope-command-note clipped">
      {{ t("The command is not shown in full: its end is missing here.") }}
    </p>
    <p v-else-if="overflows" class="scope-command-note">{{ t("Long command: scroll to read it to the end.") }}</p>
  </div>
</template>

<style scoped>
.scope-command {
  flex-basis: 100%;
  min-width: 0;
}
.scope-command > pre {
  margin: 2px 0 0;
  padding: 8px 10px;
  border-radius: var(--radius-md);
  background: var(--sunken);
  border: 1px solid var(--border);
  font: var(--text-xs) / 1.6 var(--mono);
  color: var(--ink);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  max-height: 160px;
  overflow: auto;
}
.scope-command-note {
  margin: var(--space-1) 0 0;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--warn-ink);
}
.scope-command-note.clipped {
  font-weight: 600;
  color: var(--danger-ink);
}
</style>
