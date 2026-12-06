<script setup lang="ts">
import { computed, ref } from "vue";
import { useI18n } from "../i18n";
import { errorMessage } from "./api";
import Icon from "./Icon.vue";
import {
  previewDiskReclaim,
  reclaimDisk,
  refreshSchedulerSettings,
  schedulerReady,
  schedulerSaving,
  schedulerSettings,
  updateSchedulerSettings,
  type DiskArtifact,
  unmanagedDisk,
} from "./orchestrator";
import { formatBytes } from "./system-format";
import { groupUnmanaged, UNMANAGED_SHOWN } from "./disk-unmanaged";

const { t } = useI18n();
const items = ref<DiskArtifact[]>();
const unmanaged = ref<string[]>([]);
const confirming = ref(false);
const busy = ref(false);
const status = ref("");
const error = ref("");
const recoverable = computed(() => items.value?.reduce((total, item) => total + item.bytes, 0));
/** What Tendly leaves alone: leftovers that share a parent are one entry, and only the first few show. */
const entries = computed(() => groupUnmanaged(unmanaged.value));
const showAll = ref(false);
const shown = computed(() => (showAll.value ? entries.value : entries.value.slice(0, UNMANAGED_SHOWN)));

async function load(preview = false) {
  if (busy.value) return;
  busy.value = true;
  error.value = "";
  status.value = "";
  confirming.value = false;
  try {
    [items.value, unmanaged.value] = await Promise.all([previewDiskReclaim(), unmanagedDisk()]);
    confirming.value = preview && items.value.length > 0;
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = false;
  }
}

async function confirm() {
  if (!items.value?.length || busy.value) return;
  busy.value = true;
  error.value = "";
  const planned = items.value;
  try {
    const removed = await reclaimDisk(planned.map(item => item.id));
    const ids = new Set(removed.map(item => item.id));
    const bytes = removed.reduce((total, item) => total + item.bytes, 0);
    status.value = t("Reclaimed {count} of {planned} directories ({bytes})", {
      count: removed.length,
      planned: planned.length,
      bytes: formatBytes(bytes),
    });
    confirming.value = false;
    items.value = planned.filter(item => !ids.has(item.id));
    await refreshSchedulerSettings();
    items.value = await previewDiskReclaim();
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = false;
  }
}

async function saveMinimum(event: Event) {
  const input = event.target as HTMLInputElement;
  const value = input.valueAsNumber;
  input.value = String(schedulerSettings.value.disk_min_free_gib ?? 20);
  if (!Number.isInteger(value) || value < 0 || value > 1_000_000) return;
  error.value = "";
  try {
    await updateSchedulerSettings(() => ({ disk_min_free_gib: value }));
    await refreshSchedulerSettings();
  } catch (cause) {
    error.value = errorMessage(cause);
  }
}
</script>

<template>
  <!-- Its rows are the panel's own (preference-rows.css); what is a list rather than a control is a block under them. -->
  <details class="disk-settings" @toggle="($event.target as HTMLDetailsElement).open && load()">
    <summary class="preference-row">
      <span
        ><strong>{{ t("Disk space") }}</strong></span
      >
      <Icon name="chevron" :size="14" />
    </summary>
    <label class="preference-row">
      <span>
        <strong>{{ t("Minimum free space (GiB)") }}</strong>
        <small>{{ t("New workers wait below this limit. Set to 0 to turn off the disk gate.") }}</small>
      </span>
      <input
        type="number"
        min="0"
        max="1000000"
        step="1"
        :value="schedulerSettings.disk_min_free_gib ?? 20"
        :disabled="!schedulerReady || schedulerSaving"
        @change="saveMinimum"
      />
    </label>
    <div v-if="schedulerSettings.disk_readings?.length" class="preference-row disk-block" data-disk-readings>
      <ul class="disk-list">
        <li v-for="reading in schedulerSettings.disk_readings" :key="reading.path" class="disk-reading">
          <span class="disk-path" :title="reading.path">{{ reading.path }}</span>
          <span :class="['disk-figure', { low: reading.low }]">{{
            reading.available_bytes === null
              ? t("Free space unavailable")
              : t("{bytes} free", { bytes: formatBytes(reading.available_bytes) })
          }}</span>
        </li>
      </ul>
    </div>
    <div class="preference-row">
      <span>
        <strong>{{ t("Reclaimable Tendly artifacts") }}</strong>
        <small>{{ recoverable === undefined ? "—" : formatBytes(recoverable) }}</small>
      </span>
      <button type="button" class="small-button" :disabled="busy || confirming" @click="load(true)">
        {{ t("Reclaim now") }}
      </button>
    </div>
    <div v-if="confirming" class="preference-row disk-block disk-preview">
      <strong>{{ t("Directories to reclaim") }}</strong>
      <ul class="disk-list">
        <li v-for="item in items" :key="item.id">
          <span class="disk-path" :title="item.path">{{ item.path }}</span>
          <span class="disk-figure">{{ formatBytes(item.bytes) }}</span>
        </li>
      </ul>
      <div class="disk-actions">
        <button type="button" class="small-button danger" :disabled="busy" @click="confirm">
          {{ t("Confirm reclaim") }}
        </button>
        <button type="button" class="small-button" :disabled="busy" @click="confirming = false">
          {{ t("Cancel") }}
        </button>
      </div>
    </div>
    <div v-if="entries.length" class="preference-row disk-block disk-preview" data-disk-unmanaged>
      <strong>{{ t("Not managed by Tendly") }}</strong>
      <small>{{ t("Tendly never removes these. Clean them up yourself if they are no longer used.") }}</small>
      <ul class="disk-list">
        <li v-for="entry in shown" :key="entry.path">
          <span v-if="!entry.names.length" class="disk-path" :title="entry.path">{{ entry.path }}</span>
          <details v-else class="disk-group">
            <summary>
              <span class="disk-path" :title="entry.path">{{ entry.path }}</span>
              <span class="disk-figure">{{ t("{count} directories", { count: entry.names.length }) }}</span>
              <Icon name="chevron" :size="12" />
            </summary>
            <ul class="disk-names">
              <li v-for="name in entry.names" :key="name">{{ name }}</li>
            </ul>
          </details>
        </li>
      </ul>
      <button
        v-if="entries.length > UNMANAGED_SHOWN"
        type="button"
        class="text-button"
        :aria-expanded="showAll"
        @click="showAll = !showAll"
      >
        {{ showAll ? t("Collapse") : t("Show all {count}", { count: entries.length }) }}
      </button>
    </div>
    <p v-if="error" class="disk-status low" role="alert">{{ error }}</p>
    <p v-else-if="status" class="disk-status" role="status">{{ status }}</p>
  </details>
</template>

<style scoped>
/* A block of the section that is a list, not a label beside a control: the row's rule and padding, stacked. */
.disk-block {
  display: block;
}
.disk-list {
  display: grid;
  gap: 2px;
  margin: 0;
  padding: 0;
  list-style: none;
  color: var(--ink-soft);
  font-size: var(--text-xs);
  line-height: 1.6;
}
.disk-block > :is(strong, small) + .disk-list {
  margin-top: var(--space-1);
}
.disk-list > li,
.disk-group summary {
  display: flex;
  align-items: baseline;
  gap: var(--space-3);
  min-width: 0;
}
.disk-path {
  flex: 1;
  min-width: 0;
  font-family: var(--mono);
  overflow-wrap: anywhere;
}
/* How much, or how many: kept whole at the row's end, and warm only when space is short. */
.disk-figure {
  flex: none;
  color: var(--muted);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.low {
  color: var(--warn-ink);
}
.disk-actions {
  display: flex;
  gap: var(--space-2);
  margin-top: var(--space-2);
}
/* Leftovers that share a parent: one line that opens onto their names. */
.disk-group {
  flex: 1;
  min-width: 0;
}
.disk-group summary {
  align-items: center;
  list-style: none;
  cursor: pointer;
}
.disk-group summary::-webkit-details-marker {
  display: none;
}
.disk-group summary > svg {
  flex: none;
  color: var(--faint);
}
.disk-group[open] summary > svg {
  transform: rotate(90deg);
}
.disk-names {
  max-height: 11.5em;
  margin: 2px 0 var(--space-1);
  padding: 0 0 0 var(--space-3);
  overflow: auto;
  border-left: 1px solid var(--border);
  color: var(--muted);
  font-family: var(--mono);
  list-style: none;
  overflow-wrap: anywhere;
}
.disk-block > .text-button {
  margin-top: var(--space-1);
}
.disk-status {
  margin: 0;
  padding: var(--space-2) 0;
  border-top: 1px solid var(--border);
  color: var(--muted);
  font-size: var(--text-xs);
  line-height: 1.5;
}
.disk-status.low {
  color: var(--warn-ink);
}
</style>
