<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import {
  deleteCharBackward,
  deleteCharForward,
  historyKeymap,
  insertNewline,
  standardKeymap,
} from "@codemirror/commands";
import { Compartment, EditorState, Facet, Prec, Text } from "@codemirror/state";
import { Decoration, EditorView, keymap, placeholder, WidgetType, type DecorationSet } from "@codemirror/view";
import { useI18n } from "../i18n";
import { targetState, type BrainTarget } from "./brain-targets";
import {
  adjacentReference,
  composerDocument,
  deleteComposerReference,
  editorReferences,
  insertComposerReference,
  readComposer,
  referenceEditing,
  type ComposerReference,
} from "./composer-references";
import type { ObjectRef } from "./orchestrator";

const props = defineProps<{
  text: string;
  references?: readonly ComposerReference[];
  targets: readonly BrainTarget[];
  label: string;
  title: string;
  placeholder: string;
  disabled: boolean;
  touchFirst: boolean;
  composing: boolean;
}>();
const emit = defineEmits<{
  edit: [value: ReturnType<typeof readComposer>];
  caret: [position: number];
  keydown: [event: KeyboardEvent];
  focus: [];
  paste: [event: ClipboardEvent];
  drop: [event: DragEvent];
  composition: [active: boolean];
}>();
const { t } = useI18n();
const host = ref<HTMLElement>();
const settings = new Compartment(),
  labels = new Compartment();
const chipRanges = Facet.define<DecorationSet, DecorationSet>({ combine: sets => sets[0] ?? Decoration.none });
let view: EditorView | undefined;

const settingsExtension = computed(() => [
  EditorState.readOnly.of(props.disabled),
  EditorView.editable.of(!props.disabled),
  EditorView.contentAttributes.of({
    "aria-label": props.label,
    "aria-placeholder": props.placeholder,
    title: props.title,
    ...(props.touchFirst ? { enterkeyhint: "enter" } : {}),
    ...(props.disabled ? { "aria-disabled": "true", tabindex: "-1" } : { "data-pane-input": "" }),
  }),
  placeholder(props.placeholder),
]);

function composing(editor: EditorView) {
  return props.composing || editor.compositionStarted;
}

class ReferenceChip extends WidgetType {
  constructor(
    readonly reference: ObjectRef,
    readonly label: string,
    readonly title: string,
    readonly removeLabel: string,
    readonly missing: boolean,
  ) {
    super();
  }

  eq(other: ReferenceChip) {
    return (
      this.reference.kind === other.reference.kind &&
      this.reference.id === other.reference.id &&
      this.label === other.label &&
      this.title === other.title &&
      this.removeLabel === other.removeLabel &&
      this.missing === other.missing
    );
  }

  toDOM(editor: EditorView) {
    const doc = editor.contentDOM.ownerDocument;
    const chip = doc.createElement("span");
    chip.className = "chat-inline-reference";
    chip.classList.toggle("is-gone", this.missing);
    chip.contentEditable = "false";
    chip.title = this.title;
    const name = doc.createElement("span");
    name.textContent = this.label;
    const remove = doc.createElement("button");
    remove.type = "button";
    remove.tabIndex = -1;
    remove.setAttribute("aria-label", this.removeLabel);
    remove.textContent = "×";
    // Keep the caret in the editor when removing a chip with a mouse.
    remove.addEventListener("mousedown", event => event.preventDefault());
    remove.addEventListener("click", () => {
      if (editor.state.readOnly || composing(editor)) return;
      const item = editor.state
        .field(editorReferences)
        .find(({ ref }) => ref.kind === this.reference.kind && ref.id === this.reference.id);
      if (item) editor.dispatch(deleteComposerReference(item.from));
      editor.focus();
    });
    chip.append(name, remove);
    return chip;
  }
}

const referenceDecorations = computed(() => {
  const widgets = new Map(
    props.targets.map(target => [
      target.value,
      new ReferenceChip(
        target.ref,
        target.label,
        target.label + " · " + t(targetState(target.state)),
        t("Remove reference to {name}", { name: target.label }),
        false,
      ),
    ]),
  );
  const missing = t("No longer in this ledger");
  return chipRanges.compute([editorReferences], state =>
    Decoration.set(
      state.field(editorReferences).map(({ from, ref }) =>
        Decoration.replace({
          widget:
            widgets.get(ref.kind + ":" + ref.id) ??
            new ReferenceChip(
              ref,
              ref.id.slice(0, 8),
              missing,
              t("Remove reference to {name}", { name: ref.id }),
              true,
            ),
        }).range(from, from + 1),
      ),
    ),
  );
});

function copySelection(event: ClipboardEvent, editor: EditorView) {
  const { from, to, empty } = editor.state.selection.main;
  if (empty) return true;
  if (!event.clipboardData) return false;
  event.clipboardData.setData("text/plain", readComposer(editor.state, from, to).text);
  if (event.type === "cut" && !editor.state.readOnly && !composing(editor))
    editor.dispatch({ changes: { from, to }, scrollIntoView: true, userEvent: "delete.cut" });
  return true;
}

const events = Prec.highest(
  EditorView.domEventHandlers({
    keydown(event, editor) {
      if (composing(editor) || event.isComposing || event.keyCode === 229) return false;
      emit("keydown", event);
      if (event.defaultPrevented || editor.state.readOnly || event.altKey || event.metaKey || event.ctrlKey)
        return false;
      if (event.key === "Enter") return insertNewline(editor);
      if (event.key !== "Backspace" && event.key !== "Delete") return false;
      const backward = event.key === "Backspace";
      const from = adjacentReference(editor.state, backward);
      if (from === undefined) return backward ? deleteCharBackward(editor) : deleteCharForward(editor);
      editor.dispatch(deleteComposerReference(from));
      return true;
    },
    focus: () => {
      emit("focus");
    },
    compositionstart: () => {
      emit("composition", true);
    },
    compositionend: () => {
      emit("composition", false);
    },
    paste: event => {
      emit("paste", event);
    },
    dragover: () => true,
    drop: event => {
      emit("drop", event);
    },
    copy: copySelection,
    cut: copySelection,
  }),
);

function createState() {
  const doc = Text.of(composerDocument(props.text, props.references).split(/\r\n?|\n/));
  return EditorState.create({
    doc,
    selection: { anchor: doc.length },
    extensions: [
      referenceEditing(props.references),
      settings.of(settingsExtension.value),
      labels.of(referenceDecorations.value),
      EditorView.decorations.compute([chipRanges], state => state.facet(chipRanges)),
      EditorView.atomicRanges.of(editor => editor.state.facet(chipRanges)),
      EditorView.lineWrapping,
      keymap.of([
        ...historyKeymap,
        ...standardKeymap.filter(binding => !["Backspace", "Delete", "Enter"].includes(binding.key ?? "")),
      ]),
      events,
      EditorView.updateListener.of(update => {
        if (update.docChanged) emit("edit", readComposer(update.state));
        if (update.docChanged || update.selectionSet) emit("caret", update.state.selection.main.from);
      }),
    ],
  });
}

onMounted(() => {
  view = new EditorView({ parent: host.value, state: createState() });
  emit("caret", view.state.selection.main.from);
});
onBeforeUnmount(() => view?.destroy());

watch(settingsExtension, value => view?.dispatch({ effects: settings.reconfigure(value) }));
watch(referenceDecorations, value => view?.dispatch({ effects: labels.reconfigure(value) }));
watch(
  () => [props.text, props.references] as const,
  ([text, references = []]) => {
    if (!view) return;
    const current = readComposer(view.state);
    if (
      current.text === text &&
      current.references.length === references.length &&
      current.references.every(
        ({ offset, ref }, index) =>
          offset === references[index].offset &&
          ref.kind === references[index].ref.kind &&
          ref.id === references[index].ref.id,
      )
    )
      return;
    // An app-driven draft replacement (for example an accepted send) starts
    // fresh history so undo cannot put a sent message back in the box.
    view.setState(createState());
    emit("caret", view.state.selection.main.from);
  },
);

function focus() {
  if (!props.disabled) view?.focus();
}
function focusEnd() {
  if (!view || props.disabled) return;
  view.dispatch({ selection: { anchor: view.state.doc.length }, scrollIntoView: true });
  focus();
}
function replace(from: number, to: number, text: string) {
  if (!view || props.disabled || composing(view)) return;
  const changes = view.state.changes({ from, to, insert: text });
  view.dispatch({ changes, selection: { anchor: changes.mapPos(to, 1) }, scrollIntoView: true, userEvent: "input" });
  focus();
}
function insertReference(reference: ObjectRef, range?: { from: number; to: number }) {
  if (!view || props.disabled || composing(view)) return;
  const { head } = view.state.selection.main;
  const { from, to } = range ?? { from: head, to: head };
  view.dispatch(insertComposerReference(reference, from, to));
  focus();
}
defineExpose({ focus, focusEnd, replace, insertReference, contains: (target: Node) => !!host.value?.contains(target) });
</script>

<template>
  <div ref="host" class="chat-reference-editor" @click.self="focusEnd" />
</template>

<style scoped>
.chat-reference-editor :deep(.cm-editor) {
  flex: 1 1 auto;
  min-height: 0;
}
.chat-reference-editor :deep(.cm-editor.cm-focused) {
  outline: none;
}
.chat-reference-editor :deep(.cm-scroller) {
  flex: 1 1 auto;
  min-height: 0;
  font: inherit;
}
.chat-reference-editor :deep(.cm-content) {
  align-self: stretch;
  padding: 0;
  caret-color: var(--ink);
}
.chat-reference-editor :deep(.cm-line) {
  padding: 0;
}
.chat-reference-editor :deep(.cm-placeholder) {
  color: var(--muted);
}
.chat-reference-editor :deep(.chat-inline-reference) {
  display: inline-flex;
  align-items: center;
  vertical-align: baseline;
  gap: 3px;
  max-width: min(260px, 90%);
  margin: 0 2px;
  padding: 0 3px 0 7px;
  border: 1px solid var(--border);
  border-radius: var(--radius-sm);
  background: var(--fill);
  color: var(--ink-soft);
  font-size: var(--text-xs);
  line-height: 1.5;
}
.chat-reference-editor :deep(.chat-inline-reference.is-gone) {
  color: var(--muted);
  text-decoration: line-through;
}
.chat-reference-editor :deep(.chat-inline-reference > span) {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.chat-reference-editor :deep(.chat-inline-reference > button) {
  flex: none;
  min-width: 18px;
  padding: 0 2px;
  border: 0;
  border-radius: var(--radius-sm);
  background: none;
  color: var(--muted);
  cursor: pointer;
}
.chat-reference-editor :deep(.chat-inline-reference > button:hover) {
  background: var(--surface);
  color: var(--ink);
}
</style>
