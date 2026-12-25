import { reactive } from "vue";
import { composeMessage, type Attachment } from "./attachment-state";
import { dropKept, keep, readKept } from "./chat-storage";
import type { SentUnder } from "./chat-model";
import type { ComposerReference } from "./composer-references";
import type { ObjectRef } from "./orchestrator";

/**
 * Messages written while the agent is still working.
 *
 * Neither client accepts a second message mid-turn, so pressing Enter then
 * used to do nothing. The message waits here instead, visible above the
 * composer where it can still be edited back or removed, and the pane sends
 * the first one the moment the turn ends. A reload keeps the queue (see
 * chat-storage.ts) but pauses it: nothing goes out until the person, who sees
 * it again, says so.
 */
/** Attachments wait with the words; a screenshot pasted mid-turn used to be
 * refused here, and Enter then did nothing at all. */
export interface QueuedMessage extends SentUnder {
  /** Also the id it is sent under, every time it is tried, so the server can tell a repeat. */
  id: string;
  text: string;
  references?: ComposerReference[];
  attachments?: Attachment[];
  targetRef?: ObjectRef;
  /** Why it does not go out by itself. It holds those behind it too. */
  held?: HeldMessage;
  /** Told of a turn the page saw nothing of, it was tried once more; it now waits for a turn to end. */
  retried?: boolean;
}
export interface HeldMessage {
  /**
   * `refused`: turned down, so the person edits, retries or removes it.
   * `busy`: a turn was still going, so it goes once that has ended.
   * `reloaded`: the page was reloaded, so the person has it go on.
   */
  why: "refused" | "busy" | "reloaded";
  /** What the server said. */
  reason?: string;
}

/** What goes on the wire for a waiting message: its words, with its files named. */
export function queuedContent(message: QueuedMessage, inSessionDirectory = false) {
  return composeMessage(message.text, message.attachments ?? [], inSessionDirectory);
}

const queues = reactive(new Map<string, QueuedMessage[]>());

const isQueued = (value: unknown): value is QueuedMessage =>
  !!value &&
  typeof value === "object" &&
  typeof (value as QueuedMessage).id === "string" &&
  typeof (value as QueuedMessage).text === "string";
/** The queue a reload left, all of it paused; one that was refused still says why. */
function keptQueue(sessionId: string): QueuedMessage[] {
  const kept = readKept("queue", sessionId);
  if (!Array.isArray(kept)) return [];
  return kept.filter(isQueued).map(({ retried: _, held, ...item }): QueuedMessage => ({
    ...item,
    held: held?.why === "refused" ? held : { why: "reloaded" },
  }));
}

export const messageQueue = {
  get(sessionId: string): QueuedMessage[] {
    if (!queues.has(sessionId)) {
      queues.set(sessionId, keptQueue(sessionId));
      const list = queues.get(sessionId)!;
      keep(
        "queue",
        sessionId,
        list,
        () => (list.length ? list : undefined),
        () => list.map(item => item.id).join(),
      );
    }
    return queues.get(sessionId)!;
  },
  push(sessionId: string, message: QueuedMessage) {
    messageQueue.get(sessionId).push(message);
  },
  /** Back at the head, where it was taken from, and there it stays while `held`. */
  putBack(sessionId: string, message: QueuedMessage, held?: HeldMessage) {
    messageQueue.get(sessionId).unshift({ ...message, held });
  },
  remove(sessionId: string, id: string) {
    const list = messageQueue.get(sessionId),
      index = list.findIndex(item => item.id === id);
    return index < 0 ? undefined : list.splice(index, 1)[0];
  },
  shift(sessionId: string) {
    return messageQueue.get(sessionId).shift();
  },
  /** The person has the queue go on after a reload. */
  resume(sessionId: string) {
    for (const item of messageQueue.get(sessionId)) if (item.held?.why === "reloaded") item.held = undefined;
  },
  /** A turn has ended, which is what a message told of one was waiting for. */
  turnEnded(sessionId: string) {
    for (const item of messageQueue.get(sessionId)) {
      item.retried = undefined;
      if (item.held?.why === "busy") item.held = undefined;
    }
  },
  /** The conversation has these messages: one still waiting here arrived after all. */
  arrived(sessionId: string, ids: ReadonlySet<string>) {
    const list = messageQueue.get(sessionId);
    for (let index = list.length - 1; index >= 0; index--) if (ids.has(list[index].id)) list.splice(index, 1);
  },
  /** The session is gone, and what waited for it. */
  forget(sessionId: string) {
    dropKept("queue", sessionId);
    queues.delete(sessionId);
  },
};
