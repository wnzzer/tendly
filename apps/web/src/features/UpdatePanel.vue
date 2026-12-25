<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import Icon from "./Icon.vue";
import ActionButton from "./ActionButton.vue";
import CopyButton from "./CopyButton.vue";
import InstallProgress from "./InstallProgress.vue";
import UpdateReleaseNotes from "./UpdateReleaseNotes.vue";
import { errorMessage, request } from "./api";
import type { BackendHealth } from "./backend-capabilities";
import { useInstallProgress } from "./installs";
import {
  chooseRegistry,
  installUpdate,
  readUpdate,
  restartForUpdate,
  updateStage,
  visibleReleaseNotes,
  waitForVersion,
  type UpdateStatus,
} from "./update";
import { useI18n } from "../i18n";

/**
 * The installed version and the way to a newer one.
 *
 * Installing and restarting are two clicks because only the second costs
 * anything: a restart stops every running session, so the panel says how many
 * and asks again before doing it.
 */
const { t } = useI18n();
const status = ref<UpdateStatus>();
const busy = ref<"" | "checking" | "installing" | "restarting" | "registry">("");
const error = ref(""),
  confirming = ref(false),
  restartFailed = ref(false);
const { step, follow } = useInstallProgress();
const stage = computed(() => status.value && updateStage(status.value));
const notes = computed(() => visibleReleaseNotes(status.value));
const showNotes = computed(
  () =>
    notes.value.length > 0 &&
    (stage.value === "available" ||
      stage.value === "mirror-behind" ||
      stage.value === "needs-permission" ||
      stage.value === "restart"),
);

async function load(refresh = false) {
  busy.value = "checking";
  error.value = "";
  try {
    status.value = await readUpdate(refresh);
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = "";
  }
}
onMounted(() => load());

async function install(official = false) {
  busy.value = "installing";
  error.value = "";
  try {
    status.value = await follow("tendly", installUpdate(official));
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = "";
  }
}

/** Offered by name; anything else is typed. */
const REGISTRIES = ["https://registry.npmjs.org/", "https://registry.npmmirror.com/"];
const editing = ref(false),
  address = ref("");
function editRegistry() {
  address.value = status.value?.registry_choice ?? status.value?.registry ?? "";
  editing.value = true;
}
async function saveRegistry(url: string | null) {
  busy.value = "registry";
  error.value = "";
  try {
    status.value = await chooseRegistry(url);
    editing.value = false;
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = "";
  }
}

async function restart() {
  const target = status.value?.installed;
  if (!target) return;
  if (status.value!.running_sessions > 0 && !confirming.value) {
    confirming.value = true;
    return;
  }
  confirming.value = false;
  busy.value = "restarting";
  error.value = "";
  restartFailed.value = false;
  try {
    await restartForUpdate();
    if (await waitForVersion(target, () => request<BackendHealth>("/health"))) {
      location.reload();
      return;
    }
    restartFailed.value = true;
  } catch (cause) {
    error.value = errorMessage(cause);
  }
  busy.value = "";
}
</script>

<template>
  <section class="update-page">
    <div class="settings-lead">
      <p>{{ t("Which Tendly this server runs, and how to move it to the newest release.") }}</p>
    </div>
    <p v-if="error" class="inline-error" role="alert">{{ error }}</p>
    <article class="preference-card update-card">
      <div class="update-row">
        <span
          ><strong>{{ t("Installed version") }}</strong
          ><small>{{ status?.current ?? "…" }}</small></span
        >
        <span
          ><strong>{{ t("Latest release") }}</strong
          ><small>{{
            status?.latest ?? (stage === "manual" ? t("Not checked for this kind of install") : "—")
          }}</small></span
        >
        <ActionButton
          class="small-button"
          :busy="busy === 'checking'"
          :busy-label="t('Checking…')"
          :disabled="!!busy"
          @click="load(true)"
        >
          <Icon name="refresh" :size="14" />{{ t("Check for updates") }}
        </ActionButton>
      </div>

      <div v-if="stage === 'current'" class="update-state" role="status">
        <Icon name="check" :size="15" />{{ t("Up to date.") }}
      </div>

      <div v-else-if="stage === 'check-failed'" class="update-state warn" role="status">
        {{ t("Could not check for a newer version: {error}", { error: status!.check_error! }) }}
      </div>

      <div v-else-if="stage === 'available'" class="update-state">
        <p>
          {{
            t(
              "Tendly {version} is available. Installing does not interrupt anything; it takes effect when you restart.",
              { version: status!.latest! },
            )
          }}
        </p>
        <button type="button" class="primary-button" :disabled="!!busy" @click="install()">
          <Icon name="download" :size="14" />{{
            t(busy === "installing" ? "Installing…" : "Install {version}", {
              version: status!.latest!,
            })
          }}
        </button>
      </div>

      <div v-else-if="stage === 'mirror-behind'" class="update-state warn">
        <p>
          {{
            t("Tendly {version} is out, but your npm registry has not synced it yet.", {
              version: status!.mirror_behind!,
            })
          }}
        </p>
        <button v-if="status!.writable" type="button" class="primary-button" :disabled="!!busy" @click="install(true)">
          <Icon name="download" :size="14" />{{
            t(busy === "installing" ? "Installing…" : "Install {version} from npmjs.org", {
              version: status!.mirror_behind!,
            })
          }}
        </button>
        <div v-else-if="status!.official_command" class="update-command">
          <code>{{ status!.official_command }}</code><CopyButton
            :text="status!.official_command"
            :label="t('Copy command')"
          />
        </div>
        <p class="update-hint">
          {{ t("Or wait for the mirror to sync; it installs from your registry as usual then.") }}
        </p>
      </div>

      <div v-else-if="stage === 'needs-permission'" class="update-state">
        <p>
          {{
            t(
              "Tendly {version} is available, but this install belongs to another user (usually installed with sudo). Run this on the server:",
              { version: status!.latest! },
            )
          }}
        </p>
        <div class="update-command">
          <code>{{ status!.command }}</code><CopyButton :text="status!.command" :label="t('Copy command')" />
        </div>
        <p class="update-hint">
          {{ t("Installing it under your own npm prefix instead lets this button update it next time.") }}
        </p>
      </div>

      <div v-else-if="stage === 'manual'" class="update-state">
        <p>{{ t("This Tendly was built from source, so it does not update itself. Releases are at:") }}</p>
        <div class="update-command">
          <code>{{ status!.command }}</code><CopyButton :text="status!.command" :label="t('Copy link')" />
        </div>
      </div>

      <div v-else-if="stage === 'restart'" class="update-state">
        <p>{{ t("Tendly {version} is installed. Restart to use it.", { version: status!.installed! }) }}</p>
        <template v-if="status!.restart === 'manual'">
          <p class="update-hint">
            {{
              t(
                "Nothing would start this server again on its own. Restart it where it was started, for example with tendly restart.",
              )
            }}
          </p>
        </template>
        <template v-else>
          <p v-if="confirming" class="preference-note danger" role="alert">
            {{
              t("Restarting stops {count} running sessions. Their history stays; start them again afterwards.", {
                count: status!.running_sessions,
              })
            }}
          </p>
          <p v-if="restartFailed" class="preference-note danger" role="alert">
            {{
              t(
                "Tendly did not come back with the new version within 90 seconds. Check the server, for example with tendly status.",
              )
            }}
          </p>
          <div class="update-actions">
            <button
              type="button"
              :class="confirming ? 'primary-button danger' : 'primary-button'"
              :disabled="!!busy"
              @click="restart"
            >
              <Icon name="refresh" :size="14" />{{
                t(busy === "restarting" ? "Restarting…" : confirming ? "Stop sessions and restart" : "Restart now")
              }}
            </button>
            <button v-if="confirming" type="button" class="secondary-button" @click="confirming = false">
              {{ t("Cancel") }}
            </button>
          </div>
        </template>
      </div>

      <InstallProgress v-if="busy === 'installing'" :step="step" />

      <UpdateReleaseNotes v-if="showNotes" :notes="notes" class="update-panel-notes" />
    </article>
    <article v-if="status?.registry" class="preference-card update-card update-registry">
      <div class="update-row">
        <span
          ><strong>{{ t("Download source") }}</strong
          ><small>{{ status.registry }}</small></span
        >
        <button
          v-if="!status.registry_fixed && !editing"
          type="button"
          class="small-button"
          :disabled="!!busy"
          @click="editRegistry"
        >
          {{ t("Change…") }}
        </button>
      </div>
      <form v-if="editing" class="update-registry-form form-stack" @submit.prevent="saveRegistry(address)">
        <input
          v-model="address"
          type="url"
          list="update-registries"
          required
          :aria-label="t('Package registry address')"
        />
        <datalist id="update-registries">
          <option v-for="registry in REGISTRIES" :key="registry" :value="registry" />
        </datalist>
        <div class="update-actions">
          <button type="submit" class="primary-button" :disabled="!!busy">{{ t("Save") }}</button>
          <button
            v-if="status.registry_choice"
            type="button"
            class="secondary-button"
            :disabled="!!busy"
            @click="saveRegistry(null)"
          >
            {{ t("Use the server's npm setting") }}
          </button>
          <button type="button" class="secondary-button" @click="editing = false">{{ t("Cancel") }}</button>
        </div>
      </form>
      <p class="update-hint">
        {{
          t(
            status.registry_fixed
              ? "Set by TENDLY_NPM_REGISTRY on the server."
              : "Any npm registry works; npm itself is not needed. Programs from it run on this server, so use one you trust.",
          )
        }}
      </p>
    </article>
    <p class="update-hint">
      {{ t("From a terminal: tendly update installs the same way, and tendly update --check only looks.") }}
    </p>
  </section>
</template>

<style scoped>
.update-page {
  min-width: 0;
}
.settings-lead {
  margin: 2px 0 16px;
}
.settings-lead p {
  margin: 0;
  font-size: var(--text-sm);
  line-height: 1.7;
  color: var(--ink-soft);
}
.update-card {
  padding-bottom: 13px;
}
.update-row {
  display: flex;
  align-items: center;
  gap: 18px;
  flex-wrap: wrap;
}
.update-row > span {
  min-width: 110px;
}
.update-row > span:nth-child(2) {
  flex: 1;
}
.update-row strong {
  display: block;
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--ink);
}
.update-row small {
  display: block;
  margin-top: 2px;
  font-size: var(--text-sm);
  font-family: var(--mono, ui-monospace, monospace);
  color: var(--ink-soft);
}
.update-state {
  margin-top: 12px;
  padding-top: 12px;
  border-top: 1px solid var(--border);
  font-size: var(--text-sm);
  line-height: 1.6;
  color: var(--ink-soft);
}
.update-state[role="status"] {
  display: flex;
  align-items: center;
  gap: 7px;
}
.update-state.warn {
  color: var(--danger-ink);
}
.update-state p {
  margin: 0 0 10px;
}
.update-command {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.update-command code {
  flex: 1;
  min-width: 0;
  overflow-x: auto;
  white-space: nowrap;
  padding: 7px 9px;
  border-radius: var(--radius-sm);
  background: var(--fill);
  font-size: var(--text-sm);
  color: var(--ink);
}
.update-registry {
  margin-top: 12px;
}
.update-registry-form {
  display: grid;
  gap: 10px;
  margin-top: 12px;
}
.update-registry .update-row > span {
  flex: 1;
  min-width: 0;
  overflow-wrap: anywhere;
}
.update-actions {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
.primary-button.danger {
  background: var(--danger-ink);
  border-color: var(--danger-ink);
}
.update-hint {
  margin: 10px 0 0;
  font-size: var(--text-xs);
  line-height: 1.6;
  color: var(--muted);
}
.update-panel-notes {
  margin: 12px 0 0;
}
</style>
