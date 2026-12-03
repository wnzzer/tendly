<script setup lang="ts">
/**
 * The super agent's place at the top of the sidebar: a card with two levels
 * only, the super agent and its open requirements, with counts shown only
 * when there is something to count.
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { Workspace } from "@tendly/protocol";
import { knownBrains, refreshBrains, superAgentName, superAgentSessionIds } from "./orchestrator";
import { useI18n } from "../i18n";

const props = defineProps<{ workspaces: Workspace[] }>();
const emit = defineEmits<{
  /** `null`: set up a new one. */
  open: [brainId?: string | null, requirementId?: string];
  /** The sessions the workspace lists should leave out: the super agent's, unless shown. */
  hidden: [ids: string[]];
}>();
const { t } = useI18n();
const brains = knownBrains;
let timer: ReturnType<typeof setInterval> | undefined;
async function refresh() {
  try {
    await refreshBrains();
  } catch {
    // An older server has no super agent; the entry still opens its setup.
  }
}
onMounted(() => {
  void refresh();
  timer = setInterval(() => {
    if (document.visibilityState === "visible") void refresh();
  }, 5000);
});
onBeforeUnmount(() => clearInterval(timer));
defineExpose({ refresh });

const running = computed(() => brains.value.reduce((sum, brain) => sum + brain.running, 0));
const waiting = computed(() => brains.value.reduce((sum, brain) => sum + brain.waiting, 0));

// A session appears in one place: the super agent's under it, unless the
// person asks to see them in their workspaces too.
const SHOW_KEY = "tendly:super-agent-sessions";
const showSessions = ref(readShow());
function readShow() {
  try {
    return localStorage.getItem(SHOW_KEY) === "shown";
  } catch {
    return false;
  }
}
function toggleSessions() {
  showSessions.value = !showSessions.value;
  try {
    localStorage.setItem(SHOW_KEY, showSessions.value ? "shown" : "hidden");
  } catch {
    /* Still toggles for this window. */
  }
}
const owned = computed(() => superAgentSessionIds(brains.value));
watch([owned, showSessions], () => emit("hidden", showSessions.value ? [] : owned.value), { immediate: true });
const workspaceName = (id: string) => props.workspaces.find(workspace => workspace.id === id)?.name ?? "";
const nameOf = (brain: (typeof brains.value)[number]) =>
  superAgentName(brain.session, workspaceName(brain.session.workspace_id)) || t("Super agent");
</script>

<template>
  <nav class="sa" :aria-label="t('Super agent')">
    <button class="sa-h" @click="emit('open', brains[0]?.session.id)">
      <span class="sa-star">★</span><span class="sa-name">{{ t("Super agent") }}</span>
      <span v-if="running" class="badge run" :title="t('Running')"><i class="sa-dot-run" />{{ running }}</span>
      <span v-if="waiting" class="badge wait" :title="t('Waiting for you')"
        ><i class="sa-dot-wait" />{{ waiting }}</span
      >
    </button>
    <template v-for="brain in brains" :key="brain.session.id">
      <button v-if="brains.length > 1" class="sa-brain" @click="emit('open', brain.session.id)">
        <span class="sa-req-name">{{ nameOf(brain) }}</span>
        <span class="sa-counts"
          ><span v-if="brain.running" class="run">● {{ brain.running }}</span
          ><span v-if="brain.waiting" class="wait">◐ {{ brain.waiting }}</span></span
        >
      </button>
      <button
        v-for="requirement in brain.requirements"
        :key="requirement.id"
        :class="['sa-req', { draft: requirement.status === 'draft' }]"
        @click="emit('open', brain.session.id, requirement.id)"
      >
        <span class="sa-req-name"
          >{{ requirement.title }}<template v-if="requirement.status === 'draft'">（{{ t("Draft") }}）</template></span
        >
        <span
          v-if="requirement.status !== 'draft' && requirement.waiting"
          class="sa-dot"
          :title="t('Waiting for you')"
        />
        <span v-if="requirement.status === 'draft'" class="sa-mini" />
        <span v-else class="sa-pct">{{ Math.round(requirement.progress.estimate * 100) }}%</span>
      </button>
    </template>
    <div v-if="brains.length" class="sa-foot">
      <button v-if="owned.length" class="sa-toggle" role="switch" :aria-checked="showSessions" @click="toggleSessions">
        <span :class="['sa-switch', { on: showSessions }]" />{{ t("Show the super agent's sessions") }} ({{
          owned.length
        }})
      </button>
      <button class="sa-new" :title="t('New super agent')" @click="emit('open', null)">+ {{ t("New") }}</button>
    </div>
  </nav>
</template>

<style scoped>
.sa {
  display: flex;
  flex-direction: column;
  margin: 0 0 6px;
  padding: 0;
  border: 0;
  background: transparent;
}
.sa button {
  border: 0;
  background: transparent;
  color: inherit;
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.sa-foot {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 4px 8px 0;
}
.sa-new {
  flex: none;
  margin-left: auto;
  padding: 1px 6px;
  border-radius: var(--radius-sm);
  color: var(--muted) !important;
  font-size: var(--text-xs) !important;
}
.sa-new:hover {
  background: var(--fill) !important;
  color: var(--accent-ink) !important;
}
.sa-counts {
  display: flex;
  gap: 6px;
  margin-left: auto;
  font-size: var(--text-xs);
  font-weight: 600;
}
.sa-counts .run {
  color: var(--accent-ink);
}
.sa-counts .wait {
  color: var(--warn-ink);
}
.sa-h {
  display: flex;
  align-items: center;
  gap: 7px;
  min-height: 32px;
  padding: 6px 8px;
  border-radius: var(--radius-md);
  font-size: var(--text-md);
  font-weight: 600;
  color: var(--ink);
}
.sa-h:hover {
  background: var(--fill);
}
.sa-star {
  color: var(--accent);
}
.sa-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.badge {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: var(--text-xs);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}
.badge.run {
  color: var(--accent-ink);
}
.badge.wait {
  color: var(--warn-ink);
}
.sa-dot-run,
.sa-dot-wait {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex: none;
}
.sa-dot-run {
  background: var(--accent);
}
.sa-dot-wait {
  background: var(--warn);
}
.sa-brain,
.sa-req {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 4px 8px 4px 22px;
  border-radius: var(--radius-sm);
  color: var(--ink-soft) !important;
  font-size: var(--text-sm) !important;
  white-space: nowrap;
}
.sa-brain {
  padding-left: 14px;
  color: var(--ink) !important;
  font-weight: 600;
}
.sa-brain:hover,
.sa-req:hover {
  background: var(--accent-soft) !important;
  color: var(--accent-ink) !important;
}
.sa-req.draft {
  color: var(--faint) !important;
}
.sa-req-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.sa-dot {
  flex: none;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--warn);
}
.sa-pct {
  margin-left: auto;
  color: var(--muted);
  font-size: var(--text-xs);
}
.sa-mini {
  flex: none;
  width: 34px;
  height: 4px;
  margin-left: auto;
  border-radius: var(--radius-xs);
  background: var(--fill);
}
.sa-toggle {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  padding: 2px 0;
  color: var(--faint) !important;
  font-size: var(--text-xs) !important;
}
.sa-switch {
  position: relative;
  flex: none;
  width: 22px;
  height: 12px;
  border-radius: var(--radius-sm);
  background: var(--line);
}
.sa-switch::after {
  content: "";
  position: absolute;
  top: 2px;
  left: 2px;
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--on-accent);
  transition: left var(--duration-fast, 0.12s);
}
.sa-switch.on {
  background: var(--accent);
}
.sa-switch.on::after {
  left: 12px;
}
</style>
