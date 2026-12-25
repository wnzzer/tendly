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
  /** The host's text this was typed on, and which version of the file that is. */
  original: string;
  version: string;
  loaded: boolean;
  view?: FileView;
  /** The host's text is being fetched to replace this: nobody types in it or saves it meanwhile, in any pane. */
  reloading?: boolean;
  /** A save is on its way. One at a time, whichever pane sent it. */
  saving?: boolean;
  /** An input method is composing in it: text on screen that `content` does not have yet. */
  composing?: boolean;
  /** Times it was typed in, saved or reloaded: a look at the host's file begun before the last of them does not count. */
  changes: number;
  /** A look at the host's file is on its way. */
  checking?: boolean;
  /** The host's file is to be looked at again once it can be. */
  missed?: boolean;
}
const newDraft = (): FileDraft => ({ content: "", original: "", version: "", loaded: false, changes: 0 });
/** Drafts survive tab/split moves and closed tabs. They are deliberately not written to localStorage. */
const drafts = reactive(new Map<string, FileDraft>());
/** After the place: neither a place nor a path can hold this, so two files never share a key. */
const SEPARATOR = "\u0000:";
const isDirty = (draft: FileDraft) => draft.content !== draft.original;
/** `place`: the workspace and checkout the file is in (`placeKey`). */
export function fileDraft(place: string, path: string): FileDraft {
  const key = place + SEPARATOR + path;
  if (!drafts.has(key)) drafts.set(key, newDraft());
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

/*
 * One draft, several panes. What always holds:
 *
 *   1. Typed text is replaced only once it was saved, or given up by the
 *      person ("Discard draft"). A file without changes follows the host.
 *   2. While the draft is reloaded nobody types in it or saves it, in any pane.
 *      It ends with the answer, an error, or after RELOAD_LIMIT.
 *   3. A look at the file nobody asked for never stops the typing. Its answer
 *      counts only if nothing happened to the draft since; otherwise it looks
 *      again.
 *
 * file-drafts.test.mjs runs `openDraft` through every order of events.
 */
export interface HostText {
  content: string;
  version: string;
}
/** How long the host may take before a reload is given up, in milliseconds. */
export const RELOAD_LIMIT = 10_000;
export class TookTooLong extends Error {}

/** What a pane shows about its file besides the text. */
export interface PaneState {
  /** Reading the file for the first time. */
  loading: boolean;
  /** Asking whether the draft may be given up. */
  confirming: boolean;
  /** The host's file is another version than the draft's, or no longer there. */
  warning?: "changed" | "gone";
}
export interface DraftHost {
  read(signal?: AbortSignal): Promise<HostText>;
  save(content: string, version: string): Promise<HostText>;
  /** Why the host did not answer with the file, when it was for the file's sake. */
  refusal(cause: unknown, doing: "read" | "save"): "changed" | "gone" | undefined;
}
export interface DraftView {
  state: PaneState;
  /** A reload or a save begins: what the last one said is over. */
  started(): void;
  /** The draft's text was replaced; the page does not show it yet. */
  taken(): void;
  saved(): void;
  failed(cause: unknown, doing: "read" | "save"): void;
}
export interface DraftPane {
  /** Reload, asking first when there is something to lose. */
  reload(): void;
  /** Give up what is typed, and reload. */
  discard(): void;
  save(): Promise<void>;
  /** The host's file may have changed. */
  check(): Promise<void>;
  /** The pane is gone. A reload or a save it asked for still reaches the draft. */
  close(): void;
}
const openPanes = new WeakMap<FileDraft, Set<{ view: DraftView; check(): Promise<void> }>>();
/** Reloads waiting for a save or an input method to finish. */
const waiting = new WeakMap<FileDraft, () => void>();
/** Something ended: go on with what waited for it. */
function settled(draft: FileDraft) {
  if (!draft.saving && !draft.composing) waiting.get(draft)?.();
  // In whichever pane is there to do it. A pane opened later looks anyway.
  if (draft.missed) void [...(openPanes.get(draft) ?? [])][0]?.check();
}
/** Something was typed in the draft. */
export function typedIn(draft: FileDraft) {
  draft.changes++;
}
export function setComposing(draft: FileDraft, on: boolean) {
  draft.composing = on;
  if (!on) settled(draft);
}
/** Work that is given up, and aborted, once RELOAD_LIMIT has passed. */
function withinLimit() {
  const abort = new AbortController();
  let timer: ReturnType<typeof setTimeout>;
  const late = new Promise<never>((_, fail) => {
    timer = setTimeout(() => {
      fail(new TookTooLong());
      abort.abort();
    }, RELOAD_LIMIT);
  });
  return {
    signal: abort.signal,
    wait: <T>(work: Promise<T>) => Promise.race([work, late]),
    end: () => clearTimeout(timer),
  };
}
/** A pane shows this draft from now on: reads the file, or looks whether it changed since. */
export function openDraft(draft: FileDraft, host: DraftHost, view: DraftView): DraftPane {
  const { state } = view;
  if (!openPanes.has(draft)) openPanes.set(draft, new Set());
  const panes = openPanes.get(draft)!;
  const self = { view, check };
  const warn = (warning: PaneState["warning"]) => {
    for (const pane of panes) pane.view.state.warning = warning;
  };
  const stopAsking = () => {
    for (const pane of panes) pane.view.state.confirming = false;
  };
  /** The host's text replaces the draft's. */
  function take({ content, version }: HostText) {
    Object.assign(draft, { content, original: content, version, loaded: true });
    warn(undefined);
    stopAsking();
    for (const pane of panes) pane.view.taken();
  }
  /** The first time: there is nothing to lose yet, and each pane reads for itself. */
  async function read() {
    state.loading = true;
    view.started();
    try {
      const file = await host.read();
      if (!draft.loaded && panes.has(self)) take(file);
    } catch (cause) {
      if (!draft.loaded && panes.has(self)) view.failed(cause, "read");
    } finally {
      state.loading = false;
    }
    settled(draft);
  }
  /** `discarded`: the text that was given up. Any other text not saved is asked about. */
  async function replace(discarded?: string) {
    if (draft.reloading) return;
    draft.reloading = true;
    draft.changes++;
    state.confirming = false;
    view.started();
    const limit = withinLimit();
    try {
      await limit.wait(
        new Promise<void>(done => {
          waiting.set(draft, done);
          settled(draft);
        }),
      );
      if (isDirty(draft) && draft.content !== discarded) state.confirming = true;
      else take(await limit.wait(host.read(limit.signal)));
    } catch (cause) {
      if (host.refusal(cause, "read") === "gone") warn("gone");
      if (panes.has(self)) view.failed(cause, "read");
    } finally {
      limit.end();
      waiting.delete(draft);
      draft.reloading = false;
    }
    settled(draft);
  }
  async function check() {
    draft.missed = true;
    const busy = () => draft.reloading || draft.saving || draft.composing;
    if (!draft.loaded || draft.checking || busy()) return;
    draft.missed = false;
    draft.checking = true;
    const { changes } = draft,
      limit = withinLimit();
    let file: HostText | undefined, refusal: PaneState["warning"];
    try {
      file = await limit.wait(host.read(limit.signal));
    } catch (cause) {
      // Deleted or renamed on the host: said now, not as a conflict at the next save.
      // Otherwise unreadable: an explicit reload says why.
      refusal = host.refusal(cause, "read");
    } finally {
      limit.end();
      draft.checking = false;
    }
    if (busy() || draft.changes !== changes) draft.missed = true;
    else if (!file) {
      if (refusal) warn(refusal);
    } else if (file.version === draft.version) warn(undefined);
    else if (isDirty(draft) && draft.content !== file.content) warn("changed");
    else take(file);
    settled(draft);
  }
  async function save() {
    if (!isDirty(draft) || draft.saving || draft.reloading) return;
    const { content, version } = draft;
    draft.saving = true;
    draft.changes++;
    view.started();
    try {
      const file = await host.save(content, version);
      Object.assign(draft, { original: content, version: file.version });
      warn(undefined);
      // Nothing left to give up, whichever pane was asking.
      if (!isDirty(draft)) stopAsking();
      if (panes.has(self)) view.saved();
    } catch (cause) {
      // Whatever it says, the host may have another text by now.
      draft.missed = true;
      const refusal = host.refusal(cause, "save");
      if (refusal) warn(refusal);
      else if (panes.has(self)) view.failed(cause, "save");
    } finally {
      draft.saving = false;
    }
    settled(draft);
  }
  panes.add(self);
  void (draft.loaded ? check() : read());
  return {
    reload() {
      if (!draft.loaded) void (state.loading || read());
      else if (isDirty(draft)) state.confirming = true;
      else void replace();
    },
    discard: () => void replace(draft.content),
    save,
    check,
    close: () => void panes.delete(self),
  };
}
