<script setup lang="ts">
/**
 * The one spinner: a small ring with a gap, for something short that is under
 * way right now. It takes the colour of the text around it. It is hidden from
 * assistive tech; whoever shows it says what is going on (`aria-busy`, a
 * label). Under reduced motion it stands still and still reads as "not yet".
 */
withDefaults(defineProps<{ size?: number }>(), { size: 14 });
</script>

<template>
  <span class="spinner" aria-hidden="true" :style="{ '--spinner-size': `${size}px` }" />
</template>

<style scoped>
.spinner {
  display: inline-block;
  flex: none;
  box-sizing: border-box;
  width: var(--spinner-size);
  height: var(--spinner-size);
  border: 1.5px solid currentColor;
  border-top-color: transparent;
  border-radius: 50%;
  animation: spin 0.9s linear infinite;
}
@media (prefers-reduced-motion: reduce) {
  .spinner {
    animation: none;
  }
}
</style>
