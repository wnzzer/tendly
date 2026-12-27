<script setup lang="ts">
import { computed } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import { useI18n } from "../i18n";
import Icon from "./Icon.vue";
import SlotStepper from "./SlotStepper.vue";
import {
  idleStopLine,
  nativeChatActivity,
  nativeChatDetail,
  nativeChats,
  nativeChatsWarning,
  nativeChatsWarningText,
  schedulerReady,
  schedulerSettings,
  SLOT_WORK_TEXT,
  SLOTLESS_REASON_TEXT,
  slotsForOthers,
  workingWithoutSlot,
  type Ticket,
} from "./orchestrator";

/**
 * What the count on the panel's status line opens: who holds the slots, one row
 * for each it counts, and who works without one; the limit to change, each
 * endpoint's own limit, and the native processes -- the one place they are
 * counted, with a sentence on what they are. All of it is rarely needed, so
 * none of it stays on the panel. The token sums are here too, as the line
 * words them, because a narrow panel drops them from the line. Where it sits
 * is the opener's business.
 */
const props = defineProps<{
  profiles?: readonly EndpointProfile[];
  /** The panel's tickets: a holder that is none of them is another super agent's. */
  tickets?: readonly Ticket[];
  /** Tokens across all tickets and since local midnight; one nobody reported is left out. */
  total?: string;
  today?: string;
}>();
const emit = defineEmits<{ close: [] }>();
const { t } = useI18n();

const slots = computed(() => {
  const settings = schedulerSettings.value;
  const used = schedulerReady.value ? settings.slots_in_use?.total : undefined;
  return {
    used,
    limit: settings.slots,
    full: used !== undefined && used >= settings.slots,
    paused: !!settings.paused,
  };
});
/** Who holds the slots now, this panel's first: as many rows as the count says, whosever they are. */
const holders = computed(() => (schedulerReady.value ? schedulerSettings.value.slots_in_use?.tickets : undefined));
const holderGroups = computed(() => {
  const own = new Set(props.tickets?.map(ticket => ticket.id));
  const all = holders.value ?? [];
  return [
    { other: false, holders: all.filter(holder => own.has(holder.id)) },
    { other: true, holders: all.filter(holder => !own.has(holder.id)) },
  ].filter(group => group.holders.length);
});
/** This panel's workers in a turn that hold none; unknown without the server's names. */
const slotless = computed(() => (holders.value ? workingWithoutSlot(props.tickets ?? [], holders.value) : []));
const endpointName = (id: string) => props.profiles?.find(profile => profile.id === id)?.name ?? id.slice(0, 8);
/** Each endpoint with a limit of its own, and how many of its workers run now. */
const endpoints = computed(() => {
  const settings = schedulerSettings.value;
  const loads =
    settings.endpoint_load?.map(load => ({
      id: load.id,
      name: load.name,
      // Counts are from the last poll. Show newly saved limits immediately.
      limit: settings.account_soft_limit === undefined ? load.soft_limit : settings.per_endpoint?.[load.id],
      used: load.running,
      failure: load.last_failure,
      at: load.last_failed_at,
      cooldown: load.cooldown,
      accountRunning: load.account_running,
      accountLimit: settings.account_soft_limit === undefined ? load.account_limit : settings.account_soft_limit,
    })) ??
    Object.entries(settings.per_endpoint ?? {}).map(([id, limit]) => ({
      id,
      name: endpointName(id),
      limit,
      used: settings.slots_in_use ? (settings.slots_in_use.by_endpoint[id] ?? 0) : undefined,
      failure: null,
      at: null,
      cooldown: null,
      accountRunning: null,
      accountLimit: null,
    }));
  return loads.sort((a, b) => a.name.localeCompare(b.name));
});
const native = computed(() => nativeChats(schedulerSettings.value));
const nativeDetail = computed(() =>
  native.value ? nativeChatDetail(native.value, activity => t(nativeChatActivity(activity))) : "",
);
const nativeWarning = computed(() => nativeChatsWarning(native.value));
const idleStop = computed(() => {
  const line = idleStopLine(native.value);
  return line ? t(line.text, line.values) : "";
});
</script>

<template>
  <div class="slots-popover" role="dialog" :aria-label="t('Slots')">
    <div class="pop-row">
      <span class="pop-label">{{ t("Running at once") }}</span>
      <SlotStepper />
    </div>
    <p class="pop-note">{{ t("Workers and reviewers working at once; your own sessions do not count") }}</p>
    <h4 class="pop-row" data-holding>
      <span>{{ t("Holding a slot") }}</span><b :class="{ warn: slots.full && !slots.paused }"
        >{{ slots.used ?? "—" }}/{{ slots.limit }}</b
      >
    </h4>
    <template v-for="group in holderGroups" :key="group.other ? 'other' : 'own'">
      <p v-if="group.other" class="pop-row pop-group">
        <span>{{ t("Other super agents") }}</span><span>{{ group.holders.length }}</span>
      </p>
      <ul
        class="holder-list"
        :aria-label="group.other ? t('Other super agents') : t('Holding a slot')"
        :data-holders="group.other ? 'other' : 'own'"
      >
        <li
          v-for="holder in group.holders"
          :key="`${holder.id} ${holder.work}`"
          :title="[holder.title, holder.endpoint_id && endpointName(holder.endpoint_id)].filter(Boolean).join('\n')"
          data-holder
        >
          <b>{{ holder.key }}</b>
          <span class="holder-title">{{ holder.title }}</span>
          <small>{{ t(SLOT_WORK_TEXT[holder.work ?? "worker"]) }}</small>
          <small v-if="holder.endpoint_id" class="holder-endpoint">{{ endpointName(holder.endpoint_id) }}</small>
        </li>
      </ul>
    </template>
    <p v-if="slotsForOthers()" class="pop-row pop-group" data-remote-runs>
      <span>{{ t("Tickets other machines sent here") }}</span><span>{{ slotsForOthers() }}</span>
    </p>
    <template v-if="slotless.length">
      <h4 class="pop-row">
        <span>{{ t("At work without a slot") }}</span><b>+{{ slotless.length }}</b>
      </h4>
      <ul class="holder-list" :aria-label="t('At work without a slot')">
        <li
          v-for="{ ticket, reason } in slotless"
          :key="ticket.id"
          class="slotless"
          :title="ticket.title"
          data-slotless
        >
          <b>{{ ticket.key }}</b>
          <span class="holder-title">{{ ticket.title }}</span>
          <small>{{ t(SLOTLESS_REASON_TEXT[reason]) }}</small>
        </li>
      </ul>
    </template>
    <p class="pop-note">
      {{ t("Super agents hold no slot; nor does a worker or reviewer that is idle or waits for you") }}
    </p>
    <p v-if="slots.paused" class="pop-note">{{ t("Dispatch paused") }}</p>
    <p v-else-if="slots.full" class="pop-note warn">{{ t("All slots are taken: queued tickets wait for one") }}</p>
    <template v-if="endpoints.length">
      <h4>{{ t("Limits per endpoint") }}</h4>
      <ul class="endpoint-list" :aria-label="t('Limits per endpoint')">
        <li
          v-for="endpoint in endpoints"
          :key="endpoint.id"
          :class="{ full: endpoint.limit != null && (endpoint.used ?? 0) >= endpoint.limit }"
        >
          <span class="endpoint-name" :title="endpoint.name">{{ endpoint.name }}</span>
          <b>{{ endpoint.used ?? "—" }}/{{ endpoint.limit ?? t("Unlimited") }}</b>
          <small
            v-if="
              endpoint.accountRunning !== null &&
              (endpoint.accountLimit != null || endpoint.accountRunning !== endpoint.used)
            "
            :class="{ warn: endpoint.accountLimit != null && endpoint.accountRunning >= endpoint.accountLimit }"
            class="endpoint-state"
            >{{
              t("Shared account {used}/{limit}", {
                used: endpoint.accountRunning,
                limit: endpoint.accountLimit ?? t("Unlimited"),
              })
            }}</small
          >
          <small
            v-if="endpoint.failure"
            class="endpoint-state"
            :title="
              [endpoint.cooldown, endpoint.at && new Date(endpoint.at).toLocaleString()].filter(Boolean).join(' · ')
            "
            >{{ t("Recent failure: {reason}", { reason: endpoint.failure }) }}</small
          >
        </li>
      </ul>
    </template>
    <template v-if="native">
      <h4 class="pop-row">
        <span>{{ t("Native chats") }}</span><b :class="{ warn: nativeWarning }"
          >{{ native.running }}/{{ native.limit }}</b
        >
      </h4>
      <p v-if="nativeDetail" class="pop-note">{{ nativeDetail }}</p>
      <p v-if="idleStop" class="pop-note" data-idle-stop>{{ idleStop }}</p>
      <p class="pop-note">
        {{
          t(
            "Client processes alive on this machine at once (Claude Code, Codex, agy and the like), your own sessions included. The limit protects the machine's memory and CPU.",
          )
        }}
      </p>
      <p v-if="nativeWarning" class="pop-note warn" data-native-warning>
        {{ t(nativeChatsWarningText(nativeWarning)) }}
      </p>
    </template>
    <template v-if="total || today">
      <h4 class="pop-row" data-tokens>
        <span>{{ t("Tokens") }}</span><b>{{ total ?? "—" }}</b>
      </h4>
      <p v-if="today" class="pop-note">{{ t("Today") }} {{ today }}</p>
      <p class="pop-note">
        {{ t("Reported tokens of workers and their reviewers across all tickets. + indicates incomplete data.") }}
      </p>
    </template>
    <RouterLink class="pop-more" to="/settings/preferences#super-agent" @click="emit('close')">
      {{ t("More options") }} <Icon name="chevron" :size="12" />
    </RouterLink>
  </div>
</template>

<style scoped>
.slots-popover {
  display: grid;
  gap: var(--space-2);
  padding: var(--space-3);
  border-radius: var(--radius-md);
  background: var(--surface);
  box-shadow: var(--shadow-md);
  color: var(--muted);
  font-size: var(--text-xs);
  line-height: 1.5;
}
.pop-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-2);
}
.pop-label {
  color: var(--ink);
  font-size: var(--text-sm);
}
h4 {
  margin: var(--space-1) 0 0;
  color: var(--ink-soft);
  font-size: var(--text-xs);
  font-weight: 600;
}
b {
  color: var(--ink-soft);
  font-weight: 500;
  font-variant-numeric: tabular-nums;
}
h4 b {
  font-weight: 600;
}
.pop-note {
  margin: 0;
}
.pop-note.warn,
.endpoint-state.warn,
b.warn {
  color: var(--warn-ink);
}
.pop-group {
  margin: 0;
  color: var(--faint);
  font-variant-numeric: tabular-nums;
}
.pop-row :deep(.slot-stepper button) {
  min-width: 28px;
  min-height: 26px;
}
.holder-list {
  display: grid;
  gap: 2px;
  margin: 0;
  padding: 0;
  list-style: none;
  max-height: 10rem;
  overflow: auto;
}
.holder-list li {
  display: flex;
  align-items: baseline;
  gap: var(--space-2);
  min-width: 0;
}
.holder-list li.slotless b {
  color: var(--faint);
}
.holder-title {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.holder-list small {
  flex: none;
}
.holder-list .holder-endpoint {
  max-width: 7rem;
  overflow: hidden;
  color: var(--faint);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.endpoint-list {
  display: grid;
  gap: 2px;
  margin: 0;
  padding: 0;
  list-style: none;
  max-height: 12rem;
  overflow: auto;
}
.endpoint-list li {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: 0 var(--space-2);
}
.endpoint-state {
  grid-column: 1 / -1;
  overflow-wrap: anywhere;
}
.endpoint-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.endpoint-list li.full b {
  color: var(--warn-ink);
}
.pop-more {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  justify-self: end;
  color: var(--muted);
  text-decoration: none;
}
.pop-more:hover {
  color: var(--ink);
}
@media (pointer: coarse), (max-width: 600px) {
  .pop-row :deep(.slot-stepper button) {
    min-width: 36px;
    min-height: 34px;
  }
}
</style>
