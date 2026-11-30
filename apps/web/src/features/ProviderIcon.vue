<script setup lang="ts">
import type { ProviderKind } from "@tendly/protocol";
import { computed, useId } from "vue";
import { providerColor } from "./icon-palette";
import { agentClient } from "./clients";
const props = withDefaults(defineProps<{ provider: ProviderKind; size?: number }>(), { size: 18 });
// An agent client draws its own mark (clients.ts); anything else is the terminal prompt.
const client = computed(() => agentClient(props.provider));
// Gradient ids must be unique in the page: an icon in a hidden subtree that
// owned a shared id would leave every other copy unpainted.
const uid = `pi${useId().replace(/[^\w-]/g, "")}`;
const colors = computed(() => {
  const art = client.value?.colors;
  if (!art) return undefined;
  const named = (text?: string) => text?.replaceAll("{id}", uid) ?? "";
  return "fill" in art
    ? { fill: named(art.fill), defs: named(art.defs), layers: "" }
    : { fill: "", defs: named(art.defs), layers: named(art.layers) };
});
</script>
<template>
  <svg
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="currentColor"
    aria-hidden="true"
    class="provider-glyph"
    :data-colors="colors ? '' : undefined"
    :style="{
      '--icon-semantic-color': providerColor(provider),
      color: 'var(--icon-color, var(--icon-semantic-color))',
    }"
  >
    <template v-if="client">
      <path class="provider-mono" :d="client.glyph.path" :fill-rule="client.glyph.evenOdd ? 'evenodd' : undefined" />
      <g v-if="colors" class="provider-colors">
        <defs
          v-if="colors.defs || colors.layers"
          v-html="
            colors.defs +
            (colors.layers
              ? `<clipPath id='${uid}-clip'><path d='${client.glyph.path}'${client.glyph.evenOdd ? ` clip-rule='evenodd'` : ''}/></clipPath>`
              : '')
          "
        />
        <path
          v-if="colors.fill"
          :d="client.glyph.path"
          :fill="colors.fill"
          :fill-rule="client.glyph.evenOdd ? 'evenodd' : undefined"
        />
        <g v-else :clip-path="`url(#${uid}-clip)`" v-html="colors.layers" />
      </g>
    </template>
    <g v-else fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
      <path d="m5 6 6 6-6 6M14 18h6" />
    </g>
  </svg>
</template>
<style scoped>
.provider-glyph {
  flex: none;
  vertical-align: middle;
  color: var(--icon-color, var(--icon-semantic-color));
}
.provider-glyph[data-colors] .provider-mono {
  display: none;
}
</style>
<style>
/* On a solid or destructive control the mark takes the control's foreground,
   as every other icon there does: brand colours on a brand-coloured button
   would fight it. */
:where(
    .primary-button,
    .primary,
    .chat-primary,
    .chat-send,
    .account-primary,
    .danger,
    .danger-text,
    .account-danger,
    .danger-button
  )
  .provider-glyph[data-colors] {
  & .provider-mono {
    display: inline;
  }
  & .provider-colors {
    display: none;
  }
}
</style>
