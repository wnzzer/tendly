<script setup lang="ts">
import { STATUS_SHAPE, canMove, type StatusKind } from "./status-indicator";

/**
 * The corner mark every state indicator wears on a client's icon (session rows,
 * the brain, ticket rows). It is positioned against its parent, which sets
 * `--badge-ground` to the colour it sits on so the badge reads as cut out of the
 * icon on every theme. Colour and shape differ per kind (`status-indicator.ts`);
 * `live` makes running and review breathe and starting turn, and nothing moves
 * under reduced motion. Labelling is the caller's: the badge itself is hidden
 * from assistive tech unless it is given a `label`.
 */
const props = defineProps<{ kind: StatusKind; live?: boolean; label?: string; inline?: boolean }>();
</script>

<template>
  <span
    :class="['status-badge', kind, { live: live && canMove(kind), inline }]"
    :role="label ? 'img' : undefined"
    :title="label"
    :aria-label="label"
    :aria-hidden="label ? undefined : true"
    :data-status="kind"
    ><svg viewBox="0 0 10 10" aria-hidden="true">
      <path v-if="STATUS_SHAPE[props.kind]" :d="STATUS_SHAPE[props.kind]" /></svg
  ></span>
</template>

<style scoped>
.status-badge {
  --ground: var(--badge-ground, var(--surface));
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
  box-shadow: 0 0 0 1.5px var(--ground);
}
.status-badge.inline {
  position: relative;
  right: auto;
  bottom: auto;
  flex: none;
  isolation: isolate;
  box-shadow: none;
}
.status-badge.inline.queued,
.status-badge.inline.lined {
  box-shadow: inset 0 0 0 1.5px var(--faint);
}
.status-badge > svg {
  width: 10px;
  height: 10px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.4;
  stroke-linecap: round;
  stroke-linejoin: round;
}
/* Queued and draft: an empty ring, dashed while it is only a plan. */
.queued,
.lined,
.draft {
  background: var(--ground);
  box-shadow:
    0 0 0 1.5px var(--ground),
    inset 0 0 0 1.5px var(--faint);
}
.lined {
  color: var(--muted);
}
.draft {
  box-shadow: 0 0 0 1.5px var(--ground);
  border: 1.5px dashed var(--faint);
}
/* Starting: a ring with a gap, turning. */
.starting {
  background: var(--ground);
  border: 1.5px solid var(--muted);
  border-top-color: transparent;
}
.running {
  background: var(--focus);
}
/* Idle between turns: the running colour, hollow. */
.idle {
  background: var(--ground);
  color: var(--focus);
  border: 1px solid var(--focus);
}
/* A verifier reading it: half filled. */
.review {
  background: linear-gradient(90deg, var(--violet) 50%, var(--ground) 50%);
  border: 1.5px solid var(--violet);
}
.waiting {
  background: var(--warn);
}
.blocked,
.failed {
  background: var(--danger);
}
/* Over (delivered, cancelled) or stopped: a neutral grey ring, like a stopped
   session; only the glyph inside ("✓" or "⊘") tells them apart. */
.delivered,
.cancelled,
.stopped {
  background: var(--ground);
  color: var(--faint);
  border: 1.5px solid var(--faint);
}
.delivered > svg,
.cancelled > svg,
.stopped > svg {
  margin: -1.5px;
}

/* Under way: running and review breathe a halo out of the badge; starting turns. */
.live::after {
  content: "";
  position: absolute;
  inset: -1.5px;
  z-index: -1;
  border-radius: 50%;
  background: var(--halo, var(--focus));
  pointer-events: none;
}
.live.running::after {
  animation: status-breathe 1.8s ease-out infinite;
}
.live.review {
  --halo: var(--violet);
}
.live.review::after {
  animation: status-breathe 2.4s ease-out infinite;
}
.live.starting::after {
  display: none;
}
.live.starting {
  animation: status-turn 1s linear infinite;
}
@keyframes status-breathe {
  0% {
    transform: scale(1);
    opacity: 0.55;
  }
  80%,
  100% {
    transform: scale(1.9);
    opacity: 0;
  }
}
@keyframes status-turn {
  to {
    transform: rotate(360deg);
  }
}
@media (prefers-reduced-motion: reduce) {
  .live::after {
    display: none;
  }
  .live {
    animation: none;
  }
}
</style>
