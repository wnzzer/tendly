<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, watch } from "vue";
import Icon from "./Icon.vue";
import Spinner from "./Spinner.vue";

/**
 * A button for something that takes a moment. While `busy` it keeps the width
 * it had, shows a spinner in place of its words and takes no second press;
 * `busyLabel` ("Accepting…") is then its text for assistive tech and tooltip.
 * If `ok` says it worked when `busy` ends, a tick shows briefly, and only when
 * it was pressed: work that began by itself ends without one. The tick
 * holds nothing back: the result is already on the page, and the button can be
 * pressed again at once. Looks come from the class it is given.
 */
const props = defineProps<{ busy?: boolean; busyLabel?: string; ok?: boolean; disabled?: boolean; title?: string }>();
const emit = defineEmits<{ click: [event: MouseEvent] }>();
const TICK = 900;
const root = ref<HTMLButtonElement>();
const width = ref("");
const done = ref(false);
let pressed = false;
let timer: ReturnType<typeof setTimeout> | undefined;
watch(
  () => props.busy,
  busy => {
    clearTimeout(timer);
    done.value = false;
    if (busy) {
      // Before the words go: their width is the button's until they are back.
      width.value = root.value ? `${root.value.getBoundingClientRect().width}px` : "";
      return;
    }
    const wasPressed = pressed;
    pressed = false;
    if (!props.ok || !wasPressed) {
      width.value = "";
      return;
    }
    done.value = true;
    timer = setTimeout(() => {
      done.value = false;
      width.value = "";
    }, TICK);
  },
);
onBeforeUnmount(() => clearTimeout(timer));
defineExpose({ focus: () => root.value?.focus() });
// `busy` reaches the page a tick after the press; a second press before then is the same one.
let held = false;
function press(event: MouseEvent) {
  if (held || props.busy || props.disabled) {
    // Nor does it submit the form it is in again.
    event.preventDefault();
    return;
  }
  held = true;
  pressed = true;
  void nextTick(() => {
    held = false;
  });
  emit("click", event);
}
</script>

<template>
  <button
    ref="root"
    type="button"
    :class="{ 'is-busy': busy, 'is-done': done }"
    :style="width ? { width, minWidth: width } : undefined"
    :disabled="disabled || busy"
    :aria-busy="busy ? true : undefined"
    :title="busy && busyLabel ? busyLabel : title"
    @click="press"
  >
    <template v-if="busy"
      ><Spinner :size="13" /><span v-if="busyLabel" class="action-said">{{ busyLabel }}</span
      ><span v-else class="action-said"><slot /></span
    ></template>
    <template v-else-if="done"
      ><Icon class="action-tick" name="check" :size="14" /><span class="action-said"><slot /></span
    ></template>
    <slot v-else />
  </button>
</template>

<style scoped>
.is-busy,
.is-done {
  position: relative;
  justify-content: center;
  padding-inline: 0;
}
.is-busy {
  cursor: progress;
}
.action-said {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
.action-tick {
  animation: fade-in var(--duration-normal) var(--ease-out);
}
</style>
