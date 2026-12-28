<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { EndpointProfile, Session, Workspace } from "@tendly/protocol";
import PageShell from "./PageShell.vue";
import Icon from "./Icon.vue";
import AgentClientsPanel from "./AgentClientsPanel.vue";
import ProfilesDialog from "./ProfilesDialog.vue";
import AccountsDialog from "./AccountsDialog.vue";
import PreferencesPanel from "./PreferencesPanel.vue";
import UsagePage from "./UsagePage.vue";
import SystemPage from "./SystemPage.vue";
import UpdatePanel from "./UpdatePanel.vue";
import RemoteAccessPanel from "./RemoteAccessPanel.vue";
import MachinesPanel from "./MachinesPanel.vue";
import { backendCapabilities } from "./backend-capabilities";
import { navPeek, type NavPeek } from "./nav-peek";
import { useI18n } from "../i18n";

import { useRoute, useRouter } from "vue-router";
import type { SettingsSection } from "../router";

/**
 * Settings, as a page with an address per section (/settings/endpoints). It
 * was a dialog holding two other dialogs; it is a place you go now, so the
 * browser's back button, a reload and a link all work.
 */
const props = withDefaults(
  defineProps<{
    profiles: EndpointProfile[];
    section: SettingsSection;
    sessions?: Session[];
    workspaces?: Workspace[];
    /** The first answers are still out: an empty list does not yet mean there is none. */
    loading?: boolean;
  }>(),
  { sessions: () => [], workspaces: () => [] },
);
const emit = defineEmits<{
  back: [];
  navigate: [section: SettingsSection];
  changed: [profile?: EndpointProfile];
  openSession: [session: Session];
  openRemoteSession: [machine: { id: string; name: string }, session: { id: string; title: string; provider: string }];
}>();
const { t } = useI18n();

const ALL_SECTIONS = [
  { id: "preferences", icon: "gauge", label: "Preferences" },
  { id: "agents", icon: "spark", label: "Agent clients" },
  { id: "endpoints", icon: "settings", label: "Endpoint profiles" },
  { id: "accounts", icon: "account", label: "Official accounts" },
  { id: "usage", icon: "chart", label: "Usage" },
  { id: "system", icon: "monitor", label: "System" },
  { id: "remote", icon: "globe", label: "Remote access" },
  { id: "machines", icon: "machines", label: "Machines" },
  { id: "updates", icon: "download", label: "Updates" },
] as const;
/** An older server lacks some APIs, so it gets no page that would fail. */
const SECTIONS = computed(() =>
  ALL_SECTIONS.filter(
    entry =>
      (entry.id !== "updates" || backendCapabilities.selfUpdate) &&
      (entry.id !== "remote" || backendCapabilities.tailnet) &&
      (entry.id !== "machines" || backendCapabilities.peers),
  ),
);

const section = computed(() =>
  SECTIONS.value.some(entry => entry.id === props.section) ? props.section : "preferences",
);
const nav = ref<HTMLElement>();
/**
 * On a narrow screen the sections are one row that scrolls sideways. The one
 * in use is brought into it, with half of another still showing to say there
 * is more. Only the row scrolls: `scrollIntoView` would move the page as well.
 */
async function revealSection() {
  const row = nav.value;
  if (!row) return;
  const items = [...row.children] as HTMLElement[];
  peek.value =
    getComputedStyle(row).flexDirection === "row"
      ? navPeek(
          items.map(item => item.getBoundingClientRect().width),
          row.clientWidth,
          items.findIndex(item => item.getAttribute("aria-current") === "page"),
        )
      : undefined;
  // The gaps and the room at the end are there before it scrolls by them.
  await nextTick();
  if (peek.value) row.scrollLeft = peek.value.scroll;
}
const peek = ref<NavPeek>();
let sizes: ResizeObserver | undefined;
onMounted(() => {
  void revealSection();
  if (!nav.value || typeof ResizeObserver === "undefined") return;
  // The window turned, or the items got another width: another language, a font that came late.
  sizes = new ResizeObserver(() => void revealSection());
  watchSizes();
});
function watchSizes() {
  sizes?.disconnect();
  if (nav.value) for (const element of [nav.value, ...nav.value.children]) sizes?.observe(element);
}
watch(section, revealSection, { flush: "post" });
watch(SECTIONS, watchSizes, { flush: "post" });
onBeforeUnmount(() => sizes?.disconnect());
const route = useRoute();
watch(
  [section, () => route.hash],
  async ([section, hash]) => {
    if (section !== "preferences" || hash !== "#super-agent") return;
    await nextTick();
    document.getElementById("super-agent")?.scrollIntoView({ block: "nearest" });
  },
  { immediate: true, flush: "post" },
);
const profilesPage = ref<{ requestLeave: (action: () => void) => void }>();

/**
 * The endpoints page guards unsaved edits, so leaving it, by any route, asks
 * it first. A choice to stay simply never resolves the navigation, and the
 * next one replaces it.
 */
const removeGuard = useRouter().beforeEach((to, from) => {
  if (from.name !== "settings" || section.value !== "endpoints" || !profilesPage.value || to.fullPath === from.fullPath)
    return true;
  const page = profilesPage.value;
  return new Promise<boolean>(resolve => page.requestLeave(() => resolve(true)));
});
onBeforeUnmount(removeGuard);
// The page itself already comes in; after that, each section swapped in does.
const moved = ref(false);
watch(section, () => {
  moved.value = true;
});
function select(next: SettingsSection) {
  if (next !== section.value) emit("navigate", next);
}
</script>

<template>
  <PageShell named-above :title="t('Settings')" @back="emit('back')">
    <div class="settings-layout">
      <nav
        ref="nav"
        class="settings-nav"
        data-arrow-nav
        :style="peek && { columnGap: `${peek.gap}px`, paddingInlineEnd: `${peek.end}px` }"
        :aria-label="t('Settings sections')"
      >
        <button
          v-for="entry in SECTIONS"
          :key="entry.id"
          type="button"
          :class="['settings-nav-item', { selected: section === entry.id }]"
          :aria-current="section === entry.id ? 'page' : undefined"
          @click="select(entry.id)"
        >
          <Icon :name="entry.icon" :size="16" />
          <strong>{{ t(entry.label) }}</strong>
        </button>
      </nav>
      <div
        :class="[
          'settings-page',
          { wide: section === 'usage' || section === 'system', roomy: section === 'endpoints', moved },
        ]"
      >
        <PreferencesPanel v-if="section === 'preferences'" :profiles="profiles" />
        <AgentClientsPanel v-else-if="section === 'agents'" />
        <ProfilesDialog
          v-else-if="section === 'endpoints'"
          ref="profilesPage"
          embedded
          :profiles="profiles"
          :loading="loading"
          @close="emit('back')"
          @changed="emit('changed', $event)"
          @accounts="select('accounts')"
        />
        <UsagePage
          v-else-if="section === 'usage'"
          embedded
          :sessions="sessions"
          :workspaces="workspaces"
          @back="emit('back')"
          @open-session="emit('openSession', $event)"
        />
        <SystemPage
          v-else-if="section === 'system'"
          embedded
          :sessions="sessions"
          @back="emit('back')"
          @open-session="emit('openSession', $event)"
        />
        <UpdatePanel v-else-if="section === 'updates'" />
        <RemoteAccessPanel v-else-if="section === 'remote'" />
        <MachinesPanel
          v-else-if="section === 'machines'"
          @remote="select('remote')"
          @open-session="(machine, session) => emit('openRemoteSession', machine, session)"
        />
        <AccountsDialog v-else embedded @close="emit('back')" @changed="emit('changed', $event)" />
      </div>
    </div>
  </PageShell>
</template>

<style scoped>
.settings-page.moved > :deep(*) {
  animation: reveal var(--duration-normal) var(--ease-out);
}
/* A page now: the section list stays put beside the content, which scrolls
   with the page. */
.settings-layout {
  display: grid;
  grid-template-columns: 200px minmax(0, 1fr);
  gap: var(--space-6);
  align-items: start;
}
.settings-nav {
  position: sticky;
  top: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.settings-nav-item {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  min-height: 38px;
  text-align: left;
  padding: 8px 10px;
  border: 0;
  border-radius: var(--radius-md);
  background: none;
  color: var(--ink-soft);
  cursor: pointer;
  font: inherit;
}
.settings-nav-item:hover {
  background: var(--fill);
  color: var(--ink);
}
.settings-nav-item.selected {
  background: var(--selected);
  color: var(--ink);
}
.settings-nav-item.selected > svg:first-child {
  color: var(--accent);
}
.settings-nav-item strong {
  font-size: var(--text-md);
  font-weight: 600;
  color: inherit;
}
.settings-nav-item:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 2px;
}
.settings-page {
  min-width: 0;
  max-width: 820px;
}
/* A list beside a form: the names in the list get their room without taking it from the form. */
.settings-page.roomy {
  max-width: 900px;
}
.settings-page.wide {
  max-width: none;
}
@media (max-width: 760px) {
  .settings-layout {
    grid-template-columns: minmax(0, 1fr);
    gap: var(--space-3);
  }
  .settings-nav {
    position: static;
    flex-direction: row;
    border-bottom: 1px solid var(--border);
    padding: 0 0 var(--space-2);
    overflow-x: auto;
  }
  .settings-nav-item {
    width: auto;
    flex-shrink: 0;
    min-height: 44px;
  }
}
</style>
