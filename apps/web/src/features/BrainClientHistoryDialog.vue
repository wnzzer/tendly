<script setup lang="ts">
/**
 * The record of a super agent's client moves (docs/super-agent.md): who asked,
 * from and to which client, on which endpoint, model and depth, when, and
 * whether the earlier conversation was carried.
 */
import { computed, onMounted, ref } from "vue";
import type { EndpointProfile, Session } from "@tendly/protocol";
import ModalDialog from "./ModalDialog.vue";
import { listBrainClientSwitches, since, type BrainClientSwitch } from "./orchestrator";
import { switchConfiguration, switchDirection } from "./brain-client-switch";
import { errorMessage } from "./api";
import { useI18n } from "../i18n";

const props = defineProps<{
  session: Session;
  profiles: readonly EndpointProfile[];
  /** What the brain list already carries, shown until the full record loads. */
  recent?: readonly BrainClientSwitch[];
}>();
const emit = defineEmits<{ close: [] }>();
const { t } = useI18n();
const switches = ref<BrainClientSwitch[]>([...(props.recent ?? [])]);
const loading = ref(true);
const error = ref("");

onMounted(async () => {
  try {
    switches.value = await listBrainClientSwitches(props.session.id);
  } catch (failure) {
    error.value = errorMessage(failure);
  } finally {
    loading.value = false;
  }
});
const rows = computed(() =>
  switches.value.map(record => ({
    record,
    direction: switchDirection(record, t),
    configuration: switchConfiguration(record, props.profiles, t),
    reason: record.reason ?? "",
    carried: record.carried,
  })),
);
</script>

<template>
  <ModalDialog :title="t('Client changes')" wide @close="emit('close')">
    <div class="client-history">
      <p v-if="loading" class="client-history-empty">{{ t("Loading…") }}</p>
      <p v-else-if="error" class="client-history-error" role="alert">{{ error }}</p>
      <p v-else-if="!rows.length" class="client-history-empty">
        {{ t("This super agent has not changed clients yet.") }}
      </p>
      <ul v-else>
        <li v-for="row in rows" :key="row.record.id">
          <div class="client-history-line">
            <strong>{{ row.direction }}</strong>
            <span class="client-history-when">{{ since(row.record.at) }}</span>
          </div>
          <div class="client-history-config">{{ row.configuration }}</div>
          <div class="client-history-meta">
            <span>{{ row.record.by === "person" ? t("By you") : t("By the super agent") }}</span>
            <span v-if="row.reason">· {{ row.reason }}</span>
            <span v-if="row.carried">· {{ t("Earlier conversation carried as text") }}</span>
          </div>
        </li>
      </ul>
    </div>
  </ModalDialog>
</template>

<style scoped>
.client-history ul {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.client-history li {
  border-bottom: 1px solid var(--line);
  padding-bottom: 10px;
  font-size: var(--text-sm);
}
.client-history li:last-child {
  border-bottom: none;
}
.client-history-line {
  display: flex;
  justify-content: space-between;
  gap: 12px;
}
.client-history-when,
.client-history-config,
.client-history-meta {
  color: var(--muted);
  font-size: var(--text-xs);
}
.client-history-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.client-history-empty {
  margin: 0;
  color: var(--muted);
  font-size: var(--text-sm);
}
.client-history-error {
  margin: 0;
  color: var(--danger-ink);
  font-size: var(--text-sm);
}
</style>
