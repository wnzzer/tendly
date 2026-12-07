/**
 * The objects the super agent's composer can address, and the rule-based
 * candidates it offers while the person types (docs/super-agent.md,
 * 「聊天框目标与候选」). No model is asked: every candidate comes from a
 * reference, a ticket key, a full title, a recently addressed object or a
 * pronoun's fixed meaning. A candidate is only ever offered; binding it is the
 * person's click or key, and the composer sends to the super agent otherwise.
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
 * it was made (or last used). "" as the value is the super agent itself.
 */
export interface ComposerChoice {
  value: string;
  brainTurn?: string;
}

/**
 * Whether an explicit choice of a requirement or ticket still stands. Once the
 * brain has said something after it, what the person types next is most
 * likely a reply to the brain, so the composer goes back to the super agent
 * (and says so) instead of sending a follow-up to a ticket unseen.
 */
export function choiceStands(choice: ComposerChoice | undefined, brainTurn: string | undefined) {
  return !!choice && (choice.value === "" || choice.brainTurn === brainTurn);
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
