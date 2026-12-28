<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { accountQuota, accountResetDate, quotaShortTitle, quotaWindowTitle } from "./account-ui";
import { balanceIsStale, balanceLabel, balanceLevel, balanceShort, type BalanceReading } from "./balance-model";
import { accountFor, balanceFor, balances } from "./balance-store";
import { preferences } from "./preferences";
import { useI18n } from "../i18n";

/**
 * What is left on an endpoint, as a short figure coloured as it runs low: a
 * custom balance, or an official account's allowance (its tightest window).
 * In the message box's endpoint chip, where it is being spent, and beside
 * each endpoint in its menu. Nothing renders without a reading.
 */
const props = defineProps<{ profileId?: string | null; compact?: boolean }>();
const { t, locale } = useI18n();
const now = ref(Date.now());
let timer: ReturnType<typeof setInterval> | undefined;
onMounted(() => {
  timer = setInterval(() => {
    now.value = Date.now();
  }, 30_000);
});
onBeforeUnmount(() => clearInterval(timer));

const row = computed(() => balanceFor(props.profileId));
const account = computed(() => {
  const account = row.value ? undefined : accountFor(props.profileId);
  return account && !preferences.value.hidden_account_quotas?.includes(account.id) ? account : undefined;
});
const quota = computed(() => (account.value ? accountQuota(account.value, now.value) : undefined));
/** The account was refused for quota, or shows a window used up, until its reset. */
const exhausted = computed(() => {
  const marked = account.value?.exhausted;
  return marked && (!marked.resets_at || Date.parse(marked.resets_at) > now.value) ? marked : undefined;
});
/** An allowance reads like a remaining-percentage balance, so both share one look and the same thresholds. */
const reading = computed<BalanceReading | null>(
  () =>
    row.value?.reading ??
    (quota.value || exhausted.value
      ? {
          value: String(exhausted.value ? 0 : quota.value!.remaining),
          unit: { kind: "percentage" },
          checked_at: "",
        }
      : null),
);
const busy = computed(() => !!row.value && balances.busy.includes(row.value.id));
const stale = computed(() =>
  row.value
    ? balanceIsStale(reading.value, row.value.stale || !!row.value.error, now.value)
    : !exhausted.value && !!account.value?.quota_refresh?.stale,
);
const windowName = computed(() => {
  if (!quota.value) return "";
  const name = quotaShortTitle(quota.value.slot, quota.value.limit);
  return t(name.key, name.values);
});
const title = computed(() => {
  if (quota.value || exhausted.value) {
    const lines: string[] = [];
    if (exhausted.value) {
      const back = exhausted.value.resets_at ? new Date(exhausted.value.resets_at) : undefined;
      lines.push(
        back
          ? t("Quota used up; it comes back {time}.", { time: back.toLocaleString(locale.value) })
          : t("Quota used up."),
      );
    }
    if (quota.value) {
      const name = quotaWindowTitle(quota.value.slot, quota.value.limit),
        resets = accountResetDate(quota.value.limit.resets_at);
      lines.push(`${t(name.key, name.values)} · ${t("{percent}% left", { percent: quota.value.remaining })}`);
      if (resets) lines.push(t("Resets {time}", { time: resets.toLocaleString(locale.value) }));
    }
    const refresh = account.value?.quota_refresh;
    if (refresh?.figures_checked_at)
      lines.push(t("Checked {time}", { time: new Date(refresh.figures_checked_at).toLocaleString(locale.value) }));
    if (refresh?.stale) lines.push(t("Old data"));
    if (refresh?.last_error) lines.push(t(refresh.last_error));
    return lines.join("\n");
  }
  if (!row.value || !reading.value) return "";
  const lines = [
    `${t("Balance")} · ${balanceLabel(reading.value)}`,
    t("Checked {time}", { time: new Date(reading.value.checked_at).toLocaleString(locale.value) }),
  ];
  if (row.value.error) lines.push(t(row.value.error));
  else if (stale.value) lines.push(t("Outdated"));
  return lines.join("\n");
});
</script>

<template>
  <span v-if="reading" :class="['balance-badge', balanceLevel(reading), { stale, busy }]" :title="title"
    >{{
      windowName && !exhausted
        ? `${windowName} ${balanceShort(reading, locale, compact)}`
        : balanceShort(reading, locale, compact)
    }}<template v-if="stale && account"> · {{ t("Old data") }}</template></span
  >
</template>

<style scoped>
.balance-badge {
  font: 600 var(--text-xs)/1 var(--mono);
  font-variant-numeric: tabular-nums;
  color: var(--accent-ink);
  white-space: nowrap;
}
.balance-badge.warn {
  color: var(--warn-ink);
}
.balance-badge.danger {
  color: var(--danger-ink);
}
.balance-badge.stale {
  color: var(--muted);
}
.balance-badge.busy {
  animation: balance-pulse 1.6s ease-in-out infinite;
}
@keyframes balance-pulse {
  50% {
    opacity: 0.35;
  }
}
@media (prefers-reduced-motion: reduce) {
  .balance-badge.busy {
    animation: none;
  }
}
</style>
