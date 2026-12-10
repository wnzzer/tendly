import type { TicketBadgeKind } from "./ticket-badge";

/**
 * The one vocabulary every status indicator draws from: the session list, the
 * ticket rows, the brain, the status bar and the endpoint/workspace dots.
 *
 * A kind is a visual state, not a new meaning: `session-badge.ts` and
 * `ticket-badge.ts` still decide which kind a session or ticket is in, and this
 * file only says how a kind looks (shape, colour, and whether it breathes), so
 * the same state reads the same everywhere.
 *
 *   running    solid cyan dot, breathing        starting   ring with a gap, turning
 *   idle       hollow cyan dot                  review     half violet dot (breathes while the verifier works)
 *   waiting    amber "!"                        blocked    red "–"        failed   red "×"
 *   queued     hollow grey ring                 lined      ring with clock hands
 *   draft      dashed ring
 *   delivered  grey ring with "✓"               stopped    grey ring with "⊘" (a cancelled ticket; a stopped session draws nothing)
 *
 * What is over (delivered, cancelled, stopped) is neutral grey, never green:
 * green would read as "going well" next to the work still under way.
 */
export type StatusKind = TicketBadgeKind | "stopped";

/** The corner glyph (10x10 viewBox path) of each kind; kinds drawn by their ring or fill alone have none. */
export const STATUS_SHAPE: Record<StatusKind, string | undefined> = {
  running: undefined,
  starting: undefined,
  queued: undefined,
  lined: "M5 2.9V5l1.4.9",
  draft: undefined,
  review: undefined,
  idle: "M4 3.4v3.2m2-3.2v3.2",
  waiting: "M5 2.4v3M5 7.4v.2",
  blocked: "M2.9 5h4.2",
  failed: "m3.3 3.3 3.4 3.4M6.7 3.3 3.3 6.7",
  delivered: "m2.9 5.2 1.5 1.5 2.8-3",
  cancelled: "m3.2 6.8 3.6-3.6",
  stopped: "m3.2 6.8 3.6-3.6",
};

/** Breathing period per kind, in seconds: the working colour's halo, one beat slower for a verifier. */
export const BREATHE_SECONDS: Partial<Record<StatusKind, number>> = { running: 1.8, review: 2.4 };

/** Whether a kind under way may move at all. Only these three ever animate. */
export const canMove = (kind: StatusKind): boolean => kind === "running" || kind === "review" || kind === "starting";
