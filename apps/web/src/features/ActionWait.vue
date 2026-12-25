<script setup lang="ts">
/**
 * What an action nobody has answered for long says beside the thing it is
 * about: what is still waited for, what is known of it, and what the person
 * can do. It turns only while the server is being asked how things stand.
 */
import { computed } from "vue";
import { useI18n } from "../i18n";
import { PENDING_NAME, type Wait, type WaitState } from "./ledger-actions";
import Spinner from "./Spinner.vue";

const props = defineProps<{ wait: Wait; name?: string }>();
const emit = defineEmits<{ look: []; resend: []; release: [] }>();
const { t } = useI18n();
const SAID: Record<WaitState, string> = {
  checking: "Checking where it stands…",
  not_done: "It has not happened so far, but still may.",
  unknown: "It may have gone through: look before doing it again.",
  unread: "Its state could not be read either.",
};
const checking = computed(() => props.wait.state === "checking");
</script>

<template>
  <div class="action-wait" role="status" :data-wait="wait.state">
    <p>
      <Spinner v-if="checking" :size="11" />
      <b v-if="name">{{ name }}: </b
      >{{ t("No answer from the server yet: {action}.", { action: t(PENDING_NAME[wait.kind]) }) }}
      {{ t(SAID[wait.state]) }}
    </p>
    <span v-if="!checking" class="action-wait-do">
      <button type="button" class="small-button" @click="emit('look')">{{ t("Check its state again") }}</button>
      <button v-if="wait.repeatable" type="button" class="small-button" @click="emit('resend')">
        {{ t("Send again") }}
      </button>
      <button type="button" class="small-button" @click="emit('release')">{{ t("Stop waiting") }}</button>
    </span>
  </div>
</template>

<style scoped>
.action-wait {
  display: grid;
  gap: var(--space-1);
  min-width: 0;
  color: var(--warn-ink);
  font-size: var(--text-xs);
  line-height: 1.5;
}
.action-wait p {
  margin: 0;
  overflow-wrap: anywhere;
}
.action-wait .spinner {
  margin-right: var(--space-1);
  vertical-align: -1px;
}
.action-wait-do {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-1);
  /* The buttons have no edge of their own: their words line up with the text above. */
  margin-inline-start: -9px;
}
</style>
