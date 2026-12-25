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
