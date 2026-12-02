<script setup lang="ts">
/**
 * Who runs a ticket: its client and that client's endpoint, as one choice,
 * so a client is never paired with another's endpoint. Editable until the
 * ticket starts; after that it only says who ran it.
 */
import { computed } from "vue";
import type { AgentProviderKind, EndpointProfile } from "@tendly/protocol";
import ProviderIcon from "./ProviderIcon.vue";
import { AGENT_CLIENTS, clientLabel, providerLabel } from "./clients";
import type { Ticket } from "./orchestrator";
import { useI18n } from "../i18n";

const props = defineProps<{ ticket: Ticket; profiles: readonly EndpointProfile[]; disabled?: boolean }>();
const emit = defineEmits<{ change: [provider: string, endpointId: string | null] }>();
const { t } = useI18n();

const editable = computed(() => props.ticket.stage === "draft" || props.ticket.stage === "queued");
const endpointName = (id: string | null) =>
  id ? (props.profiles.find(profile => profile.id === id)?.name ?? t("Unknown endpoint")) : t("Default endpoint");
const groups = computed(() =>
  AGENT_CLIENTS.map(client => ({
    client,
    profiles: props.profiles.filter(profile => profile.provider === client),
  })),
);
const value = computed(() => `${props.ticket.provider}|${props.ticket.endpoint_id ?? ""}`);
function choose(event: Event) {
  const [provider, endpoint] = (event.target as HTMLSelectElement).value.split("|");
  emit("change", provider!, endpoint || null);
}
</script>

<template>
  <span class="executor">
    <ProviderIcon :provider="ticket.provider" :size="13" />
    <select
      v-if="editable"
      :value="value"
      :disabled="disabled"
      :aria-label="t('Who runs {key}', { key: ticket.key })"
      @change="choose"
    >
      <optgroup v-for="group in groups" :key="group.client" :label="clientLabel(group.client as AgentProviderKind)">
        <option :value="`${group.client}|`">
          {{ clientLabel(group.client as AgentProviderKind) }} · {{ t("Default endpoint") }}
        </option>
        <option v-for="profile in group.profiles" :key="profile.id" :value="`${group.client}|${profile.id}`">
          {{ clientLabel(group.client as AgentProviderKind) }} · {{ profile.name }}
        </option>
      </optgroup>
    </select>
    <span v-else class="executor-fixed"
      >{{ providerLabel(ticket.provider) }} · {{ endpointName(ticket.endpoint_id) }}</span
    >
  </span>
</template>

<style scoped>
.executor {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  max-width: 100%;
}
select {
  min-width: 0;
  max-width: 100%;
  height: 26px;
  padding: 0 8px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background-color: var(--surface);
  color: var(--ink);
  font-size: var(--text-xs);
}
select:hover {
  border-color: var(--line-strong);
}
select:focus-visible {
  outline: none;
  border-color: var(--focus);
  box-shadow: 0 0 0 3px var(--accent-soft);
}
.executor-fixed {
  overflow: hidden;
  color: var(--ink-soft);
  white-space: nowrap;
  text-overflow: ellipsis;
}
</style>
