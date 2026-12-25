<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import InstallProgress from "./InstallProgress.vue";
import { useInstallProgress } from "./installs";
import Icon from "./Icon.vue";
import CopyButton from "./CopyButton.vue";
import UpdateReleaseNotes from "./UpdateReleaseNotes.vue";
import { errorMessage, request } from "./api";
import type { BackendHealth } from "./backend-capabilities";
import {
  installUpdate,
  readUpdate,
  releaseNotesUrl,
  restartForUpdate,
  sharedUpdate,
  UPDATE_POLL_MS,
  updateHint,
  visibleReleaseNotes,
  waitForVersion,
} from "./update";
import { useI18n } from "../i18n";
import { isComposingKey } from "./ime";

/**
 * The top bar's update icon.
 *
 * It is there for as long as there is an update to finish: a newer release,
 * or one installed and waiting for a restart. Reloading the page or the
 * server does not clear it, because it is read from the server each time;
 * only running the newest version does. With nothing to do it renders
 * nothing and takes no room.
 *
 * The popover offers the same two steps as Settings → Updates. Installing
 * interrupts nothing; restarting stops every running session, so it always
 * says how many (and how many are ticket workers) and asks again first.
 */
const props = defineProps<{ online: boolean; mobile?: boolean; initialOpen?: boolean }>();
const emit = defineEmits<{ (event: "open-settings"): void }>();
const { t } = useI18n();

const status = sharedUpdate;
const hint = computed(() => updateHint(status.value));
const notes = computed(() => visibleReleaseNotes(status.value));
const open = ref(Boolean(props.initialOpen)),
  confirming = ref(false),
  restartFailed = ref(false);
const { step, follow } = useInstallProgress();
const busy = ref<"" | "installing" | "restarting" | "counting">("");
const error = ref("");
const root = ref<HTMLElement>(),
  trigger = ref<HTMLButtonElement>(),
  panel = ref<HTMLElement>();

const target = computed(() =>
  hint.value === "mirror-behind"
    ? (status.value?.mirror_behind ?? "")
    : (status.value?.installed ?? status.value?.latest ?? ""),
);
const title = computed(() => {
  if (!status.value || !hint.value) return "";
  return hint.value === "restart"
    ? t("Tendly {from} → {to} is installed. Restart to finish updating.", {
        from: status.value.current,
        to: target.value,
      })
    : hint.value === "mirror-behind"
      ? t("{to} is out; your npm mirror has not synced it yet", { to: target.value })
      : t("Update available: {from} → {to}", { from: status.value.current, to: target.value });
});

async function refresh() {
  if (!props.online) return;
  try {
    await readUpdate();
  } catch {
    /* Quiet: Settings → Updates is where a failed check is explained. */
  }
}
let timer: ReturnType<typeof setInterval> | undefined;
onMounted(() => {
  void refresh();
  timer = setInterval(refresh, UPDATE_POLL_MS);
  document.addEventListener("pointerdown", outside, true);
  document.addEventListener("keydown", escape);
});
onBeforeUnmount(() => {
  clearInterval(timer);
  document.removeEventListener("pointerdown", outside, true);
  document.removeEventListener("keydown", escape);
});
// Back after an outage, which may have been a restart onto the new version.
watch(
  () => props.online,
  online => {
    if (online) void refresh();
  },
);
// Nothing left to do (the update finished elsewhere): nothing left open.
watch(hint, value => {
  if (!value) close();
});

function close() {
  open.value = false;
  confirming.value = false;
  error.value = "";
}
function toggle() {
  if (open.value) return close();
  open.value = true;
  restartFailed.value = false;
  void nextTick(() => panel.value?.querySelector<HTMLElement>("button:not(:disabled), a")?.focus());
}
function outside(event: PointerEvent) {
  const target = event.target as Node;
  if (open.value && !root.value?.contains(target) && !panel.value?.contains(target)) close();
}
function escape(event: KeyboardEvent) {
  if (event.key !== "Escape" || !open.value || isComposingKey(event)) return;
  close();
  trigger.value?.focus();
}

async function install(official = false) {
  busy.value = "installing";
  error.value = "";
  try {
    await follow("tendly", installUpdate(official));
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = "";
  }
}

/** The first click only asks: with fresh counts, because sessions come and go while the icon waits. */
async function askRestart() {
  busy.value = "counting";
  error.value = "";
  try {
    await readUpdate();
  } catch {
    /* The last counts are still a fair warning. */
  }
  busy.value = "";
  if (hint.value === "restart") confirming.value = true;
}

async function restart() {
  const version = status.value?.installed;
  if (!version) return;
  busy.value = "restarting";
  error.value = "";
  restartFailed.value = false;
  try {
    await restartForUpdate();
    if (await waitForVersion(version, () => request<BackendHealth>("/health"))) {
      location.reload();
      return;
    }
    restartFailed.value = true;
  } catch (cause) {
    error.value = errorMessage(cause);
  }
  confirming.value = false;
  busy.value = "";
}

const running = computed(() => status.value?.running_sessions ?? 0);
const workers = computed(() => status.value?.running_workers ?? 0);

function settings() {
  close();
  emit("open-settings");
}
</script>

<template>
  <div
    v-if="hint && status"
    ref="root"
    :class="['update-hint', `is-${hint}`, { 'is-mobile': mobile, 'is-open': open }]"
  >
    <button
      ref="trigger"
      type="button"
      class="update-hint-trigger"
      :title="title"
      :aria-label="title"
      :aria-expanded="open"
      aria-haspopup="dialog"
      @click="toggle"
    >
      <span class="update-hint-icon"
        ><Icon :name="hint === 'restart' ? 'refresh' : 'download'" :size="mobile ? 18 : 14" /><i aria-hidden="true"
      /></span>
      <span v-if="!mobile" class="update-hint-label">{{
        hint === "restart" ? t("Restart to finish updating") : target
      }}</span>
    </button>

    <!-- On a phone the bar sits under the page's own layer, so the popover goes to the body to be seen. -->
    <Teleport to="body" :disabled="!mobile">
      <section
        v-if="open"
        ref="panel"
        :class="['update-pop', `is-${hint}`, { 'is-mobile': mobile }]"
        role="dialog"
        :aria-label="t('Tendly update')"
      >
        <header>
          <strong>{{
            t(
              hint === "restart"
                ? "Restart to finish updating"
                : hint === "mirror-behind"
                  ? "Your npm mirror is behind"
                  : "A new Tendly is available",
            )
          }}</strong>
          <button type="button" class="icon-button" :aria-label="t('Close')" @click="close">
            <Icon name="close" :size="14" />
          </button>
        </header>
        <p class="update-pop-versions">
          <span>{{ status.current }}</span><Icon name="arrow" :size="13" /><b>{{ target }}</b>
          <small>{{
            t(
              hint === "restart"
                ? "installed, not running yet"
                : hint === "mirror-behind"
                  ? "on npmjs.org"
                  : "latest release",
            )
          }}</small>
        </p>

        <UpdateReleaseNotes v-if="notes.length && !confirming" :notes="notes" compact />

        <InstallProgress v-if="busy === 'installing'" :step="step" />

        <template v-if="hint === 'available'">
          <p class="update-pop-note">
            {{ t("Installing interrupts nothing. The new version runs after a restart, which you choose.") }}
          </p>
          <div class="update-pop-actions">
            <button type="button" class="primary-button" :disabled="!!busy" @click="install()">
              <Icon name="download" :size="14" />{{ t(busy === "installing" ? "Installing…" : "Update now") }}
            </button>
            <a class="secondary-button" :href="releaseNotesUrl(target)" target="_blank" rel="noopener noreferrer">{{
              t("Release notes")
            }}</a>
          </div>
        </template>

        <template v-else-if="hint === 'mirror-behind'">
          <p class="update-pop-note">
            {{ t("Your npm mirror has not synced this release yet. You can install it from npmjs.org now.") }}
          </p>
          <template v-if="status.writable">
            <div class="update-pop-actions">
              <button type="button" class="primary-button" :disabled="!!busy" @click="install(true)">
                <Icon name="download" :size="14" />{{
                  t(busy === "installing" ? "Installing…" : "Install from npmjs.org")
                }}
              </button>
              <a class="secondary-button" :href="releaseNotesUrl(target)" target="_blank" rel="noopener noreferrer">{{
                t("Release notes")
              }}</a>
            </div>
          </template>
          <div v-else-if="status.official_command" class="update-pop-command">
            <code>{{ status.official_command }}</code><CopyButton
              :text="status.official_command"
              :label="t('Copy command')"
              compact
            />
          </div>
        </template>

        <template v-else-if="hint === 'needs-permission'">
          <p class="update-pop-note">
            {{ t("This install belongs to another user (usually installed with sudo). Run this on the server:") }}
          </p>
          <div class="update-pop-command">
            <code>{{ status.command }}</code><CopyButton :text="status.command" :label="t('Copy command')" compact />
          </div>
          <div class="update-pop-actions">
            <a class="secondary-button" :href="releaseNotesUrl(target)" target="_blank" rel="noopener noreferrer">{{
              t("Release notes")
            }}</a>
          </div>
        </template>

        <template v-else>
          <p v-if="status.restart === 'manual'" class="update-pop-note">
            {{
              t(
                "Nothing would start this server again on its own. Restart it where it was started, for example with tendly restart.",
              )
            }}
          </p>
          <template v-else-if="confirming">
            <p class="update-pop-warn" role="alert">
              <template v-if="running === 0">{{
                t("No session is running. Restarting takes Tendly offline for a few seconds.")
              }}</template>
              <template v-else>{{
                t(
                  workers
                    ? "Restarting stops {count} running sessions, {workers} of them ticket workers. Their history stays; start them again afterwards."
                    : "Restarting stops {count} running sessions. Their history stays; start them again afterwards.",
                  { count: running, workers },
                )
              }}</template>
            </p>
            <div class="update-pop-actions">
              <button
                type="button"
                :class="['primary-button', { danger: running > 0 }]"
                :disabled="!!busy"
                @click="restart"
              >
                <Icon name="refresh" :size="14" />{{
                  t(busy === "restarting" ? "Restarting…" : running > 0 ? "Stop sessions and restart" : "Restart now")
                }}
              </button>
              <button
                type="button"
                class="secondary-button"
                :disabled="busy === 'restarting'"
                @click="confirming = false"
              >
                {{ t("Cancel") }}
              </button>
            </div>
          </template>
          <template v-else>
            <p class="update-pop-note">
              {{ t("Restarting stops running sessions; you will see how many before it happens.") }}
            </p>
            <p v-if="restartFailed" class="update-pop-warn" role="alert">
              {{
                t(
                  "Tendly did not come back with the new version within 90 seconds. Check the server, for example with tendly status.",
                )
              }}
            </p>
            <div class="update-pop-actions">
              <button type="button" class="primary-button" :disabled="!!busy" @click="askRestart">
                <Icon name="refresh" :size="14" />{{ t("Restart to finish updating") }}
              </button>
              <a class="secondary-button" :href="releaseNotesUrl(target)" target="_blank" rel="noopener noreferrer">{{
                t("Release notes")
              }}</a>
            </div>
          </template>
        </template>

        <p v-if="error" class="update-pop-warn" role="alert">{{ error }}</p>
        <button type="button" class="update-pop-more" @click="settings">
          {{ t("Settings → Updates") }}<Icon name="chevron" :size="12" />
        </button>
      </section>
    </Teleport>
  </div>
</template>

<style scoped>
.update-hint {
  position: relative;
  display: inline-flex;
  flex: none;
}
.update-hint-trigger {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 28px;
  padding: 0 10px 0 7px;
  border: 1px solid var(--accent-line);
  border-radius: var(--radius-full);
  background: var(--accent-soft);
  color: var(--accent-ink);
  font: inherit;
  font-size: var(--text-xs);
  font-weight: 600;
  white-space: nowrap;
  cursor: pointer;
  transition:
    background var(--duration-fast),
    border-color var(--duration-fast);
}
.update-hint-trigger:hover,
.update-hint.is-open .update-hint-trigger {
  border-color: var(--accent);
}
.is-restart .update-hint-trigger {
  border-color: var(--warn-line);
  background: var(--warn-soft);
  color: var(--warn-ink);
}
.is-restart .update-hint-trigger:hover,
.update-hint.is-restart.is-open .update-hint-trigger {
  border-color: var(--warn);
}
.update-hint-trigger:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 2px;
}
.update-hint-icon {
  position: relative;
  display: inline-flex;
}
.update-hint-icon > i {
  display: none;
}
.update-hint-label {
  font-family: var(--mono);
  letter-spacing: -0.01em;
}
.is-restart .update-hint-label {
  font-family: inherit;
}

/* The phone's bar holds 44px icon targets; the update becomes one of them, marked by a dot. */
.update-hint.is-mobile .update-hint-trigger {
  width: 44px;
  height: 44px;
  padding: 0;
  justify-content: center;
  border: 0;
  border-radius: var(--radius-lg);
  background: none;
  color: var(--accent-ink);
}
.update-hint.is-mobile.is-restart .update-hint-trigger {
  color: var(--warn-ink);
}
.update-hint.is-mobile .update-hint-icon > i {
  display: block;
  position: absolute;
  top: -3px;
  right: -4px;
  width: 7px;
  height: 7px;
  border-radius: var(--radius-full);
  background: var(--accent);
  box-shadow: 0 0 0 2px var(--sunken);
}
.update-hint.is-mobile.is-restart .update-hint-icon > i {
  background: var(--warn);
}

.update-pop {
  position: absolute;
  top: calc(100% + 8px);
  right: 0;
  z-index: 60;
  width: min(400px, calc(100vw - 24px));
  padding: 12px 14px 8px;
  border-radius: var(--radius-lg);
  background: var(--surface);
  box-shadow:
    var(--shadow-lg),
    0 0 0 1px var(--border),
    inset 0 1px 0 var(--card-highlight);
  color: var(--ink);
  font-size: var(--text-sm);
  line-height: 1.55;
  white-space: normal;
  cursor: default;
}
.update-pop.is-mobile {
  position: fixed;
  z-index: 70;
  top: calc(var(--mobile-topbar-height, 52px) + env(safe-area-inset-top) + 4px);
  left: 10px;
  right: 10px;
  width: auto;
  max-height: calc(100dvh - var(--mobile-topbar-height, 52px) - env(safe-area-inset-top) - 16px);
  overflow-y: auto;
}
.update-pop > header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin: -2px -6px 6px 0;
}
.update-pop > header strong {
  font-size: var(--text-md);
  font-weight: 600;
}
.update-pop-versions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  margin: 0 0 8px;
  font-family: var(--mono);
  font-size: var(--text-sm);
  color: var(--ink-soft);
}
.update-pop-versions b {
  color: var(--accent-ink);
  font-weight: 600;
}
.update-pop.is-restart .update-pop-versions b {
  color: var(--warn-ink);
}
.update-pop-versions small {
  margin-left: 2px;
  font-family: var(--font-body);
  font-size: var(--text-xs);
  color: var(--muted);
}
.update-pop-note {
  margin: 0 0 10px;
  color: var(--ink-soft);
}
.update-pop-warn {
  margin: 0 0 10px;
  padding: 8px 10px;
  border-radius: var(--radius-sm);
  background: var(--danger-soft);
  color: var(--danger-ink);
}
.update-pop-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-bottom: 6px;
}
.update-pop-actions > a {
  text-decoration: none;
}
.update-pop-command {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  margin-bottom: 10px;
}
.update-pop-command code {
  flex: 1;
  min-width: 0;
  overflow-x: auto;
  white-space: nowrap;
  padding: 6px 8px;
  border-radius: var(--radius-sm);
  background: var(--fill);
  font-size: var(--text-xs);
}
.update-pop-more {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  margin-top: 2px;
  padding: 4px 0;
  border: 0;
  background: none;
  color: var(--muted);
  font: inherit;
  font-size: var(--text-xs);
  cursor: pointer;
}
.update-pop-more:hover {
  color: var(--ink);
}
</style>
