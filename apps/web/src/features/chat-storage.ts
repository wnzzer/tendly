/**
 * What the chat composer keeps through a reload of the page: words not sent
 * yet, messages that may have been sent, and the queue. It lives in this tab's
 * sessionStorage, one entry per conversation, so it ends with the tab. Only the
 * chat composer's own state comes here, never a field that asks for a secret.
 *
 * Keeping is a convenience: a browser that refuses to (a private window, a
 * full store) changes nothing about typing or sending.
 */
import { effectScope, watch } from "vue";

export type KeptKind = "draft" | "queue";
/** Typing writes at most this often, in milliseconds; leaving the page writes what is left. */
export const KEEP_EVERY = 300;

const keyOf = (kind: KeptKind, id: string) => `tendly.chat.${kind}.${id}`;
/** Raised when what is kept changes shape: an entry of another version is not read. */
const VERSION = 1;

/** Reading the property itself can throw, where storage is blocked. */
function storage(): Storage | undefined {
  try {
    return globalThis.sessionStorage;
  } catch {
    return undefined;
  }
}
function erase(key: string) {
  try {
    storage()?.removeItem(key);
  } catch {
    /* Nothing can be kept here, so nothing is. */
  }
}
function put(key: string, value: unknown) {
  if (value === undefined) return erase(key);
  try {
    storage()?.setItem(key, JSON.stringify({ version: VERSION, value }));
  } catch {
    // An older state is worse than none: it could bring back a message sent since.
    erase(key);
  }
}

export function readKept(kind: KeptKind, id: string): unknown {
  try {
    const entry = JSON.parse(storage()?.getItem(keyOf(kind, id)) ?? "null") as { version?: number; value?: unknown };
    return entry?.version === VERSION ? entry.value : undefined;
  } catch {
    return undefined;
  }
}

/** Writes still owed, by key, and how to end each entry's upkeep. */
const owed = new Map<string, () => void>();
const keepers = new Map<string, () => void>();
/** What was dropped is over: an answer that comes late brings none of it back. */
const dropped = new Set<string>();

/**
 * Keeps what `value` makes of the reactive `source`, from now on; `undefined`
 * is nothing to keep. A change of `now` is written at once, any other within
 * KEEP_EVERY: a send is not to be missed, a letter can wait.
 */
export function keep(kind: KeptKind, id: string, source: object, value: () => unknown, now: () => unknown) {
  const key = keyOf(kind, id);
  if (dropped.has(key)) return;
  keepers.get(key)?.();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const write = () => {
    clearTimeout(timer);
    timer = undefined;
    owed.delete(key);
    put(key, value());
  };
  // Outlives the pane that first asked for it, so not in that component's scope.
  const scope = effectScope(true);
  scope.run(() => {
    watch(
      source,
      () => {
        if (owed.has(key)) return;
        owed.set(key, write);
        timer = setTimeout(write, KEEP_EVERY);
      },
      { deep: true, flush: "sync" },
    );
    watch(now, () => queueMicrotask(() => owed.get(key)?.()), { flush: "sync" });
  });
  keepers.set(key, () => {
    clearTimeout(timer);
    owed.delete(key);
    scope.stop();
  });
}

/** Ends the upkeep of an entry for good and removes it: its session is deleted. */
export function dropKept(kind: KeptKind, id: string) {
  const key = keyOf(kind, id);
  keepers.get(key)?.();
  keepers.delete(key);
  dropped.add(key);
  erase(key);
}

/** Everything still owed, written now: the page may not come back. */
export function flushKept() {
  for (const write of [...owed.values()]) write();
}
if (typeof window !== "undefined" && typeof document !== "undefined") {
  window.addEventListener("pagehide", flushKept);
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) flushKept();
  });
}
