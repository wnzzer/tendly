/**
 * What becomes of a message once it leaves the composer: the pending record
 * the draft keeps while it is in flight, and what the draft holds once the
 * server has answered or the request has failed.
 */
import type { Session } from "@tendly/protocol";
import { ApiConnectionError, errorMessage } from "./api";
import {
  acknowledgeReceipt,
  clearSentDraft,
  restoreSent,
  uncertainNote,
  type ChatDraft,
  type ChatItem,
  type SentMessage,
} from "./chat-model";
import type { RoutingReceipt } from "./orchestrator";

type Pending = NonNullable<ChatDraft["pending"]>;

/** A message on its way, tied to the endpoint and configuration it was sent under. */
export function pendingMessage(
  id: string,
  content: string,
  text: string,
  session: Pick<Session, "endpoint_profile_id" | "configuration_revision">,
  after?: number,
): Pending {
  return {
    id,
    content,
    text,
    state: "sending",
    profileId: session.endpoint_profile_id,
    configurationRevision: session.configuration_revision ?? 0,
    ...(after === undefined ? {} : { after }),
  };
}

/**
 * Whether a failed send may still have reached the client. A refusal (a 4xx)
 * did not; a lost connection, a server error or anything unrecognised might
 * have, so the message is never sent again on its own.
 */
export function deliveryUncertain(cause: unknown): boolean {
  if (cause instanceof ApiConnectionError || !(cause instanceof Error) || !("status" in cause)) return true;
  const status = Number(cause.status);
  return status >= 500 || status < 400;
}

/**
 * Refusals that end with the turn that is running: the same message can go once
 * it has. Every other 4xx (an endpoint changed meanwhile, a session gone or out
 * of slots, text too long) would only be repeated by sending it again.
 */
const UNTIL_TURN_ENDS = new Set([
  "Wait for the active turn and its approvals before sending another message",
  "Wait for the client switch to finish",
]);
export const turnStillGoing = (cause: unknown): boolean =>
  cause instanceof Error && "status" in cause && cause.status === 409 && UNTIL_TURN_ENDS.has(cause.message);

/** What a message sent to a supervised session says beside it, by how it was delivered. */
const DELIVERY_NOTE: Partial<Record<NonNullable<RoutingReceipt["delivery"]>, string>> = {
  delivered: "Message delivered.",
  steered: "Sent into the running turn.",
  queued: "Queued for the next turn.",
  parked: "Queued until the target session resumes.",
  uncertain: "Delivery is uncertain. Inspect the target conversation before sending again.",
};

/** Shows `message` until the conversation has it, in place of what was shown of it before. */
export function keepSent(draft: ChatDraft, message: SentMessage) {
  const sent = draft.sent ?? [];
  draft.sent = sent.some(one => one.id === message.id)
    ? sent.map(one => (one.id === message.id ? message : one))
    : [...sent, message];
}
export function forgetSent(draft: ChatDraft, id: string) {
  if (draft.sent?.length) draft.sent = draft.sent.filter(message => message.id !== id);
}
/** The person has seen that a message may have been sent, and leaves it at that: only the mark goes. */
export function letGo(draft: ChatDraft, id: string) {
  if (draft.pending?.id === id && draft.pending.state === "unknown") {
    draft.pending = undefined;
    draft.notice = undefined;
  }
  forgetSent(draft, id);
}
/** The messages that may have been sent, which nothing goes out by itself after. */
export function uncertainMessages(draft: ChatDraft): { id: string; after?: number }[] {
  const steered = (draft.sent ?? []).flatMap(({ id, state, steer }) =>
    state === "unknown" ? [{ id, after: steer?.after }] : [],
  );
  return draft.pending?.state === "unknown" ? [draft.pending, ...steered] : steered;
}
/** A message that was refused is shown until the next one leaves the composer: its words went back there. */
export function forgetFailed(draft: ChatDraft) {
  if (draft.sent?.length) draft.sent = draft.sent.filter(message => message.state !== "failed");
}

/** The messages on their way, as the conversation shows them after its own rows. */
export function outgoingMessages(draft: ChatDraft): SentMessage[] {
  const { pending, notice, sent = [] } = draft;
  if (!pending) return sent;
  const { id, content, mentions, reason } = pending;
  const unknown = pending.state === "unknown";
  return [
    ...sent.filter(message => message.id !== id),
    {
      id,
      content,
      state: pending.state,
      ...(unknown ? { note: notice ?? "Waiting for delivery confirmation." } : {}),
      ...(unknown && reason ? { reason } : {}),
      ...(mentions?.length ? { mentions } : {}),
    },
  ];
}

/**
 * The conversation with the messages it does not have yet at its end. Each
 * has the id its own event will bring, so that takes its place in the page.
 */
export function withOutgoing(
  items: ChatItem[],
  outgoing: readonly SentMessage[],
  mentionsOf: (refs: NonNullable<SentMessage["mentions"]>) => Extract<ChatItem, { type: "message" }>["mentions"],
): ChatItem[] {
  if (!outgoing.length) return items;
  const shown = new Set(items.flatMap(item => (item.type === "message" ? [item.id] : [])));
  const rows = outgoing
    .filter(message => !shown.has(message.id))
    .map(({ id, content, mentions, ...outgoing }): ChatItem => {
      const named = mentions?.length ? mentionsOf(mentions) : undefined;
      return {
        type: "message",
        role: "user",
        id,
        text: content,
        outgoing,
        ...(named?.length ? { mentions: named } : {}),
      };
    });
  return rows.length ? [...items, ...rows] : items;
}

/**
 * The server took the message. The composer lets go of what was sent; a
 * receipt for some other message leaves this one waiting for its event.
 */
export function settleAccepted(draft: ChatDraft, messageId: string, content: string, receipt: unknown) {
  const mentions = draft.pending?.id === messageId ? draft.pending.mentions : undefined;
  if (acknowledgeReceipt(draft, receipt)) {
    // Shown until its event arrives, which for one the server holds may be a while.
    const delivery = (receipt as RoutingReceipt).delivery;
    const note = delivery && DELIVERY_NOTE[delivery];
    keepSent(draft, {
      id: messageId,
      content,
      state: "accepted",
      ...(note ? { note } : {}),
      ...(delivery === "queued" || delivery === "parked" || delivery === "uncertain" ? { waiting: true } : {}),
      ...(delivery === "parked" ? { parked: true } : {}),
      ...(mentions?.length ? { mentions } : {}),
    });
  }
  // A durable receipt can acknowledge an older, already-trimmed message.
  // Missing receipts still need the canonical event; never replay automatically.
  if (draft.pending?.id === messageId) {
    clearSentDraft(draft, content);
    draft.pending.state = "unknown";
    draft.notice = "Message accepted. Refresh the conversation if its event has not appeared.";
  }
}

/**
 * The send failed. One that may have arrived stays pending, marked uncertain;
 * one that was refused is over, and says why beside itself. Either way its
 * words are back in the composer, unless they were sent again from the
 * conversation, which still has them.
 */
export function settleFailed(draft: ChatDraft, messageId: string, content: string, cause: unknown) {
  if (draft.pending?.id !== messageId) return;
  const { again, taken, text } = draft.pending;
  restoreSent(draft);
  if (deliveryUncertain(cause)) {
    draft.pending.state = "unknown";
    draft.pending.reason = errorMessage(cause);
    // One from the queue, or sent again, was never in the composer.
    draft.notice = uncertainNote(!!draft.pending.fromQueue || !!again);
  } else {
    refuseSent(draft, errorMessage(cause));
    // One taken from the composer has its files back as chips: never their wire header as text.
    if (!draft.text && !again) draft.text = taken === undefined ? content : text;
  }
}

/** The message in flight was turned down: it is over, and stays in the conversation as not sent. */
export function refuseSent(draft: ChatDraft, reason: string) {
  const pending = draft.pending;
  if (!pending) return;
  draft.pending = undefined;
  draft.notice = undefined;
  const { id, content, mentions } = pending;
  keepSent(draft, { id, content, state: "failed", reason, ...(mentions?.length ? { mentions } : {}) });
}
