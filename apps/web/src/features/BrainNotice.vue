<script setup lang="ts">
/**
 * The notice for a super agent whose client keeps its own tools
 * (brain-notice.ts): its permission risk and what to expect of it, in one
 * panel, which "Got it" folds to a marker that stays. `layout` picks which
 * of the two this instance draws, so a pane can put the marker in its header
 * and the panel below it; both follow the same state.
 */
import { computed, ref, watch } from "vue";
import type { ProviderKind } from "@tendly/protocol";
import Icon from "./Icon.vue";
import { providerLabel } from "./clients";
import { useI18n } from "../i18n";
import {
  brainExposure,
  expectationLines,
  noticeOpen,
  riskLines,
  setNoticeOpen,
  type BrainExposure,
} from "./brain-notice";

// A class from the pane places the panel; the marker sits wherever it is put.
defineOptions({ inheritAttrs: false });
const props = withDefaults(
  defineProps<{
    provider: ProviderKind;
    /** The endpoint a new super agent would use, or the running brain's session. */
    endpointId?: string;
    sessionId?: string;
    /** Whose notice this is: a running brain's id, or the new super agent form. */
    noticeKey: string;
    /** Whether "Got it" is remembered across reloads (a running brain's is). */
    persist?: boolean;
    layout?: "panel" | "marker" | "both";
  }>(),
  { endpointId: undefined, sessionId: undefined, persist: false, layout: "both" },
);
const { t } = useI18n();
const client = computed(() => providerLabel(props.provider));
const open = computed(() => noticeOpen(props.noticeKey, props.persist).value);
const toggle = (value: boolean) => setNoticeOpen(props.noticeKey, props.persist, value);

/** `undefined` while it is read; `null` where nothing could be. */
const exposure = ref<BrainExposure | null | undefined>(undefined);
let asked = 0;
watch(
  () => [open.value, props.layout, props.provider, props.endpointId, props.sessionId] as const,
  async ([isOpen, layout]) => {
    if (!isOpen || layout === "marker") return;
    const mine = ++asked;
    exposure.value = undefined;
    // No endpoint chosen yet: the general warning, with no claim about what was read.
    if (!props.sessionId && !props.endpointId) return;
    try {
      const reply = await brainExposure({
        provider: props.provider,
        endpointId: props.endpointId,
        sessionId: props.sessionId,
      });
      if (mine === asked) exposure.value = reply.exposure;
    } catch {
      if (mine === asked) exposure.value = null;
    }
  },
  { immediate: true },
);
const risks = computed(() => riskLines(exposure.value));
const expectations = expectationLines();
</script>

<template>
  <button
    v-if="layout !== 'panel'"
    type="button"
    class="bn-marker"
    :aria-expanded="open"
    :title="t('{client} as the super agent: its tools are declined, not removed. Show the notice.', { client })"
    @click="toggle(!open)"
  >
    <Icon name="shield" :size="12" />{{ t("Limited tool gate") }}
  </button>
  <section
    v-if="open && layout !== 'marker'"
    v-bind="$attrs"
    class="bn"
    role="note"
    :aria-label="t('{client} as the super agent', { client })"
  >
    <header class="bn-head">
      <Icon name="info" :size="14" />
      <b>{{ t("{client} as the super agent", { client }) }}</b>
    </header>
    <div class="bn-block">
      <h4>{{ t("Permission risk") }}</h4>
      <ul>
        <li v-for="line in risks" :key="line.text">{{ t(line.text, line.values) }}</li>
      </ul>
    </div>
    <div class="bn-block">
      <h4>{{ t("What to expect") }}</h4>
      <ul>
        <li v-for="line in expectations" :key="line.text">{{ t(line.text, line.values) }}</li>
      </ul>
    </div>
    <div class="bn-foot">
      <button type="button" class="bn-ok" @click="toggle(false)">{{ t("Got it") }}</button>
    </div>
  </section>
</template>

<style scoped>
.bn-marker {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 4px;
  padding: 1px 8px;
  border: 1px solid var(--warn-line);
  border-radius: var(--radius-full);
  background: var(--warn-soft);
  color: var(--warn-ink);
  font: inherit;
  font-size: var(--text-xs);
  line-height: 18px;
  white-space: nowrap;
  cursor: pointer;
}
.bn-marker:hover {
  border-color: var(--warn);
}
.bn {
  display: grid;
  gap: 8px;
  padding: 10px 12px;
  border: 1px solid var(--warn-line);
  border-radius: var(--radius-md);
  background: var(--warn-soft);
  color: var(--ink);
  font-size: var(--text-xs);
  line-height: 1.5;
  text-align: left;
}
.bn-head {
  display: flex;
  align-items: center;
  gap: 6px;
  color: var(--warn-ink);
  font-size: var(--text-sm);
}
.bn-block h4 {
  margin: 0 0 2px;
  color: var(--warn-ink);
  font-size: var(--text-xs);
  font-weight: 600;
}
.bn-block ul {
  display: grid;
  gap: 2px;
  margin: 0;
  padding-left: 16px;
}
.bn-foot {
  display: flex;
  justify-content: flex-end;
}
.bn-ok {
  padding: 2px 10px;
  border: 1px solid var(--warn-line);
  border-radius: var(--radius-sm);
  background: var(--elevated);
  color: var(--ink);
  font: inherit;
  font-size: var(--text-xs);
  cursor: pointer;
}
.bn-ok:hover {
  border-color: var(--warn);
}
</style>
