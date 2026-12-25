import type { Session } from "@tendly/protocol";
import type { StatusKind } from "./status-indicator";

/**
 * How a session stands, and the mark that says so -- the one rule for every
 * place a session is shown: the sidebar, All sessions, the canvas tabs, the
 * phone's open views, and the worker behind a ticket row.
 *
 * The breathing mark means work under way, not a process left open: a client
 * stays up between turns, so its `status` is "running" long after it finished.
 * Whether a turn is running is the server's to say (`activity`).
 *
 *   waiting    it asked something: yours to answer, whatever else it is doing
 *   starting   its client is coming up
 *   working    a turn is under way
 *   idle       nothing under way, its client still open: no mark
 *   open       a terminal: it has no turns and does not say when it is busy, so
 *              no mark is made up for it
 *   failed, stopped
 *
 * Each kind of mark differs in shape as well as colour (`status-indicator.ts`).
 */
export type SessionState = "waiting" | "starting" | "working" | "idle" | "open" | "failed" | "stopped";
type Standing = Pick<Session, "status"> & Partial<Pick<Session, "activity" | "interaction_mode" | "provider">>;

export function sessionState(session: Standing): SessionState {
  const { status, activity } = session;
  if (status === "stopped" || status === "failed") return status;
  if (status === "waiting" || activity === "waiting_for_approval") return "waiting";
  if (status === "starting") return "starting";
  if (session.provider === "terminal" || session.interaction_mode === "pty") return "open";
  if (activity === "starting" || activity === "working") return activity;
  // Said to be idle, or not said at all (an older server): nothing is claimed.
  return "idle";
}

/** The word for each state, a text key. */
export const STATE_LABEL: Record<SessionState, string> = {
  waiting: "Needs you",
  starting: "starting",
  working: "At work",
  idle: "Idle",
  open: "Terminal open",
  failed: "failed",
  stopped: "stopped",
};
/** What a search finds a session by besides `STATE_LABEL`: how it stands, not that its client is open. */
const STATE_WORDS: Record<SessionState, string> = {
  waiting: "waiting",
  starting: "starting",
  working: "working running",
  idle: "idle",
  open: "open",
  failed: "failed",
  stopped: "stopped",
};
export type StateLabels = Partial<Record<SessionState, string>>;
export const stateWords = (session: Standing, labels?: StateLabels): string => {
  const state = sessionState(session);
  return `${STATE_WORDS[state]} ${labels?.[state] ?? ""}`;
};
/** The single words among them. Each names a state, so a search takes it whole: "running" is not found in the
 * letters of a long path. "open" is too common a word for that. */
export const wholeStateWords = (labels?: StateLabels): ReadonlySet<string> =>
  new Set(
    [...Object.values(STATE_WORDS).flatMap(words => words.split(" ")), ...Object.values(labels ?? {})]
      .map(word => word.normalize("NFKC").toLocaleLowerCase())
      .filter(word => word !== "open" && !/\s/.test(word)),
  );
/** What a tooltip says beyond the word, where there is no mark to look at. */
export const STATE_HINT: Partial<Record<SessionState, string>> = {
  idle: "Nothing under way; its client is still open",
  open: "Open; a terminal does not say whether it is working",
};

/** The label text key says the state in a word, except that a review names itself. */
export interface SessionBadge<K extends StatusKind = StatusKind> {
  kind: K;
  labelKey: string;
  /** Something is under way right now: running/review breathe, starting turns. */
  live: boolean;
}

/**
 * The mark a session wears, or none. A reviewer speaks the shared review
 * vocabulary (a half-violet dot while it reads, a ring once stopped); every
 * other session leaves "stopped" unmarked.
 */
export function sessionBadge(
  session: Standing & Pick<Partial<Session>, "stop_reason">,
  role?: "worker" | "reviewer" | "verifier",
): SessionBadge | undefined {
  const state = sessionState(session),
    labelKey = STATE_LABEL[state];
  switch (state) {
    case "waiting":
    case "failed":
      return { kind: state, labelKey, live: false };
    case "starting":
      return { kind: "starting", labelKey, live: true };
    case "working":
      return role === "reviewer"
        ? { kind: "review", labelKey: "Under review", live: true }
        : { kind: "running", labelKey, live: true };
    case "stopped":
      return role === "reviewer"
        ? { kind: "stopped", labelKey: session.stop_reason ? "Asleep" : labelKey, live: false }
        : undefined;
    default:
      return undefined;
  }
}

/**
 * The word for a session that wears no mark, a text key. Idle, stopped and an
 * open terminal look alike without one, so a list with room for it says which
 * (`SessionBadge` with `worded`); where there is none, the icon of a stopped
 * session steps back and the name or tooltip has the word.
 */
export const unmarkedLabel = (...of: Parameters<typeof sessionBadge>): string | undefined =>
  sessionBadge(...of) ? undefined : STATE_LABEL[sessionState(of[0])];

/** A ticket row's worker between turns is a session with nothing under way: no mark either, only the tooltip's word. */
export const drawsMark = (kind: StatusKind): boolean => kind !== "idle";
