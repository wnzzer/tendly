<script setup lang="ts">
/**
 * What Tendly remembers for this workspace (docs/super-agent.md,
 * "Remembered notes"): its notes, one line each, which every worker here
 * starts with and the super agent also keeps; and the sensitive paths whose
 * change makes a ticket R2, which only the person sets.
 */
import { computed, onMounted, ref } from "vue";
import type { Workspace } from "@tendly/protocol";
import { errorMessage, json, request, workspacePath } from "./api";
import ModalDialog from "./ModalDialog.vue";
import { useI18n } from "../i18n";
const { t } = useI18n();

interface Note {
  id: string;
  content: string;
  updated_at: string;
}
const props = defineProps<{ workspace: Workspace }>();
const emit = defineEmits<{ close: [] }>();

const notes = ref<Note[]>([]);
const draft = ref("");
/**
 * Paths whose change makes a ticket R2, one per line: a directory, a file or a
 * glob, relative to the repository root.
 */
const MAX_SENSITIVE_PATHS = 40;
const MAX_SENSITIVE_PATH_BYTES = 200;
const pathsText = ref("");
const savedPaths = ref("");
const sensitivePaths = computed(() => [
  ...new Set(
    pathsText.value
      .split("\n")
      .map(line => line.trim().replace(/^\.\//, ""))
      .filter(Boolean),
  ),
]);
const bytes = (text: string) => new TextEncoder().encode(text).length;
const pathProblem = computed(() => {
  const paths = sensitivePaths.value;
  if (paths.length > MAX_SENSITIVE_PATHS) return t("At most {count} sensitive paths.", { count: MAX_SENSITIVE_PATHS });
  const long = paths.find(path => bytes(path) > MAX_SENSITIVE_PATH_BYTES);
  if (long) return t("{path} is longer than {limit} bytes.", { path: long, limit: MAX_SENSITIVE_PATH_BYTES });
  const outside = paths.find(path => path.startsWith("/") || path.split("/").includes(".."));
  if (outside) return t("{path} must be relative to the repository root.", { path: outside });
  return "";
});
const pathsDirty = computed(() => pathsText.value.trim() !== savedPaths.value.trim());
const loading = ref(true);
const busy = ref(false);
const error = ref("");
const base = () => workspacePath(props.workspace.id);

onMounted(async () => {
  try {
    const [listed, paths] = await Promise.all([
      request<{ notes: Note[] }>(`${base()}/notes`),
      request<{ sensitive_paths: string[] }>(`${base()}/sensitive-paths`),
    ]);
    notes.value = listed.notes;
    pathsText.value = savedPaths.value = paths.sensitive_paths.join("\n");
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    loading.value = false;
  }
});

async function act(work: () => Promise<void>) {
  if (busy.value) return;
  busy.value = true;
  error.value = "";
  try {
    await work();
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = false;
  }
}

const addNote = () =>
  act(async () => {
    const content = draft.value.trim();
    if (!content) return;
    const note = await request<Note>(`${base()}/notes`, json("POST", { content }));
    notes.value = [note, ...notes.value];
    draft.value = "";
  });

const removeNote = (note: Note) =>
  act(async () => {
    await request(`${base()}/notes/${encodeURIComponent(note.id)}`, { method: "DELETE" });
    notes.value = notes.value.filter(item => item.id !== note.id);
  });

const savePaths = () =>
  act(async () => {
    if (!pathsDirty.value || pathProblem.value) return;
    const saved = await request<{ sensitive_paths: string[] }>(
      `${base()}/sensitive-paths`,
      json("PUT", { sensitive_paths: sensitivePaths.value }),
    );
    pathsText.value = savedPaths.value = saved.sensitive_paths.join("\n");
  });
</script>
<template>
  <ModalDialog
    :title="t('Memory for {workspace}', { workspace: props.workspace.name })"
    :closable="!busy"
    :dirty="pathsDirty || !!draft.trim()"
    wide
    @close="emit('close')"
  >
    <div class="form-stack">
      <p class="form-description">
        {{
          t(
            "Every ticket in this workspace starts with these notes, and the super agent keeps them too. One line each; never put a secret in one — say where the credential lives instead.",
          )
        }}
      </p>
      <ul v-if="notes.length" class="memory-notes">
        <li v-for="note in notes" :key="note.id">
          <span>{{ note.content }}</span>
          <button
            type="button"
            class="secondary-button"
            :disabled="busy"
            :aria-label="t('Remove')"
            @click="removeNote(note)"
          >
            {{ t("Remove") }}
          </button>
        </li>
      </ul>
      <p v-else-if="!loading" class="form-help">{{ t("No notes yet.") }}</p>
      <form class="memory-add" @submit.prevent="addNote">
        <input
          v-model="draft"
          maxlength="500"
          autocomplete="off"
          :disabled="busy || loading"
          :placeholder="t('pnpm check verifies a change here')"
        />
        <button class="secondary-button" :disabled="busy || loading || !draft.trim()">{{ t("Add") }}</button>
      </form>
      <form @submit.prevent="savePaths">
        <label>
          <span class="memory-label"
            >{{ t("Sensitive paths") }}
            <small :class="{ over: sensitivePaths.length > MAX_SENSITIVE_PATHS }">
              {{ sensitivePaths.length }}/{{ MAX_SENSITIVE_PATHS }}
            </small></span
          >
          <textarea
            v-model="pathsText"
            class="memory-field"
            rows="4"
            spellcheck="false"
            autocomplete="off"
            :disabled="busy || loading"
            placeholder="migrations/&#10;*.proto&#10;crates/**/auth.rs"
          />
          <span class="form-help">{{
            t(
              "One per line: a directory, a file or a glob, relative to the repository root. When a worker's change touches one, its ticket becomes R2 and waits for you.",
            )
          }}</span>
          <span v-if="pathProblem" class="form-help over" role="alert">{{ pathProblem }}</span>
        </label>
        <div class="dialog-actions">
          <button class="primary-button" :disabled="busy || loading || !pathsDirty || !!pathProblem">
            {{ busy ? t("Saving…") : t("Save paths") }}
          </button>
        </div>
      </form>
      <div v-if="error" class="inline-error" role="alert">{{ error }}</div>
    </div>
  </ModalDialog>
</template>
<style scoped>
.memory-notes {
  display: grid;
  gap: 6px;
  margin: 0;
  padding: 0;
  list-style: none;
}
.memory-notes li {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 6px 9px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
}
.memory-add {
  display: flex;
  gap: 8px;
}
.memory-add input {
  flex: 1;
}
.memory-label {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
}
.memory-label small {
  font: var(--text-xs) var(--mono);
  color: var(--muted);
}
.memory-label small.over,
.form-help.over {
  color: var(--danger);
}
.memory-field {
  width: 100%;
  padding: 8px 9px;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  font: var(--text-sm)/1.5 var(--mono);
  resize: vertical;
  background: var(--surface);
  color: var(--ink);
}
</style>
