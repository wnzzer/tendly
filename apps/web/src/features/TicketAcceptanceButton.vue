<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "../i18n";
import ActionButton from "./ActionButton.vue";
import { forceOffered, reviewInProgress, ticketAcceptanceActions, type Ticket } from "./orchestrator";

const props = defineProps<{
  ticket: Ticket;
  disabled: boolean;
  force?: boolean;
  /** What is on its way for this ticket: said in place of the button's own words. */
  pending?: string;
}>();
const emit = defineEmits<{ accept: [] }>();
const { t } = useI18n();
const actions = computed(() => ticketAcceptanceActions(props.ticket));
</script>

<template>
  <ActionButton
    v-if="actions && (!force || forceOffered(ticket))"
    :class="['small-button', { primary: !force }]"
    :busy="!!pending"
    :busy-label="pending && t(pending)"
    :disabled="disabled || (!force && ticket.review_report_confirmed && !!reviewInProgress(ticket))"
    @click="emit('accept')"
  >
    {{
      t(
        force
          ? "Accept anyway"
          : reviewInProgress(ticket)
            ? ticket.review_report_confirmed
              ? "Accepted · waiting for review"
              : "Deliver after review passes"
            : "Accept",
      )
    }}
  </ActionButton>
</template>
