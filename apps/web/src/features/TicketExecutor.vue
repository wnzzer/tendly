<script setup lang="ts">
import { computed } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import type { Ticket } from "./orchestrator";
import { ticketExecutor } from "./ticket-executor";
import { useI18n } from "../i18n";

const props = defineProps<{ ticket: Ticket; profiles: readonly EndpointProfile[] }>();
const { t } = useI18n();
const summary = computed(() => Object.values(ticketExecutor(props.ticket, props.profiles, t)).join(" · "));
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
