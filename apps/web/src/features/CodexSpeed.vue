<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "../i18n";
import { errorMessage, json, request, sessionPath } from "./api";
import ChipMenu from "./ChipMenu.vue";
import Icon from "./Icon.vue";

interface Speed {
  fast: boolean;
  supported: boolean | null;
  /** The endpoint does not say whether it has Fast. */
  unstated: boolean;
  /** Codex drops Fast from the requests of a model it does not know. */
  unknown_model: boolean;
  /** The endpoint's model list could not be read. */
  unread: boolean;
  /** Why the last turn was Standard though Fast was chosen for it. */
  unsent?: string;
  sent_fast: boolean | null;
  failed: boolean;
  configuration_revision: number;
  busy: boolean;
}
const props = defineProps<{
  sessionId?: string;
  ticketId?: string;
  /** The ticket form edits locally until the person saves it. */
  draft?: boolean;
  supported?: boolean;
  unstated?: boolean;
  unknownModel?: boolean;
  unread?: boolean;
  disabled?: boolean;
  refresh?: number;
}>();
const emit = defineEmits<{ pick: [fast: boolean] }>();
const { t } = useI18n();
const live = ref<Speed>();
const saving = ref(false);
const error = ref("");
const fast = computed(() => (props.sessionId ? live.value?.fast : props.draft));
const available = computed(() => (props.sessionId ? live.value?.supported : props.supported));
const unstated = computed(() => available.value && (props.sessionId ? live.value?.unstated : props.unstated));
const problem = computed(() => !!error.value || (fast.value && (available.value === false || live.value?.failed)));
// What the running turn asked for is one thing, and what the next can ask for another.
const next = computed(() => live.value?.busy && live.value.sent_fast !== (fast.value && !!available.value));
const reason = computed(() => {
  if (props.sessionId ? live.value?.unknown_model : props.unknownModel)
    return t("Codex does not know this model, so Fast would not be sent.");
  if (props.sessionId ? live.value?.unread : props.unread)
    return t("This endpoint's model list could not be read, so Fast would not be sent.");
  return t("Fast unavailable for this client or model.");
});
const requested = computed(() => {
  const now = live.value;
  if (!now) return "";
  if (now.busy && now.sent_fast != null) {
    return now.sent_fast ? t("Fast requested this turn.") : t("This turn uses Standard.");
  }
  if (now.busy) return "";
  if (now.sent_fast) return t("Fast requested last turn.");
  return now.unsent ? t("The last turn used Standard; Fast was not sent.") : "";
});
const label = computed(() => {
  if (error.value) return t("Speed unavailable");
  if (fast.value === undefined || (fast.value && available.value == null)) return "…";
  if (fast.value && live.value?.failed) return t("Fast failed");
  if (next.value) return fast.value && available.value ? t("Next turn · Fast") : t("Next turn · Standard");
  if (problem.value) return t("Fast unavailable");
  if (fast.value && props.sessionId && !live.value?.sent_fast) return t("Next turn · Fast");
  return fast.value ? "Fast" : "Standard";
});
/** What the chip says is no longer "…". */
defineExpose({ known: computed(() => !!live.value || !!error.value) });
let generation = 0;
let mounted = false;
let refreshPending = false;
const path = (id: string) => sessionPath(id) + "/conversation/speed";
async function refresh() {
  if (!mounted || !props.sessionId) return;
  if (saving.value) {
    refreshPending = true;
    return;
  }
  const own = ++generation;
  try {
    const result = await request<Speed>(path(props.sessionId));
    if (own === generation) {
      live.value = result;
      error.value = "";
    }
  } catch (cause) {
    if (own === generation) error.value = errorMessage(cause);
  }
}
async function pick(fast: boolean) {
  if (!props.sessionId) return emit("pick", fast);
  if (!live.value || saving.value) return;
  const own = ++generation;
  saving.value = true;
  try {
    const result = await request<Speed>(
      path(props.sessionId),
      json("PUT", {
        fast,
        configuration_revision: live.value.configuration_revision,
        ticket_id: props.ticketId,
      }),
    );
    if (own === generation) {
      live.value = result;
      error.value = "";
    }
  } catch (cause) {
    if (own === generation) error.value = errorMessage(cause);
  } finally {
    if (own === generation) {
      saving.value = false;
      if (refreshPending && !error.value) void refresh();
      refreshPending = false;
    }
  }
}
onMounted(() => {
  mounted = true;
  void refresh();
});
onBeforeUnmount(() => {
  mounted = false;
  ++generation;
});
watch(() => props.refresh, refresh);
watch(
  () => props.sessionId,
  () => {
    ++generation;
    refreshPending = false;
    live.value = undefined;
    saving.value = false;
    error.value = "";
    void refresh();
  },
);
</script>

<template>
  <component
    :is="ticketId ? 'div' : ChipMenu"
    :class="ticketId ? 'ticket-speed' : 'chat-speed'"
    v-bind="
      ticketId
        ? {}
        : {
            label,
            caption: t('Codex speed'),
            active: fast && available && !problem,
            tone: problem ? 'danger' : undefined,
          }
    "
    @opened="refresh"
  >
    <template #mark><Icon name="bolt" :size="14" /></template>
    <div class="speed-body">
      <div role="group" :aria-label="t('Codex speed')" class="speed-options">
        <button
          v-for="choice in [false, true]"
          :key="String(choice)"
          type="button"
          :disabled="disabled || saving || fast === undefined || (choice && !available)"
          :aria-pressed="choice === fast && !problem && (!choice || !!available)"
          @click="pick(choice)"
        >
          <Icon v-if="choice" name="bolt" :size="13" />{{ choice ? "Fast" : "Standard" }}
        </button>
      </div>
      <p v-if="error" role="alert">{{ t(error) }}</p>
      <template v-else>
        <p v-if="requested" class="speed-requested" role="status">{{ requested }}</p>
        <p v-if="available === false" role="status">
          {{ reason }} {{ sessionId ? t("The next turn uses Standard.") : t("Using Standard.") }}
        </p>
        <p v-else-if="available == null">{{ t("Checking Fast support…") }}</p>
        <p v-else-if="problem" role="alert">
          {{ t("Fast request failed. Choose Standard or check access before retrying.") }}
        </p>
        <p v-else-if="live?.busy" role="status">{{ t("Changes apply next turn.") }}</p>
        <p v-else-if="fast && live && !live.sent_fast" role="status">{{ t("Next turn · Fast") }}</p>
      </template>
      <p v-if="unstated">
        {{ t("This endpoint does not say whether it supports Fast. It decides whether Fast takes effect.") }}
      </p>
      <p>{{ t("Fast uses more allowance or credits. Thinking depth stays the same.") }}</p>
    </div>
  </component>
</template>

<style scoped>
.speed-body {
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--ink-soft);
  white-space: normal;
}
.chat-speed .speed-body {
  padding: 12px;
  width: min(276px, calc(100vw - 44px));
}
.speed-options {
  display: flex;
  gap: 3px;
  background: var(--fill);
  padding: 3px;
  border-radius: var(--radius-md);
}
.speed-options button {
  min-width: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 4px;
  color: var(--ink-soft);
  flex: 1;
  font: inherit;
  font-weight: 500;
  min-height: 30px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
}
.speed-options button:hover:enabled {
  background: var(--fill-hover);
}
.speed-options button[aria-pressed="true"] {
  background: var(--surface);
  color: var(--accent-ink);
  box-shadow: var(--shadow-sm);
  font-weight: 600;
}
.speed-options button:disabled {
  opacity: 0.55;
}
.speed-body p {
  margin: 6px 0 0;
}
.speed-body [role="alert"] {
  color: var(--danger-ink);
}
.speed-body [role="status"] {
  color: var(--ink);
}
.chat-composer.is-phone .chat-speed :deep(summary) {
  width: 34px;
  justify-content: center;
  padding: 0;
}
.chat-composer.is-phone .chat-speed :deep(.chip-menu-label),
.chat-composer.is-phone .chat-speed :deep(.chip-menu-caret) {
  display: none;
}
.chat-composer.is-phone .chat-speed :deep(summary > svg) {
  width: 17px;
  height: 17px;
}
.chat-composer.is-phone .chat-speed.is-active :deep(summary > svg) {
  fill: var(--accent);
  color: var(--accent);
}
.chat-composer.is-phone .speed-body {
  width: auto;
  font-size: var(--text-sm);
}
@media (pointer: coarse) {
  .speed-options button {
    min-height: 40px;
  }
}
</style>
