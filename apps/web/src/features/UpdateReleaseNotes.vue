<script setup lang="ts">
import { MarkdownContent } from "./MarkdownContent";
import { releaseNotesUrl, type ReleaseNote } from "./update";
import { useI18n } from "../i18n";

/**
 * Scrollable markdown release notes shown in the update popover and settings.
 */
defineProps<{
  notes: ReleaseNote[];
  compact?: boolean;
}>();

const { t } = useI18n();
</script>

<template>
  <section v-if="notes.length" :class="['update-notes', { 'is-compact': compact }]" :aria-label="t('What\'s new')">
    <header class="update-notes-head">
      <strong>{{ t("What's new") }}</strong>
      <small v-if="notes.length > 1">{{ t("{count} releases", { count: notes.length }) }}</small>
    </header>
    <div class="update-notes-scroll" tabindex="0">
      <article v-for="entry in notes" :key="entry.version" class="update-note-entry">
        <div v-if="notes.length > 1" class="update-note-version">
          <a :href="releaseNotesUrl(entry.version)" target="_blank" rel="noopener noreferrer">v{{ entry.version }}</a>
        </div>
        <MarkdownContent :text="entry.body" />
      </article>
    </div>
  </section>
</template>

<style scoped>
.update-notes {
  margin: 0 0 10px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--fill);
  overflow: hidden;
}
.update-notes-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 10px;
  border-bottom: 1px solid var(--border);
  background: var(--sunken);
}
.update-notes-head strong {
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--ink);
}
.update-notes-head small {
  font-size: var(--text-xs);
  color: var(--muted);
}
.update-notes-scroll {
  max-height: 320px;
  overflow-y: auto;
  padding: 8px 10px;
}
.update-notes.is-compact .update-notes-scroll {
  max-height: 220px;
}
.update-notes-scroll:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: -2px;
}
.update-note-entry + .update-note-entry {
  margin-top: 10px;
  padding-top: 10px;
  border-top: 1px solid var(--border);
}
.update-note-version {
  margin-bottom: 4px;
  font-family: var(--mono);
  font-size: var(--text-xs);
  font-weight: 600;
}
.update-note-version a {
  color: var(--accent-ink);
  text-decoration: none;
}
.update-note-version a:hover {
  text-decoration: underline;
}
.update-notes :deep(.chat-markdown) {
  font-size: var(--text-xs);
  line-height: 1.55;
  color: var(--ink-soft);
  overflow-wrap: anywhere;
}
.update-notes :deep(.chat-markdown > :first-child) {
  margin-top: 0;
}
.update-notes :deep(.chat-markdown > :last-child) {
  margin-bottom: 0;
}
.update-notes :deep(.chat-markdown h1),
.update-notes :deep(.chat-markdown h2),
.update-notes :deep(.chat-markdown h3),
.update-notes :deep(.chat-markdown h4),
.update-notes :deep(.chat-markdown h5),
.update-notes :deep(.chat-markdown h6) {
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--ink);
  line-height: 1.45;
  margin: 8px 0 4px;
}
.update-notes :deep(.chat-markdown p) {
  margin: 0 0 6px;
}
.update-notes :deep(.chat-markdown ul),
.update-notes :deep(.chat-markdown ol) {
  margin: 4px 0 6px;
  padding-left: 16px;
}
.update-notes :deep(.chat-markdown li) {
  margin: 2px 0;
}
.update-notes :deep(.chat-markdown .chat-code) {
  margin: 6px 0;
}
.update-notes :deep(.chat-markdown pre) {
  padding: 8px 10px;
  font-size: var(--text-xs);
  line-height: 1.5;
}
.update-notes :deep(.chat-markdown blockquote) {
  margin: 6px 0;
  padding: 2px 10px;
}
.update-notes :deep(.chat-markdown hr) {
  margin: 8px 0;
  border: 0;
  border-top: 1px solid var(--border);
}
</style>
