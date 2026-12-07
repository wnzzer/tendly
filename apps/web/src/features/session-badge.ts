import type { Session } from "@tendly/protocol";

/**
 * The corner mark a sidebar row puts on its client icon.
 *
 * It is the same four-way split the row's status dot already made -- every
 * status except `stopped`, which draws nothing -- so the mark adds no state of
 * its own. Each kind differs in shape as well as colour (a ring, a solid dot,
 * a "!", a "×"), so it still reads without telling teal from amber. How each
 * kind is drawn, and which of them move (`live`), is `status-indicator.ts`: the
 * same language the ticket rows speak.
 */
export type SessionBadgeKind = "starting" | "running" | "waiting" | "failed";

/** The label text key: the status itself, except that "waiting" says whose move it is. */
export interface SessionBadge {
  kind: SessionBadgeKind;
  labelKey: string;
  /** Something is under way right now: running breathes, starting turns. */
  live: boolean;
}

export function sessionBadge(status: Session["status"]): SessionBadge | undefined {
  switch (status) {
    case "starting":
    case "running":
      return { kind: status, labelKey: status, live: true };
    case "failed":
      return { kind: status, labelKey: status, live: false };
    case "waiting":
      return { kind: "waiting", labelKey: "Needs you", live: false };
    default:
      return undefined;
  }
}
