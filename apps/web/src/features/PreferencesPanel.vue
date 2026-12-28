<script setup lang="ts">
import SlotStepper from "./SlotStepper.vue";
import {
  DEFAULT_IDLE_STOP_MINUTES,
  DEFAULT_NATIVE_CHATS,
  DEFAULT_REVIEW_MAX_DURATION_SECS,
  DEFAULT_REVIEW_MAX_TOOL_CALLS,
  IDLE_STOP_CHOICES,
  endpointLimits,
  MAX_WORKER_SLOTS,
  NATIVE_CHAT_LIMITS,
  REVIEW_DURATION_CHOICES,
  REVIEW_TOOL_CALL_CHOICES,
  refreshSchedulerSettings,
  schedulerReady,
  schedulerSaving,
  schedulerSettings,
  slotsForOthers,
  slotsForOthersText,
  updateSchedulerSettings,
  type SchedulerSettings,
} from "./orchestrator";

function saveWorkerLimit(event: Event, endpointId?: string) {
  const select = event.target as HTMLSelectElement;
  const limit = select.value ? Number(select.value) : null;
  const settings = schedulerSettings.value;
  select.value = String((endpointId ? settings.per_endpoint?.[endpointId] : settings.account_soft_limit) ?? "");
  void updateSchedulerSettings(current =>
    endpointId ? { per_endpoint: endpointLimits(current, endpointId, limit) } : { account_soft_limit: limit },
  ).catch(() => showToast(t("Could not save worker slots"), { tone: "error" }));
}

function saveNativeChatLimit(event: Event) {
  const select = event.target as HTMLSelectElement;
  const limit = Number(select.value);
  // Shown as saved only once it is: until then the select keeps the limit in force.
  select.value = String(schedulerSettings.value.native_chat_limit ?? "");
  void updateSchedulerSettings(() => ({ native_chat_limit: limit })).catch(() =>
    showToast(t("Could not save the native process limit"), { tone: "error" }),
  );
}

function saveIdleStop(event: Event) {
  const select = event.target as HTMLSelectElement;
  const minutes = Number(select.value);
  select.value = String(schedulerSettings.value.idle_stop_minutes ?? "");
  void updateSchedulerSettings(() => ({ idle_stop_minutes: minutes })).catch(() =>
    showToast(t("Could not save automatic sleep"), { tone: "error" }),
  );
}

function idleStopLabel(minutes: number) {
  if (minutes === 0) return t("Off");
  const label = t("{n} min", { n: minutes });
  return minutes === DEFAULT_IDLE_STOP_MINUTES ? t("{n} (default)", { n: label }) : label;
}

function saveReviewToolCalls(event: Event) {
  const select = event.target as HTMLSelectElement;
  const limit = Number(select.value);
  select.value = String(schedulerSettings.value.review_max_tool_calls ?? "");
  void updateSchedulerSettings(() => ({ review_max_tool_calls: limit })).catch(() =>
    showToast(t("Could not save review budget"), { tone: "error" }),
  );
}

function saveReviewDuration(event: Event) {
  const select = event.target as HTMLSelectElement;
  const seconds = Number(select.value);
  select.value = String(schedulerSettings.value.review_max_duration_secs ?? "");
  void updateSchedulerSettings(() => ({ review_max_duration_secs: seconds })).catch(() =>
    showToast(t("Could not save review budget"), { tone: "error" }),
  );
}

function reviewDurationLabel(seconds: number) {
  const minutes = Math.round(seconds / 60);
  const label = seconds % 60 === 0 ? t("{n} min", { n: minutes }) : `${seconds}s`;
  return seconds === DEFAULT_REVIEW_MAX_DURATION_SECS ? t("{n} (default)", { n: label }) : label;
}

import { computed, nextTick, onMounted, ref, watch } from "vue";
import {
  setTerminalThemePreference,
  setThemePreference,
  terminalThemePreference,
  themePreference,
  type TerminalThemePreference,
  type ThemePreference,
} from "./theme";
import { RECENT_DAY_CHOICES, recentDays, setRecentDays, type RecentDays } from "./recent-sessions";
import {
  CHAT_FONTS,
  INTERFACE_FONTS,
  PALETTES,
  TEXT_SCALES,
  chatFont,
  interfaceFont,
  palette,
  setChatFont,
  setInterfaceFont,
  setPalette,
  setTextScale,
  textScale,
  type ChatFont,
  type InterfaceFont,
  type Palette,
  type TextScale,
} from "./appearance";
import { desktopNotifications, notificationSupport, setDesktopNotifications } from "./attention";
import type { EndpointProfile } from "@tendly/protocol";
import ProviderIcon from "./ProviderIcon.vue";
import Icon from "./Icon.vue";
import Skeleton from "./Skeleton.vue";
import { useDelayed } from "./delayed";
import InlineError from "./InlineError.vue";
import { explainError, type Explained } from "./explain-error";
import { errorMessage, json, providerLabel, request } from "./api";
import { showToast } from "./toasts";
import { REASONING_EFFORTS, effortLabel } from "./reasoning-effort";
import {
  loadPreferences,
  preferences,
  savePreferences,
  type PreferenceProvider,
  type Preferences,
} from "./preferences";
import { backendCapabilities } from "./backend-capabilities";
import { AGENT_CLIENTS, clientInfo, clientTone } from "./clients";
import { addHostRoot, loadHostRoots, removeHostRoot, type HostRoots } from "./host-roots";
import { useI18n } from "../i18n";

/**
 * Defaults for new sessions: which account, how deeply to think, and how
 * tools are approved. Each takes effect when a session is created or
 * started; the dialog and the session's own chips can still change it.
 * A change saves at once -- there is nothing to lose by not asking.
 */
defineProps<{ profiles: EndpointProfile[] }>();
const { t, locale, setLocale } = useI18n();
const PERMISSION_LABELS: Record<string, string> = {
  ask: "Ask every time",
  plan: "Plan first",
  accept_edits: "Accept edits",
  danger: "Never ask",
};
const PALETTE_LABELS: Record<Palette, string> = {
  dock: "Dock · warm paper, teal",
  slate: "Slate · cool grey, blue",
  ember: "Ember · charcoal, coral",
};
const FONT_LABELS: Record<InterfaceFont, string> = {
  "instrument-sans": "Instrument Sans",
  inter: "Inter",
  geist: "Geist",
  "dm-sans": "DM Sans",
  system: "System",
};
const CHAT_FONT_LABELS: Record<ChatFont, string> = {
  interface: "Match interface",
  lora: "Lora · serif",
  serif: "System serif",
};
const SCALE_LABELS: Record<TextScale, string> = {
  small: "Small",
  default: "Default",
  large: "Large",
  larger: "Larger",
  largest: "Largest",
};
const loaded = ref(false),
  saving = ref(false),
  error = ref("");
// Every choice saves as it is made, anywhere down the page: say so where
// every save does rather than at the top, which may be scrolled away.
watch(error, message => {
  if (message) {
    showToast(t(message), { tone: "error" });
    error.value = "";
  }
});
onMounted(async () => {
  void refreshSchedulerSettings().catch(() => showToast(t("Could not load worker slots"), { tone: "error" }));
  await loadPreferences(true);
  loaded.value = true;
});

/** Why the last choice was not saved, said under the row it was made in. */
const failed = ref<{ at: string; error: Explained }>();
/**
 * Saves one choice made at `control`, whose row is `at` and called `name`;
 * `held` reads that choice. Not saved, the control goes back to what the server
 * has: asked again, as an answer that was lost may have been a yes.
 */
async function save(
  at: string,
  name: string,
  control: HTMLElement,
  held: (from: Preferences) => unknown,
  change: (next: Preferences) => void,
) {
  const next: Preferences = JSON.parse(JSON.stringify(preferences.value));
  change(next);
  saving.value = true;
  failed.value = undefined;
  try {
    await savePreferences(next);
    showToast(t("Saved"));
  } catch (cause) {
    await loadPreferences(true);
    if (held(preferences.value) === held(next)) showToast(t("Saved"));
    else failed.value = { at, error: explainError(t("save “{name}”", { name: t(name) }), cause) };
  } finally {
    saving.value = false;
  }
  await nextTick();
  // It was disabled meanwhile, which takes the focus off it.
  if (document.activeElement === document.body) control.focus();
}
const update = (provider: PreferenceProvider, field: "effort" | "permission", control: HTMLSelectElement) =>
  save(
    `${provider}.${field}`,
    field === "effort" ? "Default thinking depth" : "Default permission",
    control,
    from => from[provider][field] || "",
    next => {
      if (control.value) next[provider][field] = control.value;
      else delete next[provider][field];
    },
  );
const SWITCHES = {
  agent_tools: "Tendly tools for agents",
  cross_review: "Cross-review code tickets",
  auto_deliver_low_risk: "Deliver low-risk tickets automatically",
  resource_monitoring: "Resource monitoring",
} as const;
type Switch = keyof typeof SWITCHES;
/** Off is stored as `false`; on is the default, so it is stored as nothing. */
async function setSwitch(key: Switch, box: HTMLInputElement) {
  const on = box.checked;
  await save(
    key,
    SWITCHES[key],
    box,
    from => from[key] !== false,
    next => {
      if (on) delete next[key];
      else next[key] = false;
    },
  );
  // The box flipped itself; Vue sees no change to put back.
  box.checked = preferences.value[key] !== false;
}
/** Clearing asks twice: the first press arms it for a few seconds. */
const clearArmed = ref(false),
  clearing = ref(false),
  cleared = ref(false);
let disarm: ReturnType<typeof setTimeout> | undefined;
async function clearHistory() {
  if (!clearArmed.value) {
    clearArmed.value = true;
    cleared.value = false;
    disarm = setTimeout(() => {
      clearArmed.value = false;
    }, 4000);
    return;
  }
  if (disarm) clearTimeout(disarm);
  clearArmed.value = false;
  clearing.value = true;
  error.value = "";
  try {
    await request("/host/resources/history", { method: "DELETE" });
    cleared.value = true;
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    clearing.value = false;
  }
}
const pick = (provider: PreferenceProvider, field: "effort" | "permission") => (event: Event) =>
  update(provider, field, event.target as HTMLSelectElement);
/** Desktop notifications need a secure page and the browser's permission; the row says which is missing. */
const support = ref(notificationSupport());
const notificationsPossible = computed(
  () => support.value !== "unsupported" && support.value !== "insecure" && support.value !== "denied",
);
const notificationNote = computed(
  () =>
    ({
      unsupported: "This browser cannot show notifications.",
      insecure: "Browsers allow notifications only over https or on localhost.",
      denied: "This browser blocks notifications for this page; allow them in its site settings.",
      default: "When a session needs you while this page is in the background.",
      granted: "When a session needs you while this page is in the background.",
    })[support.value],
);
async function toggleNotifications(on: boolean) {
  await setDesktopNotifications(on);
  support.value = notificationSupport();
}
/** Temporary read-only grants for the file preview, so they can be seen and ended. */
const hostGrants = ref<Array<{ path: string; directory: boolean }>>([]);
async function loadGrants() {
  try {
    hostGrants.value = await request("/host/grants");
  } catch {
    hostGrants.value = [];
  }
}
async function revokeGrants() {
  try {
    hostGrants.value = await request("/host/grants/all", json("DELETE"));
  } catch {
    /* Left as listed. */
  }
}
/** Where workspaces may be: the configured folders, and those added here. */
const hostRoots = ref<HostRoots | null>(null),
  newRoot = ref(""),
  rootBusy = ref(false);
async function loadRoots() {
  if (backendCapabilities.hostRoots)
    try {
      hostRoots.value = await loadHostRoots();
    } catch {
      hostRoots.value = null;
    }
}
onMounted(async () => {
  await Promise.all([loadGrants(), loadRoots()]);
  placed.value = true;
});
async function changeRoots(change: () => Promise<HostRoots>, clear = false) {
  rootBusy.value = true;
  try {
    hostRoots.value = await change();
    if (clear) newRoot.value = "";
    showToast(t("Saved"));
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    rootBusy.value = false;
  }
}
/**
 * How tall the temporary grants and the folders are is known once they have
 * answered. What is below them is drawn after that, so that it stays where it
 * is; but one that never answers does not keep the rest away.
 */
const placed = ref(false);
const waited = useDelayed(() => !placed.value, 5000);
/** An older server leaves out what it cannot change. Until it has answered, the row holds its place. */
const offered = (key: keyof SchedulerSettings) => !schedulerReady.value || schedulerSettings.value[key] !== undefined;
</script>

<template>
  <section class="preferences-page">
    <div class="settings-lead">
      <p>
        {{
          t(
            "What a new session starts with. The new-session dialog and each session's own controls can still change it.",
          )
        }}
      </p>
    </div>
    <article id="super-agent" class="preference-card">
      <header>
        <span class="preference-mark general"><Icon name="superAgent" :size="17" /></span>
        <strong>{{ t("Super agent") }}</strong>
      </header>
      <div class="preference-row">
        <span>
          <strong>{{ t("Concurrent workers") }}</strong>
          <small>{{ t("Reviews count too. Reducing the limit lets running work finish.") }}</small>
          <small v-if="slotsForOthers()" data-remote-runs>{{
            t("{total} in use now, {remote}", {
              total: schedulerSettings.slots_in_use?.total ?? 0,
              remote: slotsForOthersText(t),
            })
          }}</small>
        </span>
        <SlotStepper />
      </div>
      <div class="preference-row">
        <span>
          <strong>{{ t("Quota reserve") }}</strong>
          <small>{{ t("New workers wait when quota falls below this reserve.") }}</small>
        </span>
        <SlotStepper reserve />
      </div>
      <!-- Only where the server can change it: an older one keeps the limit it was built with. -->
      <label v-if="offered('native_chat_limit')" class="preference-row">
        <span>
          <strong>{{ t("Native process limit") }}</strong>
          <small>{{
            t(
              "The most client processes (Claude Code, Codex, agy and the like) alive on this machine at once, your own sessions included. Raising it uses more memory and CPU; lowering it ends nothing that is running.",
            )
          }}</small>
        </span>
        <select
          data-native-chat-limit
          :value="schedulerSettings.native_chat_limit"
          :disabled="!schedulerReady || schedulerSaving"
          @change="saveNativeChatLimit"
        >
          <option
            v-if="
              schedulerSettings.native_chat_limit !== undefined &&
              !NATIVE_CHAT_LIMITS.some(n => n === schedulerSettings.native_chat_limit)
            "
            :value="schedulerSettings.native_chat_limit"
          >
            {{ schedulerSettings.native_chat_limit }}
          </option>
          <option v-for="n in NATIVE_CHAT_LIMITS" :key="n" :value="n">
            {{ n === DEFAULT_NATIVE_CHATS ? t("{n} (default)", { n }) : n }}
          </option>
        </select>
      </label>
      <label v-if="offered('idle_stop_minutes')" class="preference-row">
        <span>
          <strong>{{ t("Put idle helpers to sleep") }}</strong>
          <small>{{
            t(
              "Stops the worker of a delivered or cancelled ticket, or a reviewer with nothing left to review, once it has been idle this long. Its history stays and it resumes when you or the super agent write to it. At the native process limit, the ones idle longest make room first.",
            )
          }}</small>
        </span>
        <select
          data-idle-stop
          :value="schedulerSettings.idle_stop_minutes"
          :disabled="!schedulerReady || schedulerSaving"
          @change="saveIdleStop"
        >
          <option
            v-if="
              schedulerSettings.idle_stop_minutes !== undefined &&
              !IDLE_STOP_CHOICES.some(n => n === schedulerSettings.idle_stop_minutes)
            "
            :value="schedulerSettings.idle_stop_minutes"
          >
            {{ idleStopLabel(schedulerSettings.idle_stop_minutes) }}
          </option>
          <option v-for="n in IDLE_STOP_CHOICES" :key="n" :value="n">{{ idleStopLabel(n) }}</option>
        </select>
      </label>
      <label v-if="offered('review_max_tool_calls')" class="preference-row">
        <span>
          <strong>{{ t("Review tool-call limit") }}</strong>
          <small>{{ t("Maximum tool calls a reviewer may make in one round before it must conclude.") }}</small>
        </span>
        <select
          data-review-tool-limit
          :value="schedulerSettings.review_max_tool_calls"
          :disabled="!schedulerReady || schedulerSaving"
          @change="saveReviewToolCalls"
        >
          <option
            v-if="
              schedulerSettings.review_max_tool_calls !== undefined &&
              !REVIEW_TOOL_CALL_CHOICES.some(n => n === schedulerSettings.review_max_tool_calls)
            "
            :value="schedulerSettings.review_max_tool_calls"
          >
            {{ schedulerSettings.review_max_tool_calls }}
          </option>
          <option v-for="n in REVIEW_TOOL_CALL_CHOICES" :key="n" :value="n">
            {{ n === DEFAULT_REVIEW_MAX_TOOL_CALLS ? t("{n} (default)", { n }) : n }}
          </option>
        </select>
      </label>
      <label v-if="offered('review_max_duration_secs')" class="preference-row">
        <span>
          <strong>{{ t("Review duration limit") }}</strong>
          <small>{{ t("Maximum wall-clock time a review round may run before timing out without a verdict.") }}</small>
        </span>
        <select
          data-review-duration-limit
          :value="schedulerSettings.review_max_duration_secs"
          :disabled="!schedulerReady || schedulerSaving"
          @change="saveReviewDuration"
        >
          <option
            v-if="
              schedulerSettings.review_max_duration_secs !== undefined &&
              !REVIEW_DURATION_CHOICES.some(n => n === schedulerSettings.review_max_duration_secs)
            "
            :value="schedulerSettings.review_max_duration_secs"
          >
            {{ reviewDurationLabel(schedulerSettings.review_max_duration_secs) }}
          </option>
          <option v-for="n in REVIEW_DURATION_CHOICES" :key="n" :value="n">{{ reviewDurationLabel(n) }}</option>
        </select>
      </label>
      <label v-if="offered('account_soft_limit')" class="preference-row">
        <span>
          <strong>{{ t("Maximum per subscription account") }}</strong>
          <small>{{
            t(
              "Workers on all endpoints using the same sign-in count together. Service limits and quota reserves still apply.",
            )
          }}</small>
        </span>
        <select
          data-account-limit
          :value="schedulerSettings.account_soft_limit ?? ''"
          :disabled="!schedulerReady || schedulerSaving"
          @change="saveWorkerLimit($event)"
        >
          <option value="">{{ t("Unlimited") }}</option>
          <option
            v-if="(schedulerSettings.account_soft_limit ?? 0) > MAX_WORKER_SLOTS"
            :value="schedulerSettings.account_soft_limit"
          >
            {{ schedulerSettings.account_soft_limit }}
          </option>
          <option v-for="n in MAX_WORKER_SLOTS" :key="n" :value="n">{{ n }}</option>
        </select>
      </label>
      <details>
        <summary class="preference-row">
          <span
            ><strong>{{ t("Maximum per endpoint") }}</strong>
            <small>{{
              t("Unlimited removes only the endpoint limit. Account and overall limits still apply.")
            }}</small></span
          >
          <Icon name="chevron" :size="14" />
        </summary>
        <div v-for="profile in profiles" :key="profile.id">
          <label class="preference-row">
            <span
              ><strong><ProviderIcon :provider="profile.provider" :size="15" /> {{ profile.name }}</strong></span
            >
            <select
              :value="schedulerSettings.per_endpoint?.[profile.id] ?? ''"
              :disabled="!schedulerReady || schedulerSaving"
              @change="saveWorkerLimit($event, profile.id)"
            >
              <option value="">{{ t("Unlimited") }}</option>
              <option
                v-if="(schedulerSettings.per_endpoint?.[profile.id] ?? 0) > MAX_WORKER_SLOTS"
                :value="schedulerSettings.per_endpoint?.[profile.id]"
              >
                {{ schedulerSettings.per_endpoint?.[profile.id] }}
              </option>
              <option v-for="n in MAX_WORKER_SLOTS" :key="n" :value="n">{{ n }}</option>
            </select>
          </label>
        </div>
        <p v-if="!profiles.length" class="preference-row">{{ t("No endpoint profiles") }}</p>
      </details>
    </article>
    <!-- The interface language belongs to this browser, not the server: it is
         a per-viewer choice, and a phone and a laptop may well differ. The
         appearance is kept by the server, like the rest of the preferences. -->
    <article class="preference-card">
      <header>
        <span class="preference-mark general"><Icon name="settings" :size="17" /></span
        ><strong>{{ t("General") }}</strong>
      </header>
      <label class="preference-row">
        <span
          ><strong>{{ t("Language") }}</strong
          ><small>{{ t("For this browser.") }}</small></span
        >
        <select
          :value="locale"
          :aria-label="t('Language')"
          @change="setLocale(($event.target as HTMLSelectElement).value === 'en' ? 'en' : 'zh-CN')"
        >
          <option value="zh-CN" lang="zh-CN">中文</option>
          <option value="en" lang="en">English</option>
        </select>
      </label>
      <label class="preference-row">
        <span
          ><strong>{{ t("Desktop notifications") }}</strong
          ><small>{{ t(notificationNote) }}</small></span
        >
        <select
          :value="desktopNotifications ? 'on' : 'off'"
          :disabled="!notificationsPossible"
          :aria-label="t('Desktop notifications')"
          @change="toggleNotifications(($event.target as HTMLSelectElement).value === 'on')"
        >
          <option value="off">{{ t("Off") }}</option>
          <option value="on">{{ t("On") }}</option>
        </select>
      </label>
      <label class="preference-row">
        <span
          ><strong>{{ t("Fold idle sessions") }}</strong
          ><small>{{
            t("Sessions not used for this long move under Earlier in the sidebar. For this browser.")
          }}</small></span
        >
        <select
          :value="recentDays"
          :aria-label="t('Fold idle sessions')"
          @change="setRecentDays(Number(($event.target as HTMLSelectElement).value) as RecentDays)"
        >
          <option v-for="days in RECENT_DAY_CHOICES" :key="days" :value="days">
            {{ days ? t(days === 1 ? "After 1 day" : "After {n} days", { n: days }) : t("Never") }}
          </option>
        </select>
      </label>
      <div v-if="hostGrants.length" class="preference-row">
        <span
          ><strong>{{ t("Temporary file access") }}</strong
          ><small>{{ t("Read-only, for the file preview, until Tendly restarts.") }}</small
          ><code v-for="item in hostGrants" :key="item.path" class="grant-path"
            >{{ item.path }}{{ item.directory ? "/" : "" }}</code
          ></span
        >
        <button type="button" class="small-button danger" @click="revokeGrants">{{ t("Revoke all") }}</button>
      </div>
    </article>
    <article v-if="hostRoots && (placed || waited)" class="preference-card">
      <header>
        <span class="preference-mark general"><Icon name="folder" :size="17" /></span
        ><strong>{{ t("Available folders") }}</strong>
      </header>
      <div class="preference-row">
        <span
          ><strong>{{ t("Set when Tendly starts") }}</strong
          ><small>{{ t("The folder picker and new workspaces reach these and everything inside them.") }}</small
          ><code v-for="path in hostRoots.configured" :key="path" class="grant-path">{{ path }}</code></span
        >
      </div>
      <div v-for="path in hostRoots.added" :key="path" class="preference-row">
        <span
          ><code class="grant-path">{{ path }}</code></span
        >
        <button
          v-if="hostRoots.editable"
          type="button"
          class="small-button"
          :disabled="rootBusy"
          @click="changeRoots(() => removeHostRoot(path))"
        >
          {{ t("Remove") }}
        </button>
      </div>
      <form
        v-if="hostRoots.editable"
        class="preference-row"
        @submit.prevent="newRoot.trim() && changeRoots(() => addHostRoot(newRoot.trim()), true)"
      >
        <span
          ><strong>{{ t("Add a folder") }}</strong
          ><small>{{
            t("An absolute path on this machine, such as E:\\code. Takes effect at once and is kept across restarts.")
          }}</small></span
        >
        <input
          v-model="newRoot"
          class="root-input"
          :placeholder="t('/path/to/folder')"
          autocomplete="off"
          spellcheck="false"
          :aria-label="t('Add a folder')"
          :disabled="rootBusy"
        />
        <button type="submit" class="small-button" :disabled="rootBusy || !newRoot.trim()">{{ t("Add") }}</button>
      </form>
      <p v-else class="preference-note">
        {{ t("Folders can be added only from a browser on the machine Tendly runs on.") }}
      </p>
    </article>
    <Skeleton v-if="!loaded || !(placed || waited)" class="preferences-loading" kind="rows" :count="6" />
    <template v-else>
      <!-- Light and dark are kept by the server with the other preferences;
           the palette, faces and type size belong to this browser, like the
           language: a phone and a desk may well differ. -->
      <article class="preference-card appearance-card">
        <header>
          <span class="preference-mark general"><Icon name="image" :size="17" /></span
          ><strong>{{ t("Appearance") }}</strong>
        </header>
        <label class="preference-row">
          <span
            ><strong>{{ t("Light or dark") }}</strong></span
          >
          <select
            :value="themePreference"
            :aria-label="t('Light or dark')"
            @change="setThemePreference(($event.target as HTMLSelectElement).value as ThemePreference)"
          >
            <option value="system">{{ t("Match system") }}</option>
            <option value="light">{{ t("Light") }}</option>
            <option value="dark">{{ t("Dark") }}</option>
          </select>
        </label>
        <label class="preference-row">
          <span
            ><strong>{{ t("Terminal appearance") }}</strong></span
          >
          <select
            :value="terminalThemePreference"
            :aria-label="t('Terminal appearance')"
            @change="setTerminalThemePreference(($event.target as HTMLSelectElement).value as TerminalThemePreference)"
          >
            <option value="interface">{{ t("Match interface") }}</option>
            <option value="light">{{ t("Light") }}</option>
            <option value="dark">{{ t("Dark") }}</option>
          </select>
        </label>
        <div class="preference-row preference-row-stack">
          <span
            ><strong>{{ t("Palette") }}</strong
            ><small>{{ t("For this browser.") }}</small></span
          >
          <div class="palette-choices" role="radiogroup" :aria-label="t('Palette')">
            <button
              v-for="option in PALETTES"
              :key="option"
              type="button"
              role="radio"
              :class="['palette-choice', { selected: palette === option }]"
              :aria-checked="palette === option"
              :data-palette="option"
              @click="setPalette(option)"
            >
              <span class="palette-swatch" aria-hidden="true"
                ><i class="swatch-bg" /><i class="swatch-surface" /><i class="swatch-accent"
              /></span>
              <span class="palette-name">{{ t(PALETTE_LABELS[option]) }}</span>
            </button>
          </div>
        </div>
        <label class="preference-row">
          <span
            ><strong>{{ t("Interface font") }}</strong
            ><small>{{ t("Chrome, lists and controls. Code stays in JetBrains Mono.") }}</small></span
          >
          <select
            :value="interfaceFont"
            :aria-label="t('Interface font')"
            @change="setInterfaceFont(($event.target as HTMLSelectElement).value as InterfaceFont)"
          >
            <option v-for="option in INTERFACE_FONTS" :key="option" :value="option">
              {{ t(FONT_LABELS[option]) }}
            </option>
          </select>
        </label>
        <label class="preference-row">
          <span
            ><strong>{{ t("Conversation font") }}</strong
            ><small>{{ t("Prose in the conversation only.") }}</small></span
          >
          <select
            :value="chatFont"
            :aria-label="t('Conversation font')"
            @change="setChatFont(($event.target as HTMLSelectElement).value as ChatFont)"
          >
            <option v-for="option in CHAT_FONTS" :key="option" :value="option">
              {{ t(CHAT_FONT_LABELS[option]) }}
            </option>
          </select>
        </label>
        <label class="preference-row">
          <span
            ><strong>{{ t("Text size") }}</strong></span
          >
          <select
            :value="textScale"
            :aria-label="t('Text size')"
            @change="setTextScale(($event.target as HTMLSelectElement).value as TextScale)"
          >
            <option v-for="option in TEXT_SCALES" :key="option" :value="option">{{ t(SCALE_LABELS[option]) }}</option>
          </select>
        </label>
        <p class="preference-sample" aria-hidden="true">
          <span class="sample-ui">{{ t("Interface text") }} · Aa 字体</span
          ><span class="sample-chat">{{
            t("The quick brown fox jumps over the lazy dog. 敏捷的棕色狐狸跳过懒狗。")
          }}</span
          ><code>const dock = await connect(host);</code>
        </p>
      </article>
      <article v-for="provider in AGENT_CLIENTS" :key="provider" class="preference-card">
        <header>
          <span :class="['preference-mark', provider]" :style="clientTone(provider)"
            ><ProviderIcon :provider="provider" :size="17" /></span
          ><strong>{{ providerLabel(provider) }}</strong>
        </header>
        <label class="preference-row">
          <span
            ><strong>{{ t("Default thinking depth") }}</strong
            ><small>{{
              t(
                clientInfo(provider).effortLadder
                  ? "Deeper is slower and uses more of your quota."
                  : "Only where the model offers it.",
              )
            }}</small></span
          >
          <select
            :value="preferences[provider].effort ?? ''"
            :disabled="saving"
            @change="pick(provider, 'effort')($event)"
          >
            <option value="">{{ t("Automatic · provider default") }}</option>
            <option v-for="level in REASONING_EFFORTS" :key="level" :value="level">{{ effortLabel(level) }}</option>
          </select>
        </label>
        <InlineError
          v-if="failed?.at === `${provider}.effort`"
          :error="failed.error"
          dismissible
          @dismiss="failed = undefined"
        />
        <label v-if="clientInfo(provider).permissionModes.length" class="preference-row">
          <span
            ><strong>{{ t("Default permission") }}</strong
            ><small>{{
              t(
                "How tools are approved each time a session starts. The session's own chip can change it between turns.",
              )
            }}</small></span
          >
          <select
            :value="preferences[provider].permission ?? ''"
            :class="{ danger: preferences[provider].permission === 'danger' }"
            :disabled="saving"
            @change="pick(provider, 'permission')($event)"
          >
            <option value="">{{ t("Client default") }}</option>
            <option v-for="mode in clientInfo(provider).permissionModes" :key="mode" :value="mode">
              {{ t(PERMISSION_LABELS[mode]) }}
            </option>
          </select>
        </label>
        <InlineError
          v-if="failed?.at === `${provider}.permission`"
          :error="failed.error"
          dismissible
          @dismiss="failed = undefined"
        />
        <p v-if="preferences[provider].permission === 'danger'" class="preference-note danger">
          {{ t("New sessions will run tools without asking. Only choose this for directories you trust completely.") }}
        </p>
      </article>
      <!-- What Tendly itself does on this host, beside the clients' defaults. -->
      <article class="preference-card">
        <header>
          <span class="preference-mark general"><Icon name="spark" :size="17" /></span><strong>Tendly</strong>
        </header>
        <label class="preference-row">
          <span
            ><strong>{{ t("Tendly tools for agents") }}</strong
            ><small>{{
              t(
                "Claude Code and Codex sessions can look at Tendly and, once you confirm here, change it: endpoints, defaults, workspaces. Takes effect when a session next starts.",
              )
            }}</small></span
          >
          <input
            type="checkbox"
            class="preference-switch"
            role="switch"
            :checked="preferences.agent_tools !== false"
            :disabled="saving"
            :aria-label="t('Tendly tools for agents')"
            data-preference="agent_tools"
            @change="setSwitch('agent_tools', $event.target as HTMLInputElement)"
          />
        </label>
        <InlineError
          v-if="failed?.at === 'agent_tools'"
          :error="failed.error"
          dismissible
          @dismiss="failed = undefined"
        />
        <label class="preference-row">
          <span>
            <strong>{{ t("Cross-review code tickets") }}</strong>
            <small>{{ t("Add cross-review to new code tickets by default.") }}</small>
          </span>
          <input
            type="checkbox"
            class="preference-switch"
            role="switch"
            :checked="preferences.cross_review !== false"
            :disabled="saving"
            :aria-label="t('Cross-review code tickets')"
            data-preference="cross_review"
            @change="setSwitch('cross_review', $event.target as HTMLInputElement)"
          />
        </label>
        <InlineError
          v-if="failed?.at === 'cross_review'"
          :error="failed.error"
          dismissible
          @dismiss="failed = undefined"
        />
        <label class="preference-row">
          <span>
            <strong>{{ t("Deliver low-risk tickets automatically") }}</strong>
            <small>{{
              t(
                "R0/R1 tickets are delivered once every command, file and review condition passes. A check the plan asks you for still waits for you; R2/R3 always wait.",
              )
            }}</small>
          </span>
          <input
            type="checkbox"
            class="preference-switch"
            role="switch"
            :checked="preferences.auto_deliver_low_risk !== false"
            :disabled="saving"
            :aria-label="t('Deliver low-risk tickets automatically')"
            data-preference="auto_deliver_low_risk"
            @change="setSwitch('auto_deliver_low_risk', $event.target as HTMLInputElement)"
          />
        </label>
        <InlineError
          v-if="failed?.at === 'auto_deliver_low_risk'"
          :error="failed.error"
          dismissible
          @dismiss="failed = undefined"
        />
        <template v-if="backendCapabilities.resourceMonitoring">
          <label class="preference-row">
            <span
              ><strong>{{ t("Resource monitoring") }}</strong
              ><small>{{
                t(
                  "Reads the host's CPU, memory, temperature, fans and clock for the status bar and the system page, and every five seconds keeps them, with each session's share, on this machine for up to 90 days. Off reads nothing at all; what is already kept stays until cleared.",
                )
              }}</small></span
            >
            <input
              type="checkbox"
              class="preference-switch"
              role="switch"
              :checked="preferences.resource_monitoring !== false"
              :disabled="saving"
              :aria-label="t('Resource monitoring')"
              data-preference="resource_monitoring"
              @change="setSwitch('resource_monitoring', $event.target as HTMLInputElement)"
            />
          </label>
          <InlineError
            v-if="failed?.at === 'resource_monitoring'"
            :error="failed.error"
            dismissible
            @dismiss="failed = undefined"
          />
          <div class="preference-row">
            <span
              ><strong>{{ t("Recorded history") }}</strong
              ><small>{{
                cleared
                  ? t("Cleared.")
                  : t("Removes every recorded sample. Recording continues while monitoring is on.")
              }}</small></span
            >
            <button
              type="button"
              :class="['small-button', { danger: clearArmed }]"
              :disabled="clearing"
              @click="clearHistory"
            >
              {{ t(clearArmed ? "Press again to clear" : "Clear history") }}
            </button>
          </div>
        </template>
      </article>
    </template>
  </section>
</template>

<style scoped>
.preferences-page {
  min-width: 0;
}
.settings-lead {
  display: flex;
  align-items: center;
  gap: 12px;
  margin: 2px 0 16px;
}
.settings-lead p {
  flex: 1;
  margin: 0;
  font-size: var(--text-sm);
  line-height: 1.7;
  color: var(--ink-soft);
}
.preference-card {
  border: 1px solid var(--border);
  border-radius: var(--radius-lg);
  padding: 13px 14px 6px;
  margin-bottom: 10px;
  background: var(--surface);
}
.preference-card header {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-bottom: 6px;
}
.preference-card header strong {
  font-size: var(--text-md);
  font-weight: 600;
  color: var(--ink);
}
.preference-mark {
  display: grid;
  place-items: center;
  width: 30px;
  height: 30px;
  border-radius: var(--radius-md);
  background: var(--client-soft);
  color: var(--client-ink);
  flex-shrink: 0;
}
/* Only the cards carry an icon; the rows are read by their labels. Functional
   icons take the text's tone rather than a hue of their own (icon-palette.ts). */
.preference-mark.general {
  background: var(--fill);
  color: var(--ink-soft);
}
/* The rows themselves (.preference-row) are in preference-rows.css, shared with the sections that are components. */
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
.preference-switch:focus-visible {
  outline: 2px solid var(--focus, var(--focus));
  outline-offset: 2px;
}
.preference-note {
  margin: -4px 0 8px;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--muted);
}
.preference-note.danger {
  color: var(--danger-ink);
}
.root-input {
  width: 220px;
  flex-shrink: 0;
  height: 32px;
  padding: 0 8px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--surface);
  font-family: var(--mono);
  font-size: var(--text-xs);
  color: var(--ink);
}
@media (max-width: 520px) {
  .root-input {
    width: 100%;
    height: 40px;
  }
}
.grant-path {
  display: block;
  margin-top: 4px;
  font-family: var(--mono);
  font-size: var(--text-xs);
  color: var(--ink-soft);
  overflow-wrap: anywhere;
}
.preference-row-stack {
  flex-direction: column;
  align-items: stretch;
  gap: 10px;
}
.palette-choices {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 8px;
}
.palette-choice {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 8px;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--surface);
  color: var(--ink-soft);
  font: inherit;
  font-size: var(--text-xs);
  text-align: left;
  cursor: pointer;
  transition:
    border-color var(--duration-fast),
    box-shadow var(--duration-fast),
    transform var(--duration-fast) var(--ease-out);
}
.palette-choice:hover {
  border-color: var(--line-strong);
  transform: translateY(-1px);
}
.palette-choice.selected {
  border-color: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-soft);
  color: var(--ink);
}
.palette-name {
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
/* Each swatch paints its own palette's light tokens, whatever palette is active. */
.palette-swatch {
  position: relative;
  display: block;
  height: 44px;
  border-radius: var(--radius-sm);
  overflow: hidden;
  --sw-bg: #e7e2d8;
  --sw-surface: #fdfcfa;
  --sw-accent: #0f7f70;
  --sw-side: #f5f2ec;
}
.palette-choice[data-palette="slate"] .palette-swatch {
  --sw-bg: #dde2ea;
  --sw-side: #f3f5f8;
  --sw-surface: #fff;
  --sw-accent: #2f6bea;
}
.palette-choice[data-palette="ember"] .palette-swatch {
  --sw-bg: #0e1015;
  --sw-side: #13151b;
  --sw-surface: #191c24;
  --sw-accent: #ff5c5c;
}
.palette-swatch i {
  position: absolute;
  display: block;
}
.swatch-bg {
  inset: 0;
  background: linear-gradient(90deg, var(--sw-side) 0 30%, var(--sw-bg) 30%);
}
.swatch-surface {
  left: 36%;
  right: 8%;
  top: 10px;
  bottom: 0;
  border-radius: var(--radius-sm) var(--radius-sm) 0 0;
  background: var(--sw-surface);
  box-shadow: 0 0 0 1px #0000000f;
}
.swatch-accent {
  right: 16%;
  bottom: 8px;
  width: 22px;
  height: 8px;
  border-radius: 999px;
  background: var(--sw-accent);
}
.preference-sample {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 6px 14px;
  margin: 4px 0 8px;
  padding: 10px 12px;
  border-radius: var(--radius-md);
  background: var(--sunken);
  font-size: var(--text-sm);
  color: var(--ink-soft);
}
.sample-ui {
  font-weight: 600;
  color: var(--ink);
}
.sample-chat {
  font-family: var(--font-chat);
  font-size: var(--text-base);
  color: var(--ink);
}
.preference-sample code {
  font-family: var(--mono);
  font-size: var(--text-xs);
  color: var(--muted);
}
@media (max-width: 520px) {
  .palette-choices {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
}
.preference-card > .explained-error {
  margin: 0 0 10px;
}
</style>
