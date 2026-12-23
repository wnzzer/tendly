/**
 * What the person has asked of the ledger and the server has not answered yet:
 * accepting or settling a ticket, ending its review, starting a plan. Each is
 * held by the ticket (or requirement) it is about, so one that takes long
 * keeps nothing else waiting, and a second click on it sends nothing.
 *
 * Nothing here guesses the outcome: until the server answers, the ticket keeps
 * the stage it had. Its answer carries the requirement as it now is, which is
 * shown at once; the list is read again behind it, for what the answer does
 * not cover (a ticket it unblocked, once the scheduler takes it).
 */
import { getCurrentScope, onScopeDispose, shallowRef, type Ref } from "vue";
import type { RequirementView } from "./orchestrator";

export type PendingKind = "accept" | "settle" | "end_review" | "check" | "approve";
/** What a button says while its action is on the way. */
export const PENDING_LABEL: Record<PendingKind, string> = {
  accept: "Accepting…",
  settle: "Settling…",
  end_review: "Ending review…",
  check: "Saving…",
  approve: "Starting…",
};

export interface LedgerActionTarget {
  /** The ticket, or the requirement itself for `approve`. */
  id: string;
  requirementId: string;
  kind: PendingKind;
  /** The tickets a requirement's action changes, when it is not all of them. */
  tickets?: readonly string[];
}
/** How long an answered action waits for others under way before the list is read again. */
const REFRESH_DELAY = 300;

export function createLedgerActions(options: {
  views: Ref<RequirementView[]>;
  fullViews: Ref<Record<string, RequirementView>>;
  /** Drop the reads under way: they may have been answered before the change. */
  invalidate: () => void;
  refresh: () => Promise<unknown>;
}) {
  const { views, fullViews, invalidate, refresh } = options;
  const pending = shallowRef<ReadonlyMap<string, PendingKind>>(new Map());
  const running = new Set<{ requirementId: string; overlapped: boolean }>();
  let refreshTimer: ReturnType<typeof setTimeout> | undefined;
  /** The pane is gone: an answer still on its way has no list to read again. */
  let disposed = false;
  if (getCurrentScope())
    onScopeDispose(() => {
      disposed = true;
      clearTimeout(refreshTimer);
    });

  function mark(ids: readonly string[], kind?: PendingKind) {
    const next = new Map(pending.value);
    for (const id of ids) {
      if (kind) next.set(id, kind);
      else next.delete(id);
    }
    pending.value = next;
  }

  /**
   * Show a requirement as the server answered it. With `only`, take just those
   * tickets: when two answers about one requirement cross, either may have been
   * written before the other's change, and would undo it on screen.
   */
  function show(answer: RequirementView, only?: readonly string[]) {
    const id = answer.requirement.id;
    const own = only && new Map(answer.tickets.filter(item => only.includes(item.id)).map(item => [item.id, item]));
    const take = (current: RequirementView): RequirementView =>
      own
        ? { ...current, tickets: current.tickets.map(item => own.get(item.id) ?? item) }
        : // The list stays a brief one, so an open page goes on reading its full copy.
          { ...answer, ...(current.brief ? { brief: true as const } : {}) };
    if (!views.value.some(view => view.requirement.id === id)) return;
    invalidate();
    views.value = views.value.map(view => (view.requirement.id === id ? take(view) : view));
    const full = fullViews.value[id];
    if (full) fullViews.value = { ...fullViews.value, [id]: own ? take(full) : answer };
  }

  /** Requests that end together read the list once, after the last; a slow one keeps it waiting only so long. */
  function settle(id: string) {
    mark([id]);
    if (disposed) return;
    if (running.size) {
      refreshTimer ??= setTimeout(reread, REFRESH_DELAY);
      return;
    }
    reread();
  }
  function reread() {
    clearTimeout(refreshTimer);
    refreshTimer = undefined;
    void refresh();
  }

  /**
   * The list was read and brought something new: an answer still on its way
   * may be older than that (another action, a poll), and takes only its own.
   */
  function listed() {
    for (const own of running) own.overlapped = true;
  }

  /**
   * Send one action and show its answer. Resolves with the answer, or with
   * undefined when the same ticket already has one on the way; a refusal is
   * thrown, with the ticket back as it was.
   */
  async function run(
    target: LedgerActionTarget,
    action: () => Promise<RequirementView>,
  ): Promise<RequirementView | undefined> {
    if (pending.value.has(target.id)) return undefined;
    const own = { requirementId: target.requirementId, overlapped: false };
    for (const other of running)
      if (other.requirementId === own.requirementId) other.overlapped = own.overlapped = true;
    running.add(own);
    mark([target.id], target.kind);
    try {
      const answer = await action();
      const only = target.tickets ?? (target.id === target.requirementId ? undefined : [target.id]);
      show(answer, own.overlapped ? only : undefined);
      return answer;
    } finally {
      running.delete(own);
      settle(target.id);
    }
  }

  return { pending, mark, run, listed };
}
