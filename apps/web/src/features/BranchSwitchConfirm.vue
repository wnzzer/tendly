<script setup lang="ts">
import { computed } from "vue";
import ActionButton from "./ActionButton.vue";
import { vConfirmBar } from "./confirm-bar";
import { relativeTime } from "./git-model";
import { useI18n } from "../i18n";

/**
 * Asked under the branch that was pressed, when switching to it would change
 * the files under running sessions. However many there are it stays under 200px
 * (docs/ui-design.md, 5.0.1): the first few by name, the rest as a number.
 */
const props = defineProps<{
  branch: string;
  sessions: Array<{ title: string; updated_at: string }>;
  busy: boolean;
}>();
const emit = defineEmits<{ cancel: []; confirm: [] }>();
const { t } = useI18n();
const SHOWN = 3;
const shown = computed(() => {
  const titles = props.sessions.map(session => session.title);
  const rows = props.sessions.slice(0, SHOWN).map(({ title, updated_at }) => {
    const at = Date.parse(updated_at);
    const known = Number.isFinite(at);
    return {
      title,
      at,
      // Only for what the name does not tell apart.
      age: known && titles.indexOf(title) !== titles.lastIndexOf(title) ? relativeTime(at / 1000, t) : "",
      hint: known ? `${title}\n${t("Last active {time}", { time: new Date(at).toLocaleString() })}` : title,
    };
  });
  // Nor does "just now" twice: then the time itself.
  const same = (row: (typeof rows)[number]) =>
    rows.some(other => other !== row && other.title === row.title && other.age === row.age);
  return rows.map(row => (row.age && same(row) ? { ...row, age: new Date(row.at).toLocaleTimeString() } : row));
});
</script>

<template>
  <div
    v-confirm-bar
    class="ws-blocking reveal"
    role="alertdialog"
    :aria-label="t('Switching to {branch} changes the files under these running sessions:', { branch })"
  >
    <p class="ws-blocking-what">
      {{
        t(
          sessions.length === 1
            ? "{count} running session uses these files:"
            : "{count} running sessions use these files:",
          {
            count: sessions.length,
          },
        )
      }}
    </p>
    <ul>
      <li v-for="(session, index) in shown" :key="index" :title="session.hint">
        <span>{{ session.title }}</span><small v-if="session.age">{{ session.age }}</small>
      </li>
      <li v-if="sessions.length > SHOWN" class="ws-blocking-more">
        {{ t("{count} more", { count: sessions.length - SHOWN }) }}
      </li>
    </ul>
    <p>{{ t("Or move a session to its own branch from its branch chip.") }}</p>
    <div class="ws-blocking-actions">
      <button type="button" class="small-button" data-cancel :disabled="busy" @click="emit('cancel')">
        {{ t("Cancel") }}</button><ActionButton class="small-button danger" :busy="busy" @click="emit('confirm')">{{
        t("End them and switch")
      }}</ActionButton>
    </div>
  </div>
</template>

<style scoped>
.ws-blocking {
  flex-basis: 100%;
  min-width: 0;
  margin: 4px;
  padding: 8px 12px;
  border-radius: var(--radius-sm);
  background: var(--danger-soft);
  font-size: var(--text-xs);
  line-height: 18px;
}
.ws-blocking p {
  margin: 0;
  color: var(--ink-soft);
}
.ws-blocking .ws-blocking-what {
  color: var(--danger-ink);
}
.ws-blocking ul {
  margin: 4px 0 6px;
  padding: 0;
  list-style: none;
  color: var(--ink);
}
.ws-blocking li {
  display: flex;
  gap: 8px;
}
.ws-blocking li > span {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ws-blocking li > small {
  flex: none;
  font-size: inherit;
  color: var(--muted);
}
.ws-blocking .ws-blocking-more {
  color: var(--muted);
}
.ws-blocking-actions {
  display: flex;
  justify-content: flex-end;
  gap: 6px;
  margin-top: 6px;
}
/* What it does is filled, as in the menu's other questions. */
.ws-blocking-actions .danger,
.ws-blocking-actions .danger:hover:not(:disabled) {
  background: var(--danger);
  color: var(--on-accent);
}
.ws-blocking-actions .danger:hover:not(:disabled) {
  background: var(--danger-ink);
}
@media (pointer: coarse) {
  .ws-blocking-actions {
    margin-top: 4px;
  }
  .ws-blocking-actions button {
    min-height: 40px;
    padding-inline: 12px;
  }
}
</style>
