<script setup lang="ts">
import { computed, ref } from "vue";

/**
 * The one straight progress bar. The fill is as wide as the track and scaled
 * down, so a change moves nothing around it; the track clips it, so its round
 * ends stay round. `value` is a percentage; without one the amount is not
 * known yet and a short piece passes quietly along the track.
 *
 * `enter` grows it from nothing the first time it appears, and only then.
 * With a `label` it is a progress bar to assistive tech; without one the
 * figure is written beside it and the bar is decoration. Colour and height
 * come from `--bar-tone`, `--bar-track` and `--bar-height`.
 */
const props = defineProps<{ value?: number; enter?: boolean; label?: string; valueText?: string }>();
const known = computed(() => props.value !== undefined && Number.isFinite(props.value));
const share = computed(() => (known.value ? Math.max(0, Math.min(100, props.value!)) : 0));
// Dropped once it has played: hidden and shown again, the bar is simply there.
const entering = ref(props.enter);
</script>

<template>
  <span
    :class="['progress-bar', { unknown: !known, entering }]"
    :role="label ? 'progressbar' : undefined"
    :aria-label="label"
    :aria-hidden="label ? undefined : true"
    :aria-valuemin="label ? 0 : undefined"
    :aria-valuemax="label ? 100 : undefined"
    :aria-valuenow="label && known ? Math.round(share) : undefined"
    :aria-valuetext="label ? valueText : undefined"
    ><i :style="known ? { transform: `scaleX(${share / 100})` } : undefined" @animationend="entering = false"
  /></span>
</template>

<style scoped>
.progress-bar {
  display: block;
  height: var(--bar-height, 6px);
  overflow: hidden;
  border-radius: var(--radius-full);
  background: var(--bar-track, var(--fill));
}
.progress-bar > i {
  display: block;
  height: 100%;
  background: var(--bar-tone, var(--accent));
  transform-origin: 0 50%;
  transition: transform var(--duration-normal) var(--ease-out);
}
.entering:not(.unknown) > i {
  animation: bar-enter var(--duration-normal) var(--ease-out);
}
.unknown > i {
  width: 30%;
  opacity: 0.6;
  transition: none;
  animation: bar-pass 1.6s var(--ease-in-out) infinite;
}
@keyframes bar-enter {
  from {
    transform: scaleX(0);
  }
}
@keyframes bar-pass {
  from {
    transform: translateX(-100%);
  }
  to {
    transform: translateX(334%);
  }
}
@media (prefers-reduced-motion: reduce) {
  .progress-bar > i {
    transition: none;
    animation: none;
  }
}
</style>
