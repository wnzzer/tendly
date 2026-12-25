<script setup lang="ts">
import { computed } from "vue";
import type { Session } from "@tendly/protocol";
import { useI18n } from "../i18n";
import { ticketMarks } from "./orchestrator";
import { sessionBadge } from "./session-badge";
import StatusBadge from "./StatusBadge.vue";

/** A session's mark, by the one rule (`session-badge.ts`), wherever the session is shown; nothing when it has none. */
const props = defineProps<{ session: Session; inline?: boolean }>();
const { t } = useI18n();
const badge = computed(() => sessionBadge(props.session, ticketMarks.value.get(props.session.id)?.role));
</script>

<template>
  <StatusBadge v-if="badge" :kind="badge.kind" :live="badge.live" :inline="inline" :label="t(badge.labelKey)" />
</template>
