<script setup lang="ts">
import { useI18n } from "../i18n";
import { useDelayed } from "./delayed";

/**
 * The one placeholder for content on its first load, shaped roughly like what
 * will take its place: `lines` of text, `rows` of a list (a mark and a line),
 * or `cards`. It takes its room at once, so nothing jumps, but stays unseen for
 * the first 200 ms: a quick answer shows no loading state. It does not shimmer.
 *
 * Only for a view with nothing to show yet. A refresh keeps the old content.
 */
withDefaults(defineProps<{ kind?: "lines" | "rows" | "cards"; count?: number; label?: string }>(), {
  kind: "lines",
  count: 3,
});
const { t } = useI18n();
const shown = useDelayed(() => true);
const WIDTHS = [72, 54, 64, 46, 58];
</script>

<template>
  <div :class="['skeleton', kind, { shown }]" role="status" aria-busy="true">
    <span v-if="shown" class="skeleton-label">{{ label ?? t("Loading…") }}</span>
    <div v-for="index in count" :key="index" class="skeleton-item" aria-hidden="true">
      <i v-if="kind === 'rows'" class="skeleton-mark" />
      <i class="skeleton-bar" :style="{ width: `${WIDTHS[(index - 1) % WIDTHS.length]}%` }" />
      <i v-if="kind === 'cards'" class="skeleton-bar" style="width: 38%" />
    </div>
  </div>
</template>

<style scoped>
.skeleton {
  --skeleton-tone: color-mix(in srgb, var(--ink) 9%, transparent);
  position: relative;
  display: grid;
  gap: var(--space-2);
  width: 100%;
  min-width: 0;
  visibility: hidden;
  opacity: 0;
  transition: opacity var(--duration-normal) var(--ease-out);
}
.skeleton.shown {
  visibility: visible;
  opacity: 1;
}
.skeleton-label {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
.skeleton-item {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  min-height: 20px;
}
.skeleton-bar {
  height: 10px;
  border-radius: var(--radius-xs);
  background: var(--skeleton-tone);
}
.rows {
  gap: 0;
}
.rows > .skeleton-item {
  min-height: 32px;
  padding: 0 var(--space-3);
}
.skeleton-mark {
  flex: none;
  width: 16px;
  height: 16px;
  border-radius: var(--radius-xs);
  background: var(--skeleton-tone);
}
.cards {
  grid-template-columns: repeat(auto-fit, minmax(min(200px, 100%), 1fr));
  gap: var(--space-3);
}
.cards > .skeleton-item {
  flex-direction: column;
  align-items: flex-start;
  justify-content: center;
  gap: var(--space-3);
  min-height: 96px;
  padding: var(--space-4);
  border-radius: var(--radius-lg);
  background: var(--surface);
}
</style>
