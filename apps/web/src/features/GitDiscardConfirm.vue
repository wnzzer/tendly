<script setup lang="ts">
import { computed } from "vue";
import type { GitFile } from "@tendly/protocol";
import ActionButton from "./ActionButton.vue";
import { vConfirmBar } from "./confirm-bar";
import { useI18n } from "../i18n";

/**
 * Asks before throwing changes away, right under the row or the group it is
 * about. It names every file: what it says is exactly what is discarded.
 */
const props = defineProps<{
  files: GitFile[];
  /** Some it first named are no longer as they were, and were taken off. */
  changed?: boolean;
  /** The discard itself is under way. */
  running?: boolean;
  /** Some Git action is: this one waits. */
  busy?: boolean;
}>();
const emit = defineEmits<{ cancel: []; confirm: [] }>();
const { t } = useI18n();
const fresh = computed(() => props.files.filter(file => file.worktree === "?").length);
const SHOWN = 3;
</script>

<template>
  <div
    v-confirm-bar
    class="confirmation-bar git-discard-confirm reveal"
    role="alertdialog"
    :aria-label="t('Discard changes')"
  >
    <div class="git-discard-what">
      {{
        files.length === 1
          ? t("Discard changes to {path}? This cannot be undone.", { path: files[0].path })
          : t("Discard changes to {count} files? This cannot be undone.", { count: files.length })
      }}<template v-if="fresh"> {{ t("{count} new files will be deleted.", { count: fresh }) }}</template
      ><template v-if="changed"> {{ t("The list changed: only these files will be discarded.") }}</template>
      <template v-if="files.length > 1">
        <ul>
          <li v-for="file in files.slice(0, SHOWN)" :key="file.path">{{ file.path }}</li>
        </ul>
        <details v-if="files.length > SHOWN">
          <summary>{{ t("{count} more files", { count: files.length - SHOWN }) }}</summary>
          <ul>
            <li v-for="file in files.slice(SHOWN)" :key="file.path">{{ file.path }}</li>
          </ul>
        </details>
      </template>
    </div>
    <div class="toolbar-buttons">
      <button type="button" class="small-button" data-cancel :disabled="running" @click="emit('cancel')">
        {{ t("Cancel") }}
      </button>
      <ActionButton
        class="small-button danger"
        :busy="running"
        :busy-label="t('Discarding…')"
        :disabled="busy"
        @click="emit('confirm')"
      >
        {{ t("Discard") }}
      </ActionButton>
    </div>
  </div>
</template>

<style scoped>
.git-discard-confirm {
  margin: 2px 6px 6px;
}
/* The names scroll; the buttons under them always show. */
.git-discard-what {
  flex: 1 1 100%;
  min-width: 0;
  max-height: 132px;
  overflow: auto;
}
.git-discard-confirm > .toolbar-buttons {
  margin-left: auto;
}
.git-discard-what ul {
  margin: 0;
  padding: 0;
  list-style: none;
  font: var(--text-xs) / 1.5 var(--mono);
}
.git-discard-what summary {
  font-size: var(--text-xs);
  cursor: pointer;
}
</style>
