<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "../i18n";
import { providerLabel } from "./api";
import ProviderIcon from "./ProviderIcon.vue";
import type { Ticket } from "./orchestrator";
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
    ><ProviderIcon :provider="ticket.provider" :size="size" /><span class="ts-badge" aria-hidden="true"
      ><svg viewBox="0 0 10 10">
        <path v-if="badge.kind === 'lined'" d="M5 2.9V5l1.4.9" />
        <path v-else-if="badge.kind === 'waiting'" d="M5 2.4v3M5 7.4v.2" />
        <path v-else-if="badge.kind === 'idle'" d="M4 3.4v3.2m2-3.2v3.2" />
        <path v-else-if="badge.kind === 'failed'" d="m3.3 3.3 3.4 3.4M6.7 3.3 3.3 6.7" />
        <path v-else-if="badge.kind === 'blocked'" d="M2.9 5h4.2" />
        <path v-else-if="badge.kind === 'delivered'" d="m2.9 5.2 1.5 1.5 2.8-3" />
        <path v-else-if="badge.kind === 'cancelled'" d="m3.2 6.8 3.6-3.6" /></svg></span
  ></span>
</template>

<style scoped>
/* The badge is cut out of the icon by a ring of the ground it sits on
   (--badge-ground, set by the list), so it reads on every theme. */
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
.ts-badge {
  position: absolute;
  right: -4px;
  bottom: -3px;
  display: grid;
  place-items: center;
  box-sizing: border-box;
  width: 10px;
  height: 10px;
  border-radius: 50%;
  background: var(--faint);
  color: var(--on-accent);
  box-shadow: 0 0 0 1.5px var(--badge-ground, var(--surface));
}
.ts-badge > svg {
  width: 10px;
  height: 10px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.4;
  stroke-linecap: round;
  stroke-linejoin: round;
}
/* Queued and draft: an empty ring, dashed while it is only a plan. */
.queued .ts-badge,
.lined .ts-badge,
.draft .ts-badge {
  background: var(--badge-ground, var(--surface));
  box-shadow:
    0 0 0 1.5px var(--badge-ground, var(--surface)),
    inset 0 0 0 1.5px var(--faint);
}
.lined .ts-badge {
  color: var(--muted);
}
.draft .ts-badge {
  box-shadow: 0 0 0 1.5px var(--badge-ground, var(--surface));
  border: 1.5px dashed var(--faint);
}
/* Starting: a ring with a gap, turning. */
.starting .ts-badge {
  background: var(--badge-ground, var(--surface));
  border: 1.5px solid var(--muted);
  border-top-color: transparent;
}
.running .ts-badge {
  background: var(--focus);
}
/* Idle between turns: the running colour, hollow. */
.idle .ts-badge {
  background: var(--badge-ground, var(--surface));
  color: var(--focus);
  border: 1px solid var(--focus);
}
/* A verifier reading it: half filled. */
.review .ts-badge {
  background: linear-gradient(90deg, var(--violet) 50%, var(--badge-ground, var(--surface)) 50%);
  border: 1.5px solid var(--violet);
}
.waiting .ts-badge {
  background: var(--warn);
}
.blocked .ts-badge,
.failed .ts-badge {
  background: var(--danger);
}
.delivered .ts-badge {
  background: var(--ok);
}
.cancelled .ts-badge {
  background: var(--badge-ground, var(--surface));
  color: var(--faint);
  border: 1.5px solid var(--faint);
}
.cancelled .ts-badge > svg {
  margin: -1.5px;
}

/* Under way: running and review breathe a halo out of the badge; starting turns. */
.live .ts-badge::after {
  content: "";
  position: absolute;
  inset: -1.5px;
  z-index: -1;
  border-radius: 50%;
  background: var(--ts-halo, var(--focus));
  pointer-events: none;
}
.live.running .ts-badge::after {
  animation: ts-breathe 1.8s ease-out infinite;
}
.live.review {
  --ts-halo: var(--violet);
}
.live.review .ts-badge::after {
  animation: ts-breathe 2.4s ease-out infinite;
}
.live.starting .ts-badge::after {
  display: none;
}
.live.starting .ts-badge {
  animation: ts-turn 1s linear infinite;
}
@keyframes ts-breathe {
  0% {
    transform: scale(1);
    opacity: 0.55;
  }
  80%,
  100% {
    transform: scale(2.1);
    opacity: 0;
  }
}
@keyframes ts-turn {
  to {
    transform: rotate(360deg);
  }
}
@media (prefers-reduced-motion: reduce) {
  .live .ts-badge::after {
    display: none;
  }
  .live .ts-badge {
    animation: none;
  }
}
</style>
