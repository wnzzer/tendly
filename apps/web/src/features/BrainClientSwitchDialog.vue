<script setup lang="ts">
/**
 * Moving a super agent to another client in place (docs/super-agent.md).
 *
 * The dialog says what changes before it happens: a new native conversation,
 * the earlier one carried as text only, the new client's tools and
 * permissions, and a ledger nothing touches. A running turn is interrupted
 * only when the person ticks that box, and approvals are always handled first
 * (the server refuses otherwise).
 */
import { computed, ref, watch } from "vue";
import type { EndpointProfile, ProviderKind, Session } from "@tendly/protocol";
import ModalDialog from "./ModalDialog.vue";
import BrainNotice from "./BrainNotice.vue";
import ProviderIcon from "./ProviderIcon.vue";
import EndpointPicker from "./EndpointPicker.vue";
import type { Coordinator } from "./orchestrator";
import { switchBrainClient } from "./orchestrator";
import { switchEndpointSelection, switchNotes, switchTargets } from "./brain-client-switch";
import { preferenceFor } from "./preferences";
import { errorMessage } from "./api";
import { agentClient, providerLabel } from "./clients";
import { REASONING_EFFORTS } from "./reasoning-effort";
import { useI18n } from "../i18n";

const props = defineProps<{
  session: Session;
  profiles: readonly EndpointProfile[];
  coordinators: readonly Coordinator[];
}>();
const emit = defineEmits<{ close: []; switched: [session: Session]; profiles: [] }>();
const { t } = useI18n();

const targets = computed(() => switchTargets(props.coordinators, props.profiles, props.session.provider, t));
const target = ref<ProviderKind | "">(
  targets.value.find(entry => !entry.blocked)?.provider ?? targets.value[0]?.provider ?? "",
);
const chosen = computed(() => targets.value.find(entry => entry.provider === target.value));
const endpoint = ref("");
const touched = ref(false);
const model = ref("");
const effort = ref("");
const reason = ref("");
const interrupt = ref(false);
const busy = ref(false);
const error = ref("");
const startError = ref("");
const done = ref(false);

function endpointFor(provider: ProviderKind) {
  return switchEndpointSelection(provider, props.profiles, preferenceFor(provider)?.last_endpoint_profile_id);
}
function chooseTarget(provider: ProviderKind) {
  if (target.value === provider) return;
  target.value = provider;
  touched.value = false;
  endpoint.value = endpointFor(provider);
  model.value = "";
  effort.value = "";
}
// The endpoints and the remembered last one arrive after the dialog opens.
watch(
  () => props.profiles,
  () => {
    if (!touched.value && target.value) endpoint.value = endpointFor(target.value);
  },
);
endpoint.value = target.value ? endpointFor(target.value) : "";
watch(
  () => [endpoint.value, chosen.value?.provider] as const,
  () => {
    model.value = "";
    effort.value = "";
  },
);

const endpointProfile = computed(() => props.profiles.find(profile => profile.id === endpoint.value));
const chosenProfiles = computed(() =>
  chosen.value ? props.profiles.filter(profile => profile.provider === chosen.value?.provider) : [],
);
const modelOptions = computed(() => endpointProfile.value?.models ?? []);
const endpointUsable = computed(
  () =>
    !!endpointProfile.value &&
    endpointProfile.value.provider === target.value &&
    endpointProfile.value.usable !== false,
);
const notes = computed(() => (chosen.value ? switchNotes(chosen.value, t) : []));
const canSubmit = computed(() => !busy.value && !!chosen.value && !chosen.value.blocked && endpointUsable.value);

async function submit() {
  if (!canSubmit.value || !chosen.value || !endpoint.value) return;
  busy.value = true;
  error.value = "";
  try {
    const result = await switchBrainClient(props.session.id, {
      provider: chosen.value.provider,
      endpointId: endpoint.value,
      model: model.value,
      effort: effort.value,
      reason: reason.value,
      interrupt: interrupt.value,
    });
    startError.value = result.start_error ?? "";
    done.value = true;
    emit("switched", result.session);
  } catch (failure) {
    // Nothing moved: the super agent keeps the client it had.
    error.value = errorMessage(failure);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <ModalDialog :title="t('Switch client')" wide :closable="!busy" @close="emit('close')">
    <div class="switch-client">
      <p class="switch-client-lede">
        {{
          t(
            "This super agent keeps its session, its requirements and its tickets. The client that coordinates it changes.",
          )
        }}
      </p>
      <div class="switch-client-clients" role="radiogroup" :aria-label="t('Client')">
        <button
          v-for="entry in targets"
          :key="entry.provider"
          type="button"
          role="radio"
          :aria-checked="target === entry.provider"
          :disabled="!!entry.blocked || busy"
          :class="{ on: target === entry.provider }"
          :title="entry.blocked || ''"
          @click="chooseTarget(entry.provider)"
        >
          <ProviderIcon :provider="entry.provider" :size="14" />{{ entry.label }}
        </button>
      </div>
      <p v-if="!targets.length" class="switch-client-note">
        {{ t("No other client can coordinate work here.") }}
      </p>
      <p v-else-if="chosen?.blocked" class="switch-client-blocked">{{ chosen.blocked }}</p>

      <template v-if="chosen && !chosen.blocked">
        <div class="switch-client-field">
          <span>{{ t("Endpoint") }}</span>
          <EndpointPicker
            :model-value="endpoint"
            :profiles="chosenProfiles"
            :client="chosen.label"
            :disabled="busy"
            @update:model-value="
              id => {
                endpoint = id;
                touched = true;
              }
            "
            @manage="emit('profiles')"
          />
        </div>
        <div v-if="modelOptions.length" class="switch-client-field">
          <span>{{ t("Model") }}</span>
          <select v-model="model" :disabled="busy" :aria-label="t('Model')">
            <option value="">{{ t("Endpoint model") }}</option>
            <option v-for="option in modelOptions" :key="option" :value="option">{{ option }}</option>
          </select>
        </div>
        <label v-if="endpointUsable" class="switch-client-field">
          <span>{{ t("Thinking depth") }}</span>
          <select v-model="effort" :disabled="busy" :aria-label="t('Thinking depth')">
            <option value="">{{ t("The endpoint's own depth") }}</option>
            <option v-for="level in REASONING_EFFORTS" :key="level" :value="level">{{ level }}</option>
          </select>
        </label>
        <label class="switch-client-field">
          <span>{{ t("Why") }}</span>
          <input v-model="reason" :disabled="busy" :placeholder="t('Optional, for the record')" maxlength="200" />
        </label>

        <section class="switch-client-what" :aria-label="t('What changes')">
          <h4>{{ t("What changes") }}</h4>
          <ul>
            <li v-for="line in notes" :key="line">{{ line }}</li>
          </ul>
        </section>

        <BrainNotice
          v-if="!done && agentClient(chosen.provider)?.brainGate"
          :provider="chosen.provider"
          :endpoint-id="endpointUsable ? endpoint : undefined"
          :notice-key="`switch:${session.id}:${chosen.provider}:${endpoint}`"
        />

        <label v-if="session.status === 'running' && !done" class="switch-client-interrupt">
          <input v-model="interrupt" type="checkbox" :disabled="busy" />
          <span>
            {{
              t(
                "Interrupt the turn that is running now and switch. Pending approvals are never skipped: resolve them first.",
              )
            }}
          </span>
        </label>
      </template>

      <p v-if="error" class="switch-client-error" role="alert">{{ error }}</p>
      <p v-if="done" class="switch-client-done" role="status">
        {{ t("The super agent now runs on {client}.", { client: chosen?.label ?? providerLabel(session.provider) }) }}
      </p>
      <p v-if="startError" class="switch-client-error" role="alert">
        {{ t("It moved, but the new client did not start: {reason}", { reason: startError }) }}
      </p>

      <footer class="switch-client-actions">
        <button type="button" class="quiet-button" :disabled="busy" @click="emit('close')">
          {{ done ? t("Close") : t("Cancel") }}
        </button>
        <button v-if="!done" type="button" class="primary-button" :disabled="!canSubmit" @click="submit">
          {{ busy ? t("Switching…") : interrupt ? t("Interrupt and switch") : t("Switch client") }}
        </button>
      </footer>
    </div>
  </ModalDialog>
</template>

<style scoped>
.switch-client {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.switch-client-lede,
.switch-client-note,
.switch-client-blocked,
.switch-client-error,
.switch-client-done {
  margin: 0;
  font-size: var(--text-sm);
  line-height: 1.5;
}
.switch-client-lede,
.switch-client-note {
  color: var(--muted);
}
.switch-client-blocked,
.switch-client-error {
  color: var(--danger-ink);
}
.switch-client-done {
  color: var(--ok-ink);
}
.switch-client-clients {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.switch-client-clients button {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 6px 12px;
  border-radius: var(--radius-full);
  border: 1px solid var(--line);
  background: var(--surface);
  color: inherit;
  font: inherit;
  font-size: var(--text-sm);
  cursor: pointer;
}
.switch-client-clients button.on {
  border-color: var(--accent);
  background: var(--accent-soft);
}
.switch-client-clients button:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
.switch-client-field {
  display: grid;
  grid-template-columns: 110px 1fr;
  align-items: center;
  gap: 10px;
  font-size: var(--text-sm);
}
.switch-client-field > span {
  color: var(--muted);
}
.switch-client-field input,
.switch-client-field select {
  width: 100%;
  padding: 6px 8px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--line);
  background: var(--surface);
  color: inherit;
  font: inherit;
}
.switch-client-what {
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  padding: 10px 14px;
  background: var(--surface-2, transparent);
}
.switch-client-what h4 {
  margin: 0 0 6px;
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--muted);
  text-transform: uppercase;
  letter-spacing: 0.04em;
}
.switch-client-what ul {
  margin: 0;
  padding-left: 18px;
  font-size: var(--text-sm);
  line-height: 1.55;
}
.switch-client-interrupt {
  display: flex;
  gap: 8px;
  align-items: flex-start;
  font-size: var(--text-sm);
  line-height: 1.5;
}
.switch-client-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 4px;
}
</style>
