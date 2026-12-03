<script setup lang="ts">
/**
 * The super agent's place at the top of the sidebar: an entry with how many
 * of its tickets run and how many wait for the person, and a row per super
 * agent when there is more than one. Requirements and their progress are not
 * listed here: the super agent's ticket drawer shows them, once. Showing its
 * sessions in their workspaces and starting another super agent are rarely
 * needed, so they wait behind the row's "⋯".
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import Icon from "./Icon.vue";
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
// The row's "⋯": closes on a pointer outside it or Escape.
const menuOpen = ref(false);
const menuRoot = ref<HTMLElement>();
function closeMenu(event: Event) {
  if (!menuOpen.value) return;
  if (event instanceof KeyboardEvent ? event.key === "Escape" : !menuRoot.value?.contains(event.target as Node))
    menuOpen.value = false;
}
onMounted(() => {
  document.addEventListener("pointerdown", closeMenu, true);
  document.addEventListener("keydown", closeMenu);
});
onBeforeUnmount(() => {
  document.removeEventListener("pointerdown", closeMenu, true);
  document.removeEventListener("keydown", closeMenu);
});
const workspaceName = (id: string) => props.workspaces.find(workspace => workspace.id === id)?.name ?? "";
const nameOf = (brain: (typeof brains.value)[number]) =>
  superAgentName(brain.session, workspaceName(brain.session.workspace_id)) || t("Super agent");
</script>

<template>
  <nav class="sa" :aria-label="t('Super agent')">
    <div :class="['sa-row', { open: menuOpen }]">
      <button class="sa-h" @click="emit('open', brains[0]?.session.id)">
        <span class="sa-star">★</span><span class="sa-name">{{ t("Super agent") }}</span>
        <span v-if="waiting" class="badge wait" :title="t('Waiting for you')"
          ><i class="sa-dot-wait" />{{ t("{count} waiting", { count: waiting }) }}</span
        >
        <span v-if="running" class="badge run" :title="t('Running')"
          ><i class="sa-dot-run" />{{ t("{count} running", { count: running }) }}</span
        >
      </button>
      <div v-if="brains.length" ref="menuRoot" class="sa-more">
        <button
          type="button"
          class="sa-more-button"
          :aria-label="t('More actions')"
          :title="t('More actions')"
          :aria-expanded="menuOpen"
          @click="menuOpen = !menuOpen"
        >
          <Icon name="more" :size="15" />
        </button>
        <div v-if="menuOpen" class="sa-menu" role="menu">
          <button
            v-if="owned.length"
            type="button"
            role="menuitemcheckbox"
            :aria-checked="showSessions"
            @click="toggleSessions"
          >
            <span class="sa-menu-check"><Icon v-if="showSessions" name="check" :size="14" /></span
            >{{ t("Show the super agent's sessions") }} ({{ owned.length }})
          </button>
          <button type="button" role="menuitem" @click="((menuOpen = false), emit('open', null))">
            <span class="sa-menu-check"><Icon name="plus" :size="14" /></span>{{ t("New super agent") }}
          </button>
        </div>
      </div>
    </div>
    <template v-for="brain in brains" :key="brain.session.id">
      <button v-if="brains.length > 1" class="sa-brain" @click="emit('open', brain.session.id)">
        <span class="sa-req-name">{{ nameOf(brain) }}</span>
        <span class="sa-counts"
          ><span v-if="brain.waiting" class="wait" :title="t('Waiting for you')">{{ brain.waiting }}</span
          ><span v-if="brain.running" class="run" :title="t('Running')">{{ brain.running }}</span></span
        >
      </button>
    </template>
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
.sa-row {
  position: relative;
  display: flex;
  align-items: center;
}
.sa-row > .sa-h {
  flex: 1;
  min-width: 0;
}
/* Room for the "⋯" only while it shows, so the name is not cut for a button
   that is hidden most of the time. */
.sa-row:hover > .sa-h,
.sa-row:focus-within > .sa-h,
.sa-row.open > .sa-h {
  padding-right: 36px;
}
@media (hover: none) {
  .sa-row > .sa-h {
    padding-right: 36px;
  }
}
.sa-more {
  position: absolute;
  top: 50%;
  right: 4px;
  transform: translateY(-50%);
}
.sa .sa-more-button {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border-radius: var(--radius-sm);
  background: var(--fill);
  color: var(--muted);
  opacity: 0;
}
/* Shown on hover or focus; a touch screen has no hover, so it stays. */
.sa-row:hover .sa-more-button,
.sa-row:focus-within .sa-more-button,
.sa-row.open .sa-more-button {
  opacity: 1;
}
@media (hover: none) {
  .sa .sa-more-button {
    opacity: 1;
    background: transparent;
  }
}
.sa .sa-more-button:hover {
  color: var(--ink);
}
.sa-menu {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 20;
  display: flex;
  flex-direction: column;
  min-width: 220px;
  padding: 4px;
  border-radius: var(--radius-md);
  background: var(--elevated);
  box-shadow: var(--shadow-lg);
}
.sa .sa-menu button {
  display: flex;
  align-items: center;
  gap: 6px;
  height: 32px;
  padding: 0 8px;
  border-radius: var(--radius-sm);
  color: var(--ink);
  font-size: var(--text-sm);
  white-space: nowrap;
}
.sa .sa-menu button:hover {
  background: var(--fill);
}
.sa-menu-check {
  display: inline-grid;
  flex: none;
  place-items: center;
  width: 16px;
  color: var(--accent);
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
.sa-brain {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 4px 8px 4px 22px;
  border-radius: var(--radius-sm);
  color: var(--ink-soft) !important;
  font-size: var(--text-sm) !important;
  white-space: nowrap;
}
.sa-brain:hover {
  background: var(--fill) !important;
  color: var(--ink) !important;
}
.sa-req-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>
