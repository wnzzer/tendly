<script setup lang="ts">
import { ref } from "vue";
import { useI18n } from "../i18n";
import { errorMessage } from "./api";
import ActionButton from "./ActionButton.vue";
import ApprovalCommand from "./ApprovalCommand.vue";
import {
  approvalChoices,
  approvalCommand,
  approvalTitle,
  decidePermission,
  permissionLabel,
  permissionTarget,
  type ApprovalDecision,
  type PermissionRequest,
} from "./chat-approvals";

const props = defineProps<{ request: PermissionRequest; ticketKey?: string; compact?: boolean }>();
const emit = defineEmits<{ decided: [] }>();
const { t } = useI18n();
const busy = ref(false);
/** The answer on its way: its button shows so. */
const deciding = ref<ApprovalDecision>();
const error = ref("");
async function decide(decision: ApprovalDecision) {
  if (busy.value) return;
  busy.value = true;
  deciding.value = decision;
  error.value = "";
  try {
    await decidePermission(props.request, decision);
    emit("decided");
  } catch (cause) {
    error.value = errorMessage(cause);
    busy.value = false;
    deciding.value = undefined;
  }
}
</script>

<template>
  <div class="permission-request">
    <div v-if="!compact" class="permission-copy">
      <strong>{{ [ticketKey, t(approvalTitle(request.title))].filter(Boolean).join(" · ") }}</strong>
      <ApprovalCommand
        v-if="permissionTarget(request)"
        :text="permissionTarget(request)"
        :clipped="approvalCommand(request).clipped"
      />
      <details v-if="request.text || request.scope?.outside?.length" :open="approvalCommand(request).clipped">
        <summary>{{ t("Details") }}</summary>
        <pre>{{ request.text }}</pre>
        <code v-for="path in request.scope?.outside" :key="path">{{ path }}</code>
      </details>
    </div>
    <div class="permission-actions">
      <ActionButton
        v-for="decision in approvalChoices(request)"
        :key="decision"
        class="permission-button"
        :class="{ allow: decision === 'accept' }"
        :busy="deciding === decision"
        :disabled="busy"
        @click="decide(decision)"
      >
        {{ t(permissionLabel(decision)) }}
      </ActionButton>
    </div>
    <p v-if="error" class="permission-error" role="alert">{{ error }}</p>
  </div>
</template>

<style scoped>
.permission-request {
  display: flex;
  flex-wrap: wrap;
  align-items: start;
  gap: var(--space-2);
  min-width: 0;
}
.permission-copy {
  flex: 1 1 160px;
  min-width: 0;
  font-size: var(--text-sm);
}
.permission-copy details code,
.permission-copy details pre {
  display: block;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.permission-copy details {
  color: var(--muted);
}
.permission-copy summary {
  cursor: pointer;
}
.permission-actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-1);
}
.permission-button {
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--ink);
  padding: var(--space-1) var(--space-2);
  min-height: 30px;
  cursor: pointer;
}
.permission-button.allow {
  background: var(--sunken);
  font-weight: 600;
}
.permission-button:disabled {
  cursor: wait;
  opacity: 0.65;
}
.permission-error {
  flex-basis: 100%;
  margin: 0;
  color: var(--danger-ink);
}
@media (pointer: coarse) {
  .permission-button {
    min-height: 44px;
  }
}
</style>
