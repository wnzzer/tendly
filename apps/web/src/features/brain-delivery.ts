/**
 * Delivery state for what the person sends from the super agent's composer
 * (docs/super-agent.md, 「投递提示规则」).
 *
 * Every message carries its own quiet status beside it. Only a result that
 * needs the person's eye -- queued, waiting for resume, closed, uncertain or
 * failed -- also raises a short toast, which goes away on its own, when the
 * status changes or when dismissed. Nothing stays parked above the composer.
 */
import { reactive } from "vue";
import type { ChatDraft, ChatItem } from "./chat-model";
import type { MessageMention } from "./brain-mentions";
import type { ObjectRef, RoutingReceipt } from "./orchestrator";

export type Delivery = NonNullable<RoutingReceipt["delivery"]>;
/** A receipt's state, plus the one a refused or broken send ends in. */
export type DeliveryState = Delivery | "failed";

export interface BrainReceipt {
  delivery: DeliveryState;
  text: string;
  /** The target's name, as the chip showed it when the message went. */
  target?: string;
  targetRef?: ObjectRef;
  reason?: string;
  /** The conversation row it was sent after, for a message the brain's transcript never shows. */
  after?: string;
  /** What it referenced, as the composer named it, until the transcript's own row shows it. */
  mentions?: MessageMention[];
  /** Taken back for the super agent, which then turned it down: it can be sent on once more. */
  resend?: boolean;
}

/** The status shown beside a message. */
export const DELIVERY_LABEL = {
  delivered: "Message delivered",
  steered: "Message delivered",
  queued: "Message queued",
  parked: "Waiting for resume",
  closed: "Message closed",
  uncertain: "Delivery uncertain",
  withdrawn: "Withdrawn",
  failed: "Message not sent",
} satisfies Record<DeliveryState, string>;

/** How long a toast stays when nothing else ends it first. */
export const TOAST_MS = 6000;

export interface DeliveryToast {
  messageId: string;
  delivery: DeliveryState;
  tone: "info" | "warning" | "danger";
  text: string;
}

/** The toast an out-of-the-ordinary result raises; none for a routine delivery. */
export function deliveryToast(messageId: string, receipt: BrainReceipt): DeliveryToast | undefined {
  const name = receipt.target;
  switch (receipt.delivery) {
    case "delivered":
    case "steered":
    case "withdrawn":
      return undefined;
    case "queued":
      return {
        messageId,
        delivery: "queued",
        tone: "info",
        text: "Queued: {target} reads it when its current turn ends.",
      };
    case "parked":
      return {
        messageId,
        delivery: "parked",
        tone: "warning",
        text: "Waiting for resume: {target} is stopped. The message goes when its worker resumes or is replaced.",
      };
    case "uncertain":
      return {
        messageId,
        delivery: "uncertain",
        tone: "warning",
        text: "Delivery uncertain. Open {target} before sending again.",
      };
    case "closed":
      return {
        messageId,
        delivery: "closed",
        tone: "danger",
        text: receipt.reason ?? (name ? "{target} is closed. Your draft is back in the box." : "The target is closed"),
      };
    case "failed":
      return { messageId, delivery: "failed", tone: "danger", text: receipt.reason ?? "The message was not sent." };
  }
}

/** Still held by the server, so the person can take it back. */
export const withdrawable = (delivery: DeliveryState) => delivery === "queued" || delivery === "parked";

/** Still on its way: worth asking the server again. */
export function waitingForDelivery(delivery: DeliveryState) {
  return delivery === "queued" || delivery === "parked" || delivery === "uncertain";
}

const receipts = new WeakMap<ChatDraft, Map<string, BrainReceipt>>();
/** The receipts of one brain's composer, kept with its draft across tab switches. */
export function brainReceipts(draft: ChatDraft) {
  let records = receipts.get(draft);
  if (!records) {
    records = reactive(new Map<string, BrainReceipt>());
    receipts.set(draft, records);
  }
  return records;
}

/**
 * The conversation with each sent message's status on it.
 *
 * A message sent to a ticket or requirement has no event in the brain's own
 * transcript, so it is shown at the place it was sent from. A message to the
 * brain itself gains its status on the row its native event makes.
 */
export function withBrainReceipts(items: ChatItem[], records: ReadonlyMap<string, BrainReceipt>): ChatItem[] {
  if (!records.size) return items;
  const status = (receipt: BrainReceipt) => ({
    delivery: receipt.delivery,
    ...(receipt.target ? { target: receipt.target } : {}),
    ...(receipt.targetRef?.kind === "ticket" ? { ticket: true } : {}),
    ...(receipt.resend ? { resend: true } : {}),
  });
  const native = new Set(items.filter(item => item.type === "message").map(item => item.id));
  const after = new Map<string | undefined, ChatItem[]>();
  for (const [id, receipt] of records) {
    if (native.has(id) || receipt.delivery === "closed" || receipt.delivery === "failed") continue;
    const anchor = receipt.after && items.some(item => item.id === receipt.after) ? receipt.after : undefined;
    const row: ChatItem = {
      type: "message",
      role: "user",
      id,
      text: receipt.text,
      sent: status(receipt),
      ...(receipt.mentions?.length ? { mentions: receipt.mentions } : {}),
    };
    const group = after.get(anchor);
    if (group) group.push(row);
    else after.set(anchor, [row]);
  }
  return items
    .flatMap(item => {
      const receipt = item.type === "message" && item.role === "user" ? records.get(item.id) : undefined;
      const row =
        receipt && item.type === "message"
          ? {
              ...item,
              sent: status(receipt),
              ...(!item.mentions?.length && receipt.mentions?.length ? { mentions: receipt.mentions } : {}),
            }
          : item;
      return [row, ...(after.get(item.id) ?? [])];
    })
    .concat(after.get(undefined) ?? []);
}
