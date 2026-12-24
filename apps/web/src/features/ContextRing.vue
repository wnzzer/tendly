<script setup lang="ts">
import { computed } from "vue";
import { compactTokens, contextMeter, type ContextUsage } from "./context-meter";
import { windowSourceLabel } from "./model-limits";
import { useI18n } from "../i18n";

/** A ring showing how much of the model's context window is in use. */
const props = withDefaults(
  defineProps<{ usage?: ContextUsage; size?: number; reported?: number; configured?: number }>(),
  { size: 14 },
);
const { t } = useI18n();
const meter = computed(() => contextMeter(props.usage));
/** A window the client filled in itself, not one the model publishes. */
const estimated = computed(() => props.usage?.context_window_estimated === true);
/** Where the window came from, when it is a setting or a published figure: "400k (environment variable)". */
const source = computed(() =>
  props.usage?.context_window_source ? t(windowSourceLabel(props.usage.context_window_source)) : "",
);
const geometry = computed(() => {
  // Sized to the text beside it, and thick enough at that size to read as a
  // meter: at 22px with a 2px line it looked like a loading spinner.
  const stroke = Math.max(2, props.size / 6);
  const radius = (props.size - stroke) / 2;
  const circumference = 2 * Math.PI * radius;
  return { stroke, radius, circumference, center: props.size / 2 };
});
const label = computed(() => {
  if (!meter.value) return "";
  const { percent, used, window } = meter.value;
  const compare = (props.reported && props.reported !== window) || (props.configured && props.configured !== window);
  const format = (tokens: number) => (compare ? tokens.toLocaleString() : compactTokens(tokens));
  const summary = t("Context {percent}% · {used} of {window} tokens{estimate}", {
    percent,
    used: format(used),
    window: (estimated.value ? "~" : "") + format(window),
    estimate: estimated.value
      ? t(" (the client's own estimate)")
      : source.value
        ? " " + t("({source})", { source: source.value })
        : "",
  });
  if (props.reported && props.reported !== window) {
    return summary + " · " + t("Client reports {tokens} tokens", { tokens: props.reported.toLocaleString() });
  }
  if (props.configured && props.configured !== window) {
    return summary + " · " + t("Configured window {tokens} tokens", { tokens: props.configured.toLocaleString() });
  }
  return summary;
});
</script>

<template>
  <span v-if="meter" :class="['context-ring', meter.level]" :title="label">
    <svg :width="size" :height="size" :viewBox="`0 0 ${size} ${size}`" role="img" :aria-label="label">
      <circle
        class="context-ring-track"
        :cx="geometry.center"
        :cy="geometry.center"
        :r="geometry.radius"
        fill="none"
        :stroke-width="geometry.stroke"
      />
      <circle
        class="context-ring-value"
        :cx="geometry.center"
        :cy="geometry.center"
        :r="geometry.radius"
        fill="none"
        :stroke-width="geometry.stroke"
        stroke-linecap="round"
        :stroke-dasharray="geometry.circumference"
        :stroke-dashoffset="geometry.circumference * (1 - meter.fraction)"
        :transform="`rotate(-90 ${geometry.center} ${geometry.center})`"
      />
    </svg>
    <span class="context-ring-text">{{ meter.percent }}%</span>
    <!-- The share alone reads as arbitrary when the window is unusual: 143k of a
         1M model is 14%, which looks wrong until the denominator is visible.
         A window the client assumed rather than read is marked, so it is not
         mistaken for one the endpoint declared. -->
    <span class="context-ring-scale"
      >{{ compactTokens(meter.used) }}/{{ estimated ? "~" : "" }}{{ compactTokens(meter.window)
      }}<template v-if="source">{{ t("({source})", { source }) }}</template></span
    >
  </span>
</template>

<style scoped>
.context-ring {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  color: var(--muted);
  font-size: var(--text-xs);
  line-height: 1;
  white-space: nowrap;
}
.context-ring svg {
  display: block;
  flex-shrink: 0;
}
.context-ring-scale {
  color: var(--faint);
  font-variant-numeric: tabular-nums;
}
.context-ring-scale::before {
  content: "·";
  margin-right: 4px;
}
.context-ring-track {
  stroke: var(--line);
}
.context-ring-value {
  stroke: var(--teal);
  transition: stroke-dashoffset var(--duration-normal) var(--ease-out);
}
.context-ring.high .context-ring-value {
  stroke: var(--warn);
}
.context-ring.high .context-ring-text {
  color: var(--warn-ink);
}
.context-ring.full .context-ring-value {
  stroke: #d94b55;
}
.context-ring.full .context-ring-text {
  color: var(--danger);
}
.context-ring-text {
  font-weight: 600;
  color: var(--ink-soft);
  font-variant-numeric: tabular-nums;
}
@media (prefers-reduced-motion: reduce) {
  .context-ring-value {
    transition: none;
  }
}
</style>
