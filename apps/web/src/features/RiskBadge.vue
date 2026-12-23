<script setup lang="ts">
/**
 * A ticket's risk tier as a small badge: R1, R2 or R3 (R0 reads as nothing
 * special and stays hidden), and when one of Tendly's rules raised it for a
 * sensitive path the worker touched, a hint naming those paths. A list row
 * leaves the ordinary tier, R1, to its tooltip (`quiet`).
 */
import { computed } from "vue";
import { useI18n } from "../i18n";
import { RISK_SOURCE_LABEL, RISK_TIER_LABEL, riskBadge, sensitivePaths, type Ticket } from "./orchestrator";

const props = defineProps<{ ticket: Pick<Ticket, "risk">; editable?: boolean; showZero?: boolean; quiet?: boolean }>();
const emit = defineEmits<{ edit: [] }>();
const { t } = useI18n();
const tier = computed(() => (props.showZero ? props.ticket.risk?.tier : riskBadge(props.ticket)));
const paths = computed(() => sensitivePaths(props.ticket));
const shown = computed(() => !(props.quiet && tier.value === "R1"));
const title = computed(() => {
  const risk = props.ticket.risk;
  if (!risk || !tier.value) return "";
  return [
    `${tier.value} · ${t(RISK_TIER_LABEL[tier.value])}`,
    `${t("Set by")}: ${t(RISK_SOURCE_LABEL[risk.source])}`,
    risk.reason ?? "",
    paths.value.length ? `${t("Sensitive paths changed")}: ${paths.value.join(", ")}` : "",
    props.editable ? t("Click to change the tier") : "",
  ]
    .filter(Boolean)
    .join("\n");
});
</script>

<template>
  <span v-if="tier && (shown || paths.length)" class="risk-badge-wrap">
    <component
      :is="editable ? 'button' : 'span'"
      v-if="shown"
      :type="editable ? 'button' : undefined"
      :class="['risk-badge', tier.toLowerCase(), { editable }]"
      :title="title"
      :aria-label="t('Risk tier {tier}', { tier })"
      @click.stop="editable && emit('edit')"
      @keydown.enter.stop
      @keydown.space.stop
      >{{ tier }}</component><span v-if="paths.length" class="risk-path" :title="paths.join('\n')">{{
      t("Sensitive path")
    }}</span>
  </span>
</template>

<style scoped>
.risk-badge-wrap {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 4px;
  min-width: 0;
}
.risk-badge {
  display: inline-grid;
  place-items: center;
  height: 16px;
  padding: 0 4px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--muted);
  font: 600 10px/1 var(--mono);
  letter-spacing: 0.02em;
}
.risk-badge.r2 {
  border-color: color-mix(in srgb, var(--warn) 45%, transparent);
  color: var(--warn-ink);
}
.risk-badge.r3 {
  border-color: color-mix(in srgb, var(--danger) 50%, transparent);
  background: color-mix(in srgb, var(--danger) 8%, transparent);
  color: var(--danger-ink);
}
.risk-badge.editable {
  cursor: pointer;
}
.risk-badge.editable:hover {
  background: var(--fill);
}
.risk-path {
  overflow: hidden;
  color: var(--warn-ink);
  font-size: var(--text-xs);
  white-space: nowrap;
  text-overflow: ellipsis;
}
</style>
