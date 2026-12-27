<script setup lang="ts">
/**
 * What a worker's question offers under its row, so most answers take one
 * click or none: its quick replies, the command it asks the person to run
 * (with a copy button), the read-only check Tendly runs for it ("goes on by
 * itself when done"), and, once answered, who answered.
 */
import { computed, ref } from "vue";
import { useI18n } from "../i18n";
import { copyText } from "./clipboard";
import Icon from "./Icon.vue";
import type { Ticket } from "./orchestrator";

const props = defineProps<{ ticket: Ticket; busy: boolean }>();
const emit = defineEmits<{ reply: [text: string] }>();
const { t } = useI18n();

const ask = computed(() => {
  const report = props.ticket.last_report;
  // What holds it up comes first: an answer would not reach its worker.
  return report?.state === "waiting" && props.ticket.stage === "running" && !props.ticket.stall
    ? (report.ask ?? undefined)
    : undefined;
});
const answer = computed(() => ask.value?.answer ?? undefined);
const check = computed(() => ask.value?.check ?? undefined);
const shown = computed(
  () =>
    !!ask.value &&
    (!!answer.value ||
      ask.value.options.length > 0 ||
      !!ask.value.command ||
      check.value?.status === "watching" ||
      check.value?.status === "expired"),
);
const WHO = { person: "You answered", brain: "The brain answered", auto: "Detected done automatically" } as const;
const answerText = computed(() => (answer.value?.by === "auto" ? "" : answer.value?.text.replace(/\s+/g, " ")));

const copied = ref(false);
let reset: ReturnType<typeof setTimeout> | undefined;
async function copy() {
  const command = ask.value?.command;
  if (!command) return;
  try {
    await copyText(command);
    copied.value = true;
    clearTimeout(reset);
    reset = setTimeout(() => (copied.value = false), 1600);
  } catch {
    copied.value = false;
  }
}
</script>

<template>
  <div v-if="shown && ask" class="ask" :data-ask="ask.report_id">
    <p v-if="answer" class="ask-answered" :title="answer.text">
      <Icon :name="answer.by === 'auto' ? 'check' : 'arrow'" :size="11" />
      <span class="ask-who">{{ t(WHO[answer.by]) }}</span><template v-if="answerText"
        >: <span class="ask-answer">{{ answerText }}</span></template
      >
    </p>
    <template v-else>
      <div v-if="ask.command" class="ask-command">
        <code :title="ask.command">{{ ask.command }}</code>
        <button
          type="button"
          class="ask-copy"
          :aria-label="t('Copy command')"
          :title="t('Copy command')"
          @click.stop="copy"
        >
          <Icon :name="copied ? 'check' : 'clipboard'" :size="12" />
          <span>{{ t(copied ? "Copied" : "Copy") }}</span>
        </button>
      </div>
      <div v-if="ask.options.length || check?.status === 'watching' || check?.status === 'expired'" class="ask-row">
        <button
          v-for="option in ask.options"
          :key="option"
          type="button"
          class="ask-option"
          :disabled="busy"
          :title="t('Send “{reply}” to the worker', { reply: option })"
          @click.stop="emit('reply', option)"
        >
          {{ option }}
        </button>
        <span
          v-if="check?.status === 'watching'"
          class="ask-auto"
          :title="
            t('Tendly runs {command} every {seconds}s in its checkout', {
              command: check.run,
              seconds: check.every_seconds,
            })
          "
        >
          <i class="ask-pulse" aria-hidden="true" />{{ t("Goes on by itself once done") }}
        </span>
        <span v-else-if="check?.status === 'expired'" class="ask-auto expired" :title="check.run">{{
          t("Automatic check timed out; answer it yourself")
        }}</span>
      </div>
    </template>
  </div>
</template>

<style scoped>
.ask {
  display: grid;
  gap: 4px;
  margin: -2px var(--space-2) var(--space-1) 26px;
  min-width: 0;
  font-size: var(--text-xs);
}
.ask-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px;
  min-width: 0;
}
.ask-option {
  min-height: 22px;
  max-width: 100%;
  padding: 0 9px;
  overflow: hidden;
  border: 1px solid var(--info-line, var(--line-strong));
  border-radius: 999px;
  background: var(--info-soft);
  color: var(--info-ink);
  font: inherit;
  font-weight: 600;
  white-space: nowrap;
  text-overflow: ellipsis;
  cursor: pointer;
}
.ask-option:hover:not(:disabled) {
  border-color: var(--info-ink);
}
.ask-option:disabled {
  opacity: 0.55;
  cursor: default;
}
.ask-command {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
  padding: 2px 2px 2px 8px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--bg);
}
.ask-command code {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  color: var(--ink);
  font-family: var(--mono);
  font-size: var(--text-xs);
  white-space: nowrap;
  text-overflow: ellipsis;
}
.ask-copy {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 3px;
  min-height: 20px;
  padding: 0 6px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--muted);
  font: inherit;
  cursor: pointer;
}
.ask-copy:hover {
  background: var(--accent-soft);
  color: var(--accent-ink);
}
.ask-auto {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  color: var(--muted);
}
.ask-auto.expired {
  color: var(--warn-ink, var(--muted));
}
.ask-pulse {
  width: 6px;
  height: 6px;
  flex: none;
  border-radius: 50%;
  background: var(--info-ink);
  animation: ask-pulse 1.8s ease-in-out infinite;
}
@keyframes ask-pulse {
  50% {
    opacity: 0.3;
  }
}
@media (prefers-reduced-motion: reduce) {
  .ask-pulse {
    animation: none;
  }
}
.ask-answered {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
  margin: 0;
  overflow: hidden;
  color: var(--muted);
  white-space: nowrap;
}
.ask-who {
  flex: none;
  color: var(--ink-soft, var(--ink));
  font-weight: 600;
}
.ask-answer {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
@media (pointer: coarse) {
  .ask-option {
    min-height: 32px;
    padding: 0 12px;
  }
  .ask-copy {
    min-height: 30px;
  }
}
/* A long reply is cut off at its edge, and with it what is unseen around it: it is drawn as large as a finger takes. */
@media (max-width: 760px) {
  .ask-option {
    min-width: 40px;
    min-height: 40px;
  }
}
</style>
