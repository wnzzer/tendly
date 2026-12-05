import type { Session } from "@tendly/protocol";

/**
 * The corner mark a sidebar row puts on its client icon.
 *
 * It is the same four-way split the row's status dot already made -- every
 * status except `stopped`, which draws nothing -- so the mark adds no state of
 * its own. Each kind differs in shape as well as colour (a ring, a solid dot,
 * a "!", a "×"), so it still reads without telling teal from amber.
 */
export type SessionBadgeKind = "starting" | "running" | "waiting" | "failed";

/** The label text key: the status itself, except that "waiting" says whose move it is. */
export interface SessionBadge {
  kind: SessionBadgeKind;
  labelKey: string;
}

export function sessionBadge(status: Session["status"]): SessionBadge | undefined {
  switch (status) {
    case "starting":
    case "running":
    case "failed":
      return { kind: status, labelKey: status };
    case "waiting":
      return { kind: "waiting", labelKey: "Needs you" };
    default:
      return undefined;
  }
}
