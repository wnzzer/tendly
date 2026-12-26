/**
 * What becomes of a message once it leaves the composer: the pending record
 * the draft keeps while it is in flight, and what the draft holds once the
 * server has answered or the request has failed.
 */
import type { Session } from "@tendly/protocol";
import { ApiConnectionError, errorMessage } from "./api";
import { parseMessage } from "./attachment-state";
import { addMention } from "./brain-mentions";
import {
  UNCERTAIN_NOTE,
  acknowledgeReceipt,
  clearSentDraft,
  restoreSent,
  sentUnder,
  type ChatDraft,
  type ChatItem,
  type LastWord,
  type SentMessage,
} from "./chat-model";
import { composerMentions } from "./composer-references";
import type { QueuedMessage } from "./message-queue";
import type { RoutingReceipt } from "./orchestrator";

type Pending = NonNullable<ChatDraft["pending"]>;

/**
 * Where a message stands. `resending` is on its way too, but an earlier try of
 * it ended without an answer; `aside` is one the person has nothing wait for
 * any more. The other three are the ends of it: `returned` is known not to be
 * there, so its words may go again, as a new message.
 */
export type Stage = "sending" | "resending" | "unknown" | "aside" | "returned" | "arrived" | "removed";
/**
 * What can happen to it. A try is `accepted`, `refused` (a 4xx), `closed` (the
 * ledger turned it down) or `lost`. Asked by id, the server has it (`found`),
 * does not and never will (`absent`), or could not be asked (`unchecked`); one
 * too old to be asked is not sent a steer again (`outdated`).
 * The rest is the person's doing, but for a `reload` of the page.
 */
export type Happening =
  | "accepted"
  | "refused"
  | "closed"
  | "lost"
  | "found"
  | "absent"
  | "unchecked"
  | "outdated"
  | "retry"
  | "letGo"
  | "remove"
  | "reload";
/**
 * The whole of what is decided about a message that left the composer; what is
 * not here changes nothing. One rule runs through it: once a try has ended
 * without an answer, only the server's record of the id says whether the
 * message is there. A later refusal speaks for that later try alone.
 */
const NEXT: Partial<Record<Stage, Partial<Record<Happening, Stage>>>> = {
  sending: {
    accepted: "arrived",
    refused: "returned",
    closed: "returned",
    lost: "unknown",
    found: "arrived",
    reload: "unknown",
  },
  resending: {
    accepted: "arrived",
    refused: "unknown",
    closed: "unknown",
    lost: "unknown",
    found: "arrived",
    reload: "unknown",
  },
  unknown: { found: "arrived", absent: "returned", retry: "resending", letGo: "aside" },
  aside: { found: "arrived", absent: "returned", remove: "removed" },
};
export const after = (stage: Stage, happened: Happening): Stage => NEXT[stage]?.[happened] ?? stage;

type Tracked = Pending | SentMessage;
function find(draft: ChatDraft, id: string): Tracked | undefined {
  return draft.pending?.id === id ? draft.pending : draft.sent?.find(message => message.id === id && message.request);
}
export function stageOf(draft: ChatDraft, id: string): Stage | undefined {
  const message = find(draft, id);
  if (!message || message.state === "accepted" || message.state === "failed") return undefined;
  return message.state === "sending" && message.uncertain ? "resending" : message.state;
}

const LAST_WORD: Partial<Record<Happening, string>> = {
  refused: "The last try was refused: {reason}. An earlier one may still have arrived.",
  closed: "The last try was refused: {reason}. An earlier one may still have arrived.",
  unchecked: "Could not check whether it was sent: {reason}. Nothing was changed, and its words stay here.",
  outdated:
    "Not retried: Tendly on the other machine is an older version, which could send this to another endpoint. Its words stay here; update Tendly there, then retry.",
};
/**
 * Moves the message on by what happened, and says where it stands then. At an
 * end it leaves the draft: take its words (`wordsOf`) first if they are needed.
 * Nothing for a message the draft does not have, such as one whose event came.
 */
export function step(
  draft: ChatDraft,
  id: string,
  happened: Happening,
  { reason, place }: { reason?: string; place?: string } = {},
): Stage | undefined {
  const message = find(draft, id),
    from = stageOf(draft, id);
  if (!message || !from) return undefined;
  const to = after(from, happened);
  if (to === "returned" || to === "removed" || to === "aside") noReplyTo(draft, id);
  if (to === "returned" || to === "arrived" || to === "removed") {
    if (message === draft.pending) {
      draft.pending = undefined;
      draft.notice = undefined;
    } else forgetSent(draft, id);
    return to;
  }
  const key = LAST_WORD[happened];
  message.said = key ? { key, reason } : undefined;
  if (to === "resending") {
    message.state = "sending";
    message.uncertain = true;
    if (message === draft.pending) draft.notice = undefined;
  } else if (to === "unknown") {
    message.state = "unknown";
    message.uncertain = true;
    if (happened === "lost") message.reason = reason;
    if (message === draft.pending) draft.notice = UNCERTAIN_NOTE;
    else (message as SentMessage).note = UNCERTAIN_NOTE;
  } else if (from === "unknown" && to === "aside") {
    const { content, mentions, after } = message as Pending,
      request = (message as SentMessage).request ?? { item: itemOf(message as Pending), after };
    if (message === draft.pending) {
      draft.pending = undefined;
      draft.notice = undefined;
    }
    const note = "Set aside. It is not known whether this was sent, and nothing waits for it.";
    keepSent(draft, { id, content, state: "aside", uncertain: true, note, place, mentions, request });
  }
  return to;
}
/** It did not get there, or nothing waits for it any more: no reply to it is to come. */
function noReplyTo(draft: ChatDraft, id: string) {
  if (draft.redirected) draft.redirected = draft.redirected.filter(message => message.id !== id);
}
/** A message in flight as one that waits: its words as they were written, its files and what it names. */
function itemOf(pending: Pending): QueuedMessage {
  if (pending.queued) return pending.queued;
  const { id, content, text, references, attachments, targetRef, profileId, configurationRevision } = pending;
  return {
    id,
    ...(pending.again ? sentAgain(pending) : { text, references, attachments }),
    targetRef,
    profileId,
    configurationRevision,
  };
}
/** One sent again from the conversation was never written here: only its wire form is known, and what it names, not where. */
function sentAgain({ content, mentions }: Pending) {
  const { text, attachments } = parseMessage(content);
  return { text, attachments, references: mentions?.map(ref => ({ offset: text.length, ref })) };
}
/** The words of a message the draft still tracks, and whether the queue is where they came from. */
export function wordsOf(draft: ChatDraft, id: string): { item: QueuedMessage; queued: boolean } | undefined {
  const message = find(draft, id);
  if (!message) return undefined;
  const request = (message as SentMessage).request;
  return request
    ? { item: request.item, queued: true }
    : { item: itemOf(message as Pending), queued: !!(message as Pending).queued };
}
/** Puts a message's words below what the composer holds, its files and references with them. False when those are too many for one message. */
export function putInComposer(draft: ChatDraft, item: QueuedMessage): boolean {
  const prefix = draft.text.trim() || draft.references?.length ? draft.text + "\n" : "";
  const references = [...(draft.references ?? [])];
  let mentions = composerMentions(references);
  for (const reference of item.references ?? []) {
    const next = addMention(mentions, reference.ref);
    if (next.full) return false;
    if (next.list.length > mentions.length) references.push({ ...reference, offset: prefix.length + reference.offset });
    mentions = next.list;
  }
  draft.text = prefix + item.text;
  if (references.length) draft.references = references;
  if (item.attachments?.length) draft.attachments = [...(draft.attachments ?? []), ...item.attachments];
  return true;
}

/** What the server has under a message's id. `absent`, when it was asked to give the id up, is final. */
export interface Found {
  state: "arrived" | "closed" | "absent";
  delivery?: RoutingReceipt["delivery"] | null;
  reason?: string | null;
}
/** An answer that does not say is no answer: a server of another version, or something in between. */
export function parseFound(value: unknown): Found {
  const found = value as Found | undefined;
  if (!found || !["arrived", "closed", "absent"].includes(found.state)) throw Error("The server did not say");
  return found;
}

/** Why a message does not go out by itself: the session runs on something else than when it was written. */
export const MOVED_ON =
  "The endpoint or configuration of this conversation changed after this was written. Retry sends it to the one in use now.";
/** The server says so itself, when the page has not heard yet. */
export const refusedAsMoved = (reason: string) => reason.startsWith("The session configuration changed");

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
    ...sentUnder(session),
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

/**
 * The server has no way to be asked after a message by its id: it is from
 * before that, and from before a steer into a running turn was held to the
 * configuration it was written under. Another 404 is about the session.
 */
export const cannotBeAsked = (cause: unknown): boolean =>
  cause instanceof Error && "status" in cause && cause.status === 404 && cause.message === "API route not found";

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
/** The messages that may have been sent and that the person has not dealt with: nothing goes out by itself after them. */
export function uncertainMessages(draft: ChatDraft): string[] {
  const sent = (draft.sent ?? []).filter(message => message.state === "unknown").map(message => message.id);
  return draft.pending?.state === "unknown" ? [draft.pending.id, ...sent] : sent;
}
/** Those, and the ones set aside: the server is asked after each of them. */
export const unsettledMessages = (draft: ChatDraft): string[] => [
  ...uncertainMessages(draft),
  ...(draft.sent ?? []).filter(message => message.state === "aside").map(message => message.id),
];
/** A message that was refused is shown until the next one leaves the composer: its words went back there. */
export function forgetFailed(draft: ChatDraft) {
  if (draft.sent?.length) draft.sent = draft.sent.filter(message => message.state !== "failed");
}

/** The messages on their way, as the conversation shows them after its own rows. */
export function outgoingMessages(draft: ChatDraft): SentMessage[] {
  const { pending, notice, sent = [] } = draft;
  if (!pending) return sent;
  const { id, content, mentions, reason, said } = pending;
  const unknown = pending.state === "unknown";
  return [
    ...sent.filter(message => message.id !== id),
    {
      id,
      content,
      state: pending.state,
      ...(unknown ? { note: notice ?? "Waiting for delivery confirmation." } : {}),
      ...(unknown && reason ? { reason } : {}),
      ...(unknown && said ? { said } : {}),
      ...(mentions?.length ? { mentions } : {}),
    },
  ];
}

/**
 * The conversation with the messages it does not have yet at its end, but for
 * one set aside, which stays where it was. Each has the id its own event will
 * bring, so that takes its place in the page.
 */
export function withOutgoing(
  items: ChatItem[],
  outgoing: readonly SentMessage[],
  mentionsOf: (refs: NonNullable<SentMessage["mentions"]>) => Extract<ChatItem, { type: "message" }>["mentions"],
): ChatItem[] {
  if (!outgoing.length) return items;
  const shown = new Set(items.flatMap(item => (item.type === "message" ? [item.id] : [])));
  const row = ({ id, content, mentions, ...outgoing }: SentMessage): ChatItem => {
    const named = mentions?.length ? mentionsOf(mentions) : undefined;
    return {
      type: "message",
      role: "user",
      id,
      text: content,
      outgoing,
      ...(named?.length ? { mentions: named } : {}),
    };
  };
  const missing = outgoing.filter(message => !shown.has(message.id));
  if (!missing.length) return items;
  const end = missing.filter(message => message.state !== "aside").map(row),
    aside = missing.filter(message => message.state === "aside");
  if (!aside.length) return [...items, ...end];
  // Set aside below a row that is further back than what is read: at the top, until that is read too.
  const known = new Set(items.map(item => item.id)),
    below = new Map<string | undefined, ChatItem[]>();
  for (const message of aside) {
    const place = message.place !== undefined && known.has(message.place) ? message.place : undefined;
    below.set(place, [...(below.get(place) ?? []), row(message)]);
  }
  return [...(below.get(undefined) ?? []), ...items.flatMap(item => [item, ...(below.get(item.id) ?? [])]), ...end];
}

type Delivery = RoutingReceipt["delivery"] | null;
const heldByServer = (delivery: Delivery) => delivery === "queued" || delivery === "parked" || delivery === "uncertain";
function acceptedMessage(
  { id, content, mentions }: Pick<SentMessage, "id" | "content" | "mentions">,
  delivery: Delivery,
): SentMessage {
  const note = delivery && DELIVERY_NOTE[delivery];
  return {
    id,
    content,
    state: "accepted",
    ...(note ? { note } : {}),
    ...(heldByServer(delivery) ? { waiting: true } : {}),
    ...(delivery === "parked" ? { parked: true } : {}),
    ...(mentions?.length ? { mentions } : {}),
  };
}
/** The server has it, asked by id. One it still holds stays shown as that; what it was is returned. */
export function settleFound(draft: ChatDraft, id: string, delivery: Delivery) {
  const message = find(draft, id);
  if (!message) return undefined;
  const { content, mentions } = message,
    targetRef = wordsOf(draft, id)?.item.targetRef;
  step(draft, id, "found");
  if (heldByServer(delivery)) keepSent(draft, acceptedMessage({ id, content, mentions }, delivery));
  return { content, mentions, targetRef };
}

/**
 * The server took the message. The composer lets go of what was sent; a
 * receipt for some other message leaves this one waiting for its event.
 */
export function settleAccepted(draft: ChatDraft, messageId: string, content: string, receipt: unknown) {
  const mentions = draft.pending?.id === messageId ? draft.pending.mentions : undefined;
  if (acknowledgeReceipt(draft, receipt)) {
    // Shown until its event arrives, which for one the server holds may be a while.
    keepSent(draft, acceptedMessage({ id: messageId, content, mentions }, (receipt as RoutingReceipt).delivery));
  }
  // A durable receipt can acknowledge an older, already-trimmed message.
  // Missing receipts still need the canonical event; never replay automatically.
  if (draft.pending?.id === messageId) {
    clearSentDraft(draft, content);
    draft.pending.state = "unknown";
    draft.pending.uncertain = true;
    draft.notice = "Message accepted. Refresh the conversation if its event has not appeared.";
  }
}

/**
 * The send failed. One that may have arrived stays pending with its words,
 * marked uncertain; one that was refused is over, says why beside itself, and
 * has its words back in the composer, unless they were sent again from the
 * conversation, which still has them. Says where the message stands then.
 */
export function settleFailed(draft: ChatDraft, messageId: string, content: string, cause: unknown): Stage | undefined {
  if (draft.pending?.id !== messageId) return undefined;
  const happened = deliveryUncertain(cause) ? "lost" : "refused",
    reason = errorMessage(cause);
  if (after(stageOf(draft, messageId)!, happened) !== "returned") return step(draft, messageId, happened, { reason });
  const { again, taken, text } = draft.pending;
  restoreSent(draft);
  refuseSent(draft, reason);
  // One taken from the composer has its files back as chips: never their wire header as text.
  if (!draft.text && !again) draft.text = taken === undefined ? content : text;
  return "returned";
}

/** The message in flight was turned down: it is over, and stays in the conversation as not sent. */
export function refuseSent(draft: ChatDraft, reason: string) {
  const pending = draft.pending;
  if (!pending) return;
  draft.pending = undefined;
  draft.notice = undefined;
  const { id, content, mentions } = pending;
  noReplyTo(draft, id);
  keepSent(draft, { id, content, state: "failed", reason, ...(mentions?.length ? { mentions } : {}) });
}
