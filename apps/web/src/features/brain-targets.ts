/**
 * The objects the super agent's composer can address, and the rule-based
 * candidates it offers while the person types (docs/super-agent.md,
 * 「聊天框目标与候选」). No model is asked: every candidate comes from a
 * reference, a ticket key, a full title, a recently addressed object or a
 * pronoun's fixed meaning. A candidate is only ever offered; binding it is the
 * person's click or key, and the composer sends to the super agent otherwise.
 */
import type { ChatEvent } from "./chat-model";
import type { ObjectRef, RequirementView } from "./orchestrator";

export interface BrainTarget {
  value: string;
  ref: ObjectRef;
  label: string;
  title: string;
  requirement: string;
  requirementId: string;
  key?: string;
  state: string;
  updatedAt: string;
  /** Whether a message can reach someone now: a requirement (its brain) or a ticket with a worker session. */
  worker: boolean;
}

/** A requirement's status or a ticket's stage, as the composer names it (English source copy). */
export const TARGET_STATE_LABEL: Record<string, string> = {
  draft: "Draft",
  queued: "Queued",
  running: "running",
  review: "In review",
  delivered: "Delivered",
  cancelled: "Cancelled",
  active: "Active",
  done: "Done",
};
export const targetState = (state: string) => TARGET_STATE_LABEL[state] ?? state;

export const refKey = (ref: ObjectRef) => `${ref.kind}:${ref.id}`;

/** Every requirement of the brain and its tickets, as the composer names them. */
export function brainTargets(views: readonly RequirementView[]): BrainTarget[] {
  return views.flatMap(({ requirement, tickets }) => [
    {
      value: `requirement:${requirement.id}`,
      ref: { kind: "requirement", id: requirement.id } as ObjectRef,
      label: requirement.title,
      title: requirement.title,
      requirement: requirement.title,
      requirementId: requirement.id,
      state: requirement.status,
      updatedAt: requirement.updated_at,
      worker: true,
    },
    ...tickets.map(ticket => ({
      value: `ticket:${ticket.id}`,
      ref: { kind: "ticket", id: ticket.id } as ObjectRef,
      label: `${ticket.key} · ${ticket.title}`,
      title: ticket.title,
      requirement: requirement.title,
      requirementId: requirement.id,
      key: ticket.key,
      state: ticket.stage,
      updatedAt: ticket.updated_at,
      // A queued ticket's message is parked: the server holds it until a worker starts.
      worker: !!ticket.session_id && ticket.stage !== "queued" && ticket.stage !== "draft",
    })),
  ]);
}

export function closedTarget(state: string) {
  return ["done", "cancelled", "delivered", "archived", "superseded"].includes(state);
}

/**
 * Whether the composer may offer `target` on its own. Finished objects and
 * tickets with no worker session yet never are: a message to one would be
 * refused or parked, and the person meant the super agent far more often.
 */
export const inferable = (target: BrainTarget) => !closedTarget(target.state) && target.worker;

/**
 * The person's explicit choice of target, and the brain's last message when
 * it was made. "" as the value is the super agent itself. Kept with the draft
 * (ChatDraft.recipient), so words never outlive whom they were written for.
 */
export interface ComposerChoice {
  value: string;
  /** "" when the brain had said nothing; none when its conversation had not been read then. */
  brainTurn?: string;
  /** What it was called, to name it when it cannot be found any more. */
  label?: string;
  /** Messages sent on to the brain from the conversation (ChatDraft.redirected) whose replies do not end it. */
  held?: string[];
}
/** A message sent on to the brain from the conversation, and the last event there was before it. */
export interface Redirected {
  id: string;
  after?: number;
}
/** What the brain made of a message: whether it is through with it, and the last thing it said to it. */
export interface Reply {
  over: boolean;
  last?: string;
}
/** Whom the draft was written for, when that is not where it goes now, and why. */
export interface PassedOver {
  value: string;
  label?: string;
  /** The brain replied since; or the words came back into a draft for someone else. */
  why: "replied" | "joined";
}

/**
 * Whether an explicit choice of a requirement or ticket still stands. Once the
 * brain has said something after it, what the person types next is most
 * likely a reply to the brain, so the composer goes back to the super agent
 * (and says so) instead of sending a follow-up to a ticket unseen. `replies`
 * are those the choice is held for: it stands until each has been given, and
 * then for as long as nothing else is said.
 */
export function choiceStands(
  choice: ComposerChoice | undefined,
  brainTurn: string | undefined,
  replies: readonly Reply[] = [],
) {
  if (!choice) return false;
  if (replies.some(({ over, last }) => !over || (!!last && last === brainTurn))) return true;
  // Before its conversation is read, nothing says that the brain replied.
  return choice.value === "" || !brainTurn || choice.brainTurn === undefined || choice.brainTurn === brainTurn;
}

/**
 * How far the brain is with the message `id`: its reply is what it says from
 * reading it to the end of that turn. A client opens a turn under its message's
 * id. One steered into a running turn is answered there, or, left unread, by
 * a turn of its own or of the first left unread before it. `missed` says that
 * the message is further back than `events` begin.
 */
export function replyTo(events: readonly ChatEvent[], id: string, missed = false): Reply {
  const steered: string[] = [];
  let open = false,
    read = false,
    arrived = missed,
    last: string | undefined,
    said: string | undefined;
  for (const event of events) {
    if (event.type === "message" && event.role === "assistant") {
      said = event.id;
      if (open) last = said;
    } else if (event.type === "message") {
      if (event.steered && !steered.includes(event.id)) steered.push(event.id);
      if (event.id !== id) continue;
      arrived = true;
      if (event.steered) open = read = true;
    } else if (event.type === "turn" && event.status === "running") {
      const first = event.id === undefined ? -1 : steered.indexOf(event.id);
      open = event.id === id || (first >= 0 && steered.indexOf(id) > first);
      read ||= open;
    } else if (event.type === "turn") {
      // Its turn began further back: what it said here is the reply.
      if (missed && !read && event.id === id) last = said;
      if (event.id === id) read = true;
      open = false;
    } else if (event.type === "exit" || event.type === "cleared" || event.type === "configuration") {
      read ||= arrived;
      open = false;
    }
  }
  return { over: !open && (read || missed), last };
}

const text = (value: unknown) => (typeof value === "string" ? value : undefined);
const isTarget = (value: unknown): value is string =>
  typeof value === "string" && /^$|^(?:ticket|requirement):./.test(value);
/** A choice read back from storage; anything else is none. */
export function keptChoice(kept: unknown): ComposerChoice | undefined {
  const { value, brainTurn, label, held } = (kept ?? {}) as Record<string, unknown>;
  if (!isTarget(value)) return undefined;
  const ids = Array.isArray(held) ? held.filter(id => typeof id === "string") : [];
  return { value, brainTurn: text(brainTurn), label: text(label), ...(ids.length ? { held: ids } : {}) };
}
export function keptRedirected(kept: unknown): Redirected[] | undefined {
  return Array.isArray(kept) ? kept.filter(one => typeof one?.id === "string") : undefined;
}
export function keptPassedOver(kept: unknown): PassedOver | undefined {
  const { value, label, why } = (kept ?? {}) as Record<string, unknown>;
  return isTarget(value) && (why === "replied" || why === "joined") ? { value, label: text(label), why } : undefined;
}

const normalize = (text: string) => text.normalize("NFKC").toLowerCase().trim();

function contains(text: string, term: string) {
  const escaped = term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  // CJK title phrases need no whitespace on either side.
  const before = /^[a-z0-9]/i.test(term) ? "(?<![a-zA-Z0-9_./-])" : "";
  const after = /[a-z0-9]$/i.test(term) ? "(?![a-zA-Z0-9_/-])" : "";
  return new RegExp(before + escaped + after, "u").test(text);
}

/**
 * At most three candidates for the draft, none bound by themselves. Only an
 * explicit reference counts as a match: a canonical reference, a qualified
 * key, a ticket key or a whole title. A word shared with a title does not, as
 * "会话" or "查询" in a new question names no ticket. When nothing is named,
 * a pronoun points at the focus or a recent object -- unless the brain spoke
 * last (`brainSpokeLast`), when "this" means what the brain just said.
 */
export function brainCandidates(
  draft: string,
  targets: readonly BrainTarget[],
  recent: readonly string[],
  focus?: string,
  brainSpokeLast = false,
): BrainTarget[] {
  const text = normalize(draft);
  if (!text) return [];
  const active = targets.filter(inferable);
  const matched = active
    .map(target => {
      const title = normalize(target.title);
      const key = target.key && normalize(target.key);
      const qualified = key && `${normalize(target.requirement)}/${key}`;
      if (contains(text, target.value) || (qualified && contains(text, qualified))) return { target, rank: 2 };
      const keyMatch =
        target.key &&
        key &&
        (key.length === 1 ? contains(draft.normalize("NFKC"), target.key.normalize("NFKC")) : contains(text, key));
      return { target, rank: keyMatch || (title.length > 1 && contains(text, title)) ? 1 : 0 };
    })
    .filter(match => match.rank > 0);
  if (matched.length) {
    const best = Math.max(...matched.map(match => match.rank));
    return matched
      .filter(match => match.rank === best)
      .slice(0, 3)
      .map(match => match.target);
  }
  if (brainSpokeLast) return [];

  const isRecent = /刚才那个|上一个|\b(?:the previous one|that one|last one)\b/i.test(text);
  const requirementOnly = /这个需求|整个需求|\bthis requirement\b/i.test(text);
  const taskOnly = /这个任务|这张工单|\bthis ticket\b/i.test(text);
  const continuation = /^(?:请)?继续|^continue\b/i.test(text);
  if (!isRecent && !requirementOnly && !taskOnly && !continuation && !/这个|那个|^它|\b(?:this one|it)\b/i.test(text))
    return [];

  const eligible = active.filter(
    target => (!requirementOnly || target.ref.kind === "requirement") && (!taskOnly || target.ref.kind === "ticket"),
  );
  const focused = eligible.filter(target => target.requirementId === focus);
  const activeTickets = focused.filter(target => ["running", "review"].includes(target.state));
  const atFocus = continuation && activeTickets.length ? activeTickets : focused;
  if (!isRecent && atFocus.length) return atFocus.slice(0, 3);

  const mentioned = recent.flatMap(key => {
    const target = eligible.find(candidate => candidate.value === key);
    return target ? [target] : [];
  });
  if (mentioned.length) return mentioned.slice(0, 3);

  return eligible
    .filter(target => ["active", "queued", "running", "review"].includes(target.state))
    .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))
    .slice(0, 3);
}
