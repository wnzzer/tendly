<script setup lang="ts">
import { computed } from "vue";
import { parseUnifiedDiff } from "./git-model";
import ActionButton from "./ActionButton.vue";
import { useI18n } from "../i18n";

/** A unified diff, line-numbered. With `actions`, each hunk's header offers
 * them -- stage, unstage, discard -- for that hunk alone. */
const props = defineProps<{
  diff: string;
  actions?: { id: string; label: string; danger?: boolean }[];
  busy?: boolean;
  /** `action:hunk` being carried out: its button shows it. */
  running?: string;
}>();
const emit = defineEmits<{ hunk: [action: string, index: number] }>();
const { t } = useI18n();
const rows = computed(() => parseUnifiedDiff(props.diff));
</script>

<template>
  <div :class="['diff-lines', { 'has-actions': actions?.length }]" tabindex="0" :aria-label="t('Unified Git diff')">
    <div v-for="(line, index) in rows" :key="index" :class="['diff-line', line.kind]">
      <span class="line-number">{{ line.before }}</span><span class="line-number">{{ line.after }}</span
      ><code>{{ line.text || " " }}</code>
      <span v-if="line.kind === 'hunk' && actions?.length" class="diff-hunk-actions">
        <ActionButton
          v-for="action in actions"
          :key="action.id"
          :busy="running === `${action.id}:${line.hunk}`"
          :class="{ danger: action.danger }"
          :disabled="busy"
          @click="emit('hunk', action.id, line.hunk!)"
        >
          {{ action.label }}
        </ActionButton>
      </span>
    </div>
  </div>
</template>

<style>
/* With buttons, a hunk's header is as wide as the view and stays in it while
   the lines scroll sideways: its words wrap and the buttons have a place of
   their own, beside them or, where it is narrow, under them. */
.diff-lines.has-actions {
  display: grid;
  grid-template-columns: max-content;
  align-content: start;
  container-type: inline-size;
}
.diff-lines.has-actions > .diff-line {
  box-sizing: border-box;
  min-width: 100cqw;
}
.diff-lines.has-actions > .diff-line.hunk {
  position: sticky;
  left: 0;
  width: 100cqw;
  flex-wrap: wrap;
  align-items: flex-start;
  row-gap: 4px;
  padding-right: 6px;
}
.diff-lines.has-actions > .diff-line.hunk > code {
  flex: 1 1 160px;
  min-width: 0;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.diff-hunk-actions {
  flex: none;
  margin-left: auto;
  display: inline-flex;
  gap: 4px;
  padding-left: 12px;
  font-family: var(--font-body);
}
.diff-hunk-actions button {
  position: relative;
  height: 20px;
  padding: 0 7px;
  border: 1px solid var(--line);
  border-radius: var(--radius-xs);
  background: var(--surface);
  color: var(--ink-soft);
  font-size: var(--text-xs);
  line-height: 1;
  cursor: pointer;
}
.diff-hunk-actions button:hover:not(:disabled) {
  background: var(--fill);
  color: var(--ink);
}
.diff-hunk-actions button.danger:hover:not(:disabled) {
  background: var(--danger-soft);
  border-color: var(--danger-line);
  color: var(--danger-ink);
}
.diff-hunk-actions button:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
@media (pointer: coarse) {
  .diff-hunk-actions {
    gap: 8px;
  }
  .diff-hunk-actions button {
    height: 30px;
    min-width: 44px;
    padding: 0 10px;
  }
  /* A finger's worth, without a taller header. */
  .diff-hunk-actions button::after {
    content: "";
    position: absolute;
    inset: -6px -4px;
  }
}
</style>
