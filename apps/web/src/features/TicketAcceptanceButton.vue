<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "../i18n";
import { ticketAcceptanceActions, type Ticket } from "./orchestrator";

const props = defineProps<{ ticket: Ticket; disabled: boolean; force?: boolean }>();
const emit = defineEmits<{ accept: [] }>();
const { t } = useI18n();
const actions = computed(() => ticketAcceptanceActions(props.ticket));
</script>

<template>
  <button
    v-if="actions && (!force || actions.force)"
    type="button"
    :class="['small-button', { primary: !force }]"
    :disabled="disabled"
    @click="emit('accept')"
  >
    {{ t(force ? "Accept anyway" : "Accept") }}
  </button>
</template>
