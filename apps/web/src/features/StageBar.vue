<script lang="ts">
/** Bars that have grown in already, by `enter`: filtered away and back, or opened again, one is simply there. */
const entered = new Set<string>();
</script>

<script setup lang="ts">
import { computed, ref } from "vue";
import type { SegmentStage } from "./orchestrator";
import { stageLayers } from "./stage-layers";

/**
 * How far a requirement's tickets are, in one line: delivered, then waiting
 * for review, then running; the rest is empty track. Each stage is a full-width
 * layer scaled to where it ends, the earlier ones on top, so a ticket moving
 * on slides an edge instead of laying the line out again.
 *
 * `enter` names the bar: the first time it is seen it grows from nothing, and
 * never again. While `working`, a faint light passes along the running stage
 * alone; a stage whose tickets are all only waiting keeps its width and is still.
 */
const props = defineProps<{
  segments: readonly { stage: SegmentStage; share: number }[];
  working?: boolean;
  enter?: string;
}>();
const bar = computed(() => stageLayers(props.segments));
const entering = ref(!!props.enter && !entered.has(props.enter));
</script>

<template>
  <span :class="['stage-bar', { entering }]"
    ><i
      v-for="(layer, index) in bar.layers"
      :key="layer.stage"
      :class="layer.stage"
      :style="{ transform: `scaleX(${layer.end})`, zIndex: bar.layers.length - index }"
      @animationstart="enter && entered.add(enter)"
      @animationend="entering = false"
      @animationcancel="entering = false" /><span
      class="flow"
      :style="{ transform: `translateX(${bar.flow.start * 100}%) scaleX(${bar.flow.share})` }"
      ><b v-if="working && bar.flow.share > 0" /></span
  ></span>
</template>

<style scoped>
.stage-bar {
  position: relative;
  isolation: isolate;
  overflow: hidden;
}
.stage-bar > i,
.flow {
  position: absolute;
  inset: 0;
  transform-origin: 0 50%;
  transition: transform var(--duration-slow) var(--ease-out);
}
.entering > i {
  animation: stage-enter calc(var(--duration-slow) * 2) var(--ease-in-out);
}
.entering > .flow {
  animation: flow-enter calc(var(--duration-slow) * 2) var(--ease-in-out);
}
.delivered {
  background: var(--stage-delivered);
}
.review {
  background: var(--stage-review);
}
.running {
  background: var(--stage-running);
}
/* Exactly over the running stage, and moves with it; what passes inside is clipped to it. */
.flow {
  z-index: 1;
  overflow: hidden;
}
.flow > b {
  position: absolute;
  inset: 0;
  background: linear-gradient(90deg, transparent, var(--stage-flow, var(--accent)), transparent);
  opacity: 0.6;
  transform: translateX(-100%);
  animation: stage-flow 2.8s var(--ease-in-out) infinite;
}
/* Each starts from the same functions it ends on: a scale of nothing cannot be
   blended as a matrix, and would jump halfway. */
@keyframes stage-enter {
  from {
    transform: scaleX(0);
  }
}
@keyframes flow-enter {
  from {
    transform: translateX(0) scaleX(0);
  }
}
@keyframes stage-flow {
  70%,
  to {
    transform: translateX(100%);
  }
}
@media (prefers-reduced-motion: reduce) {
  .stage-bar > i,
  .flow {
    transition: none;
    animation: none;
  }
  .flow {
    display: none;
  }
}
</style>
