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

const { t } = useI18n();
const items = ref<DiskArtifact[]>();
const unmanaged = ref<string[]>([]);
const confirming = ref(false);
const busy = ref(false);
const status = ref("");
const error = ref("");
const recoverable = computed(() => items.value?.reduce((total, item) => total + item.bytes, 0));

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
  <details @toggle="($event.target as HTMLDetailsElement).open && load()">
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
        class="disk-minimum"
        type="number"
        min="0"
        max="1000000"
        step="1"
        :value="schedulerSettings.disk_min_free_gib ?? 20"
        :disabled="!schedulerReady || schedulerSaving"
        @change="saveMinimum"
      />
    </label>
    <div v-for="reading in schedulerSettings.disk_readings" :key="reading.path" class="preference-row disk-reading">
      <span :title="reading.path">{{ reading.path }}</span>
      <strong :class="{ low: reading.low }">{{
        reading.available_bytes === null
          ? t("Free space unavailable")
          : t("{bytes} free", { bytes: formatBytes(reading.available_bytes) })
      }}</strong>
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
    <div v-if="confirming" class="disk-preview">
      <strong>{{ t("Directories to reclaim") }}</strong>
      <ul>
        <li v-for="item in items" :key="item.id">
          <span>{{ item.path }}</span> · {{ formatBytes(item.bytes) }}
        </li>
      </ul>
      <button type="button" class="small-button danger" :disabled="busy" @click="confirm">
        {{ t("Confirm reclaim") }}
      </button>
      <button type="button" class="small-button" :disabled="busy" @click="confirming = false">
        {{ t("Cancel") }}
      </button>
    </div>
    <div v-if="unmanaged.length" class="disk-preview">
      <strong>{{ t("Not managed by Tendly") }}</strong>
      <small>{{ t("Tendly never removes these. Clean them up yourself if they are no longer used.") }}</small>
      <ul>
        <li v-for="path in unmanaged" :key="path">{{ path }}</li>
      </ul>
    </div>
    <p v-if="error" class="disk-preview low" role="alert">{{ error }}</p>
    <p v-else-if="status" class="disk-preview" role="status">{{ status }}</p>
  </details>
</template>

<style scoped>
.disk-minimum {
  width: 7em;
}
.disk-reading span,
.disk-preview li {
  overflow-wrap: anywhere;
}
.disk-reading strong {
  flex: none;
}
.disk-preview {
  padding: var(--space-2) var(--space-3);
}
.disk-preview small {
  display: block;
  color: var(--muted);
}
.disk-preview button + button {
  margin-inline-start: var(--space-2);
}
.low {
  color: var(--warn-ink);
}
</style>
