<script setup lang="ts">
/**
 * Who runs a ticket: its client and that client's endpoint, as one choice,
 * so a client is never paired with another's endpoint. Editable until the
 * ticket starts; after that it only says who ran it. There is no default
 * endpoint: an endpoint that cannot run it now is shown greyed with why, and
 * a ticket from before endpoints were required asks for one.
 */
import { computed } from "vue";
import type { AgentProviderKind, EndpointProfile } from "@tendly/protocol";
import ProviderIcon from "./ProviderIcon.vue";
import { AGENT_CLIENTS, clientLabel, providerLabel } from "./clients";
import type { Ticket } from "./orchestrator";
import { profileUsable, unusableReason } from "./profile-preferences";
import { useI18n } from "../i18n";

const props = defineProps<{ ticket: Ticket; profiles: readonly EndpointProfile[]; disabled?: boolean }>();
const emit = defineEmits<{ change: [provider: string, endpointId: string] }>();
const { t } = useI18n();

const editable = computed(() => props.ticket.stage === "draft" || props.ticket.stage === "queued");
const endpointName = (id: string | null) =>
  id ? (props.profiles.find(profile => profile.id === id)?.name ?? t("Unknown endpoint")) : t("No endpoint chosen");
const groups = computed(() =>
  AGENT_CLIENTS.map(client => ({
    client,
    profiles: props.profiles.filter(profile => profile.provider === client),
  })),
);
const value = computed(() => `${props.ticket.provider}|${props.ticket.endpoint_id ?? ""}`);
function choose(event: Event) {
  const [provider, endpoint] = (event.target as HTMLSelectElement).value.split("|");
  if (endpoint) emit("change", provider!, endpoint);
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
      <option v-if="!ticket.endpoint_id" :value="value" disabled>{{ t("Choose an endpoint") }}</option>
      <optgroup v-for="group in groups" :key="group.client" :label="clientLabel(group.client as AgentProviderKind)">
        <option
          v-for="profile in group.profiles"
          :key="profile.id"
          :value="`${group.client}|${profile.id}`"
          :disabled="!profileUsable(profile) && profile.id !== ticket.endpoint_id"
        >
          {{ clientLabel(group.client as AgentProviderKind) }} · {{ profile.name
          }}{{ profileUsable(profile) ? "" : ` · ${t(unusableReason(profile))}` }}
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
