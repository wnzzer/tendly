<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "../i18n";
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
  <button
    v-if="actions && (!force || forceOffered(ticket))"
    type="button"
    :class="['small-button', { primary: !force }]"
    :aria-busy="pending ? true : undefined"
    :disabled="disabled || !!pending || (!force && ticket.review_report_confirmed && !!reviewInProgress(ticket))"
    @click="emit('accept')"
  >
    {{
      t(
        pending ??
          (force
            ? "Accept anyway"
            : reviewInProgress(ticket)
              ? ticket.review_report_confirmed
                ? "Accepted · waiting for review"
                : "Deliver after review passes"
              : "Accept"),
      )
    }}
  </button>
</template>
