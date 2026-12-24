<script setup lang="ts">
import { computed } from "vue";
import type { SegmentStage } from "./orchestrator";

/**
 * How far a requirement's tickets are, in one line: delivered, then waiting
 * for review, then running; the rest is empty track. Each stage is a full-width
 * layer scaled to where it ends, the earlier ones on top, so a ticket moving
 * on slides an edge instead of laying the line out again.
 */
const props = defineProps<{ segments: readonly { stage: SegmentStage; share: number }[] }>();
const layers = computed(() => {
  let end = 0;
  return (["delivered", "review", "running"] as const).map(stage => {
    end += props.segments.find(segment => segment.stage === stage)?.share ?? 0;
    return { stage, end: Math.min(1, end) };
  });
});
</script>

<template>
  <span class="stage-bar"
    ><i
      v-for="(layer, index) in layers"
      :key="layer.stage"
      :class="layer.stage"
      :style="{ transform: `scaleX(${layer.end})`, zIndex: layers.length - index }"
  /></span>
</template>

<style scoped>
.stage-bar {
  position: relative;
  isolation: isolate;
  overflow: hidden;
}
.stage-bar > i {
  position: absolute;
  inset: 0;
  transform-origin: 0 50%;
  transition: transform var(--duration-normal) var(--ease-out);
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
@media (prefers-reduced-motion: reduce) {
  .stage-bar > i {
    transition: none;
  }
}
</style>
