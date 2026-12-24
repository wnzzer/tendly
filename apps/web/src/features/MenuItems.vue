<script setup lang="ts">
/**
 * A list of menu items (row-menu.ts) as the rows of whichever menu it is put
 * in: a right-click's ContextMenu, or a "⋯" panel that holds more than a list.
 */
import { computed, nextTick, ref } from "vue";
import { useI18n } from "../i18n";
import { copyText } from "./clipboard";
import Icon from "./Icon.vue";
import MenuFlyout from "./MenuFlyout.vue";
import ProviderIcon from "./ProviderIcon.vue";
import { menuEntries, type MenuItem, type MaybeEntry } from "./row-menu";
import { showToast } from "./toasts";

const props = defineProps<{
  items: MaybeEntry[];
  busy?: boolean;
  /** The item (its `id`) to open on the question of, as its key does. */
  ask?: string;
}>();
const emit = defineEmits<{ close: [] }>();
const { t } = useI18n();
const entries = computed(() => menuEntries(props.items));
/** The item being asked about: the menu shows only its question until it is answered. */
const asking = ref<MenuItem | undefined>(
  entries.value.find(
    (entry): entry is MenuItem => !!props.ask && typeof entry === "object" && "id" in entry && entry.id === props.ask,
  ),
);
const answer = ref<HTMLButtonElement>();
const isOff = (item: MenuItem) => !!item.off || (!!props.busy && !!item.writes);

/** The menu hands the focus back to its row first, so what the item opens returns it there. */
async function act(run: () => unknown) {
  asking.value = undefined;
  emit("close");
  await nextTick();
  await nextTick();
  void run();
}
async function copy(text: string) {
  try {
    await copyText(text);
    showToast(t("Copied"), { duration: 1800 });
  } catch {
    showToast(t("Could not copy to the clipboard in this browser."), { tone: "error" });
  }
}
async function choose(item: MenuItem) {
  if (item.confirm) {
    asking.value = item;
    // The question takes the focus the item had.
    await nextTick();
    answer.value?.focus();
    return;
  }
  void act(() => (item.copy === undefined ? item.run?.() : copy(item.copy)));
}
/** Cancel goes back to the list, and leaves the focus where Enter does no harm. */
async function back(event: MouseEvent) {
  const menu = (event.currentTarget as HTMLElement).parentElement;
  asking.value = undefined;
  await nextTick();
  menu?.querySelector<HTMLElement>("button:not(:disabled)")?.focus();
}
</script>

<template>
  <template v-if="asking">
    <p class="context-menu-note">{{ asking.confirm!.text }}</p>
    <button
      ref="answer"
      type="button"
      role="menuitem"
      :class="['menu-item', { danger: asking.danger }]"
      data-action="confirm"
      :disabled="isOff(asking)"
      @click="act(asking!.run ?? (() => undefined))"
    >
      <Icon v-if="asking.icon" :name="asking.icon" :size="14" /><span>{{ asking.confirm!.label }}</span>
    </button>
    <button type="button" class="menu-item" role="menuitem" @click="back">
      <i class="menu-item-gap" /><span>{{ t("Cancel") }}</span>
    </button>
  </template>
  <template v-for="(item, index) in entries" v-else :key="index">
    <hr v-if="item === '-'" />
    <div v-else-if="'heading' in item" class="context-menu-label">{{ item.heading }}</div>
    <MenuFlyout
      v-else-if="item.items"
      :label="item.label"
      :icon="item.icon"
      :title="item.title"
      :width="200"
      :data-action="item.id"
      :on-activate="item.run ? () => choose(item) : undefined"
    >
      <template v-if="item.provider" #icon><ProviderIcon :provider="item.provider" :size="14" /></template>
      <MenuItems :items="item.items" :busy="busy" @close="emit('close')" />
    </MenuFlyout>
    <button
      v-else
      type="button"
      :role="item.checked === undefined ? 'menuitem' : 'menuitemcheckbox'"
      :aria-checked="item.checked"
      :class="['menu-item', { danger: item.danger }]"
      :data-action="item.id"
      :title="item.title"
      :disabled="isOff(item)"
      @click="choose(item)"
    >
      <Icon v-if="item.checked" name="check" :size="14" /><ProviderIcon
        v-else-if="item.provider"
        :provider="item.provider"
        :size="14"
      /><Icon v-else-if="item.icon" :name="item.icon" :size="14" /><i v-else class="menu-item-gap" /><span
        >{{ item.label }}<small v-if="item.off">{{ item.off }}</small></span
      ><kbd v-if="item.keys">{{ item.keys }}</kbd>
    </button>
  </template>
</template>

<style>
/* The row of a menu that has no row style of its own (a session's "⋯"). */
:where(.menu-item) {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  min-height: 30px;
  padding: 6px 9px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  text-align: left;
  color: var(--ink-soft);
  cursor: pointer;
}
.menu-item {
  font-size: var(--text-sm);
}
.menu-item:hover:not(:disabled) {
  background: var(--fill);
}
.menu-item:active:not(:disabled) {
  background: var(--selected);
}
.menu-item.danger {
  color: var(--danger);
}
@media (pointer: coarse) {
  .menu-item {
    min-height: 44px;
  }
}
.menu-item > span {
  flex: 1;
  max-width: 280px;
}
.menu-item small {
  display: block;
  font-size: var(--text-xs);
  line-height: 1.5;
  white-space: normal;
}
/* An item without an icon still starts where the others do. */
.menu-item-gap {
  flex: none;
  width: 14px;
}
/* Greyed, but why it is stays readable. */
.context-menu > .menu-item:disabled,
.menu-flyout > .menu-item:disabled {
  opacity: 1;
  color: var(--faint);
}
.menu-item:disabled > svg {
  opacity: 0.4;
}
.menu-item:disabled small {
  color: var(--muted);
}
</style>
