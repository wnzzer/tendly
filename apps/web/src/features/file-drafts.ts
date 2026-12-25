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
  /** Times it was typed in, whichever pane did it. */
  edits: number;
  /** `edits` when what is typed here was last given up: typing after that is not covered by it. */
  givenUp?: number;
  /** An input method is composing in it: text on screen that `content` does not have yet. */
  composing?: boolean;
  /** Times `original` was replaced, by a read or a save. */
  base: number;
  /** Reads and saves in the order they were sent, the last whose answer counted, and the version on the host it told of. */
  sent: number;
  heard: number;
  seen?: string;
  /** Saves on their way. */
  saves: number;
  /** The host's file is to be looked at again once it can be. */
  missed?: boolean;
}
const newDraft = (): FileDraft => ({
  content: "",
  original: "",
  version: "",
  loaded: false,
  edits: 0,
  base: 0,
  sent: 0,
  heard: 0,
  saves: 0,
});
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
 * One draft, several panes, answers in any order. What always holds:
 *
 *   1. Typed text is given up only by the person, and only what was there at
 *      that moment ("Reload" on a file without changes, "Discard draft").
 *      What is typed later, in any pane, is kept or asked about.
 *   2. Given up and not typed in since: it is replaced, without asking twice.
 *   3. Once every answer is in, a file without the unsaved mark shows what the
 *      host has, and a draft made on another version than the host's says so.
 *
 * `heardRead` and `heardSave` decide it from the draft alone; `openDraft` sends
 * the requests. file-drafts.test.mjs runs them through every order of events.
 */
export interface HostText {
  content: string;
  version: string;
}
/** Something was typed in the draft. */
export function typedIn(draft: FileDraft) {
  draft.edits++;
}
/** What is in the draft now may be replaced by the host's text. */
export function giveUp(draft: FileDraft) {
  draft.givenUp = draft.edits;
}
const givenUp = (draft: FileDraft) => draft.givenUp === draft.edits && !draft.composing;
/** A read sent now; `heardRead` takes its turn with the answer. */
export const sendRead = (draft: FileDraft): number => ++draft.sent;
/**
 * What an answer to a read comes to:
 *
 *   again    something newer is known, and it says otherwise: read once more
 *   taken    the draft has the host's text now
 *   same     the draft, typed in or not, is on the host's version
 *   changed  the draft is kept, and the host's file is no longer the one it was typed on
 */
export type Heard = "again" | "taken" | "same" | "changed";
export function heardRead(draft: FileDraft, turn: number, file: HostText): Heard {
  if (turn <= draft.heard) {
    if (file.version !== draft.seen) return "again";
  } else {
    draft.heard = turn;
    draft.seen = file.version;
  }
  const same = draft.loaded && file.version === draft.version;
  if (same && !isDirty(draft)) return "same";
  const loses = draft.loaded && (!!draft.composing || (isDirty(draft) && draft.content !== file.content));
  if (loses && !givenUp(draft)) return same ? "same" : "changed";
  Object.assign(draft, { content: file.content, original: file.content, version: file.version, loaded: true });
  draft.givenUp = undefined;
  draft.base++;
  return "taken";
}
/** The host said the file is gone. `false` when something newer is known. */
export function heardGone(draft: FileDraft, turn: number): boolean {
  if (turn <= draft.heard) return false;
  draft.heard = turn;
  draft.seen = undefined;
  return true;
}
/** A save sent now, and what the draft was at that moment. */
export const sendSave = ({ content, version, base, heard }: FileDraft) => ({ content, version, base, heard });
export type SentSave = ReturnType<typeof sendSave>;
/**
 * A save went through. Reads sent before now may have seen the file without
 * it. `false` when it cannot tell what the host has now: another answer came
 * while it was on its way, so the file is to be looked at again.
 */
export function heardSave(draft: FileDraft, save: SentSave, version: string): boolean {
  const sure = draft.base === save.base && draft.heard === save.heard;
  if (draft.base === save.base) {
    draft.original = save.content;
    draft.version = version;
    draft.base++;
  }
  draft.heard = ++draft.sent;
  draft.seen = sure ? version : undefined;
  return sure;
}

/** What a pane shows about its file besides the text. */
export interface PaneState {
  loading: boolean;
  saving: boolean;
  /** Asking whether the draft may be given up. */
  confirming: boolean;
  /** The host's file is another version than the draft's, or no longer there. */
  warning?: "changed" | "gone";
}
export interface DraftHost {
  read(): Promise<HostText>;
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
  /** The pane is gone. What it asked for still reaches the draft. */
  close(): void;
}
const openPanes = new WeakMap<FileDraft, Set<{ view: DraftView; check(): Promise<void> }>>();
/** A pane shows this draft from now on: reads the file, or looks whether it changed since. */
export function openDraft(draft: FileDraft, host: DraftHost, view: DraftView): DraftPane {
  const { state } = view;
  if (!openPanes.has(draft)) openPanes.set(draft, new Set());
  const panes = openPanes.get(draft)!;
  const self = { view, check };
  const warn = (warning: PaneState["warning"]) => {
    for (const pane of panes) pane.view.state.warning = warning;
  };
  /** Look at the file again, in whichever pane is there to do it. A pane opened later does so anyway. */
  function catchUp() {
    if (!draft.missed || !draft.loaded || draft.saves) return;
    draft.missed = false;
    void [...panes][0]?.check();
  }
  function heard(turn: number, file: HostText): Heard {
    const found = heardRead(draft, turn, file);
    if (found === "again") return found;
    warn(found === "changed" ? "changed" : undefined);
    if (found === "taken")
      for (const pane of panes) {
        pane.view.state.confirming = false;
        pane.view.taken();
      }
    return found;
  }
  async function read() {
    state.loading = true;
    state.confirming = false;
    view.started();
    let turn = 0;
    try {
      let found: Heard;
      do {
        turn = sendRead(draft);
        found = heard(turn, await host.read());
      } while (found === "again");
      // Typed in since it was asked for.
      if (found === "same" && (isDirty(draft) || draft.composing)) state.confirming = true;
    } catch (cause) {
      draft.givenUp = undefined;
      if (host.refusal(cause, "read") === "gone" && draft.loaded && heardGone(draft, turn)) warn("gone");
      if (panes.has(self)) view.failed(cause, "read");
    } finally {
      state.loading = false;
    }
    catchUp();
  }
  async function check() {
    // Not while a save is on its way: its own text on the host would look like someone else's.
    if (!draft.loaded || draft.saves) {
      draft.missed = true;
      return;
    }
    let turn = 0;
    try {
      do {
        turn = sendRead(draft);
        const file = await host.read();
        if (draft.saves) {
          draft.missed = true;
          return;
        }
        if (heard(turn, file) !== "again") return;
      } while (true);
    } catch (cause) {
      // Deleted or renamed on the host: said now, not as a conflict at the next save.
      if (host.refusal(cause, "read") === "gone" && heardGone(draft, turn)) warn("gone");
      /* Otherwise unreadable: an explicit reload says why. */
    }
  }
  async function save(): Promise<void> {
    if (!isDirty(draft) || state.saving || state.loading) return;
    const sent = sendSave(draft);
    let again = false;
    state.saving = true;
    draft.saves++;
    view.started();
    try {
      const file = await host.save(sent.content, sent.version);
      if (!heardSave(draft, sent, file.version)) draft.missed = true;
      warn(undefined);
      // Nothing left to give up, whichever pane was asking.
      if (!isDirty(draft)) for (const pane of panes) pane.view.state.confirming = false;
      if (panes.has(self)) view.saved();
    } catch (cause) {
      // Whatever it says, the host may have another text by now.
      draft.missed = true;
      const refusal = host.refusal(cause, "save");
      // Refused for a version the draft has left behind: another pane's save came first.
      if (refusal && draft.base !== sent.base)
        again = isDirty(draft) && draft.content === sent.content && !givenUp(draft);
      else if (refusal) warn(refusal);
      else if (panes.has(self)) view.failed(cause, "save");
    } finally {
      state.saving = false;
      draft.saves--;
    }
    if (again) return save();
    catchUp();
  }
  panes.add(self);
  void (draft.loaded ? check() : read());
  return {
    reload() {
      if (isDirty(draft)) {
        state.confirming = true;
        return;
      }
      giveUp(draft);
      if (!state.loading) void read();
    },
    discard() {
      giveUp(draft);
      state.confirming = false;
      if (!state.loading) void read();
    },
    save,
    check,
    close: () => void panes.delete(self),
  };
}
