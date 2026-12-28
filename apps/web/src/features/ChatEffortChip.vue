<script setup lang="ts">
/**
 * The composer's thinking-depth chip: a slider over the levels the model in
 * use offers, with "leave it to the client" as its first stop.
 *
 * It only says which level was picked; sending it is the session's.
 */
import { computed, ref } from "vue";
import ChipMenu from "./ChipMenu.vue";
import Icon from "./Icon.vue";
import { useMobile } from "./mobile";
import {
  effortFill as effortFillFor,
  effortLabel,
  effortStops as effortStopsFor,
  effortVivid as effortVividAt,
  restingStop,
} from "./reasoning-effort";
import { useI18n } from "../i18n";

const props = defineProps<{
  /** The levels on offer, as the model or the endpoint names them. */
  choices: string[];
  inlinePanel?: boolean;
  /** The level in effect: what the client reports, or what was last chosen. */
  live: string;
  /** The level the endpoint sets, which the default goes by where there is one. */
  inherited?: string;
  /** The level the default comes to, as the client reports it. */
  resolved?: string;
  /** The endpoint is configured by hand, so whether a level takes is up to it. */
  manual: boolean;
  /** The chip opens: no turn or approval is in the way. */
  configurable: boolean;
  /** The slider moves: a level can be sent now. */
  adjustable: boolean;
}>();
/** A level let go on; "" is the default: the endpoint's, else the client's own. */
const emit = defineEmits<{ pick: [stop: string] }>();
const { t } = useI18n();
const mobile = useMobile();

const effortStops = computed(() => effortStopsFor(props.choices));
/**
 * A drag is one gesture, and the request belongs at the end of it.
 *
 * Every step used to send its own change, and the chip disables itself while
 * one is in flight -- so the slider went disabled under the finger and the drag
 * ended at the second stop, every time. The thumb follows the pointer locally
 * now, and the level is sent when it is let go. From then on `live` holds it:
 * whoever takes the pick shows it until the client has answered.
 *
 * Nothing else ends the hold. An answer to the choice before can change `live`
 * while the thumb is under the finger again, and must not take it away.
 */
const heldEffort = ref<number>();
const effortIndex = computed(() => heldEffort.value ?? restingStop(effortStops.value, props.live));
/** What the slider is pointing at: where it is being held, or where it rests. */
const effortStop = computed(() =>
  heldEffort.value === undefined ? props.live : (effortStops.value[heldEffort.value] ?? ""),
);
/** The chip names the level in effect, not the one being dragged over: its width
 * follows its name, and the row would shift at every step. */
const effortName = computed(() => (props.live ? t(effortLabel(props.live)) : t("Thinking depth")));
/** Inside the panel there is room to say what the chip cannot: that nothing has
 * been chosen, who is deciding, and what that comes to. */
const effortSetting = computed(() => {
  if (effortStop.value) return t(effortLabel(effortStop.value));
  const level = (props.live ? undefined : props.resolved) || props.inherited;
  const source = props.inherited ? t("Endpoint default") : t("Client default");
  return level ? `${source} · ${t(effortLabel(level))}` : source;
});
const effortFill = computed(() => effortFillFor(effortStops.value, effortIndex.value));
function dragEffort(event: Event) {
  heldEffort.value = Number((event.target as HTMLInputElement).value);
}
function commitEffort() {
  if (heldEffort.value === undefined) return;
  const stop = effortStops.value[heldEffort.value];
  heldEffort.value = undefined;
  if (stop !== undefined) emit("pick", stop);
}
/** The gesture was taken away (a scroll, a system one): nothing was chosen. */
function dropEffort() {
  heldEffort.value = undefined;
}
const effortVivid = computed(() => effortVividAt(effortStops.value, effortIndex.value, effortStop.value));
</script>

<template>
  <ChipMenu
    class="chat-effort"
    :inline-panel="inlinePanel"
    :caption="t('Thinking depth')"
    :class="{ vivid: effortVivid }"
    :label="mobile && !inlinePanel && !effortStop ? '' : effortName"
    :active="!!live"
    :disabled="!configurable"
    :title="
      configurable
        ? `${t('Thinking depth')} · ${effortSetting}`
        : `${t('Thinking depth')} · ${effortSetting}\n${t('Wait for the current turn and approvals to finish before changing this.')}`
    "
    ><template #mark><Icon :name="effortVivid ? 'spark' : 'gauge'" :size="12" /></template>
    <div class="chat-effort-body">
      <p v-if="manual" class="chat-effort-note">
        {{ t("Actual effort support depends on the endpoint and model.") }}
      </p>
      <header>
        <strong>{{ t("Thinking depth") }}</strong><em :title="effortSetting">{{ effortSetting }}</em>
      </header>
      <div class="chat-effort-slider" :style="{ '--effort-fill': effortFill }">
        <span class="chat-effort-track"
          ><i
            v-for="(stop, index) in effortStops"
            :key="stop || 'default'"
            :style="{
              left: effortStops.length < 2 ? '50%' : (index / (effortStops.length - 1)) * 100 + '%',
            }" /></span
        ><span class="chat-effort-fill" /><span class="chat-effort-thumb" /><input
          type="range"
          min="0"
          :max="effortStops.length - 1"
          step="1"
          :value="effortIndex"
          :disabled="!adjustable"
          :aria-label="t('Thinking depth')"
          :aria-valuetext="effortSetting"
          @input="dragEffort"
          @change="commitEffort"
          @pointerup="commitEffort"
          @blur="commitEffort"
          @pointercancel="dropEffort"
        />
      </div>
      <footer>
        <span>{{ t("Faster") }}</span><span>{{ t("Smarter") }}</span>
      </footer>
    </div></ChipMenu
  >
</template>

<style scoped>
/* The pane's defaults for its controls (ChatSessionPane). Its scoped rules do
   not reach into this component, so they are repeated here, first, where the
   pane has them. */
.chat-pane button:disabled {
  cursor: not-allowed;
  opacity: 0.5;
}
.chat-pane button:focus-visible,
.chat-pane input:is([type="checkbox"], [type="radio"], [type="range"]):focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 3px;
}
@media (prefers-reduced-motion: reduce) {
  .chat-pane * {
    scroll-behavior: auto;
  }
}
.chat-effort :deep(.chip-menu-panel) {
  padding: 13px 14px 10px;
}
.chat-effort-note {
  font-size: var(--text-xs);
  color: var(--muted);
  line-height: 1.5;
  margin: 0 0 10px;
}
.chat-effort-body {
  width: 248px;
  max-width: 74cqw;
}

.chat-effort-body header {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 11px;
}
.chat-effort-body header strong {
  flex: none;
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--ink);
}
/* One line whatever it says: a second would move the slider under the hand. */
.chat-effort-body header em {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-style: normal;
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--teal);
}
.chat-effort.vivid .chat-effort-body header em {
  background: linear-gradient(92deg, var(--accent-ink), #4f7fd8);
  -webkit-background-clip: text;
  background-clip: text;
  color: transparent;
}
.chat-effort-body footer {
  display: flex;
  justify-content: space-between;
  margin-top: 7px;
  font-size: var(--text-xs);
  color: var(--muted);
}
/* A real range input stays on top, invisible: dragging, clicking the track and
   arrow keys keep working while the pill below is free to be styled. */
.chat-effort-slider {
  position: relative;
  height: 26px;
  display: flex;
  align-items: center;
  /* The knob is moved by a share of this width. */
  container-type: inline-size;
}
.chat-effort-track {
  position: absolute;
  inset: 0;
  border-radius: var(--radius-lg);
  background: var(--fill-hover);
}
.chat-effort-track i {
  position: absolute;
  top: 50%;
  width: 4px;
  height: 4px;
  margin: -2px 0 0 -2px;
  border-radius: 50%;
  background: var(--line-strong);
}
.chat-effort-track i:first-child {
  margin-left: 5px;
}
.chat-effort-track i:last-child {
  margin-left: -9px;
}
.chat-effort-fill {
  position: absolute;
  left: 0;
  top: 0;
  bottom: 0;
  border-radius: var(--radius-lg);
  width: calc(11px + (100% - 22px) * var(--effort-fill));
  min-width: 26px;
  background: var(--teal);
  transition:
    width var(--duration-fast) ease,
    box-shadow var(--duration-fast) ease;
}
/* The charged look lies over the plain fill and fades: a gradient cannot be
   transitioned to a colour, and the bar went blank for a moment on the way. */
.chat-effort-fill::after {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: inherit;
  background: linear-gradient(92deg, var(--accent-ink), #3f9fd0 62%, #6b6ee0);
  opacity: 0;
  transition: opacity var(--duration-fast) ease;
}
/* No wider than the knob: moved along, a wider box would give the menu
   something to scroll sideways to. */
.chat-effort-thumb {
  --knob: 22px;
  /* The pulse's ring, 3px and 7px past the knob. */
  --ring: 1.273;
  --ring-wide: 1.636;
  position: absolute;
  top: calc(50% - var(--knob) / 2);
  left: 0;
  width: var(--knob);
  height: var(--knob);
  transform: translateX(calc((100cqw - var(--knob)) * var(--effort-fill)));
  transition: transform var(--duration-fast) ease;
}
.chat-effort-thumb::before,
.chat-effort.vivid .chat-effort-thumb::after {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: 50%;
}
.chat-effort-thumb::before {
  background: var(--surface);
  box-shadow: var(--shadow-md);
}
.chat-effort-slider input {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  margin: 0;
  opacity: 0;
  cursor: grab;
  -webkit-appearance: none;
  appearance: none;
}
.chat-effort-slider input:active {
  cursor: grabbing;
}
.chat-effort-slider input:disabled {
  cursor: not-allowed;
}
/* The input comes last, so its state is asked of the slider. */
.chat-effort-slider:has(input:disabled) :is(.chat-effort-fill, .chat-effort-thumb) {
  opacity: 0.45;
}
.chat-effort-slider:has(input:focus-visible) .chat-effort-thumb::before {
  outline: 2px solid var(--focus);
  outline-offset: 2px;
}
/* The top levels cost real time and money, so they read as charged rather than
   as one more step: a gradient, a lift, and a slow pulse. */
.chat-effort.vivid .chat-effort-fill {
  box-shadow: 0 0 16px #4f8fd855;
}
.chat-effort.vivid .chat-effort-fill::after {
  opacity: 1;
}
.chat-effort.vivid .chat-effort-thumb::before {
  box-shadow: 0 1px 6px #243b4c33;
}
/* Its ring: 3px wide at rest, 7px and fainter at the top of the pulse. */
.chat-effort.vivid .chat-effort-thumb::after {
  z-index: -1;
  background: #6b6ee0;
  opacity: 0.18;
  transform: scale(var(--ring));
  animation: effort-pulse 2.4s ease-in-out infinite;
}
@media (prefers-reduced-motion: reduce) {
  .chat-effort-fill,
  .chat-effort-fill::after,
  .chat-effort-thumb {
    transition: none;
  }
  .chat-effort.vivid .chat-effort-thumb::after {
    animation: none;
  }
}
@media (pointer: coarse) {
  /* A finger needs a taller pill to drag along. */
  .chat-effort-body {
    width: 256px;
  }
  .chat-effort-slider {
    height: 34px;
  }
  .chat-effort-track,
  .chat-effort-fill {
    border-radius: var(--radius-xl);
  }
  .chat-effort-fill {
    width: calc(14px + (100% - 28px) * var(--effort-fill));
    min-width: 34px;
  }
  .chat-effort-thumb {
    --knob: 28px;
    --ring: 1.214;
    --ring-wide: 1.5;
  }
}
/* Depth: the slider at full width, sized for a thumb. */
.chat-composer.is-phone .chat-effort-body {
  width: auto;
  max-width: none;
  padding: 8px 12px 10px;
}
.chat-composer.is-phone .chat-effort-body header strong,
.chat-composer.is-phone .chat-effort-body header em {
  font-size: var(--text-lg);
}
.chat-composer.is-phone .chat-effort-body footer {
  font-size: var(--text-sm);
}
@keyframes effort-pulse {
  50% {
    opacity: 0.08;
    transform: scale(var(--ring-wide));
  }
}
</style>
