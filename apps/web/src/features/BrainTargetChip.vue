<script setup lang="ts">
/**
 * Where the super agent's composer sends: a chip inside the box, naming the
 * bound object, that opens a picker in the composer's own style. It replaced
 * a native "Send to" select that matched nothing around it.
 *
 * The picker lists the super agent itself, the objects the person addressed
 * most recently, then every open requirement with its tickets. Closed objects
 * are left out: a message to one would only come back refused.
 */
import { computed, nextTick, ref } from "vue";
import ChipMenu from "./ChipMenu.vue";
import Icon from "./Icon.vue";
import { closedTarget, targetState, type BrainTarget } from "./brain-targets";
import { useI18n } from "../i18n";

const props = defineProps<{
  targets: readonly BrainTarget[];
  /** The bound target's value; "" is the super agent itself. */
  value: string;
  /** Values of the objects most recently addressed, newest first. */
  recent: readonly string[];
  disabled?: boolean;
  /** The bound target takes no message: what it is called, and whether that is certain yet. */
  gone?: { name: string; why: string };
}>();
const emit = defineEmits<{ pick: [value: string]; copy: [] }>();
const { t } = useI18n();
const menu = ref<InstanceType<typeof ChipMenu>>();
const filter = ref("");
const search = ref<HTMLInputElement>();

const current = computed(() => props.targets.find(target => target.value === props.value));
const unavailable = computed(
  () => props.value !== "" && props.gone?.why !== "unread" && (!current.value || closedTarget(current.value.state)),
);
const label = computed(() =>
  props.value === "" ? t("Super agent") : (current.value?.label ?? props.gone?.name ?? t("Target unavailable")),
);
const iconOf = (target?: BrainTarget) =>
  !target ? "superAgent" : target.ref.kind === "requirement" ? "layout" : "ticket";

const open = computed(() => props.targets.filter(target => !closedTarget(target.state)));
const matching = computed(() => {
  const needle = filter.value.trim().toLowerCase();
  if (!needle) return open.value;
  return open.value.filter(target =>
    [target.label, target.requirement, target.key ?? ""].some(text => text.toLowerCase().includes(needle)),
  );
});
const recentTargets = computed(() =>
  filter.value.trim()
    ? []
    : props.recent.flatMap(value => open.value.find(target => target.value === value) ?? []).slice(0, 3),
);
const groups = computed(() => {
  const byRequirement = new Map<string, { title: string; items: BrainTarget[] }>();
  for (const target of matching.value) {
    const group = byRequirement.get(target.requirementId) ?? { title: target.requirement, items: [] };
    group.items.push(target);
    byRequirement.set(target.requirementId, group);
  }
  return [...byRequirement.values()];
});
const hidden = computed(() => props.targets.length - open.value.length);

function pick(value: string) {
  menu.value?.close(true);
  filter.value = "";
  if (value !== props.value) emit("pick", value);
}
async function opened() {
  filter.value = "";
  await nextTick();
  // A phone's keyboard would cover the list it is meant to narrow.
  if (window.matchMedia("(pointer: fine)").matches) search.value?.focus();
}
defineExpose({ toggle: () => menu.value?.toggle() });
</script>

<template>
  <ChipMenu
    ref="menu"
    :class="['brain-target', { 'is-bound': value !== '', 'is-unavailable': unavailable }]"
    :caption="t('Send to')"
    :label="label"
    :active="value !== ''"
    :tone="unavailable ? 'danger' : undefined"
    :disabled="disabled"
    @opened="opened"
    ><template #mark><Icon :name="iconOf(current)" :size="13" /></template>
    <div class="brain-target-body">
      <header>
        <span>{{ t("Send to") }}</span><button
          v-if="current"
          type="button"
          class="brain-target-copy"
          @click="emit('copy')"
        >
          <Icon name="clipboard" :size="12" />{{ t("Copy reference") }}
        </button>
      </header>
      <input
        v-if="targets.length > 6"
        ref="search"
        v-model="filter"
        class="brain-target-search"
        type="search"
        :placeholder="t('Find a requirement or ticket…')"
        :aria-label="t('Find a requirement or ticket…')"
      />
      <nav :aria-label="t('Send to')">
        <button v-if="!filter.trim()" type="button" :class="{ selected: value === '' }" @click="pick('')">
          <Icon name="superAgent" :size="14" /><span class="brain-target-name"
            ><strong>{{ t("Super agent") }}</strong
            ><small>{{ t("The brain decides what to do with it") }}</small></span
          ><Icon v-if="value === ''" class="brain-target-check" name="check" :size="13" />
        </button>
        <template v-if="recentTargets.length">
          <p class="brain-target-section">{{ t("Recently addressed") }}</p>
          <button
            v-for="target in recentTargets"
            :key="'recent:' + target.value"
            type="button"
            :class="{ selected: target.value === value }"
            @click="pick(target.value)"
          >
            <Icon :name="iconOf(target)" :size="14" /><span class="brain-target-name"
              ><strong>{{ target.label }}</strong
              ><small
                >{{ target.ref.kind === "ticket" ? target.requirement + " · " : ""
                }}{{ t(targetState(target.state)) }}</small
              ></span
            ><Icon v-if="target.value === value" class="brain-target-check" name="check" :size="13" />
          </button>
        </template>
        <template v-for="group in groups" :key="group.title">
          <p class="brain-target-section">{{ group.title }}</p>
          <button
            v-for="target in group.items"
            :key="target.value"
            type="button"
            :class="{ selected: target.value === value, nested: target.ref.kind === 'ticket' }"
            @click="pick(target.value)"
          >
            <Icon :name="iconOf(target)" :size="14" /><span class="brain-target-name"
              ><strong>{{ target.ref.kind === "requirement" ? t("Whole requirement") : target.label }}</strong
              ><small>{{ t(targetState(target.state)) }}</small></span
            ><Icon v-if="target.value === value" class="brain-target-check" name="check" :size="13" />
          </button>
        </template>
        <p v-if="filter.trim() && !groups.length" class="brain-target-empty">{{ t("No open object matches.") }}</p>
      </nav>
      <footer v-if="hidden">{{ t("{count} finished objects are not listed.", { count: hidden }) }}</footer>
    </div>
  </ChipMenu>
</template>

<style scoped>
.brain-target :deep(summary) {
  border-color: var(--line);
  background: var(--surface);
  border-radius: var(--radius-full);
  padding: 0 9px 0 8px;
  transition:
    background var(--duration-fast),
    border-color var(--duration-fast),
    color var(--duration-fast);
}
.brain-target.is-bound :deep(summary) {
  border-color: var(--accent-line);
  background: var(--accent-soft);
  color: var(--accent-ink);
}
.brain-target.is-unavailable :deep(summary) {
  border-color: var(--danger-line);
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.brain-target :deep(.chip-menu-caption) {
  color: var(--muted);
}
.brain-target :deep(.chip-menu-panel) {
  width: min(340px, 86cqw);
  max-height: min(420px, 66vh);
  overflow-y: auto;
  padding: 5px;
}
.brain-target-body > header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 8px 6px 10px;
  font-size: var(--text-xs);
  color: var(--muted);
}
.brain-target-copy {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  padding: 3px 6px;
  font-size: var(--text-xs);
  color: var(--accent-ink);
  cursor: pointer;
}
.brain-target-copy:hover {
  background: var(--fill);
}
.brain-target-search {
  display: block;
  width: calc(100% - 10px);
  margin: 0 5px 6px;
  padding: 7px 10px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--sunken);
  color: var(--ink);
  font-size: var(--text-sm);
}
.brain-target-section {
  margin: 8px 10px 3px;
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.brain-target nav button {
  display: flex;
  align-items: center;
  gap: 9px;
  width: 100%;
  padding: 7px 10px;
  border: 0;
  border-radius: var(--radius-md);
  background: none;
  color: var(--ink-soft);
  text-align: left;
  cursor: pointer;
}
.brain-target nav button.nested {
  padding-left: 22px;
}
.brain-target nav button:hover {
  background: var(--fill);
}
.brain-target nav button.selected {
  background: var(--selected);
}
.brain-target nav button.selected strong,
.brain-target nav button.selected > svg:first-child {
  color: var(--accent-ink);
}
.brain-target-name {
  display: flex;
  flex-direction: column;
  min-width: 0;
  flex: 1;
}
.brain-target-name strong {
  font-size: var(--text-sm);
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.brain-target-name small {
  font-size: var(--text-xs);
  color: var(--muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.brain-target-check {
  flex-shrink: 0;
  color: var(--accent);
}
.brain-target-empty,
.brain-target-body > footer {
  margin: 6px 10px 4px;
  font-size: var(--text-xs);
  color: var(--muted);
}
.brain-target-body > footer {
  padding-top: 6px;
  border-top: 1px solid var(--border);
}
</style>
