<script setup lang="ts">
/**
 * The super agent's place at the top of the sidebar: two levels only, the
 * super agent and its open requirements, with counts shown only when there
 * is something to count.
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { Workspace } from "@tendly/protocol";
import Icon from "./Icon.vue";
import { listBrains, superAgentSessionIds, type BrainSummary } from "./orchestrator";
import { useI18n } from "../i18n";

const props = defineProps<{ workspaces: Workspace[]; current?: boolean }>();
const emit = defineEmits<{
  open: [brainId?: string, requirementId?: string];
  /** The sessions the workspace lists should leave out: the super agent's, unless shown. */
  hidden: [ids: string[]];
}>();
const { t } = useI18n();
const brains = ref<BrainSummary[]>([]);
let timer: ReturnType<typeof setInterval> | undefined;
async function refresh() {
  try {
    brains.value = await listBrains();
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
</script>

<template>
  <nav class="super-agent-nav" :aria-label="t('Super agent')">
    <button :class="['nav-item', 'super-agent-entry', { current }]" @click="emit('open', brains[0]?.session.id)">
      <Icon name="spark" :size="16" /><span>{{ t("Super agent") }}</span>
      <small v-if="running" class="super-count running" :title="t('Running')">● {{ running }}</small>
      <small v-if="waiting" class="super-count waiting" :title="t('Waiting for you')">◐ {{ waiting }}</small>
    </button>
    <button v-if="owned.length" class="super-agent-toggle" :aria-pressed="showSessions" @click="toggleSessions">
      {{ showSessions ? t("Hide its sessions in workspaces") : t("Show its sessions in workspaces") }}
    </button>
    <template v-for="brain in brains" :key="brain.session.id">
      <button v-if="brains.length > 1" class="super-agent-brain" @click="emit('open', brain.session.id)">
        {{ workspaceName(brain.session.workspace_id) || brain.session.title }}
      </button>
      <button
        v-for="requirement in brain.requirements"
        :key="requirement.id"
        class="super-agent-requirement"
        @click="emit('open', brain.session.id, requirement.id)"
      >
        <span class="requirement-name">{{ requirement.title }}</span>
        <small v-if="requirement.status === 'draft'">{{ t("Draft") }}</small>
        <small v-else>{{ requirement.progress.delivered }}/{{ requirement.progress.tickets }}</small>
      </button>
    </template>
  </nav>
</template>

<style scoped>
.super-agent-nav {
  display: flex;
  flex-direction: column;
  padding: 0 8px 6px;
  border-bottom: 1px solid var(--line);
  margin-bottom: 6px;
}
.super-agent-entry {
  display: flex;
  align-items: center;
  gap: 8px;
}
.super-agent-entry > span {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
  text-align: left;
}
.super-count {
  font-size: var(--text-xs);
}
.super-count.running {
  color: var(--accent-ink);
}
.super-count.waiting {
  color: var(--warn-ink);
}
.super-agent-toggle {
  order: 99;
  align-self: flex-start;
  margin: 2px 0 0 24px;
  padding: 0;
  border: 0;
  background: transparent;
  color: var(--faint);
  font: inherit;
  font-size: var(--text-xs);
  cursor: pointer;
}
.super-agent-toggle:hover {
  color: var(--ink-soft);
}
.super-agent-brain,
.super-agent-requirement {
  display: flex;
  align-items: center;
  gap: 6px;
  min-height: 24px;
  padding: 0 8px 0 32px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--ink-soft);
  font: inherit;
  font-size: var(--text-sm);
  text-align: left;
  cursor: pointer;
}
.super-agent-brain {
  padding-left: 24px;
  color: var(--ink);
}
.super-agent-brain:hover,
.super-agent-requirement:hover {
  background: var(--fill);
}
.requirement-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.super-agent-requirement small {
  flex: none;
  color: var(--faint);
  font-size: var(--text-xs);
}
</style>
