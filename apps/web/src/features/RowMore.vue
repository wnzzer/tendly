<script setup lang="ts">
/**
 * A row's "⋯", and with it the row's right-click: both open the same list, so
 * neither can offer what the other lacks. The row is the nearest element
 * marked `data-menu-row`; while its menu is open it carries `data-menu-open`.
 * Its main button, marked `data-menu-focus`, is where the focus is left.
 */
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import Icon from "./Icon.vue";
import RowMenu from "./RowMenu.vue";
import { openAt, type MaybeEntry } from "./row-menu";
import { useI18n } from "../i18n";

const props = defineProps<{
  /** Read each time the menu is drawn. */
  items: () => MaybeEntry[];
  /** Names the menu, and heads it on a phone. */
  label: string;
  /** What a screen reader calls the button; "More actions" otherwise. */
  buttonLabel?: string;
  busy?: boolean;
  busyNote?: string;
  size?: number;
  width?: number;
}>();
const emit = defineEmits<{ toggle: [open: boolean] }>();
const { t } = useI18n();
const button = ref<HTMLButtonElement>();
const place = ref<{ x: number; y: number; ask?: string }>();
let row: HTMLElement | null = null;

/** What had the focus in the row keeps it; a click on bare text gives it to the row's main button. */
function focusOf(host: HTMLElement) {
  const active = document.activeElement as HTMLElement | null;
  if (active && host.contains(active)) return active;
  if (host.matches("button, [tabindex]")) return host;
  return host.querySelector<HTMLElement>("[data-menu-focus]") ?? button.value;
}
function openFromPointer(event: MouseEvent) {
  if (row && !event.defaultPrevented) place.value = openAt(event, focusOf(row)) ?? place.value;
}
function openFromButton(event: MouseEvent) {
  place.value = openAt(event, button.value);
}
/** By the row, on the question of one item: what the item's own key does. */
function ask(id: string) {
  const box = (row ?? button.value)?.getBoundingClientRect();
  if (box) place.value = { x: box.left + 24, y: box.bottom, ask: id };
}
defineExpose({ ask, close: () => (place.value = undefined) });
watch(place, (now, before) => {
  row?.toggleAttribute("data-menu-open", !!now);
  if (!now !== !before) emit("toggle", !!now);
});
onMounted(() => {
  // The row itself may be put in the page after its parts.
  void nextTick(() => {
    row = button.value?.closest<HTMLElement>("[data-menu-row]") ?? null;
    row?.addEventListener("contextmenu", openFromPointer);
  });
});
onBeforeUnmount(() => {
  row?.removeEventListener("contextmenu", openFromPointer);
  row?.removeAttribute("data-menu-open");
});
</script>

<template>
  <button
    ref="button"
    type="button"
    class="row-more"
    aria-haspopup="menu"
    :aria-expanded="!!place"
    :aria-label="buttonLabel ?? t('More actions')"
    :title="t('More actions')"
    @click="openFromButton"
  >
    <Icon
      name="more"
      :size="size ?? 15"
    /><!-- Teleported out: here only so that the button is the one root, and takes its owner's scoped style. -->
    <RowMenu
      v-if="place"
      :key="`${place.x}:${place.y}`"
      :x="place.x"
      :y="place.y"
      :ask="place.ask"
      :label="label"
      :items="items()"
      :busy="busy"
      :busy-note="busyNote"
      :width="width"
      @close="place = undefined"
    />
  </button>
</template>

<style>
/* The row a menu is open on stays marked, as under the pointer. */
[data-menu-row] {
  -webkit-touch-callout: none;
}
[data-menu-open] {
  background: var(--fill);
}
</style>
