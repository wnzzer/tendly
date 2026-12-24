<script setup lang="ts">
/**
 * The super agent's place at the top of the sidebar: an entry with how many
 * of its tickets run and how many wait for the person, and a row per super
 * agent when there is more than one. Requirements and their progress are not
 * listed here: the super agent's ticket drawer shows them, once. Showing its
 * sessions in their workspaces and starting another super agent are rarely
 * needed, so they wait behind the row's "⋯".
 */
import { computed, inject, onBeforeUnmount, onMounted, ref, watch } from "vue";
import Icon from "./Icon.vue";
import { SESSION_ACTIONS } from "./session-actions-context";
import { archivedBrainIds, knownBrains, refreshBrains, superAgentSessionIds } from "./orchestrator";
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";

const emit = defineEmits<{
  /** `null`: set up a new one. */
  open: [brainId?: string | null, requirementId?: string];
  /** The sessions the workspace lists should leave out: the super agent's, unless shown. */
  hidden: [ids: string[]];
  archived: [id: string];
}>();
const { t } = useI18n();
const actions = inject(SESSION_ACTIONS);
const sessionOf = (brain: (typeof knownBrains.value)[number]) => actions?.session(brain.session.id) ?? brain.session;
const brains = computed(() =>
  knownBrains.value.filter(brain => !sessionOf(brain).archived_at && (!actions || actions.session(brain.session.id))),
);
const archivedBrain = computed(() => archivedBrainIds.value[0]);
async function refresh() {
  try {
    await refreshBrains();
  } catch {
    // An older server has no super agent; the entry still opens its setup.
  }
}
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
const owned = computed(() => superAgentSessionIds(knownBrains.value));
watch(
  [owned, showSessions],
  () => emit("hidden", showSessions.value ? knownBrains.value.map(brain => brain.session.id) : owned.value),
  { immediate: true },
);
// The row's "⋯": closes on a pointer outside it or Escape.
const menuOpen = ref<string>();
const menuRoot = ref<HTMLElement>();
function closeMenu(event: Event) {
  if (!menuOpen.value) return;
  if (
    event instanceof KeyboardEvent
      ? event.key === "Escape" && !isComposingKey(event)
      : !(event.target instanceof Element && menuRoot.value?.contains(event.target.closest("[data-brain-menu]")))
  )
    menuOpen.value = undefined;
}
onMounted(() => {
  document.addEventListener("pointerdown", closeMenu, true);
  document.addEventListener("keydown", closeMenu);
});
onBeforeUnmount(() => {
  document.removeEventListener("pointerdown", closeMenu, true);
  document.removeEventListener("keydown", closeMenu);
});
const nameOf = (brain: (typeof brains.value)[number]) => {
  const title = sessionOf(brain).title;
  return title && title !== "Super agent" ? title : t("Super agent");
};
function toggleMenu(id: string) {
  menuOpen.value = menuOpen.value === id ? undefined : id;
}
</script>

<template>
  <nav ref="menuRoot" class="sa" :aria-label="t('Super agent')">
    <div :class="['sa-row', { open: menuOpen === 'group' }]">
      <button
        class="sa-h"
        :title="
          [
            t('Super agent'),
            waiting ? t('{count} waiting', { count: waiting }) : '',
            running ? t('{count} running', { count: running }) : '',
          ]
            .filter(Boolean)
            .join(' · ')
        "
        @click="emit('open', brains[0]?.session.id)"
      >
        <span class="sa-icon"><Icon name="superAgent" :size="16" /></span
        ><span class="sa-name">{{ t("Super agent") }}</span
        ><span v-if="waiting" class="sa-count wait"><i />{{ t("{count} waiting", { count: waiting }) }}</span
        ><i v-else-if="running" class="sa-running" :aria-label="t('{count} running', { count: running })" />
      </button>
      <div v-if="brains.length || archivedBrain" class="sa-more" data-brain-menu>
        <button
          type="button"
          class="sa-more-button"
          :aria-label="t('More actions')"
          :title="t('More actions')"
          :aria-expanded="menuOpen === 'group'"
          @click="toggleMenu('group')"
        >
          <Icon name="more" :size="15" />
        </button>
        <div v-if="menuOpen === 'group'" class="sa-menu" role="menu">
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
          <button
            v-if="archivedBrain"
            type="button"
            role="menuitem"
            @click="((menuOpen = undefined), emit('archived', archivedBrain))"
          >
            <span class="sa-menu-check" />{{ t("Archived sessions") }}
          </button>
          <button type="button" role="menuitem" @click="((menuOpen = undefined), emit('open', null))">
            <span class="sa-menu-check"><Icon name="plus" :size="14" /></span>{{ t("New super agent") }}
          </button>
        </div>
      </div>
    </div>
    <div v-for="brain in brains" :key="brain.session.id" :class="['sa-row', { open: menuOpen === brain.session.id }]">
      <button
        class="sa-h sa-brain"
        @click="emit('open', brain.session.id)"
        @contextmenu.prevent="toggleMenu(brain.session.id)"
      >
        <span class="sa-brain-name">{{ nameOf(brain) }}</span>
        <span v-if="brain.waiting" class="sa-count wait" :title="t('Waiting for you')"><i />{{ brain.waiting }}</span>
        <i v-else-if="brain.running" class="sa-running" :title="t('Running')" />
      </button>
      <div v-if="actions" class="sa-more" data-brain-menu>
        <button
          type="button"
          class="sa-more-button"
          :aria-label="t('More actions for {name}', { name: nameOf(brain) })"
          :aria-expanded="menuOpen === brain.session.id"
          @click="toggleMenu(brain.session.id)"
        >
          <Icon name="more" :size="15" />
        </button>
        <div v-if="menuOpen === brain.session.id" class="sa-menu" role="menu">
          <button type="button" role="menuitem" @click="((menuOpen = undefined), actions.rename(brain.session.id))">
            {{ t("Rename") }}
          </button>
          <button
            type="button"
            role="menuitem"
            @click="((menuOpen = undefined), actions.archive(sessionOf(brain), true))"
          >
            {{ t("Archive") }}
          </button>
          <button type="button" role="menuitem" @click="((menuOpen = undefined), actions.delete(sessionOf(brain)))">
            {{ t("Delete session…") }}
          </button>
        </div>
      </div>
    </div>
  </nav>
</template>

<style scoped>
/* One row in the sidebar's own language: the same height, icon slot and
   hover as a session, its mark in the accent, and only what waits on the
   person spelled out. */
.sa {
  display: flex;
  flex-direction: column;
  gap: 1px;
  margin: 0 0 var(--space-2);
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
.sa-row.open {
  z-index: 20;
}
.sa-h {
  display: flex;
  flex: 1;
  align-items: center;
  gap: 8px;
  min-width: 0;
  height: var(--sidebar-row);
  padding: 0 8px;
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--ink);
  transition: background var(--duration-fast);
}
.sa-h:hover {
  background: var(--fill);
}
.sa-icon {
  display: grid;
  flex: none;
  place-items: center;
  width: 16px;
  color: var(--accent);
}
.sa-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
.sa-count {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 5px;
  font-size: var(--text-xs);
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.sa-count.wait {
  color: var(--warn-ink);
}
.sa-count > i,
.sa-running {
  flex: none;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--warn);
}
.sa-running {
  margin-right: 5px;
  background: var(--accent);
}
/* The "⋯" takes the counts' place while the row is pointed at. */
.sa-more {
  position: absolute;
  top: 50%;
  right: 2px;
  transform: translateY(-50%);
}
.sa .sa-more-button {
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: var(--radius-sm);
  color: var(--muted);
  opacity: 0;
}
.sa-row:hover .sa-more-button,
.sa-row:focus-within .sa-more-button,
.sa-row.open .sa-more-button {
  opacity: 1;
}
.sa-row:hover .sa-h,
.sa-row:focus-within .sa-h,
.sa-row.open .sa-h {
  background: var(--fill);
}
.sa-row:hover .sa-h > :is(.sa-count, .sa-running),
.sa-row:focus-within .sa-h > :is(.sa-count, .sa-running),
.sa-row.open .sa-h > :is(.sa-count, .sa-running) {
  visibility: hidden;
}
.sa .sa-more-button:hover {
  background: var(--fill-hover);
  color: var(--ink);
}
.sa-menu {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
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
/* Each super agent has a row beneath the group. */
.sa-brain {
  display: flex;
  align-items: center;
  gap: 8px;
  height: var(--sidebar-row);
  padding: 0 8px 0 32px;
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--ink-soft) !important;
}
.sa-brain:hover {
  background: var(--fill) !important;
  color: var(--ink) !important;
}
.sa-brain-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}
@media (hover: none) {
  .sa-more {
    position: relative;
    top: auto;
    right: auto;
    flex: none;
    transform: none;
  }
  .sa .sa-h {
    min-height: 44px;
  }
  .sa .sa-more-button {
    width: 44px;
    height: 44px;
    color: var(--ink);
    opacity: 1;
  }
  .sa-row:is(:hover, :focus-within, .open) .sa-h > :is(.sa-count, .sa-running) {
    visibility: visible;
  }
  .sa .sa-menu button {
    min-height: 44px;
  }
}
</style>
