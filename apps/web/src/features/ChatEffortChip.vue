<script setup lang="ts">
/**
 * The composer's chip for how the model works: its thinking depth, and whether
 * it is asked to be Fast. Each has its half of one panel, and neither changes
 * the other. What the client or the model does not offer is left out, and with
 * nothing to offer there is no chip.
 *
 * The depth is a slider over the levels the model in use offers, with "leave it
 * to the client" as its first stop. The chip only says which level was picked;
 * sending it is the session's. Fast is read and written here (codex-speed.ts).
 */
import { computed, ref, useId } from "vue";
import ChipMenu from "./ChipMenu.vue";
import { fastRefusal, offersFast, speedRequested, useCodexSpeed } from "./codex-speed";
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
  /** The levels on offer, as the model or the endpoint names them; none, and there is no slider. */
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
  /** No turn or approval is in the way of another depth. Fast can be switched all the same, for the next turn. */
  configurable: boolean;
  /** The slider moves: a level can be sent now. */
  adjustable: boolean;
  /** The session whose Fast is shown with the depth: a Codex one. */
  speedOf?: string;
  /** That session's configuration. */
  revision?: number;
  /** Counted up when its speed may have changed. */
  speedRefresh?: number;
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

const {
  live: speed,
  choosing,
  saving,
  error: speedError,
  refresh: refreshSpeed,
  choose,
} = useCodexSpeed({
  sessionId: () => props.speedOf,
  revision: () => props.revision,
  refresh: () => props.speedRefresh,
});
/** Whether there is a Fast is known, or cannot be had. */
defineExpose({ known: computed(() => !!speed.value || !!speedError.value) });
const fast = computed(() => !!speed.value?.fast);
/** There is a switch. Without an answer there is one only to say why it cannot be had. */
const fastOffered = computed(() => (speed.value ? offersFast(speed.value) : !!speedError.value));
/** Chosen, which is what the chip's bolt stands for; what the model is without is not on, whatever was chosen. */
const fastOn = computed(() => fast.value && fastOffered.value);
/** It can always be turned off, and on only where it would be sent. */
const fastLocked = computed(() => !speed.value || (!fast.value && !speed.value.supported));
/** One paragraph on where things stand, above nothing that moves: it is the same before and after a press. */
const fastStatus = computed(() => {
  const now = speed.value;
  if (!now) return "";
  if (now.supported == null) return t("Checking Fast support…");
  const said = now.busy || now.unsent ? t(speedRequested(now)) : "";
  const lines = now.supported
    ? [said, now.busy && t("Changes apply next turn.")]
    : (now.fast || now.unread) && [
        said,
        t(fastRefusal({ unknownModel: now.unknown_model, unread: now.unread })),
        t("The next turn uses Standard."),
      ];
  return (lines || []).filter(Boolean).join(" ");
});
/** Why Fast is chosen and the next turn would not have it, or what the last one failed with. */
const fastTrouble = computed(() => {
  if (speedError.value) return t(speedError.value);
  if (!fastOn.value) return "";
  if (speed.value?.supported === false) return fastStatus.value;
  return speed.value?.failed ? t("Fast request failed. Choose Standard or check access before retrying.") : "";
});
/** The panel has something on Fast: its switch, or why one that was chosen is gone. */
const fastShown = computed(() => fastOffered.value || !!fastStatus.value);
function switchFast(event: Event) {
  const box = event.target as HTMLInputElement,
    on = box.checked;
  // The box flipped itself; one press at a time is on its way.
  if (saving.value) box.checked = !!choosing.value;
  else
    void choose(on).then(() => {
      box.checked = fast.value;
    });
}
const fastNote = useId();

/** Whether anything is on offer. A Fast still being looked up does not draw a chip it may take away again. */
const shown = computed(
  () => !!props.choices.length || (fastOffered.value && (speed.value?.supported != null || !!speedError.value)),
);
const caption = computed(() => (props.choices.length ? t("Thinking depth") : t("Codex speed")));
const label = computed(() => {
  if (!props.choices.length) return speed.value ? (fastOn.value ? "Fast" : "Standard") : t("Speed unavailable");
  return mobile.value && !props.inlinePanel && !effortStop.value ? "" : effortName.value;
});
const title = computed(() => {
  const parts = [caption.value, props.choices.length ? effortSetting.value : label.value];
  if (props.choices.length && fastOffered.value && speed.value) parts.push(fastOn.value ? t("Fast on") : t("Fast off"));
  const lines = [parts.join(" · ")];
  if (fastTrouble.value) lines.push(fastTrouble.value);
  if (props.choices.length && !props.configurable)
    lines.push(t("Wait for the current turn and approvals to finish before changing this."));
  return lines.join("\n");
});
</script>

<template>
  <ChipMenu
    v-if="shown"
    class="chat-effort"
    :inline-panel="inlinePanel"
    :caption="caption"
    :class="{ vivid: effortVivid, 'fast-on': fastOn }"
    :label="label"
    :active="choices.length ? !!live : fastOn"
    :tone="fastTrouble ? 'danger' : undefined"
    :disabled="!configurable && !fastShown"
    :title="title"
    @opened="refreshSpeed"
    ><template #mark
      ><Icon v-if="choices.length" :name="effortVivid ? 'spark' : 'gauge'" :size="12" /><Icon
        v-else
        class="chat-fast-mark"
        name="bolt"
        :size="13" /></template
    ><template v-if="choices.length && fastOn" #badge><Icon class="chat-fast-mark" name="bolt" :size="12" /></template>
    <div v-if="choices.length" class="chat-effort-body">
      <p v-if="manual" class="chat-effort-note">
        {{ t("Actual effort support depends on the endpoint and model.") }}
      </p>
      <p v-if="!configurable && fastShown" class="chat-effort-note">
        {{ t("Wait for the current turn and approvals to finish before changing this.") }}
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
    </div>
    <div v-if="fastShown" class="chat-fast">
      <label v-if="fastOffered" class="chat-fast-row">
        <span
          ><strong><Icon name="bolt" :size="13" />{{ t("Fast mode") }}</strong
          ><small :id="fastNote">{{
            t("Fast uses more allowance or credits. Thinking depth stays the same.")
          }}</small></span
        ><input
          type="checkbox"
          class="preference-switch"
          role="switch"
          :checked="choosing ?? fast"
          :disabled="fastLocked"
          :aria-busy="saving"
          :aria-label="t('Fast mode')"
          :aria-describedby="fastNote"
          @change="switchFast"
        />
      </label>
      <p v-if="fastTrouble" role="alert">{{ fastTrouble }}</p>
      <p v-else-if="fastStatus" role="status">{{ fastStatus }}</p>
      <p v-if="speed?.supported && speed.unstated">
        {{ t("This endpoint does not say whether it supports Fast. It decides whether Fast takes effect.") }}
      </p>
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
/* Fast: the other half of the panel. Its row is one label, so all of it can be pressed. */
.chat-fast {
  width: 248px;
  max-width: 74cqw;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--ink-soft);
  white-space: normal;
}
.chat-effort-body + .chat-fast {
  margin-top: 12px;
  padding-top: 11px;
  border-top: 1px solid var(--line);
}
.chat-fast-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  cursor: pointer;
}
.chat-fast-row:has(input:disabled) {
  cursor: default;
}
.chat-fast-row > span {
  min-width: 0;
}
.chat-fast-row strong {
  display: flex;
  align-items: center;
  gap: 5px;
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--ink);
}
.chat-fast-row strong svg {
  --icon-color: var(--muted);
}
.chat-fast-row small {
  display: block;
  margin-top: 2px;
  font-size: var(--text-xs);
  color: var(--muted);
}
.chat-fast p {
  margin: 7px 0 0;
}
.chat-fast [role="alert"] {
  color: var(--danger-ink);
}
.chat-fast [role="status"] {
  color: var(--ink);
}
/* On, the bolt is solid, on the chip and in the panel: seen without the word. */
.chat-effort.fast-on .chat-fast-mark,
.chat-effort.fast-on .chat-fast-row strong svg {
  --icon-color: var(--accent);
  fill: currentColor;
}
.chat-effort.is-danger .chat-fast-mark {
  --icon-color: var(--danger-ink);
}
.preference-switch {
  appearance: none;
  flex: none;
  position: relative;
  width: 38px;
  height: 22px;
  margin: 0;
  border-radius: var(--radius-md);
  background: var(--line-strong);
  cursor: pointer;
  transition: background var(--duration-fast);
}
.preference-switch::after {
  content: "";
  position: absolute;
  top: 2px;
  left: 2px;
  width: 18px;
  height: 18px;
  border-radius: 50%;
  background: var(--surface);
  box-shadow: var(--shadow-sm);
  transition: transform var(--duration-fast);
}
.preference-switch:checked {
  background: var(--teal);
}
.preference-switch:checked::after {
  transform: translateX(16px);
}
.preference-switch:disabled {
  cursor: default;
  opacity: 0.5;
}
.preference-switch:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 2px;
}
@media (pointer: coarse) {
  .chat-fast {
    width: 256px;
  }
  .chat-fast-row {
    min-height: 48px;
  }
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
.chat-composer.is-phone .chat-fast {
  width: auto;
  max-width: none;
  margin: 0 12px;
  padding: 8px 0 10px;
  font-size: var(--text-sm);
}
.chat-composer.is-phone .chat-effort-body + .chat-fast {
  margin-top: 4px;
  padding-top: 12px;
}
.chat-composer.is-phone .chat-fast-row {
  min-height: 48px;
}
.chat-composer.is-phone .chat-fast-row strong {
  font-size: var(--text-lg);
}
.chat-composer.is-phone .chat-fast-row small {
  font-size: var(--text-sm);
}
@keyframes effort-pulse {
  50% {
    opacity: 0.08;
    transform: scale(var(--ring-wide));
  }
}
</style>
