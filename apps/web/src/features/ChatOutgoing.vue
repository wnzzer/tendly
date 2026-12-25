<script setup lang="ts">
/**
 * How a message the person just sent is faring, beside the message itself:
 * on its way, held by the server, perhaps sent, or refused. It is the only
 * place that says so, and it is gone once the conversation has the message.
 */
import { computed } from "vue";
import Icon from "./Icon.vue";
import Spinner from "./Spinner.vue";
import type { SentMessage } from "./chat-model";
import { useI18n } from "../i18n";

const props = defineProps<{
  message: Pick<SentMessage, "state" | "note" | "reason" | "said" | "parked">;
  /** The same request can be made again now, by hand. */
  canRetry: boolean;
  canResume: boolean;
  /** The server is being asked whether it has this message, or another one. */
  checking: boolean;
  preview: boolean;
}>();
const emit = defineEmits<{
  refresh: [];
  retry: [];
  resume: [];
  dismiss: [];
  letGo: [];
  putBack: [];
  remove: [];
}>();
const { t } = useI18n();
const text = computed(() => {
  const { state, note, reason } = props.message;
  if (state === "failed") return t("Not sent: {reason}", { reason: t(reason ?? "") });
  return note ? t(note) : "";
});
const said = computed(() => {
  const last = props.message.said;
  return last ? t(last.key, { reason: t(last.reason ?? "") }) : "";
});
</script>

<template>
  <span v-if="message.state === 'sending'" class="chat-outgoing is-sending" role="status"
    ><Spinner :size="10" />{{ t("Sending…") }}</span
  >
  <div v-else :class="['chat-outgoing', 'is-' + message.state]" :role="message.state === 'failed' ? 'alert' : 'status'">
    <Icon v-if="message.state !== 'accepted' && message.state !== 'aside'" name="info" :size="13" />
    <p :title="message.state === 'unknown' && message.reason ? t(message.reason) : undefined">{{ text }}</p>
    <p v-if="said" class="chat-outgoing-said">{{ said }}</p>
    <span v-if="(message.state === 'unknown' || message.state === 'aside') && !preview" class="chat-outgoing-actions"
      ><template v-if="message.state === 'unknown'"
        ><button type="button" class="small-button" @click="emit('refresh')">{{ t("Refresh conversation") }}</button
        ><button type="button" class="small-button" :disabled="!canRetry || checking" @click="emit('retry')">
          {{ t("Retry the same message request") }}
        </button></template
      ><button
        type="button"
        class="small-button"
        :disabled="checking"
        :title="t('Checks first that it was not sent. What is in the box stays there.')"
        @click="emit('putBack')"
      >
        {{ t("Put back in the box") }}</button
      ><button
        v-if="message.state === 'unknown'"
        type="button"
        class="small-button"
        :disabled="checking"
        :title="t('Lets what waits behind it go on. Its words stay here until you put them back or remove them.')"
        @click="emit('letGo')"
      >
        {{ t("Never mind it") }}</button
      ><button
        v-else
        type="button"
        class="small-button"
        :disabled="checking"
        :title="t('Removes these words from this page for good. It does not take back a message that was sent.')"
        @click="emit('remove')"
      >
        {{ t("Remove") }}
      </button></span
    ><span v-else-if="message.parked && canResume" class="chat-outgoing-actions"
      ><button type="button" class="small-button" @click="emit('resume')">{{ t("Resume worker") }}</button></span
    ><button
      v-else-if="message.state === 'failed'"
      type="button"
      class="chat-outgoing-dismiss"
      :aria-label="t('Dismiss')"
      :title="t('Dismiss')"
      @click="emit('dismiss')"
    >
      <Icon name="close" :size="12" />
    </button>
  </div>
</template>

<style scoped>
.chat-outgoing {
  color: var(--muted);
  font-size: var(--text-xs);
  line-height: 1.5;
}
/* Beside the bubble, where the copy button goes later: the message does not
   change its height when it arrives, so nothing below it moves. */
.chat-outgoing.is-sending {
  position: absolute;
  right: 100%;
  bottom: 6px;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding-right: 8px;
  white-space: nowrap;
}
/* A phone leaves a strip beside the bubble that holds the words alone, and a
   row paints nothing outside itself: they are sized to that strip. */
@container (max-width: 480px) {
  .chat-outgoing.is-sending {
    padding-right: 5px;
    font-size: min(var(--text-xs), 3cqw);
  }
  .chat-outgoing.is-sending:lang(en) {
    font-size: min(var(--text-xs), 2.6cqw);
  }
  .chat-outgoing.is-sending > .spinner {
    display: none;
  }
}
div.chat-outgoing {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-start;
  gap: 4px 6px;
  padding-top: 4px;
}
.chat-outgoing > :deep(svg) {
  margin-top: 2px;
}
.chat-outgoing > p {
  flex: 1 1 0;
  min-width: 0;
  margin: 0;
  overflow-wrap: anywhere;
}
.chat-outgoing.is-unknown {
  color: var(--warn-ink);
}
.chat-outgoing.is-failed {
  color: var(--danger-ink);
}
.chat-outgoing > .chat-outgoing-said {
  flex: 1 0 100%;
}
.chat-outgoing-actions {
  display: flex;
  flex: 1 0 100%;
  flex-wrap: wrap;
  gap: 6px;
}
.chat-outgoing-dismiss {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 20px;
  height: 20px;
  margin-top: -1px;
  padding: 0;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  color: inherit;
  cursor: pointer;
}
.chat-outgoing-dismiss:hover {
  background: var(--fill);
}
</style>
