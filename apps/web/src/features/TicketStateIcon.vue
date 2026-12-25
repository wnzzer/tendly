<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "../i18n";
import { providerLabel } from "./api";
import ProviderIcon from "./ProviderIcon.vue";
import StatusBadge from "./StatusBadge.vue";
import type { Ticket } from "./orchestrator";
import { drawsMark } from "./session-badge";
import { ticketBadge } from "./ticket-badge";

/**
 * A ticket's state at the head of its row: its worker's client icon with the
 * stage as a corner badge, the same language as the session list. The badge
 * differs by shape as well as colour (`ticket-badge.ts`); it moves only while
 * something is under way, and not at all under reduced motion. The icon says
 * the client and the state to a screen reader and in its tooltip.
 */
const props = withDefaults(defineProps<{ ticket: Ticket; size?: number }>(), { size: 16 });
const { t } = useI18n();
const badge = computed(() => ticketBadge(props.ticket));
const label = computed(() => `${providerLabel(props.ticket.provider)} · ${t(badge.value.labelKey)}`);
</script>

<template>
  <span
    :class="['ticket-state', badge.kind, { live: badge.live }]"
    role="img"
    :title="label"
    :aria-label="label"
    :data-badge="badge.kind"
    :style="{ '--ts-size': `${size}px` }"
    ><ProviderIcon :provider="ticket.provider" :size="size" /><StatusBadge
      v-if="drawsMark(badge.kind)"
      :kind="badge.kind"
      :live="badge.live"
  /></span>
</template>

<style scoped>
/* The badge (StatusBadge) is cut out of the icon by a ring of the ground it
   sits on (--badge-ground, set by the list), so it reads on every theme. */
.ticket-state {
  position: relative;
  display: inline-grid;
  place-items: center;
  flex: none;
  width: var(--ts-size);
  height: var(--ts-size);
  color: var(--muted);
  /* The halo sits behind the badge and the icon, above the row. */
  isolation: isolate;
}
.ticket-state.cancelled > :deep(.provider-glyph),
.ticket-state.delivered > :deep(.provider-glyph),
.ticket-state.queued > :deep(.provider-glyph),
.ticket-state.lined > :deep(.provider-glyph),
.ticket-state.draft > :deep(.provider-glyph) {
  opacity: 0.55;
}
</style>
