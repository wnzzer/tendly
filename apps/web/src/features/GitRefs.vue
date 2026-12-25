<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { foldRefs, type CommitRef } from "./git-model";
import { useI18n } from "../i18n";

/**
 * The branches and tags on a commit: two of them, and "+n" for the rest, so
 * that a commit many branches start from still has room for its subject. In
 * the list "+n" only names the others when pointed at, and a narrow list keeps
 * one name that can be read over two that cannot; with `expandable` it is a
 * button that shows them. `commit` is whose they are: another starts folded.
 */
const props = defineProps<{ refs: CommitRef[]; commit: string; expandable?: boolean; query?: string }>();
const { t } = useI18n();
const open = ref(false);
watch(
  () => props.commit,
  () => {
    open.value = false;
  },
);
const folded = computed(() => foldRefs(props.refs, props.query));
const shown = computed(() => (open.value ? [...folded.value.shown, ...folded.value.rest] : folded.value.shown));
/** Those "+n" stands for, after the first `count`. */
const names = (count: number) =>
  [...folded.value.shown, ...folded.value.rest]
    .slice(count)
    .map(item => item.name)
    .join("\n");
</script>

<template>
  <span v-if="refs.length" :class="['git-refs', { open, searched: !!query?.trim() }]">
    <span v-for="item in shown" :key="item.kind + item.name" :class="['git-ref', item.kind]" :title="item.name">{{
      item.name
    }}</span>
    <button
      v-if="expandable && folded.rest.length"
      type="button"
      class="git-ref more"
      :aria-expanded="open"
      :aria-label="open ? undefined : t('Show all {count} branches and tags', { count: refs.length })"
      :title="open ? undefined : names(2)"
      @click="open = !open"
    >
      {{ open ? t("Collapse") : `+${folded.rest.length}` }}
    </button>
    <template v-if="!expandable">
      <span v-if="refs.length > 2" class="git-ref more after-two" :title="names(2)">+{{ refs.length - 2 }}</span>
      <span v-if="refs.length > 1" class="git-ref more after-one" :title="names(1)">+{{ refs.length - 1 }}</span>
    </template>
  </span>
</template>

<style>
.git-refs {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}
.git-ref {
  flex: none;
  max-width: 180px;
  height: 18px;
  padding: 0 6px;
  border: 0;
  border-radius: var(--radius-full);
  background: var(--fill);
  color: var(--ink-soft);
  font: 600 var(--text-xs)/18px var(--mono);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-ref.head {
  background: var(--accent-soft);
  color: var(--accent-ink);
}
.git-ref.branch {
  background: var(--info-soft);
  color: var(--ink-soft);
}
.git-ref.remote {
  background: var(--violet-soft);
  color: var(--violet);
}
.git-ref.tag {
  background: var(--warn-soft);
  color: var(--warn-ink);
}
button.git-ref.more {
  position: relative;
  overflow: visible;
  cursor: pointer;
}
button.git-ref.more:hover {
  background: var(--fill-hover);
  color: var(--ink);
}
/* In the list the subject always has the rest of the line. */
.git-log-text > .git-refs {
  flex: none;
  max-width: 55%;
}
.git-log-text > .git-refs > .git-ref:not(.more) {
  flex: 0 1 auto;
  min-width: 28px;
}
.git-log-text .git-ref.after-one {
  display: none;
}
/* Too narrow for two: one, unless the second is there because it was searched for. */
@container git-log-text (max-width: 340px) {
  .git-refs:not(.searched) > .git-ref:not(.more) ~ .git-ref:not(.more),
  .git-refs:not(.searched) > .git-ref.after-two {
    display: none;
  }
  .git-log-text > .git-refs:not(.searched) > .git-ref.after-one {
    display: block;
  }
}
.git-commit-head > .git-refs {
  flex-wrap: wrap;
  margin-top: 6px;
}
/* All of them asked for: each by its whole name. */
.git-commit-head > .git-refs.open > .git-ref {
  max-width: 100%;
}
@media (pointer: coarse) {
  /* A finger's worth around a small badge. */
  button.git-ref.more::after {
    content: "";
    position: absolute;
    inset: -11px -8px;
    min-width: 40px;
  }
}
</style>
