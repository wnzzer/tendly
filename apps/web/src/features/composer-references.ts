import { history, invertedEffects, isolateHistory } from "@codemirror/commands";
import { StateEffect, StateField, type ChangeDesc, type EditorState, type TransactionSpec } from "@codemirror/state";
import type { ObjectRef } from "./orchestrator";

/** An inline reference's offset in the plain draft text. Equal offsets keep their visual order. */
export interface ComposerReference {
  offset: number;
  ref: ObjectRef;
}

// A chip takes one position in the editor. Only positions in the state field
// carry references, so pasted text can never manufacture a chip.
const marker = "\uFFFC";
type EditorReference = { from: number; ref: ObjectRef };
const noReferences: readonly ComposerReference[] = [];

export function composerDocument(text: string, references = noReferences, separator = marker): string {
  let result = "",
    start = 0;
  for (const { offset } of references) {
    result += text.slice(start, offset) + separator;
    start = offset;
  }
  return result + text.slice(start);
}

export const composerMentions = (references = noReferences) => references.map(({ ref }) => ref);

function mapReference(reference: EditorReference, changes: ChangeDesc): EditorReference | undefined {
  const from = changes.mapPos(reference.from, 1);
  // An insertion at either edge leaves the chip intact. Replacing the
  // character itself removes the reference, even if the new text is a marker.
  if (changes.mapPos(reference.from + 1, -1) !== from + 1) return undefined;
  return { ...reference, from };
}

const addReferences = StateEffect.define<readonly EditorReference[]>({
  map: (references, changes) => references.flatMap(reference => mapReference(reference, changes) ?? []),
});

export const editorReferences = StateField.define<readonly EditorReference[]>({
  create: () => [],
  update(references, transaction) {
    const added = transaction.effects.flatMap(effect => (effect.is(addReferences) ? effect.value : []));
    if (!transaction.docChanged && !added.length) return references;
    const mapped = references.flatMap(reference => mapReference(reference, transaction.changes) ?? []);
    return [...mapped, ...added].sort((a, b) => a.from - b.from);
  },
});

export function referenceEditing(references = noReferences) {
  return [
    editorReferences.init(() => references.map(({ offset, ref }, index) => ({ from: offset + index, ref }))),
    history(),
    invertedEffects.of(transaction => {
      const removed = transaction.startState
        .field(editorReferences)
        .filter(reference => !mapReference(reference, transaction.changes));
      return removed.length ? [addReferences.of(removed)] : [];
    }),
  ];
}

export function readComposer(state: EditorState, from = 0, to = state.doc.length) {
  const references: ComposerReference[] = [];
  let text = "",
    start = from;
  for (const reference of state.field(editorReferences)) {
    if (reference.from < from || reference.from >= to) continue;
    text += state.sliceDoc(start, reference.from);
    references.push({ offset: text.length, ref: reference.ref });
    start = reference.from + 1;
  }
  return { text: text + state.sliceDoc(start, to), references };
}

export function insertComposerReference(ref: ObjectRef, from: number, to = from): TransactionSpec {
  return {
    changes: { from, to, insert: marker },
    effects: addReferences.of([{ from, ref }]),
    selection: { anchor: from + 1 },
    annotations: isolateHistory.of("full"),
    scrollIntoView: true,
    userEvent: "input",
  };
}

export function deleteComposerReference(from: number): TransactionSpec {
  return {
    changes: { from, to: from + 1 },
    selection: { anchor: from },
    annotations: isolateHistory.of("full"),
    scrollIntoView: true,
    userEvent: "delete",
  };
}

export function adjacentReference(state: EditorState, backward: boolean): number | undefined {
  const { empty, head } = state.selection.main;
  const from = backward ? head - 1 : head;
  return empty && state.field(editorReferences).some(reference => reference.from === from) ? from : undefined;
}
