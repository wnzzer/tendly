<script setup lang="ts">
import { computed } from "vue";
import type { Session } from "@tendly/protocol";
import { useI18n } from "../i18n";
import { ticketMarks } from "./orchestrator";
import { sessionBadge, unmarkedLabel } from "./session-badge";
import StatusBadge from "./StatusBadge.vue";

/** A session's mark, by the one rule (`session-badge.ts`), wherever the session is shown; when it has none, nothing, or with `worded` the state in a word. */
const props = defineProps<{ session: Session; inline?: boolean; worded?: boolean }>();
const { t } = useI18n();
const role = computed(() => ticketMarks.value.get(props.session.id)?.role);
const badge = computed(() => sessionBadge(props.session, role.value));
const word = computed(() => (props.worded ? unmarkedLabel(props.session, role.value) : undefined));
</script>

<template>
  <StatusBadge v-if="badge" :kind="badge.kind" :live="badge.live" :inline="inline" :label="t(badge.labelKey)" /><small
    v-else-if="word"
    class="session-state-word"
    >{{ t(word) }}</small
  >
</template>

<style scoped>
.session-state-word {
  flex: none;
  color: var(--muted);
  font-size: var(--text-sm);
  font-weight: 400;
  white-space: nowrap;
}
</style>
