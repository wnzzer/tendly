<script setup lang="ts">
/**
 * What an action could not do, where it was asked for: one sentence from
 * `explainError`, with the original words folded under it to read or copy.
 * The slot is for a way out that belongs to the sentence, such as a link.
 */
import CopyButton from "./CopyButton.vue";
import Icon from "./Icon.vue";
import type { Explained } from "./explain-error";
import { useI18n } from "../i18n";

defineProps<{ error: Explained; dismissible?: boolean }>();
const emit = defineEmits<{ dismiss: [] }>();
const { t } = useI18n();
</script>

<template>
  <div class="inline-error explained-error">
    <div class="explained-line">
      <span class="explained-text" role="alert">{{ error.text }} <slot /></span>
      <button
        v-if="dismissible"
        type="button"
        class="icon-button explained-dismiss"
        :aria-label="t('Dismiss')"
        @click="emit('dismiss')"
      >
        <Icon name="close" :size="14" />
      </button>
    </div>
    <!-- Another failure starts folded again. -->
    <details v-if="error.original" :key="error.original" class="explained-original">
      <summary>{{ t("Original message") }}</summary>
      <div>
        <pre tabindex="0">{{ error.original }}</pre>
        <CopyButton compact :text="error.original" label="Copy original message" />
      </div>
    </details>
  </div>
</template>

<style scoped>
.explained-error {
  min-width: 0;
}
.explained-line,
.explained-original > div {
  display: flex;
  align-items: flex-start;
  gap: 8px;
}
.explained-text,
.explained-original pre {
  flex: 1;
  min-width: 0;
}
.explained-dismiss {
  flex: none;
  width: 24px;
  height: 24px;
  color: inherit;
}
.explained-original > summary {
  width: fit-content;
  padding: 2px 0;
  font-size: var(--text-xs);
  cursor: pointer;
}
/* However long it is, what is below keeps most of its room. */
.explained-original pre {
  max-height: 7em;
  margin: 2px 0 0;
  overflow: auto;
  font: var(--text-xs) / 1.6 var(--mono);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
@media (pointer: coarse) {
  .explained-dismiss {
    width: 40px;
    height: 40px;
    margin: -8px -8px -8px 0;
  }
  .explained-original > summary {
    padding: 10px 12px 10px 0;
    margin-bottom: -8px;
  }
}
</style>
