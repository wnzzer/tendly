<script setup lang="ts">
/**
 * What every ticket in this workspace starts with (docs/super-agent.md,
 * "Remembered preferences and decisions"): where things are, the commands that
 * verify a change, the rules that never change, and the traps already paid for.
 * Tendly puts it in each worker's first message, so it is worth keeping short
 * and free of secrets.
 */
import { computed, onMounted, ref } from "vue";
import type { Workspace } from "@tendly/protocol";
import { errorMessage, json, request, workspacePath } from "./api";
import ModalDialog from "./ModalDialog.vue";
import { useI18n } from "../i18n";
const { t } = useI18n();

type SectionKey = "directories" | "verify" | "constraints" | "pitfalls";
interface BriefView {
  directories: string;
  verify: string;
  constraints: string;
  pitfalls: string;
  /** Absent from a server older than risk tiers. */
  sensitive_paths?: string[];
  updated_at?: string | null;
  updated_by?: string | null;
  max_bytes: number;
  max_section_bytes: number;
}
const SECTIONS: { key: SectionKey; label: string; hint: string; placeholder: string }[] = [
  {
    key: "directories",
    label: "Directories",
    hint: "Where the parts that matter live, and what to leave alone.",
    placeholder: "crates/ for the server; apps/web for the interface. Generated: dist/, target/",
  },
  {
    key: "verify",
    label: "Verification commands",
    hint: "What counts as having checked a change here.",
    placeholder: "cargo fmt --check && cargo test --workspace && pnpm check",
  },
  {
    key: "constraints",
    label: "Branch and deployment rules",
    hint: "How changes travel, and what never to do.",
    placeholder: "Never switch branches in the main checkout. Release from release6 only.",
  },
  {
    key: "pitfalls",
    label: "Known pitfalls",
    hint: "Network, credential and tooling traps that have cost time before.",
    placeholder: "pnpm needs corepack enable first. The jump host only answers on the office network.",
  },
];
const props = defineProps<{ workspace: Workspace }>();
const emit = defineEmits<{ close: [] }>();

const empty = (): Record<SectionKey, string> => ({
  directories: "",
  verify: "",
  constraints: "",
  pitfalls: "",
});
const fields = ref(empty());
const saved = ref(empty());
/**
 * Paths whose change makes a ticket R2, one per line: a directory, a file or a
 * glob, relative to the repository root. The person keeps them; the brain
 * changes them only when asked.
 */
const MAX_SENSITIVE_PATHS = 40;
const MAX_SENSITIVE_PATH_BYTES = 200;
const pathsText = ref("");
const savedPaths = ref("");
/** False on a server without sensitive paths: the field is not offered. */
const pathsSupported = ref(false);
const sensitivePaths = computed(() => [
  ...new Set(
    pathsText.value
      .split("\n")
      .map(line => line.trim().replace(/^\.\//, ""))
      .filter(Boolean),
  ),
]);
const pathProblem = computed(() => {
  const paths = sensitivePaths.value;
  if (paths.length > MAX_SENSITIVE_PATHS) return t("At most {count} sensitive paths.", { count: MAX_SENSITIVE_PATHS });
  const long = paths.find(path => bytes(path) > MAX_SENSITIVE_PATH_BYTES);
  if (long) return t("{path} is longer than {limit} bytes.", { path: long, limit: MAX_SENSITIVE_PATH_BYTES });
  const outside = paths.find(path => path.startsWith("/") || path.split("/").includes(".."));
  if (outside) return t("{path} must be relative to the repository root.", { path: outside });
  return "";
});
const showPaths = (paths: readonly string[] | undefined) => (paths ?? []).join("\n");
const limits = ref({ max_bytes: 4000, max_section_bytes: 1200 });
const updated = ref<{ at?: string | null; by?: string | null }>({});
const loading = ref(true);
const busy = ref(false);
const error = ref("");

const bytes = (text: string) => new TextEncoder().encode(text).length;
const total = computed(() => SECTIONS.reduce((sum, section) => sum + bytes(fields.value[section.key]), 0));
const overlong = computed(() =>
  SECTIONS.filter(section => bytes(fields.value[section.key]) > limits.value.max_section_bytes),
);
const tooLong = computed(() => overlong.value.length > 0 || total.value > limits.value.max_bytes);
const dirty = computed(
  () =>
    SECTIONS.some(section => fields.value[section.key] !== saved.value[section.key]) ||
    pathsText.value.trim() !== savedPaths.value.trim(),
);
const editorName = computed(() => {
  const by = updated.value.by;
  if (!by) return "";
  if (by === "person") return t("the person");
  return by.startsWith("brain:") ? t("the super agent") : by;
});

onMounted(async () => {
  try {
    const brief = await request<BriefView>(`${workspacePath(props.workspace.id)}/brief`);
    fields.value = {
      directories: brief.directories,
      verify: brief.verify,
      constraints: brief.constraints,
      pitfalls: brief.pitfalls,
    };
    saved.value = { ...fields.value };
    pathsSupported.value = Array.isArray(brief.sensitive_paths);
    pathsText.value = savedPaths.value = showPaths(brief.sensitive_paths);
    limits.value = { max_bytes: brief.max_bytes, max_section_bytes: brief.max_section_bytes };
    updated.value = { at: brief.updated_at, by: brief.updated_by };
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    loading.value = false;
  }
});

async function save() {
  if (busy.value || !dirty.value || tooLong.value || pathProblem.value) return;
  busy.value = true;
  error.value = "";
  try {
    const body = pathsSupported.value ? { ...fields.value, sensitive_paths: sensitivePaths.value } : fields.value;
    const brief = await request<BriefView>(`${workspacePath(props.workspace.id)}/brief`, json("PUT", body));
    fields.value = {
      directories: brief.directories,
      verify: brief.verify,
      constraints: brief.constraints,
      pitfalls: brief.pitfalls,
    };
    saved.value = { ...fields.value };
    pathsText.value = savedPaths.value = showPaths(brief.sensitive_paths);
    updated.value = { at: brief.updated_at, by: brief.updated_by };
    emit("close");
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = false;
  }
}
</script>
<template>
  <ModalDialog
    :title="t('Brief for {workspace}', { workspace: props.workspace.name })"
    :closable="!busy"
    :dirty="dirty"
    wide
    @close="emit('close')"
  >
    <form class="form-stack" @submit.prevent="save">
      <p class="form-description">
        {{
          t(
            "Every ticket in this workspace starts with this: Tendly puts it in the worker's first message, so nobody has to repeat the ground rules. Keep it short, and never put a secret in it — say where the credential lives instead.",
          )
        }}
      </p>
      <label v-for="section in SECTIONS" :key="section.key">
        <span class="brief-label"
          >{{ t(section.label) }}
          <small :class="{ over: bytes(fields[section.key]) > limits.max_section_bytes }">
            {{ bytes(fields[section.key]) }}/{{ limits.max_section_bytes }}
          </small></span
        >
        <textarea
          v-model="fields[section.key]"
          class="brief-field"
          rows="3"
          spellcheck="false"
          autocomplete="off"
          :disabled="busy || loading"
          :placeholder="t(section.placeholder)"
        />
        <span class="form-help">{{ t(section.hint) }}</span>
      </label>
      <label v-if="pathsSupported">
        <span class="brief-label"
          >{{ t("Sensitive paths") }}
          <small :class="{ over: sensitivePaths.length > MAX_SENSITIVE_PATHS }">
            {{ sensitivePaths.length }}/{{ MAX_SENSITIVE_PATHS }}
          </small></span
        >
        <textarea
          v-model="pathsText"
          class="brief-field mono"
          rows="4"
          spellcheck="false"
          autocomplete="off"
          :disabled="busy || loading"
          placeholder="migrations/&#10;*.proto&#10;crates/**/auth.rs"
        />
        <span class="form-help">{{
          t(
            "One per line: a directory, a file or a glob, relative to the repository root. When a worker's change touches one, its ticket becomes R2 and waits for you. You keep this list; the super agent changes it only when you ask.",
          )
        }}</span>
        <span v-if="pathProblem" class="form-help over" role="alert">{{ pathProblem }}</span>
      </label>
      <p class="form-help" :class="{ over: tooLong }">
        {{ t("{bytes} of {limit} bytes used.", { bytes: total, limit: limits.max_bytes }) }}
      </p>
      <div v-if="error" class="inline-error" role="alert">{{ error }}</div>
      <p v-if="editorName" class="form-help">
        {{ t("Last changed by {who}{when}.", { who: editorName, when: updated.at ? ` · ${updated.at}` : "" }) }}
      </p>
      <div class="dialog-actions">
        <button type="button" class="secondary-button" :disabled="busy" @click="emit('close')">
          {{ t("Cancel") }}</button><button
          class="primary-button"
          :disabled="busy || loading || !dirty || tooLong || !!pathProblem"
        >
          {{ busy ? t("Saving…") : t("Save") }}
        </button>
      </div>
    </form>
  </ModalDialog>
</template>
<style scoped>
.brief-label {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
}
.brief-label small {
  font: var(--text-xs) var(--mono);
  color: var(--muted);
}
.brief-label small.over,
.form-help.over {
  color: var(--danger);
}
.brief-field {
  width: 100%;
  padding: 8px 9px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  font: var(--text-sm)/1.5 var(--font-body);
  line-height: 1.5;
  resize: vertical;
  background: var(--surface);
  color: var(--ink);
}
.brief-field.mono {
  font: var(--text-sm)/1.5 var(--mono);
}
</style>
