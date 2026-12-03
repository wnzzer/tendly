<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import { useI18n } from "../i18n";
import { errorMessage, providerLabel, request } from "./api";
import ChatEffortChip from "./ChatEffortChip.vue";
import ChatModelChip from "./ChatModelChip.vue";
import type { NativeModel } from "./chat-model";
import type { Ticket, TicketConfiguration } from "./orchestrator";
import TicketExecutor from "./TicketExecutor.vue";

const props = defineProps<{
  ticket: Ticket;
  profiles: readonly EndpointProfile[];
  destinations: readonly EndpointProfile[];
  restarting: boolean;
  busy: boolean;
  error: string;
}>();
const emit = defineEmits<{ close: []; save: [configuration: TicketConfiguration]; restart: []; openWorker: [] }>();
const { t } = useI18n();
const dialog = ref<HTMLDialogElement>();
const modelChip = ref<InstanceType<typeof ChatModelChip>>();
const editable = computed(() => props.ticket.stage === "draft" || props.ticket.stage === "queued");
const configuring = computed(() => editable.value || props.restarting);
const endpoint = ref(
  props.destinations.some(profile => profile.id === props.ticket.endpoint_id) ? (props.ticket.endpoint_id ?? "") : "",
);
const model = ref(endpoint.value ? (props.ticket.model ?? "") : "");
const effort = ref(endpoint.value ? (props.ticket.effort ?? "") : "");
const profile = computed(() => props.destinations.find(profile => profile.id === endpoint.value));
const selected = computed(() => props.profiles.find(profile => profile.id === props.ticket.endpoint_id));
const options = ref<{
  models: NativeModel[];
  default_model?: string | null;
  efforts: string[];
  catalog_error?: string;
}>();
const catalogError = ref("");
const loading = ref(false);
const defaultModel = computed(() => options.value?.default_model || profile.value?.model || undefined);
const models = computed(() => [
  {
    id: "",
    name: defaultModel.value ? `${t("Endpoint model")} · ${defaultModel.value}` : t("Endpoint model"),
    isDefault: true,
  },
  ...(options.value?.models ?? []),
]);
const efforts = computed(
  () =>
    options.value?.models.find(entry => entry.id === (model.value || defaultModel.value))?.efforts ??
    options.value?.efforts ??
    [],
);
const staleModel = computed(() => !!model.value && !models.value.some(entry => entry.id === model.value));
watch(
  () => profile.value?.id,
  async (id, previous, clean) => {
    let active = true;
    clean(() => {
      active = false;
    });
    options.value = undefined;
    catalogError.value = "";
    loading.value = !!id;
    if (previous) {
      model.value = "";
      effort.value = "";
    }
    if (!id) return;
    try {
      const result = await request<NonNullable<typeof options.value>>(`/endpoint-profiles/${id}/ticket-options`);
      if (active) options.value = result;
    } catch (error) {
      if (active) catalogError.value = errorMessage(error);
    } finally {
      if (active) loading.value = false;
    }
  },
  { immediate: true },
);

function pickModel(id: string) {
  if (model.value !== id) effort.value = "";
  model.value = id;
  modelChip.value?.close(true);
}

function save() {
  if (!profile.value || loading.value || staleModel.value || props.busy) return;
  emit("save", {
    provider: profile.value.provider,
    endpointId: profile.value.id,
    model: model.value,
    effort: effort.value,
  });
}

onMounted(() => dialog.value?.showModal());
</script>

<template>
  <dialog ref="dialog" class="ticket-details" :aria-label="t('Ticket details')" @cancel.prevent="emit('close')">
    <header>
      <h2>{{ ticket.key }} · {{ ticket.title }}</h2>
      <button type="button" class="icon-button" :aria-label="t('Close')" @click="emit('close')">×</button>
    </header>
    <TicketExecutor :ticket="ticket" :profiles="profiles" />
    <p v-if="selected?.usable === false">{{ selected.reason_text }}</p>
    <p v-if="ticket.quota_reserve?.message">{{ ticket.quota_reserve.message }}</p>
    <p v-else-if="ticket.quota_reserve?.unknown">{{ t("Quota unknown") }}</p>
    <p v-if="ticket.effort_ignored">{{ t("The worker ignored the requested thinking depth.") }}</p>
    <slot name="permissions" />
    <p class="ticket-task">{{ ticket.task }}</p>
    <section v-if="ticket.acceptance.length" class="ticket-acceptance">
      <h3>{{ t("Acceptance") }}</h3>
      <slot name="acceptance" />
    </section>
    <form v-if="configuring" @submit.prevent="save">
      <label>
        {{ t("Endpoint profile") }}
        <select v-model="endpoint" :disabled="busy">
          <option value="" disabled>{{ t("Choose an endpoint") }}</option>
          <option v-for="destination in destinations" :key="destination.id" :value="destination.id">
            {{ providerLabel(destination.provider) }} · {{ destination.name }}
          </option>
        </select>
      </label>
      <div v-if="profile" class="configuration">
        <ChatModelChip
          ref="modelChip"
          :session="profile"
          :models="models"
          :current="model"
          :endpoint-name="profile.name"
          :endpoint-catalog="options?.models ?? []"
          :from-endpoint="!!options"
          :pickable="!loading && !busy"
          tunable
          openable
          listed-only
          @pick="pickModel"
        />
        <ChatEffortChip
          v-if="efforts.length"
          inline-panel
          :choices="efforts"
          :live="effort"
          :manual="!profile.native_config"
          :configurable="!busy"
          :adjustable="!busy"
          @pick="effort = $event"
        />
      </div>
      <p v-if="profile && options && !efforts.length">{{ t("Thinking depth is unavailable for this model.") }}</p>
      <p v-if="staleModel && !loading">{{ t("Choose an available model.") }}</p>
      <p v-if="catalogError || (options?.catalog_error && !options.models.length)">
        {{ catalogError || options?.catalog_error }}
      </p>
      <button type="submit" class="small-button primary" :disabled="!profile || loading || staleModel || busy">
        {{ t(restarting ? "Continue on another endpoint" : "Save") }}
      </button>
    </form>
    <footer v-else>
      <slot name="actions" />
      <button v-if="ticket.stage === 'running'" type="button" class="small-button" @click="emit('restart')">
        {{ t("Continue on another endpoint") }}
      </button>
      <button v-if="ticket.session_id" type="button" class="small-button" @click="emit('openWorker')">
        {{ t("Open") }}
      </button>
    </footer>
    <p v-if="error" class="inline-error" role="alert">{{ error }}</p>
  </dialog>
</template>

<style scoped>
.ticket-details {
  width: min(500px, calc(100vw - 24px));
  max-height: calc(100dvh - 24px);
  padding: 20px;
  border: 1px solid var(--line);
  border-radius: var(--radius-lg);
  background: var(--surface);
  color: var(--ink);
  container-type: inline-size;
}
.ticket-details::backdrop {
  background: rgb(0 0 0 / 40%);
}
header,
footer,
.configuration {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
header {
  justify-content: space-between;
  flex-wrap: nowrap;
}
h2 {
  margin: 0;
  font-size: var(--text-lg);
  overflow-wrap: anywhere;
}
.ticket-acceptance {
  display: grid;
  gap: 8px;
  margin: 12px 0;
}
.ticket-acceptance h3 {
  margin: 0;
  font-size: var(--text-sm);
}
.ticket-task {
  max-height: 25vh;
  overflow: auto;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
form,
label {
  display: grid;
  gap: 8px;
}
select {
  min-width: 0;
  width: 100%;
  min-height: 36px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background-color: var(--surface);
  color: var(--ink);
  padding: 6px 10px;
}
.configuration {
  align-items: flex-start;
}
.configuration > :deep(.chip-menu) {
  max-width: 100%;
}
.configuration > :deep(.chip-menu[open]) {
  flex-basis: 100%;
}
.configuration > :deep(.chip-menu[open] .chip-menu-panel) {
  width: 100%;
  max-width: 100%;
}
.configuration > :deep(.chat-effort-body) {
  width: auto;
  max-width: none;
}
form > button {
  justify-self: start;
}
</style>
