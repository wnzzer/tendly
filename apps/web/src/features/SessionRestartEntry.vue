<script setup lang="ts">
/**
 * The super agent's restart, in its top line: it restarts when idle, asks
 * whether to wait or to interrupt while a turn runs, shows one already
 * waiting, and when the server refuses, stays there greyed and says why.
 */
import { computed, ref, watch } from "vue";
import { useI18n } from "../i18n";
import Icon from "./Icon.vue";
import ActionButton from "./ActionButton.vue";
import { serverText } from "./server-text";
import type { RestartStatus } from "./session-restart";

const props = defineProps<{ status?: RestartStatus; busy?: boolean; working?: boolean }>();
const emit = defineEmits<{ restart: [immediate: boolean]; cancel: [] }>();
const { t } = useI18n();
const hint = "Applies the latest endpoint settings; the conversation continues";

const mode = computed(() => {
  if (props.status?.pending) return "pending";
  if (!props.status?.supported) return "unavailable";
  return props.busy ? "busy" : "idle";
});
const reason = computed(() => serverText(props.status?.reason, t));
const menu = ref<HTMLDetailsElement>();
// A turn ending or starting swaps the menu for the button and back.
watch(mode, () => {
  if (menu.value) menu.value.open = false;
});
/** Pressed here: `working` alone may be something else the conversation is doing. */
const asked = ref(false);
function restart() {
  asked.value = true;
  emit("restart", false);
}
watch(
  () => props.working,
  working => {
    if (!working) asked.value = false;
  },
);
function choose(immediate: boolean) {
  if (menu.value) menu.value.open = false;
  emit("restart", immediate);
}
</script>

<template>
  <div class="restart-entry" :data-state="mode">
    <template v-if="mode === 'pending'">
      <span
        class="restart-waiting"
        role="status"
        :title="t('Restarts on the latest endpoint settings when this turn ends')"
        ><Icon name="refresh" :size="14" />{{ t("Waiting to restart") }}</span
      ><button type="button" class="restart-button" :disabled="working" @click="emit('cancel')">
        {{ t("Cancel restart") }}
      </button>
    </template>
    <ActionButton
      v-else-if="mode === 'idle'"
      class="restart-button"
      :busy="asked && working"
      :busy-label="t('Restarting…')"
      :disabled="working"
      :title="t(hint)"
      @click="restart"
    >
      <Icon name="refresh" :size="14" />{{ t("Restart") }}
    </ActionButton>
    <!-- Greyed but still pressable: a touch screen shows no tooltip, and the reason must be readable there. -->
    <details v-else ref="menu" class="restart-menu">
      <summary
        :class="['restart-button', { unavailable: mode === 'unavailable' }]"
        :title="mode === 'unavailable' ? reason || t(hint) : t(hint)"
        :aria-description="mode === 'unavailable' ? reason : undefined"
      >
        <Icon name="refresh" :size="14" />{{ t("Restart") }}
      </summary>
      <div class="restart-panel">
        <template v-if="mode === 'busy'">
          <button type="button" class="restart-after" :disabled="working" @click="choose(false)">
            {{ t("Restart after this turn") }}
          </button>
          <button type="button" class="restart-now" :disabled="working" @click="choose(true)">
            {{ t("Restart now (interrupts this reply)") }}
          </button>
          <p>{{ t(hint) }}</p>
        </template>
        <p v-else class="restart-reason">{{ reason || t("A restart is not available right now") }}</p>
      </div>
    </details>
  </div>
</template>

<style scoped>
.restart-entry {
  display: flex;
  flex: none;
  align-items: center;
  gap: 4px;
}
.restart-waiting,
.restart-button {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 28px;
  padding: 0 8px;
  font-size: var(--text-xs);
  white-space: nowrap;
}
.restart-waiting {
  color: var(--ink-soft);
}
.restart-button {
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--ink-soft);
  font-family: inherit;
  list-style: none;
  cursor: pointer;
}
summary::-webkit-details-marker {
  display: none;
}
.restart-button:hover:not(:disabled, .unavailable) {
  background: var(--fill);
  color: var(--ink);
}
.restart-button:disabled,
.restart-button.unavailable {
  opacity: 0.5;
}
.restart-button:focus-visible,
.restart-panel button:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 1px;
}
.restart-menu {
  position: relative;
}
.restart-panel {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 6;
  display: flex;
  flex-direction: column;
  width: max-content;
  max-width: min(280px, calc(100vw - 60px));
  padding: 4px;
  border-radius: var(--radius-md);
  background: var(--elevated);
  box-shadow: var(--shadow-lg);
}
.restart-panel button {
  min-height: 30px;
  padding: 6px 9px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  color: var(--ink-soft);
  font: inherit;
  font-size: var(--text-sm);
  text-align: left;
  cursor: pointer;
}
.restart-panel button:hover:not(:disabled) {
  background: var(--fill);
  color: var(--ink);
}
.restart-panel p {
  margin: 0;
  padding: 6px 9px;
  color: var(--muted);
  font-size: var(--text-xs);
}
/* The top line is 40px: a finger gets the whole of it without the button growing past it. */
@media (pointer: coarse) {
  .restart-button {
    position: relative;
  }
  .restart-button::after {
    position: absolute;
    inset: -7px 0;
    content: "";
  }
  .restart-panel button {
    min-height: 44px;
  }
}
</style>
