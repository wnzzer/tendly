<script setup lang="ts">
import ModalDialog from "./ModalDialog.vue";
import Skeleton from "./Skeleton.vue";
import { useI18n } from "../i18n";

defineProps<{
  action: "archive" | "delete";
  name: string;
  impact?: { active_tickets: number; worktree_paths: number };
  error?: string;
  busy: boolean;
}>();
const emit = defineEmits<{ close: []; confirm: [ticketAction?: "continue" | "cancel"] }>();
const { t } = useI18n();
</script>

<template>
  <ModalDialog
    :title="t(action === 'delete' ? 'Delete super agent' : 'Archive super agent')"
    :closable="!busy"
    @close="emit('close')"
  >
    <p class="form-description">
      <strong>{{ name }}</strong>
    </p>
    <p v-if="error" role="alert">{{ error }}</p>
    <Skeleton v-else-if="!impact" :count="2" />
    <template v-else-if="action === 'delete'">
      <p>{{ t("This permanently deletes the super agent, its requirements and ticket ledger.") }}</p>
      <p>{{ t("Running workers will be stopped.") }}</p>
      <p>
        {{
          t("Worktrees, branches and uncommitted changes stay on disk ({count} worktree paths).", {
            count: impact.worktree_paths,
          })
        }}
      </p>
    </template>
    <p v-else>{{ t("{count} tickets are still running or queued.", { count: impact.active_tickets }) }}</p>
    <div class="brain-dialog-actions">
      <button type="button" class="secondary-button" data-cancel :disabled="busy" @click="emit('close')">
        {{ t("Cancel") }}
      </button>
      <template v-if="impact && !error">
        <button
          v-if="action === 'delete'"
          type="button"
          class="secondary-button danger"
          :disabled="busy"
          @click="emit('confirm')"
        >
          {{ t("Delete permanently") }}
        </button>
        <template v-else>
          <button type="button" class="secondary-button danger" :disabled="busy" @click="emit('confirm', 'cancel')">
            {{ t("Cancel all and archive") }}
          </button>
          <button type="button" class="primary-button" :disabled="busy" @click="emit('confirm', 'continue')">
            {{ t("Keep running") }}
          </button>
        </template>
      </template>
    </div>
  </ModalDialog>
</template>

<style scoped>
.brain-dialog-actions {
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  gap: var(--space-2);
  margin-top: var(--space-4);
}
.brain-dialog-actions .danger {
  color: var(--danger-ink);
  border-color: var(--danger-line);
}
</style>
