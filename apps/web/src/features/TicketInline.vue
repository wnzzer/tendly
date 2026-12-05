<script setup lang="ts">
/**
 * What a row opens in place instead of sending the person to its page: one
 * line to answer or nudge its worker, or the endpoint it moves to.
 */
import { computed, nextTick, onMounted, ref } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import { useI18n } from "../i18n";
import type { Ticket, TicketConfiguration } from "./orchestrator";

const props = defineProps<{
  ticket: Ticket;
  kind: "swap" | "message" | "answer";
  destinations: readonly EndpointProfile[];
  /** The endpoint a move opens on. */
  initial: string;
  /** Said to a worker mid-turn it steers that turn instead of waiting for the next. */
  steer: boolean;
  prefill?: string;
  busy: boolean;
  error: string;
}>();
const emit = defineEmits<{ close: []; send: [text: string]; swap: [configuration: TicketConfiguration] }>();
const { t } = useI18n();
const text = ref(props.prefill ?? "");
const endpoint = ref(props.initial);
const field = ref<HTMLInputElement | HTMLSelectElement>();
const profile = computed(() => props.destinations.find(item => item.id === endpoint.value));
const label = computed(() =>
  props.kind === "swap"
    ? t("Pick an endpoint for the new worker")
    : props.kind === "answer"
      ? t("Your answer")
      : t("To the worker"),
);
onMounted(() => void nextTick(() => field.value?.focus()));
function send() {
  if (props.busy || !text.value.trim()) return;
  emit("send", text.value.trim());
}
function swap() {
  const target = profile.value;
  if (props.busy || !target) return;
  // The same endpoint keeps the ticket's model and depth; another starts on its own.
  const same = target.id === props.ticket.endpoint_id;
  emit("swap", {
    provider: target.provider,
    endpointId: target.id,
    model: same ? (props.ticket.model ?? "") : "",
    effort: same ? (props.ticket.effort ?? "") : "",
  });
}
</script>

<template>
  <form
    class="inline"
    :aria-label="label"
    @submit.prevent="kind === 'swap' ? swap() : send()"
    @keydown.esc.stop="emit('close')"
  >
    <template v-if="kind === 'swap'">
      <select v-if="destinations.length" ref="field" v-model="endpoint" :aria-label="label" :disabled="busy">
        <option v-for="item in destinations" :key="item.id" :value="item.id">
          {{ item.name }}{{ item.model ? ` · ${item.model}` : "" }}
        </option>
      </select>
      <span v-else class="inline-none">{{ t("No other endpoint is available") }}</span>
      <button type="submit" class="small-button primary" :disabled="busy || !profile">{{ t("Confirm") }}</button>
    </template>
    <template v-else>
      <input
        ref="field"
        v-model="text"
        type="text"
        :aria-label="label"
        :placeholder="kind === 'answer' ? t('Answer the worker…') : t('To the worker…')"
        :disabled="busy"
      />
      <button type="submit" class="small-button primary" :disabled="busy || !text.trim()">
        {{ t(kind === "answer" ? "Send answer" : steer ? "Steer" : "Send to worker") }}
      </button>
    </template>
    <button type="button" class="small-button" :disabled="busy" @click="emit('close')">{{ t("Cancel") }}</button>
    <p v-if="error" class="inline-error" role="alert">{{ error }}</p>
  </form>
</template>

<style scoped>
.inline {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  margin: 0 var(--space-2) var(--space-1) 26px;
}
.inline input,
.inline select {
  flex: 1 1 140px;
  min-width: 0;
  min-height: 28px;
  padding: 0 var(--space-2);
  border: 1px solid var(--line-strong);
  border-radius: var(--radius-sm);
  background: var(--surface);
  color: var(--ink);
  font: inherit;
  font-size: var(--text-sm);
}
.inline-none {
  flex: 1 1 140px;
  color: var(--muted);
  font-size: var(--text-xs);
}
.inline-error {
  flex: 1 0 100%;
  margin: 0;
  color: var(--danger-ink);
  font-size: var(--text-xs);
}
@media (pointer: coarse) {
  .inline input,
  .inline select {
    min-height: 36px;
    font-size: var(--input-text);
  }
}
</style>
