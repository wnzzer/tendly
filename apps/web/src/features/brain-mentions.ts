/**
 * References in the super agent's composer: the tickets and requirements a
 * message is about, apart from whom it goes to. The target chip still picks
 * the recipient; a reference only tells the brain which objects the person
 * means. The server names each one from the ledger and puts a `Tendly refs:`
 * header ahead of the text the brain reads.
 */
import type { BrainTarget } from "./brain-targets";
import type { ObjectRef } from "./orchestrator";
import type { RowActions } from "./orchestrator";

/** The most references one message carries (the server refuses more). */
export const MAX_MENTIONS = 4;

/** A referenced ticket or requirement, as the ledger named it when the message went. */
export interface MessageMention {
  ref: ObjectRef;
  key?: string;
  title: string;
  state: string;
  requirement_ref?: ObjectRef;
  requirement_title?: string;
}

const same = (a: ObjectRef, b: ObjectRef) => a.kind === b.kind && a.id === b.id;

/** Only tickets and requirements can be referenced. */
export const mentionable = (ref: ObjectRef) => ref.kind === "ticket" || ref.kind === "requirement";

/**
 * The list with `ref` added at the end. `full` says it was refused because
 * the list already holds as many as a message takes; a reference already
 * there is left where it is.
 */
export function addMention(list: readonly ObjectRef[], ref: ObjectRef): { list: ObjectRef[]; full: boolean } {
  if (!mentionable(ref) || list.some(item => same(item, ref))) return { list: [...list], full: false };
  if (list.length >= MAX_MENTIONS) return { list: [...list], full: true };
  return { list: [...list, ref], full: false };
}

export const removeMention = (list: readonly ObjectRef[], ref: ObjectRef) => list.filter(item => !same(item, ref));

/**
 * The `#query` being typed at the caret, if any: a `#` at the start or after
 * a space, followed by no space. `start` is where the `#` is.
 */
export function hashQuery(text: string, caret: number): { start: number; query: string } | undefined {
  const before = text.slice(0, caret);
  const match = /(^|\s)#([^\s#]*)$/.exec(before);
  if (!match) return undefined;
  return { start: caret - match[2].length - 1, query: match[2] };
}

/** The text with the `#query` at `start` (up to the caret) taken out. */
export function dropHashQuery(text: string, start: number, caret: number) {
  return text.slice(0, start) + text.slice(caret);
}

/**
 * What `#query` offers: requirements first, then tickets, open ones before
 * finished ones, those already referenced left out. An empty query lists them
 * all; otherwise a key starting with it or a title or requirement containing it.
 */
export function mentionOptions(
  targets: readonly BrainTarget[],
  query: string,
  taken: readonly ObjectRef[],
  limit = 8,
): BrainTarget[] {
  const q = query.trim().toLocaleLowerCase();
  const finished = (state: string) => ["done", "cancelled", "delivered"].includes(state);
  return targets
    .filter(target => mentionable(target.ref) && !taken.some(ref => same(ref, target.ref)))
    .filter(
      target =>
        !q ||
        target.key?.toLocaleLowerCase().startsWith(q) ||
        target.title.toLocaleLowerCase().includes(q) ||
        (target.ref.kind === "ticket" && target.requirement.toLocaleLowerCase().includes(q)),
    )
    .map((target, index) => ({ target, index }))
    .sort(
      (a, b) =>
        Number(finished(a.target.state)) - Number(finished(b.target.state)) ||
        Number(a.target.ref.kind === "ticket") - Number(b.target.ref.kind === "ticket") ||
        a.index - b.index,
    )
    .slice(0, limit)
    .map(({ target }) => target);
}

/** The well-formed references a stored message carries, at most a message's worth; none for anything else. */
export function validMentions(value: unknown): MessageMention[] {
  if (!Array.isArray(value)) return [];
  const isRef = (ref: unknown): ref is ObjectRef =>
    !!ref && typeof ref === "object" && typeof (ref as ObjectRef).id === "string" && mentionable(ref as ObjectRef);
  return value
    .filter(
      (item): item is MessageMention =>
        !!item &&
        typeof item === "object" &&
        isRef(item.ref) &&
        typeof item.title === "string" &&
        typeof item.state === "string" &&
        (item.key === undefined || typeof item.key === "string"),
    )
    .slice(0, MAX_MENTIONS);
}

/** A chip's words for a reference: a ticket's key and title, a requirement's title. */
export function mentionLabel(mention: Pick<MessageMention, "key" | "title">) {
  return mention.key ? `${mention.key} · ${mention.title}` : mention.title;
}

/** The snapshot the composer shows for a reference, from the ledger it holds; `undefined` once it is gone. */
export function mentionOf(targets: readonly BrainTarget[], ref: ObjectRef): MessageMention | undefined {
  const target = targets.find(item => same(item.ref, ref));
  if (!target) return undefined;
  return {
    ref,
    ...(target.key ? { key: target.key } : {}),
    title: target.title,
    state: target.state,
    ...(ref.kind === "ticket"
      ? { requirement_ref: { kind: "requirement", id: target.requirementId }, requirement_title: target.requirement }
      : {}),
  };
}

/** A row's menu with "Reference in chat" added at the end, ahead of anything dangerous. */
export function withMentionAction(actions: RowActions): RowActions {
  const mention = { id: "mention", label: "Reference in chat" } as const;
  const safe = actions.menu.filter(action => !action.danger);
  const danger = actions.menu.filter(action => action.danger);
  return { ...actions, menu: [...safe, mention, ...danger] };
}
