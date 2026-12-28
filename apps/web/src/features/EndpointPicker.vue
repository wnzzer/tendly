<script setup lang="ts">
/**
 * The one way to choose an endpoint for a new session or super agent. There
 * is no default endpoint: every row is an explicit choice. A usable endpoint
 * shows what is left on it (balance or allowance); one that cannot start a
 * session is greyed out with why, and cannot be picked. Those are folded into
 * one line, so they do not outweigh the ones that work. With no usable
 * endpoint at all, they are listed and the endpoint settings pointed to.
 */
import { serverText } from "./server-text";
import { computed } from "vue";
import type { EndpointProfile } from "@tendly/protocol";
import BalanceBadge from "./BalanceBadge.vue";
import Icon from "./Icon.vue";
import type { QuotaReserve } from "./orchestrator";
import { profileUsable, unusableReason } from "./profile-preferences";
import { useI18n } from "../i18n";

const props = defineProps<{
  /** This client's endpoints. */
  profiles: EndpointProfile[];
  /** The chosen endpoint id, or a placeholder for none yet. */
  modelValue: string;
  disabled?: boolean;
  /** The client, for the no-endpoint notice. */
  client: string;
  /** The paired machine these are on: they are set up there, not here. */
  machine?: string;
}>();
const emit = defineEmits<{ "update:modelValue": [id: string]; manage: [] }>();
const { t } = useI18n();

const usable = computed(() => props.profiles.filter(profileUsable));
const unusable = computed(() => props.profiles.filter(profile => !profileUsable(profile)));
/** The rows to pick from, then the ones that cannot be: folded away while anything else is on offer. */
const groups = computed(() =>
  [
    { key: "usable", profiles: usable.value, folded: false },
    { key: "unusable", profiles: unusable.value, folded: usable.value.length > 0 },
  ].filter(group => group.profiles.length),
);
/** "3 unavailable", with the reason when they all share it. */
const foldedLabel = computed(() => {
  const count = t("{count} unavailable", { count: unusable.value.length });
  const reasons = new Set(unusable.value.map(note));
  return reasons.size === 1 ? `${count} · ${[...reasons][0]}` : count;
});
function note(profile: EndpointProfile): string {
  if (!profileUsable(profile)) return t(unusableReason(profile));
  const reserve = (profile as EndpointProfile & { quota_reserve?: QuotaReserve }).quota_reserve;
  if (reserve?.message) return reserve.message;
  if (profile.native_config) return t("Host configuration · shared sign-in");
  return [profile.endpoint_url || t("Official endpoint"), profile.model || t("default model")].join(" · ");
}
</script>

<template>
  <div class="endpoint-picker">
    <div v-if="!usable.length" class="inline-notice endpoint-picker-none">
      <span v-if="machine">{{
        t(
          "{provider} has no endpoint that can be used on {machine}. Set one up there, in Settings → Endpoint profiles.",
          {
            provider: client,
            machine,
          },
        )
      }}</span>
      <span v-else>{{
        t(
          profiles.length
            ? "None of {provider}'s endpoints can be used now. Fix one, or add another, in Endpoint profiles."
            : "{provider} has no configuration yet. Link the account already signed in on this host, or add an endpoint, in Endpoint profiles.",
          { provider: client },
        )
      }}</span><button v-if="!machine" type="button" class="text-button" :disabled="disabled" @click="emit('manage')">
        {{ t("Open endpoint profiles") }}
      </button>
    </div>
    <component
      :is="group.folded ? 'details' : 'div'"
      v-for="group in groups"
      :key="group.key"
      :class="{ 'endpoint-picker-fold': group.folded }"
    >
      <summary v-if="group.folded">
        <Icon name="chevron" :size="12" class="endpoint-picker-caret" /><span>{{ foldedLabel }}</span>
      </summary>
      <div class="endpoint-picker-list" role="radiogroup" :aria-label="t('Endpoint profile')">
        <label
          v-for="profile in group.profiles"
          :key="profile.id"
          :class="{ selected: modelValue === profile.id, unusable: !profileUsable(profile) }"
          :title="serverText(profile.reason_text, t) || undefined"
          ><input
            type="radio"
            :value="profile.id"
            :checked="modelValue === profile.id"
            :disabled="disabled || !profileUsable(profile)"
            @change="emit('update:modelValue', profile.id)" /><span class="endpoint-picker-text"
            ><strong>{{ profile.name }}</strong
            ><small>{{ note(profile) }}</small></span
          ><BalanceBadge v-if="profileUsable(profile)" :profile-id="profile.id" compact
        /></label>
      </div>
    </component>
    <p v-if="usable.length && !profiles.some(p => p.id === modelValue)" class="endpoint-picker-hint">
      {{
        t(
          machine
            ? "Choose an endpoint"
            : "Choose an endpoint. There is no default; the one you used last is chosen next time.",
        )
      }}
    </p>
  </div>
</template>

<style scoped>
.endpoint-picker {
  display: grid;
  gap: 6px;
}
.endpoint-picker-list {
  display: grid;
  gap: 2px;
  max-height: 260px;
  overflow-y: auto;
  padding: 3px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--surface);
}
.endpoint-picker-list label {
  display: flex;
  flex-direction: row;
  align-items: center;
  font-weight: 400;
  gap: 10px;
  min-height: 40px;
  padding: 6px 10px;
  border-radius: var(--radius-sm);
  color: var(--ink-soft);
  cursor: pointer;
}
.endpoint-picker-list label:hover:not(.unusable) {
  background: var(--fill);
}
.endpoint-picker-list label.selected {
  background: var(--selected);
  color: var(--accent-ink);
}
.endpoint-picker-list label.unusable {
  cursor: not-allowed;
}
.endpoint-picker-list label.unusable :is(input, strong) {
  opacity: 0.55;
}
.endpoint-picker-list input {
  width: auto;
  min-height: 0;
  margin: 0;
  padding: 0;
  flex: none;
}
.endpoint-picker-text {
  display: grid;
  min-width: 0;
  flex: 1;
}
.endpoint-picker-text strong {
  overflow: hidden;
  font-size: var(--text-sm);
  font-weight: 600;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.endpoint-picker-text small {
  overflow: hidden;
  font-size: var(--text-xs);
  color: var(--muted);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.endpoint-picker-fold > summary {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px;
  border-radius: var(--radius-sm);
  list-style: none;
  font-size: var(--text-xs);
  font-weight: 400;
  color: var(--muted);
  cursor: pointer;
}
.endpoint-picker-fold > summary::-webkit-details-marker {
  display: none;
}
.endpoint-picker-fold > summary:hover {
  color: var(--ink-soft);
}
.endpoint-picker-fold > summary:focus-visible {
  outline: 2px solid var(--focus);
}
.endpoint-picker-fold > summary > span {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.endpoint-picker-fold[open] > summary {
  margin-bottom: 4px;
}
.endpoint-picker-caret {
  flex: none;
  transition: transform var(--duration-fast, 0.12s);
}
.endpoint-picker-fold[open] .endpoint-picker-caret {
  transform: rotate(90deg);
}
@media (pointer: coarse) {
  .endpoint-picker-fold > summary {
    min-height: 40px;
  }
}
.endpoint-picker-hint {
  margin: 0;
  font-size: var(--text-xs);
  font-weight: 400;
  color: var(--muted);
}
.endpoint-picker-none {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}
</style>
