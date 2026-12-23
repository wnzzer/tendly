/** What a failed turn says about itself, and whether asking again is safe. */
import type { ChatItem } from "./chat-model";

function lastIndex(items: readonly ChatItem[], match: (item: ChatItem) => boolean): number {
  let at = items.length - 1;
  while (at >= 0 && !match(items[at])) at--;
  return at;
}

/** The HTTP status an endpoint answered with, when the client's error names one. */
export function endpointStatus(text: string): string | undefined {
  return /\b(?:HTTP|API Error:?|status(?: code)?:?)\s*([45]\d\d)\b/i.exec(text)?.[1];
}

/** The error the conversation ends on: only that one still has something to do about it. */
export function lastFailure(items: readonly ChatItem[], turn: string): string | undefined {
  if (turn === "running") return undefined;
  const at = lastIndex(items, item => item.type === "error");
  return at >= 0 && !items.slice(at + 1).some(item => item.type === "message" || item.type === "tool")
    ? items[at].id
    : undefined;
}

/**
 * The message to send again after a failed turn, whose own error is `failed`
 * (conversationView's `turnError`): an error said after a turn that completed,
 * such as a refused model change, leaves nothing to send. Only when nothing was
 * done in that turn: a tool that ran, or was asked about, could otherwise run
 * twice. A turn steered midway was more than one message, so it is not offered
 * either.
 */
export function retryMessage(items: readonly ChatItem[], turn: string, failed: string | undefined): string | undefined {
  if (turn === "running" || !failed) return undefined;
  const at = lastIndex(items, item => item.type === "message" && item.role === "user");
  const asked = items[at];
  if (asked?.type !== "message" || asked.steered || !asked.text.trim()) return undefined;
  const after = items.slice(at + 1);
  const error = after.findIndex(item => item.id === failed);
  // An answer after it: the conversation went on without this message.
  if (error < 0 || after.slice(error).some(item => item.type === "message")) return undefined;
  return after.some(item => item.type === "tool" || item.type === "approval") ? undefined : asked.text;
}
