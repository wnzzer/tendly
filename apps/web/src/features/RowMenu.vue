<script setup lang="ts">
import ContextMenu from "./ContextMenu.vue";
import MenuItems from "./MenuItems.vue";
import type { MaybeEntry } from "./row-menu";
import { useI18n } from "../i18n";

/** The menu of one thing, drawn from its list of items (row-menu.ts) in the menu every right-click opens. */
defineProps<{
  x: number;
  y: number;
  label: string;
  /** What the row has no room for on a phone, line by line; elsewhere its tooltips say it. */
  about?: string;
  items: MaybeEntry[];
  /** Something is already being done to it: what would change it waits, and `busyNote` says so ("" says nothing). */
  busy?: boolean;
  busyNote?: string;
  width?: number;
  ask?: string;
}>();
const emit = defineEmits<{ close: [] }>();
const { t } = useI18n();
</script>

<template>
  <ContextMenu :x="x" :y="y" :width="width ?? 220" :label="label" @close="emit('close')">
    <p v-if="about" class="context-menu-note context-menu-about">{{ about }}</p>
    <MenuItems :items="items" :busy="busy" :ask="ask" @close="emit('close')" />
    <p v-if="busy && busyNote !== ''" class="context-menu-note">
      {{ busyNote ?? t("Another action on it is still running.") }}
    </p>
  </ContextMenu>
</template>

<style>
.context-menu > .context-menu-about {
  white-space: pre-line;
  overflow-wrap: anywhere;
}
@media (min-width: 761px) {
  .context-menu > .context-menu-about {
    display: none;
  }
}
</style>
