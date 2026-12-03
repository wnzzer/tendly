<script setup lang="ts">
import { onMounted, ref } from "vue";
import { useI18n } from "../i18n";
import { errorMessage, json, request } from "./api";

type Source = "person" | "confirmed_inference";
interface Note {
  id: string;
  content: string;
  reason: string;
  source: Source;
  updated_at: string;
}

const props = defineProps<{ workspaceId?: string }>();
const { t, locale } = useI18n();
const notes = ref<Note[]>([]);
const editing = ref<Note>();
const removing = ref<string>();
const busy = ref(true);
const error = ref("");

onMounted(async () => {
  try {
    const query = props.workspaceId ? `?workspace_id=${encodeURIComponent(props.workspaceId)}` : "";
    notes.value = await request<Note[]>(`/notes${query}`);
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = false;
  }
});

async function change(note: Note, action: "update" | "remove") {
  busy.value = true;
  error.value = "";
  try {
    const updated = await request<Note>(
      "/notes",
      json("POST", {
        action,
        id: note.id,
        workspace_id: props.workspaceId,
        ...(action === "update" ? { content: note.content, reason: note.reason, source: note.source } : {}),
      }),
    );
    const remaining = notes.value.filter(item => item.id !== note.id);
    notes.value = action === "update" ? [updated, ...remaining] : remaining;
    editing.value = undefined;
    removing.value = undefined;
  } catch (cause) {
    error.value = errorMessage(cause);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <section class="remembered-notes">
    <h3>{{ t("Remembered preferences") }}</h3>
    <p v-if="error" role="alert">{{ error }}</p>
    <p v-else-if="!busy && !notes.length">{{ t("No remembered preferences yet.") }}</p>
    <ul v-if="notes.length">
      <li v-for="note in notes" :key="note.id">
        <form v-if="editing?.id === note.id" @submit.prevent="change(editing, 'update')">
          <label>{{ t("Preference or decision") }}<input v-model="editing.content" required maxlength="500" /></label>
          <label>{{ t("Reason") }}<textarea v-model="editing.reason" required maxlength="2000" /></label>
          <label>
            {{ t("Note source") }}
            <select v-model="editing.source">
              <option value="person">{{ t("Stated by the person") }}</option>
              <option value="confirmed_inference">{{ t("Inference confirmed by the person") }}</option>
            </select>
          </label>
          <div class="note-actions">
            <button class="small-button primary" :disabled="busy">{{ t("Save") }}</button>
            <button type="button" class="small-button" :disabled="busy" @click="editing = undefined">
              {{ t("Cancel") }}
            </button>
          </div>
        </form>
        <template v-else>
          <strong>{{ note.content }}</strong>
          <p>{{ note.reason }}</p>
          <small>
            {{ t(note.source === "person" ? "Stated by the person" : "Inference confirmed by the person") }}
            · <time :datetime="note.updated_at">{{ new Date(note.updated_at).toLocaleString(locale) }}</time>
          </small>
          <div class="note-actions">
            <template v-if="removing === note.id">
              <span>{{ t("Delete this preference?") }}</span>
              <button class="small-button danger" :disabled="busy" @click="change(note, 'remove')">
                {{ t("Delete") }}
              </button>
              <button class="small-button" :disabled="busy" @click="removing = undefined">{{ t("Cancel") }}</button>
            </template>
            <template v-else>
              <button class="small-button" :disabled="busy || !!editing || !!removing" @click="editing = { ...note }">
                {{ t("Edit") }}
              </button>
              <button class="small-button" :disabled="busy || !!editing || !!removing" @click="removing = note.id">
                {{ t("Delete") }}
              </button>
            </template>
          </div>
        </template>
      </li>
    </ul>
  </section>
</template>

<style scoped>
.remembered-notes {
  padding: 12px 16px;
  min-width: 0;
  overflow-wrap: anywhere;
}
.remembered-notes h3,
.remembered-notes p {
  margin: 0 0 6px;
}
.remembered-notes ul {
  margin: 0;
  padding: 0;
  list-style: none;
}
.remembered-notes li {
  padding: 10px 0;
  border-top: 1px solid var(--line);
}
.remembered-notes label,
.remembered-notes form {
  display: grid;
  gap: 6px;
  min-width: 0;
}
.remembered-notes :is(input, textarea, select) {
  width: 100%;
  min-width: 0;
}
.remembered-notes small {
  color: var(--muted);
}
.note-actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 8px;
}
</style>
