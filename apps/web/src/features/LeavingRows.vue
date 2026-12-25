<script setup lang="ts" generic="T">
import { useLeavingRows } from "./leaving-rows";

/**
 * The rows of a list things are deleted from: the slot draws each, and gives
 * it `v-leaving="leaving"`. A row that was in `busy` when it went fades and
 * closes up; see leaving-rows.ts. `count` is how many rows go with the one
 * operation, when that is more than `busy` names. Adds no element of its own.
 */
const props = defineProps<{ rows: readonly T[]; rowKey: (row: T) => string; busy: Iterable<string>; count?: number }>();
defineSlots<{ default(row: { row: T; leaving: boolean }): unknown }>();
const shown = useLeavingRows(
  () => props.rows,
  row => props.rowKey(row),
  () => props.busy,
  () => props.count,
);
</script>

<template>
  <template v-for="entry in shown" :key="entry.key"><slot :row="entry.row" :leaving="entry.leaving" /></template>
</template>
