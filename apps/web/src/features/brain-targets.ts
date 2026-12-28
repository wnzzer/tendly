/**
 * The objects the super agent's composer can address, and the rule-based
 * candidates it offers while the person types (docs/super-agent.md,
 * 「聊天框目标与候选」). No model is asked: every candidate comes from a
 * reference, a ticket key, a full title, a recently addressed object or a
 * pronoun's fixed meaning. A candidate is only ever offered; binding it is the
 * person's click or key, and the composer sends to the super agent otherwise.
 */
import type { ChatEvent } from "./chat-model";
import { checksUnderWay, type ObjectRef, type RequirementView } from "./orchestrator";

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
  checking: "Running checks",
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
      state: checksUnderWay(ticket) ? "checking" : ticket.stage,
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
 * The person's explicit choice of target, and where the conversation was when
 * it was made. "" as the value is the super agent itself. Kept with the draft
 * (ChatDraft.recipient), so words never outlive whom they were written for.
 */
export interface ComposerChoice {
  value: string;
  /** The last event of the conversation then, 0 for an empty one; none when it had not been read. */
  at?: number;
  /** In place of `at`, from an earlier version: the brain's last message then, "" when it had said nothing. */
  brainTurn?: string;
  /** What it was called, to name it when it cannot be found any more. */
  label?: string;
  /** Messages sent on to the brain from the conversation (ChatDraft.redirected) whose replies do not end it. */
  held?: string[];
}
/** Whom the draft was written for, when that is not where it goes now, and why. */
export interface PassedOver {
  value: string;
  label?: string;
  /** The brain replied since; or the words came back into a draft for someone else. */
  why: "replied" | "joined";
}

/**
 * What a choice is judged by: an unbroken stretch of the conversation up to its
 * latest event, pared down to who spoke and when turns began and ended.
 */
export interface Heard {
  events: ChatEvent[];
  /** The cursor to the history before it, as a page gives it; none when it reaches back to the start. */
  from?: number;
  /** Its last event, pared away or not. */
  last: number;
}
type Page = { events: readonly ChatEvent[]; older?: number };

/** Leaves what a choice is not judged by out, and of each reply all but where it began. */
function pare(events: readonly ChatEvent[]) {
  const said = new Set<string>();
  return events.filter(event => {
    if (event.type !== "message") return ["turn", "exit", "cleared", "configuration"].includes(event.type);
    if (event.role === "user") return true;
    return !said.has(event.id) && !!said.add(event.id);
  });
}

/**
 * What is heard once a view holds `events`, with older history before the
 * cursor `older`. A view lets go of its oldest events and opens on the latest
 * page alone, so what was heard before is kept as long as the two meet.
 */
export function hear(heard: Heard | undefined, { events, older }: Page): Heard {
  // The latest page also carries single events from further back; between those and it anything may have happened.
  const held = events.filter(({ seq }) => seq !== undefined && (older === undefined || seq >= older)),
    last = held.reduce((latest, { seq }) => Math.max(latest, seq!), (older ?? 1) - 1);
  if (!heard || (older !== undefined && older > heard.last + 1)) return { events: pare(held), from: older, last };
  const further = heard.from !== undefined && (older === undefined || older < heard.from),
    before = further ? held.filter(({ seq }) => seq! < heard.from!) : [],
    after = held.filter(({ seq }) => seq! > heard.last);
  if (!further && !after.length) return heard;
  return {
    events: pare([...before, ...heard.events, ...after]),
    from: further ? older : heard.from,
    last: Math.max(heard.last, last),
  };
}

/** `unknown`: what would tell is in history that has not been read. */
export type Standing = "stands" | "lapsed" | "unknown";

/**
 * Whether an explicit choice of a requirement or ticket still stands. Once the
 * brain has said something after it, what the person types next is most
 * likely a reply to the brain, so the composer goes back to the super agent
 * (and says so) instead of sending a follow-up to a ticket unseen. Its replies
 * to the messages the choice is held for do not count: what it began to say
 * from reading one to the end of that turn. A client opens a turn under its
 * message's id. One steered into a running turn is answered there, or, left
 * unread, by a turn of its own or of the first left unread before it.
 *
 * The same conversation gives the same answer however much of it was read, or
 * `unknown` where the part that is there could be read either way.
 */
export function choiceStanding(choice: ComposerChoice, { events, from }: Heard): Standing {
  const { value, held: ids = [], brainTurn } = choice;
  // The super agent itself never lapses; and one made before the conversation was read has yet to be placed in it.
  if (!value || (choice.at === undefined && brainTurn === undefined)) return "stands";
  const then = events.find(event => event.type === "message" && event.role === "assistant" && event.id === brainTurn),
    since = choice.at ?? then?.seq ?? 0,
    asked = new Set<string>(),
    found = new Set<string>(),
    steered: string[] = [];
  for (const event of events)
    if (event.type === "message" && event.role === "user") {
      found.add(event.id);
      if (!event.steered) asked.add(event.id);
    }
  // Whether what is said now answers one of `ids`. With all of them further on, none was asked before.
  let answering: boolean | undefined = from === undefined || ids.every(id => found.has(id)) ? false : undefined,
    // Whether every message that may still be unread is known: no turn opens under one that is not.
    settled = from === undefined || !ids.length,
    begun = false,
    first = true,
    // Said in a turn from further back, and at all, where it cannot be told what to.
    open = 0,
    unclear = 0;
  for (const event of events) {
    if (event.type === "message" && event.role === "assistant") {
      // The first one may have begun before what is read, and so before the choice.
      const whole = begun || !first || from === undefined || from <= since;
      first = false;
      if (event.seq! <= since || answering) continue;
      if (answering === false && whole) return "lapsed";
      if (answering === undefined && !begun) open++;
      else unclear++;
    } else if (event.type === "message") {
      if (!event.steered) continue;
      if (!steered.includes(event.id)) steered.push(event.id);
      if (ids.includes(event.id)) answering = true;
    } else if (event.type === "turn" && event.status === "running") {
      const id = event.id ?? "",
        place = steered.indexOf(id);
      begun = true;
      settled ||= asked.has(id);
      if (ids.includes(id)) answering = true;
      else if (place >= 0) answering = ids.some(other => steered.indexOf(other) > place);
      else if (settled || ids.every(other => asked.has(other))) answering = false;
      else answering = undefined;
    } else {
      // A turn from further back is known by its end: all said in it so far answers its message.
      if (event.type === "turn" && !begun && ids.some(id => id === event.id)) open = 0;
      begun = true;
      answering = false;
    }
  }
  const reached = from === undefined || from <= since + 1;
  return open || unclear || !reached ? "unknown" : "stands";
}

/** How many pages before what the view holds are read to settle one choice, before it is left to the person. */
export const SETTLE_PAGES = 10;

/**
 * Reads the pages before what is `heard`, one by one and no more than needed,
 * until it is known whether the choice stands. Resolves to why it is still not
 * known, if so; `left` when it is no longer asked (`current`).
 */
export async function settleChoice(options: {
  choice: ComposerChoice;
  heard: () => Heard | undefined;
  put: (heard: Heard) => void;
  page: (before: number) => Promise<Page>;
  current: () => boolean;
}): Promise<"settled" | "left" | "failed" | "limit"> {
  for (let read = 0; ; read++) {
    const heard = options.current() ? options.heard() : undefined;
    if (!heard) return "left";
    if (choiceStanding(options.choice, heard) !== "unknown" || heard.from === undefined) return "settled";
    if (read === SETTLE_PAGES) return "limit";
    let page: Page;
    try {
      page = await options.page(heard.from);
    } catch {
      return options.current() ? "failed" : "left";
    }
    // More may have been heard meanwhile, at either end.
    const now = options.current() ? options.heard() : undefined;
    if (now?.from === heard.from) options.put(hear(now, page));
  }
}

const text = (value: unknown) => (typeof value === "string" ? value : undefined);
const isTarget = (value: unknown): value is string =>
  typeof value === "string" && /^$|^(?:ticket|requirement):./.test(value);
/** A choice read back from storage; anything else is none. */
export function keptChoice(kept: unknown): ComposerChoice | undefined {
  const { value, at, brainTurn, label, held } = (kept ?? {}) as Record<string, unknown>;
  if (!isTarget(value)) return undefined;
  const ids = keptRedirected(held);
  return {
    value,
    label: text(label),
    ...(typeof at === "number" ? { at } : {}),
    ...(typeof brainTurn === "string" ? { brainTurn } : {}),
    ...(ids?.length ? { held: ids } : {}),
  };
}
export function keptRedirected(kept: unknown): string[] | undefined {
  return Array.isArray(kept) ? kept.filter(id => typeof id === "string") : undefined;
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
  const activeTickets = focused.filter(target => ["running", "review", "checking"].includes(target.state));
  const atFocus = continuation && activeTickets.length ? activeTickets : focused;
  if (!isRecent && atFocus.length) return atFocus.slice(0, 3);

  const mentioned = recent.flatMap(key => {
    const target = eligible.find(candidate => candidate.value === key);
    return target ? [target] : [];
  });
  if (mentioned.length) return mentioned.slice(0, 3);

  return eligible
    .filter(target => ["active", "queued", "running", "review", "checking"].includes(target.state))
    .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))
    .slice(0, 3);
}
