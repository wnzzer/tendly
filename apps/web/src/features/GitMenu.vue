<script setup lang="ts">
import RowMenu from "./RowMenu.vue";
import type { GitMenuEntry } from "./git-menu";
import { useI18n } from "../i18n";

/** A Git row's menu: the shared one, waiting while another Git action runs. */
defineProps<{
  x: number;
  y: number;
  label: string;
  about?: string;
  items: GitMenuEntry[];
  busy?: boolean;
  width?: number;
}>();
const emit = defineEmits<{ close: [] }>();
const { t } = useI18n();
</script>

<template>
  <RowMenu
    :x="x"
    :y="y"
    :label="label"
    :about="about"
    :items="items"
    :busy="busy"
    :busy-note="t('Another Git action is still running.')"
    :width="width"
    @close="emit('close')"
  />
</template>

<style>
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
.git-row .icon-button:active:not(:disabled) {
  background: var(--selected);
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
