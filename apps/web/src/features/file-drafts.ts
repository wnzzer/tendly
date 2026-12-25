import { reactive } from "vue";

/** Where the caret and the scroll were when the file was last on screen. */
export interface FileView {
  start: number;
  end: number;
  top: number;
  left: number;
  /** The rendered side's scroll, when it was the only one showing. */
  preview?: number;
}
export interface FileDraft {
  content: string;
  original: string;
  version: string;
  loaded: boolean;
  view?: FileView;
  /** Times it was typed in, whichever pane did it. */
  edits?: number;
  /** An input method is composing in it: text on screen that `content` does not have yet. */
  composing?: boolean;
  /** Reads and saves in the order they were sent, and the last of them whose answer counted. */
  sent?: number;
  heard?: number;
}
/** Drafts survive tab/split moves and closed tabs. They are deliberately not written to localStorage. */
const drafts = reactive(new Map<string, FileDraft>());
/** After the place: neither a place nor a path can hold this, so two files never share a key. */
const SEPARATOR = "\u0000:";
const isDirty = (draft: FileDraft) => draft.content !== draft.original;
/** `place`: the workspace and checkout the file is in (`placeKey`). */
export function fileDraft(place: string, path: string): FileDraft {
  const key = place + SEPARATOR + path;
  if (!drafts.has(key)) drafts.set(key, { content: "", original: "", version: "", loaded: false });
  return drafts.get(key)!;
}
/**
 * A read of the file sent now. A draft is shared by every pane on the file, so
 * what is known of it may be newer than this answer by the time it comes:
 * another read heard first, or a save. `false` then, and the draft is not to
 * take it.
 */
export function sendRead(draft: FileDraft): () => boolean {
  const turn = (draft.sent = (draft.sent ?? 0) + 1);
  return () => {
    if (turn <= (draft.heard ?? 0)) return false;
    draft.heard = turn;
    return true;
  };
}
/** A save went through: reads sent before now may have seen the file without it. */
export function heardSave(draft: FileDraft) {
  draft.heard = draft.sent = (draft.sent ?? 0) + 1;
}
/** Whether taking the host's text would lose something typed. */
export const hasTyping = (draft: FileDraft): boolean => isDirty(draft) || !!draft.composing;
export function isDirtyDraft(place: string, path: string): boolean {
  const draft = drafts.get(place + SEPARATOR + path);
  return !!draft && isDirty(draft);
}
/** The files of one place with changes not saved, open or closed. */
export function dirtyPaths(place: string): string[] {
  const prefix = place + SEPARATOR;
  return [...drafts.entries()]
    .filter(([key, draft]) => key.startsWith(prefix) && isDirty(draft))
    .map(([key]) => key.slice(prefix.length));
}
export function hasDirtyDrafts(place?: string): boolean {
  return place === undefined ? [...drafts.values()].some(isDirty) : dirtyPaths(place).length > 0;
}
/** A file or folder renamed in place: its drafts, and those of files under it, go with it. */
export function moveFileDrafts(place: string, from: string, to: string) {
  const prefix = place + SEPARATOR;
  for (const [key, value] of [...drafts.entries()]) {
    const path = key.startsWith(prefix) ? key.slice(prefix.length) : undefined;
    const moved = path === from ? to : path?.startsWith(`${from}/`) ? to + path.slice(from.length) : undefined;
    if (moved === undefined) continue;
    drafts.delete(key);
    drafts.set(prefix + moved, value);
  }
}
