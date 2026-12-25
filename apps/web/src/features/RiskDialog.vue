<script setup lang="ts">
import { computed, ref } from "vue";
import ActionButton from "./ActionButton.vue";
import { useI18n } from "../i18n";
import { useModalDialog } from "./modal-layer";
import { RISK_REASON_LIMIT, RISK_TIERS, RISK_TIER_LABEL, riskLowering, type RiskTier } from "./orchestrator";

const props = defineProps<{
  title: string;
  subject: string;
  current?: RiskTier;
  emergency?: boolean;
  /** The submit button's English label, when not an override or a tier change. */
  submitLabel?: string;
  /** One sentence on what submitting does. */
  note?: string;
  busy: boolean;
  error?: string;
}>();
const emit = defineEmits<{ close: []; submit: [reason: string, tier?: RiskTier] }>();
const { t } = useI18n();
const dialog = ref<HTMLDialogElement>();
const tier = ref(props.current);
const reason = ref("");
const confirming = ref(false);
const requiresReason = computed(() => !tier.value || riskLowering(props.current, tier.value));
const valid = computed(
  () => (!requiresReason.value || !!reason.value.trim()) && (!tier.value || tier.value !== props.current),
);
useModalDialog(dialog);
/** Even while its request is on its way: that goes on, and shows with its ticket. */
function close() {
  emit("close");
}
function submit() {
  if (!valid.value || props.busy) return;
  if (props.emergency && !confirming.value) confirming.value = true;
  else emit("submit", reason.value.trim(), tier.value);
}
</script>

<template>
  <Teleport to="body">
    <dialog ref="dialog" class="risk-dialog" :aria-label="title" @cancel.prevent="close">
      <form @submit.prevent="submit">
        <h2>{{ title }}</h2>
        <p>{{ subject }}</p>
        <p v-if="note" class="risk-note">{{ note }}</p>
        <label v-if="current">
          {{ t("Risk tier") }}
          <select v-model="tier" :disabled="busy" autofocus>
            <option v-for="level in RISK_TIERS" :key="level" :value="level">
              {{ level }} · {{ t(RISK_TIER_LABEL[level]) }}
            </option>
          </select>
        </label>
        <label v-if="!confirming">
          {{ t(requiresReason ? "Reason (required)" : "Reason (optional)") }}
          <textarea
            v-model="reason"
            :required="requiresReason"
            :maxlength="RISK_REASON_LIMIT"
            :disabled="busy"
            rows="3"
          />
        </label>
        <template v-else>
          <p>{{ reason }}</p>
          <p>{{ t("Release these tickets with acceptance conditions still unmet?") }}</p>
        </template>
        <p v-if="error" role="alert">{{ error }}</p>
        <footer>
          <button type="button" class="small-button" @click="close">{{ t("Cancel") }}</button>
          <ActionButton type="submit" class="small-button primary" :busy="busy" :disabled="!valid">
            {{
              t(
                current
                  ? "Save"
                  : submitLabel
                    ? submitLabel
                    : emergency
                      ? confirming
                        ? "Confirm emergency release"
                        : "Continue"
                      : "Accept anyway",
              )
            }}
          </ActionButton>
        </footer>
      </form>
    </dialog>
  </Teleport>
</template>

<style scoped>
.risk-dialog {
  width: min(420px, calc(100% - 32px));
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  padding: var(--space-4);
  color: var(--ink);
  background: var(--surface);
}
.risk-dialog::backdrop {
  background: rgb(0 0 0 / 30%);
}
form,
label {
  display: grid;
  gap: var(--space-2);
}
h2,
p {
  margin: 0;
  overflow-wrap: anywhere;
}
select,
textarea {
  width: 100%;
  color: inherit;
  background: var(--surface);
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  padding: var(--space-2);
}
.risk-note {
  color: var(--ink-soft);
  font-size: var(--text-xs);
}
footer {
  display: flex;
  justify-content: flex-end;
  gap: var(--space-2);
}
</style>
