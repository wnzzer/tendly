/**
 * The objects the super agent's composer can address, and the rule-based
 * candidates it offers while the person types (docs/super-agent.md,
 * 「聊天框候选」). No model is asked: every candidate comes from a ticket key,
 * a title word, a recently addressed object or a pronoun's fixed meaning.
 * A candidate is only ever offered; binding it is the person's click or key.
 */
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
    })),
  ]);
}

export function closedTarget(state: string) {
  return ["done", "cancelled", "delivered", "archived", "superseded"].includes(state);
}

const words = new Intl.Segmenter(undefined, { granularity: "word" });
const normalize = (text: string) => text.normalize("NFKC").toLowerCase().trim();
const COMMON = new Set([
  "the",
  "and",
  "for",
  "with",
  "from",
  "into",
  "this",
  "that",
  "一个",
  "这个",
  "那个",
  "我们",
  "进行",
  "处理",
  "问题",
]);
/** A title's words worth matching on their own: CJK words of two or more, Latin words of three or more. */
const tokens = (text: string) =>
  Array.from(words.segment(text), word => word.segment)
    .filter((word, index, all) => all.indexOf(word) === index)
    .filter(word => /^[\p{L}\p{N}_-]+$/u.test(word) && (/[a-z0-9]/i.test(word) ? word.length > 2 : word.length > 1))
    .filter(word => !COMMON.has(word));

function contains(text: string, term: string) {
  const escaped = term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  // CJK title phrases need no whitespace on either side.
  const before = /^[a-z0-9]/i.test(term) ? "(?<![a-zA-Z0-9_./-])" : "";
  const after = /[a-z0-9]$/i.test(term) ? "(?![a-zA-Z0-9_/-])" : "";
  return new RegExp(before + escaped + after, "u").test(text);
}

export function brainCandidates(
  draft: string,
  targets: readonly BrainTarget[],
  recent: readonly string[],
  focus?: string,
): BrainTarget[] {
  const text = normalize(draft);
  if (!text) return [];
  const active = targets.filter(target => !closedTarget(target.state));
  const matched = active
    .map(target => {
      const title = normalize(target.title);
      const key = target.key && normalize(target.key);
      const qualified = key && `${normalize(target.requirement)}/${key}`;
      if (contains(text, target.value) || (qualified && contains(text, qualified))) return { target, rank: 3 };
      const keyMatch =
        target.key &&
        key &&
        (key.length === 1 ? contains(draft.normalize("NFKC"), target.key.normalize("NFKC")) : contains(text, key));
      if (keyMatch || (title.length > 1 && contains(text, title))) return { target, rank: 2 };
      return { target, rank: tokens(title).some(word => contains(text, word)) ? 1 : 0 };
    })
    .filter(match => match.rank > 0);
  if (matched.length) {
    const best = Math.max(...matched.map(match => match.rank));
    return matched
      .filter(match => match.rank === best)
      .slice(0, 3)
      .map(match => match.target);
  }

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
  const activeTickets = focused.filter(target => ["queued", "running", "review"].includes(target.state));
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
