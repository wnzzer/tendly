/**
 * What the person has asked of the ledger and the server has not answered yet:
 * accepting or settling a ticket, ticking a condition, restarting a worker,
 * starting a plan. Each is held by what it is about, so one that takes long
 * keeps nothing else waiting, and a second click on it sends nothing.
 *
 * Nothing here guesses the outcome: until the server answers, the ticket keeps
 * the stage it had. Its answer carries the requirement as it now is, which is
 * shown at once; the list is read again behind it, for what the answer does
 * not cover (a ticket it unblocked, once the scheduler takes it).
 *
 * No answer is not a refusal. After `ANSWER_WAIT` the server is asked how
 * things stand: if what was asked for is there, it is done; if not, the person
 * is told so, and may look again, send it again or stop waiting. Nothing is
 * ever sent twice by itself.
 */
import { getCurrentScope, onScopeDispose, shallowRef, type Ref } from "vue";
import type { RequirementView } from "./orchestrator";

export type PendingKind =
  | "accept"
  | "settle"
  | "end_review"
  | "check"
  | "approve"
  | "retry"
  | "restart"
  | "continue"
  | "adopt"
  | "recheck"
  | "switch_review"
  | "executor"
  | "send"
  | "interrupt"
  | "cancel";
/** What a button says while its action is on the way. */
export const PENDING_LABEL: Record<PendingKind, string> = {
  accept: "Accepting…",
  settle: "Settling…",
  end_review: "Ending review…",
  check: "Saving…",
  approve: "Starting…",
  retry: "Starting…",
  restart: "Restarting…",
  continue: "Continuing…",
  adopt: "Saving…",
  recheck: "Checking…",
  switch_review: "Switching…",
  executor: "Saving…",
  send: "Sending…",
  interrupt: "Interrupting…",
  cancel: "Cancelling…",
};
/** What a row says of one that has gone unanswered: nothing turns, since nothing is known to go on. */
export const NO_ANSWER = "No answer yet";
/** The same action as a thing waited for: "Still waiting for the server: …". */
export const PENDING_NAME: Record<PendingKind, string> = {
  accept: "Accept",
  settle: "Settle as done",
  end_review: "End review",
  check: "Save",
  approve: "Approve start",
  retry: "Retry",
  restart: "Restart",
  continue: "Continue",
  adopt: "Adopt as delivery report",
  recheck: "Recheck",
  switch_review: "Retry on another endpoint",
  executor: "Save",
  send: "Send message",
  interrupt: "Interrupt",
  cancel: "Cancel",
};

/**
 * Where an action stands once it has gone unanswered for long: the server is
 * being asked how things are; it says the action has not happened so far; or
 * it cannot be told (`unknown`: nothing in the ledger shows this action;
 * `unread`: the server did not answer that either).
 */
export type WaitState = "checking" | "not_done" | "unknown" | "unread";
export interface Wait {
  kind: PendingKind;
  state: WaitState;
  /** Sending it again is harmless if the first one arrives too. */
  repeatable: boolean;
}

export interface LedgerActionTarget {
  /** The ticket, the requirement itself for `approve`, or `conditionKey`. */
  id: string;
  requirementId: string;
  kind: PendingKind;
  /** Every id one request is about, when it is several (`id` among them). */
  ids?: readonly string[];
  /** The tickets a requirement's action changes, when it is not all of them. */
  tickets?: readonly string[];
  /** The requirement's own condition it ticks. */
  condition?: number;
  /** Whether a view read since shows that it has happened. Without it that cannot be told. */
  done?: (view: RequirementView) => boolean;
  repeatable?: boolean;
}
/** A requirement's own condition, held apart from the requirement and its other conditions. */
export const conditionKey = (requirementId: string, index: number | "") => `${requirementId}#${index}`;

/** How long an action may go unanswered before the server is asked how things stand. */
export const ANSWER_WAIT = 10_000;
/** How long that question itself may take. */
export const LOOK_WAIT = 10_000;
/** How long an answered action waits for others under way before the list is read again. */
const REFRESH_DELAY = 300;

interface Entry {
  target: LedgerActionTarget;
  ids: readonly string[];
  overlapped: boolean;
  /** Which sending of it is the last one. */
  attempt: number;
  over: boolean;
  timer?: ReturnType<typeof setTimeout>;
  send: () => void;
  look: () => void;
  finish: (view: RequirementView) => void;
}

export function createLedgerActions(options: {
  views: Ref<RequirementView[]>;
  fullViews: Ref<Record<string, RequirementView>>;
  /** Drop the reads under way: they may have been answered before the change. */
  invalidate: () => void;
  refresh: () => Promise<unknown>;
  /** One requirement as it now stands, to learn what became of an action nobody answered. */
  read?: (requirementId: string, signal: AbortSignal) => Promise<RequirementView>;
}) {
  const { views, fullViews, invalidate, refresh, read } = options;
  const pending = shallowRef<ReadonlyMap<string, PendingKind>>(new Map());
  const waits = shallowRef<ReadonlyMap<string, Wait>>(new Map());
  const running = new Set<Entry>();
  /** The last action on each thing, answered or not: an older one has nothing more to say about it. */
  const latest = new Map<string, Entry>();
  let refreshTimer: ReturnType<typeof setTimeout> | undefined;
  /** The pane is gone: an answer still on its way has no list to read again. */
  let disposed = false;
  if (getCurrentScope())
    onScopeDispose(() => {
      disposed = true;
      clearTimeout(refreshTimer);
      for (const entry of running) clearTimeout(entry.timer);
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
   * written before the other's change, and would undo it on screen. `condition`
   * likewise takes that one of the requirement's own.
   */
  function show(answer: RequirementView, only?: readonly string[], condition?: number) {
    const id = answer.requirement.id;
    const own = only && new Map(answer.tickets.filter(item => only.includes(item.id)).map(item => [item.id, item]));
    const merged = ({ requirement }: RequirementView) =>
      condition === undefined
        ? requirement
        : {
            ...requirement,
            acceptance: requirement.acceptance.map((item, index) =>
              index === condition ? (answer.requirement.acceptance[index] ?? item) : item,
            ),
          };
    const take = (current: RequirementView): RequirementView =>
      own
        ? { ...current, requirement: merged(current), tickets: current.tickets.map(item => own.get(item.id) ?? item) }
        : // The list stays a brief one, so an open page goes on reading its full copy.
          { ...answer, ...(current.brief ? { brief: true as const } : {}) };
    if (!views.value.some(view => view.requirement.id === id)) return;
    invalidate();
    views.value = views.value.map(view => (view.requirement.id === id ? take(view) : view));
    const full = fullViews.value[id];
    if (full) fullViews.value = { ...fullViews.value, [id]: own ? take(full) : answer };
  }

  /** Requests that end together read the list once, after the last; a slow one keeps it waiting only so long. */
  function settle() {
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

  /** It holds nothing any more. What a newer action on the same thing holds stays. */
  function letGo(entry: Entry) {
    clearTimeout(entry.timer);
    running.delete(entry);
    const own = entry.ids.filter(id => latest.get(id) === entry);
    mark(own);
    setWait(own);
  }
  function setWait(ids: readonly string[], wait?: Wait) {
    if (!wait && !ids.some(id => waits.value.has(id))) return;
    const next = new Map(waits.value);
    for (const id of ids) {
      if (wait) next.set(id, wait);
      else next.delete(id);
    }
    waits.value = next;
  }

  /**
   * The list was read and brought something new: an answer still on its way
   * may be older than that (another action, a poll), and takes only its own.
   * One that has gone unanswered for long is over once the list shows it done.
   */
  function listed() {
    for (const entry of [...running]) {
      entry.overlapped = true;
      const { target } = entry;
      const view = views.value.find(item => item.requirement.id === target.requirementId);
      if (view && waits.value.has(target.id) && target.done?.(view)) entry.finish(view);
    }
  }

  /**
   * Send one action and show its answer. Resolves with the answer, or with
   * undefined when the same ticket already has one on the way, or when the
   * action answers with no view; a refusal is thrown, with the ticket back as
   * it was.
   */
  function run<T extends RequirementView | void>(
    target: LedgerActionTarget,
    action: () => Promise<T>,
  ): Promise<RequirementView | undefined> {
    const ids = target.ids ?? [target.id];
    if (ids.some(id => pending.value.has(id))) return Promise.resolve(undefined);
    return new Promise((resolve, reject) => {
      const wait = (state: WaitState) =>
        setWait(ids, { kind: target.kind, state, repeatable: !!target.repeatable && state !== "checking" });
      /** A newer action on the same thing has taken its place: what became of this one is no longer news. */
      const stale = () => ids.every(id => latest.get(id) !== entry);
      const end = (tell: () => void) => {
        if (entry.over) return;
        entry.over = true;
        letGo(entry);
        tell();
        settle();
      };
      const finish = (view: RequirementView | undefined, crossed = entry.overlapped) =>
        end(() => {
          if (view) {
            const only =
              target.tickets ??
              (target.condition !== undefined ? [] : target.id === target.requirementId ? undefined : ids);
            show(view, crossed ? only : undefined, crossed ? target.condition : undefined);
          } else invalidate();
          resolve(view);
        });
      const fail = (error: unknown) => end(() => (stale() ? resolve(undefined) : reject(error as Error)));
      /** Ask the server how things stand; `lost` is why the answer will not come any more. */
      const look = async (lost?: { error: unknown }) => {
        clearTimeout(entry.timer);
        const attempt = entry.attempt;
        wait("checking");
        const abort = new AbortController();
        let view: RequirementView | undefined;
        let late: ReturnType<typeof setTimeout> | undefined;
        try {
          const asked = target.done && read?.(target.requirementId, abort.signal);
          view = await Promise.race([
            asked,
            new Promise<undefined>(done => {
              late = setTimeout(done, LOOK_WAIT);
            }),
          ]);
        } catch {
          // Said as `unread` below.
        }
        clearTimeout(late);
        abort.abort();
        // Answered, sent again or let go meanwhile.
        if (entry.over || attempt !== entry.attempt || !running.has(entry)) return;
        if (view && target.done?.(view)) finish(view, true);
        else if (lost) fail(lost.error);
        else wait(!target.done ? "unknown" : view ? "not_done" : "unread");
      };
      const entry: Entry = {
        target,
        ids,
        overlapped: false,
        attempt: 0,
        over: false,
        look: () => void look(),
        finish: view => end(() => resolve(view)),
        send() {
          const attempt = ++entry.attempt;
          setWait(ids);
          clearTimeout(entry.timer);
          entry.timer = setTimeout(entry.look, ANSWER_WAIT);
          action().then(
            answer => finish(answer || undefined),
            (error: unknown) => {
              // Of two sendings only the last can say it was refused, and then the
              // first may be why: how things stand decides, as when the line was cut.
              if (entry.over || attempt !== entry.attempt) return;
              const unsure = attempt > 1 || (error as { outcomeUnknown?: boolean } | null)?.outcomeUnknown;
              if (unsure && target.done && running.has(entry)) void look({ error });
              else fail(error);
            },
          );
        },
      };
      for (const other of running)
        if (other.target.requirementId === target.requirementId) other.overlapped = entry.overlapped = true;
      running.add(entry);
      for (const id of ids) latest.set(id, entry);
      mark(ids, target.kind);
      entry.send();
    });
  }

  const held = (id: string) => [...running].find(entry => entry.ids.includes(id));
  /** Ask the server again how an unanswered action stands. */
  const look = (id: string) => held(id)?.look();
  /** Send an unanswered action again: the person's to decide, and only where that is harmless. */
  function resend(id: string) {
    const entry = held(id);
    if (entry && waits.value.get(id)?.repeatable) entry.send();
  }
  /** Stop waiting for one, or for all when another super agent is shown. An answer that still comes is shown. */
  function release(id?: string) {
    for (const entry of id === undefined ? [...running] : [held(id)]) {
      if (!entry) continue;
      entry.overlapped = true;
      letGo(entry);
    }
  }

  return { pending, waits, run, listed, look, resend, release };
}
