<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "../i18n";
import Icon from "./Icon.vue";
import StatusBadge from "./StatusBadge.vue";
import type { Ticket } from "./orchestrator";
import { ticketReviewState } from "./ticket-review";

/**
 * Compact cross-review indicator on a ticket row: running (breathing violet
 * StatusBadge), failed / timed out (prominent danger with reason tooltip),
 * waiting for a reviewer endpoint (amber), or passed / ended.
 */
const props = withDefaults(defineProps<{ ticket: Ticket; now?: number }>(), { now: () => Date.now() });
const { t } = useI18n();
const review = computed(() => ticketReviewState(props.ticket, t, props.now));
</script>

<template>
  <span
    v-if="review"
    :class="['rv-badge', review.kind, { 'post-delivery': review.postDelivery, ended: review.ended }]"
    :data-review-state="review.kind"
    :title="review.tip"
    :aria-label="review.tip"
  >
    <StatusBadge inline :kind="review.badgeKind" :live="review.live" />
    <Icon
      v-if="review.kind === 'running' && ticket.review_report_confirmed"
      class="rv-accepted"
      name="check"
      :size="10"
    />
    <span class="rv-text">{{ review.label }}</span>
  </span>
</template>

<style scoped>
.rv-badge {
  --badge-ground: var(--surface);
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 5px;
  max-width: 100%;
  padding: 1px 6px 1px 4px;
  border-radius: var(--radius-full);
  font-size: var(--text-xs);
  line-height: 16px;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.rv-badge.running {
  --badge-ground: var(--violet-soft);
  background: var(--violet-soft);
  color: var(--violet);
  font-weight: 500;
}
.rv-badge.failed {
  --badge-ground: var(--danger-soft);
  box-shadow: inset 0 0 0 1px var(--danger-line);
  background: var(--danger-soft);
  color: var(--danger-ink);
  font-weight: 600;
}
.rv-badge.waiting {
  --badge-ground: var(--warn-soft);
  box-shadow: inset 0 0 0 1px var(--warn-line);
  background: var(--warn-soft);
  color: var(--warn-ink);
  font-weight: 500;
}
.rv-badge.passed {
  --badge-ground: var(--ok-soft);
  padding: 1px 5px 1px 4px;
  background: var(--ok-soft);
  color: var(--ok-ink);
  font-weight: 400;
}
.rv-badge.passed.ended {
  --badge-ground: var(--fill);
  background: var(--fill);
  color: var(--muted);
}
.rv-accepted {
  flex: none;
  color: var(--ok-ink);
}
.rv-text {
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>
