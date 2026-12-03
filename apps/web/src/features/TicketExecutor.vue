<script setup lang="ts">
import { computed } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import { providerLabel } from "./clients";
import type { Ticket } from "./orchestrator";
import { effortLabel } from "./reasoning-effort";
import { useI18n } from "../i18n";

const props = defineProps<{ ticket: Ticket; profiles: readonly EndpointProfile[] }>();
const { t } = useI18n();
const summary = computed(() => {
  const ticket = props.ticket;
  const profile = props.profiles.find(profile => profile.id === ticket.endpoint_id);
  const model = ticket.effective_model ?? ticket.model ?? profile?.model ?? t("Endpoint model");
  const effort = ticket.effort_ignored
    ? ticket.effective_effort
    : (ticket.effective_effort ?? ticket.effort ?? profile?.effort);
  return [
    providerLabel(ticket.provider),
    profile?.name ?? t(ticket.endpoint_id ? "Unknown endpoint" : "No endpoint chosen"),
    model,
    effort ? effortLabel(effort) : t("Client default"),
  ].join(" · ");
});
</script>

<template>
  <small class="executor">{{ summary }}</small>
</template>

<style scoped>
.executor {
  font-size: var(--text-xs);
  overflow-wrap: anywhere;
}
</style>
