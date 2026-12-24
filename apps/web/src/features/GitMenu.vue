<script setup lang="ts">
import { nextTick } from "vue";
import ContextMenu from "./ContextMenu.vue";
import Icon from "./Icon.vue";
import type { GitMenuEntry, GitMenuItem } from "./git-menu";
import { useI18n } from "../i18n";

/** A Git row's menu, drawn from its list of items (git-menu.ts) in the menu every right-click opens. */
defineProps<{ x: number; y: number; label: string; items: GitMenuEntry[]; busy?: boolean; width?: number }>();
const emit = defineEmits<{ close: [] }>();
const { t } = useI18n();
/** The menu hands the focus back to its row first, so what the item opens returns it there. */
async function choose(item: GitMenuItem) {
  emit("close");
  await nextTick();
  await nextTick();
  void item.run();
}
</script>

<template>
  <ContextMenu :x="x" :y="y" :width="width ?? 220" :label="label" @close="emit('close')">
    <template v-for="(item, index) in items" :key="index">
      <hr v-if="item === '-'" />
      <div v-else-if="'heading' in item" class="context-menu-label">{{ item.heading }}</div>
      <button
        v-else
        type="button"
        role="menuitem"
        :class="['git-menu-item', { danger: item.danger }]"
        :disabled="!!item.off || (busy && item.writes)"
        @click="choose(item)"
      >
        <Icon :name="item.icon" :size="14" /><span
          >{{ item.label }}<small v-if="item.off">{{ item.off }}</small></span
        >
      </button>
    </template>
    <p v-if="busy" class="context-menu-note">{{ t("Another Git action is still running.") }}</p>
  </ContextMenu>
</template>

<style>
.context-menu > .git-menu-item > span {
  max-width: 280px;
}
.context-menu > .git-menu-item small {
  display: block;
  font-size: var(--text-xs);
  line-height: 1.5;
  white-space: normal;
}
/* Greyed, but why it is stays readable. */
.context-menu > .git-menu-item:disabled {
  opacity: 1;
  color: var(--faint);
}
.context-menu > .git-menu-item:disabled > svg {
  opacity: 0.4;
}
.context-menu > .git-menu-item:disabled small {
  color: var(--muted);
}

/* A row's quick actions: over the end of the row while it is pointed at or
   focused, so they take no room from its text. */
.git-row {
  position: relative;
  -webkit-user-select: none;
  user-select: none;
}
.git-row.has-menu {
  background: var(--fill-hover);
}
.git-row-quick {
  position: absolute;
  z-index: 1;
  top: 50%;
  right: 4px;
  display: flex;
  align-items: center;
  padding: 1px;
  border-radius: var(--radius-sm);
  background: var(--surface);
  box-shadow: 0 0 0 1px var(--line);
  opacity: 0;
  transform: translateY(-50%);
}
.git-row-quick .icon-button {
  width: 26px;
  height: 24px;
  color: var(--muted);
}
.git-row-quick .icon-button:hover:not(:disabled) {
  color: var(--ink);
}
.git-row-quick .icon-button.danger:hover:not(:disabled) {
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.git-row:hover > .git-row-quick,
.git-row:focus-within > .git-row-quick,
.git-row.has-menu > .git-row-quick {
  opacity: 1;
}
/* A finger neither hovers nor right-clicks: "⋯" is always there, and holds the rest. */
@media (hover: none), (pointer: coarse) {
  .git-row-quick {
    position: static;
    flex: none;
    background: none;
    box-shadow: none;
    opacity: 1;
    transform: none;
  }
  .git-row-quick .icon-button {
    width: 40px;
    height: 40px;
  }
  .git-row-quick .hover-only {
    display: none;
  }
}
</style>
