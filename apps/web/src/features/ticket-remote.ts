/**
 * A ticket whose worker is on a paired machine (`machine`, docs/api.md "Tickets
 * sent to another machine"): how it stands there, in the page's language.
 *
 * The server says it whole in `remote.message`, in English. The page words it
 * from the fields instead, in the same order of what matters most, and falls
 * back to that sentence only for a status it does not know. What came from the
 * other machine is text, never markup.
 */
import type { Ticket, TicketTone, Waiting } from "./orchestrator";

type Translate = (source: string, values?: Record<string, string>) => string;

/** A message nobody knows the fate of; `text` is how it begins. */
export interface UncertainMessage {
  message_id: string;
  text?: string;
  error?: string | null;
}
export interface TicketRemote {
  run_id: string;
  machine_id: string;
  machine_name: string;
  state: "placing" | "starting" | "running" | "closing" | "closed";
  /** What that machine said last; a newer server may say one not known here. */
  status: string;
  /** All of it in an English sentence. */
  message: string;
  activity?: string;
  reachable: boolean;
  /** Why it did not answer, or what it refused with. */
  problem?: string | null;
  /** Why a machine that answers does nothing for this ticket any more. */
  refused?: string | null;
  /** Nothing was heard of it for so long that sending it elsewhere is worth a thought. */
  long_away?: boolean;
  /** Whether it can be told to go on now, and whether that is on its way. */
  can_continue?: boolean;
  continuing?: boolean;
  endpoint?: { id?: string; name?: string; provider?: string } | null;
  /** When it last answered. */
  updated_at?: string | null;
  workspace?: { id: string; name: string; path?: string } | null;
  other_workspaces?: { id: string; name: string; path?: string }[] | null;
  workspace_note?: string | null;
  session_id?: string | null;
  /** This machine has full control there, so the session opens here. */
  can_open?: boolean;
  branch?: string | null;
  base?: string | null;
  /** The last commit fetched to here, and the last one there. */
  head?: string | null;
  head_there?: string | null;
  uncommitted?: number | null;
  fetch_error?: string | null;
  /** Why the code of its last ready report was not taken. Its worker was told; stays until code is taken. */
  code_refused?: string | null;
  reason?: string | null;
  last_activity_at?: string | null;
  last_reply?: string | null;
  approval?: { kind?: string; count?: number } | null;
  failure?: { kind?: string; message?: string } | null;
  messages?: { waiting: number; taken: number; uncertain: UncertainMessage[] } | null;
  acknowledged?: boolean;
  kept?: { reason?: string; message?: string; files?: string[] } | null;
}
type Remote = Pick<Ticket, "machine" | "machine_name" | "remote">;

/** Whether it is worked on elsewhere: a local ticket's page and row say nothing of machines. */
export const isRemoteTicket = (ticket: Pick<Ticket, "machine">) => !!ticket.machine;

/** What the machine is called; one no longer paired keeps the name its run was sent under. */
export const machineName = (ticket: Remote, t: Translate): string =>
  ticket.machine_name || ticket.remote?.machine_name || t("a machine no longer paired");

/** The same for the mark of a session that stands in for a worker there. */
export const standInMachine = (mark: { machine_name?: string | null }, t: Translate): string =>
  mark.machine_name || t("a machine no longer paired");

export type RemoteKind =
  | "blocked"
  | "lost"
  | "closed"
  | "refused"
  | "away"
  | "fetch"
  | "continuing"
  | "uncertain"
  | "placing"
  | "starting"
  | "closing"
  | "running"
  | "approval"
  | "question"
  | "interrupted"
  | "undelivered"
  | "start_failed"
  | "cancelled"
  | "failed"
  | "finished"
  | "unknown";

/** Which of the things that may be true at once is the one to say: the server's own order. */
export function remoteKind(remote: TicketRemote): RemoteKind {
  if (remote.status === "blocked") return "blocked";
  if (remote.status === "lost") return "lost";
  if (remote.state === "closed") return "closed";
  if (!remote.reachable) return remote.refused ? "refused" : "away";
  if (remote.fetch_error) return "fetch";
  if (remote.continuing) return "continuing";
  if (remote.status === "delivery_uncertain" || (remote.messages?.uncertain.length && remote.status !== "interrupted"))
    return "uncertain";
  if (remote.state === "placing" || remote.state === "starting" || remote.state === "closing") return remote.state;
  switch (remote.status) {
    case "received":
    case "starting":
      return "starting";
    case "running":
      return "running";
    case "waiting_for_approval":
      return "approval";
    case "waiting_for_answer":
      return "question";
    case "interrupted":
    case "start_failed":
    case "cancelled":
      return remote.status;
    case "delivery_failed":
      return "undelivered";
    case "finished":
      return remote.failure ? "failed" : "finished";
    default:
      return "unknown";
  }
}

/** The word for a row and the details' head, a text key. Those left out read as any ticket does. */
const WORD: Partial<Record<RemoteKind, { label: string; tone: TicketTone }>> = {
  lost: { label: "Contact lost", tone: "danger" },
  refused: { label: "Does not take it any more", tone: "danger" },
  away: { label: "Out of reach", tone: "wait" },
  fetch: { label: "Result not here yet", tone: "wait" },
  uncertain: { label: "Message not confirmed", tone: "wait" },
  approval: { label: "Waits for approval", tone: "wait" },
  interrupted: { label: "Interrupted", tone: "danger" },
  undelivered: { label: "Message not delivered", tone: "wait" },
  start_failed: { label: "Could not start", tone: "danger" },
  failed: { label: "Stopped with an error", tone: "danger" },
  unknown: { label: "Unrecognised state", tone: "wait" },
};
/** The person decides what comes next: nothing goes on by itself. */
const YOURS: readonly RemoteKind[] = ["lost", "refused", "uncertain", "interrupted"];

/** How it stands there, when that is not what an ordinary running ticket says. Over tickets say nothing of it. */
export function remoteTrouble(ticket: Pick<Ticket, "machine" | "remote" | "stage">) {
  const remote = ticket.machine ? ticket.remote : undefined;
  if (!remote || (ticket.stage !== "running" && ticket.stage !== "review")) return undefined;
  const kind = remoteKind(remote);
  // Handed over: that its worker rests or cannot be asked just now holds up nothing here.
  if (
    ticket.stage === "review" &&
    !["lost", "refused", "away", "fetch", "uncertain", "approval", "interrupted"].includes(kind)
  )
    return undefined;
  const word = WORD[kind];
  return word && { kind, ...word, yours: ticket.stage === "running" && YOURS.includes(kind) };
}

/** Nothing said about its turn holds while the machine cannot be asked. */
export const remoteSilent = (ticket: Pick<Ticket, "machine" | "remote">) =>
  !!ticket.machine && !!ticket.remote && ["lost", "refused", "away"].includes(remoteKind(ticket.remote));

const INTERRUPTED: Record<string, string> = {
  restarted: "Tendly there was restarted",
  client_exited: "its client exited",
  turn_interrupted: "its turn was stopped there",
  session_deleted: "its session there was deleted",
};

/** When it last answered, for beside what may have changed since. */
export function lastHeard(time: string | null | undefined, t: Translate, now: number): string {
  if (!time) return t("never answered");
  const minutes = Math.max(0, Math.floor((now - Date.parse(time)) / 60_000));
  if (minutes < 1) return t("updated just now");
  if (minutes < 60) return t("last updated {n} min ago", { n: String(minutes) });
  if (minutes < 24 * 60) return t("last updated {n} h ago", { n: String(Math.floor(minutes / 60)) });
  return t("last updated {n} d ago", { n: String(Math.floor(minutes / 1440)) });
}

/** How the run stands, in a sentence that names the machine. */
export function remoteText(ticket: Remote, t: Translate, now = Date.now()): string {
  const remote = ticket.remote;
  if (!remote) return "";
  const machine = machineName(ticket, t);
  switch (remoteKind(remote)) {
    case "blocked": {
      const reason = remote.problem ? (machineHeld(remote.problem, t) ?? t(remote.problem)) : "";
      return [t("Dispatch to {machine} is blocked.", { machine }), reason].filter(Boolean).join(" ");
    }
    case "lost":
      return t("Lost touch with {machine}. What the worker did stays there; nothing was started here.", { machine });
    case "closed":
      return t("Finished on {machine}", { machine });
    case "refused":
      return t("{machine} no longer works on this ticket", { machine });
    case "continuing":
      return t("Told to go on; waiting for {machine} to take it up", { machine });
    case "away":
      return `${t("{machine} is out of reach", { machine })} · ${lastHeard(remote.updated_at, t, now)}`;
    case "fetch":
      return t("The result is not fetched from {machine} yet", { machine });
    case "uncertain":
      return t("Not sure {machine} got the last message. It is not sent again by itself.", { machine });
    case "placing":
      return t("Waiting to start on {machine}", { machine });
    case "starting":
      return t("Starting on {machine}", { machine });
    case "closing":
      return t("Waiting for {machine} to clean up", { machine });
    case "running":
      return t("Running on {machine}", { machine });
    case "approval":
      return t("Waiting for approval on {machine}", { machine });
    case "question":
      return t("The worker on {machine} waits for an answer", { machine });
    case "interrupted": {
      const why = INTERRUPTED[remote.reason ?? ""];
      return why
        ? t("Interrupted on {machine}: {why}. It does not go on by itself.", { machine, why: t(why) })
        : t("Interrupted on {machine}. It does not go on by itself.", { machine });
    }
    case "undelivered":
      return t("The worker on {machine} could not take the message; it is sent again", { machine });
    case "start_failed":
      return t("It could not start on {machine}", { machine });
    case "cancelled":
      return t("Cancelled on {machine}", { machine });
    case "failed":
      return t("The worker on {machine} stopped with an error", { machine });
    case "finished":
      return t("The worker on {machine} ended its turn", { machine });
    default:
      return remote.message || t("{machine} reports a state this version does not know", { machine });
  }
}

/** What the machine, or fetching from it, says is wrong: its own words. A message that may be lost says its own. */
export function remoteDetail(remote: TicketRemote): string {
  const kind = remoteKind(remote);
  if (kind === "lost" || kind === "refused" || kind === "away") return remote.problem ?? "";
  if (kind === "fetch") return remote.fetch_error ?? "";
  if (kind === "failed") return remote.failure?.message ?? "";
  return "";
}

/** Why code was not taken, by the server's own sentence (crates/server/src/ticket_bundle.rs), whichever machine said it. */
const CODE_REFUSED: readonly (readonly [RegExp, string])[] = [
  [/names differ only in case/, "file names that differ only in case"],
  [/^Submodules are not supported/, "it has submodules"],
  [/^Git LFS files are not supported/, "it has Git LFS files"],
  [/^Some file names are not valid UTF-8/, "file names that are not valid UTF-8"],
  [/^The code bundle is (?:at least|too large|[\d.]+ MiB)/, "it is too large"],
  [/failed Git's object check/, "it did not pass Git's check"],
  [
    /does not build on|without the commits of|that this one does not build on/,
    "it does not build on the commits it had before",
  ],
];
const TWO_NORMALIZATIONS = " (the same name in two Unicode normalizations)";
/** As Rust quotes a name; \u{…} is what shows no letter of its own. */
const QUOTED = /"((?:[^"\\]|\\.)*)"/g;
const unquoted = (name: string) =>
  name.replace(/\\(?:u\{([0-9a-f]+)\}|(.))/g, (_, code?: string, char?: string) =>
    code ? String.fromCodePoint(parseInt(code, 16)) : ({ n: "\n", t: "\t", r: "\r" }[char!] ?? char!),
  );

export interface CodeRefused {
  /** Undefined where its words are not known here. */
  why?: string;
  /** The files it is about, those that clash on one line. */
  files: string[];
  /** The server names only the first of them. */
  more: number;
  original: string;
}
export function codeRefused(
  ticket: Pick<Ticket, "stage" | "machine" | "remote">,
  t: Translate,
): CodeRefused | undefined {
  const original = ticket.machine && ticket.stage === "running" ? ticket.remote?.code_refused?.trim() : "";
  if (!original) return undefined;
  const key = CODE_REFUSED.find(([pattern]) => pattern.test(original))?.[1];
  const names = [...original.matchAll(QUOTED)].map(found => unquoted(found[1]!));
  const clash = key === CODE_REFUSED[0]![1];
  const pairs = clash ? names.flatMap((name, at) => (at % 2 ? [`${names[at - 1]} ↔ ${name}`] : [])) : names;
  const alike = clash && original.split(TWO_NORMALIZATIONS).length - 1 === pairs.length;
  return {
    why: alike ? t("file names that differ only in how Unicode writes them") : key && t(key),
    files: key ? pairs : [],
    more: key ? Number(/ and (\d+) more$/.exec(original)?.[1] ?? 0) : 0,
    original,
  };
}
/** The same in one line. */
export function codeRefusedText(ticket: Pick<Ticket, "stage" | "machine" | "remote">, t: Translate): string {
  const refused = codeRefused(ticket, t);
  if (!refused) return "";
  return refused.why ? t("The code was not taken: {why}", { why: refused.why }) : t("The code was not taken");
}

/** The line under its row: only what is out of the ordinary, and where an approval is decided. */
export const remoteNote = (ticket: Ticket, t: Translate, now = Date.now()): string =>
  remoteTrouble(ticket) ? remoteText(ticket, t, now) : "";

const KEPT: Record<string, string> = {
  uncommitted_changes: "it has changes that were not committed",
  ignored_files: "it has files git ignores",
  hidden_changes: "it has changes git was told not to show",
  other_commits: "it has commits that are not here",
  in_use: "it is in use",
  unknown_worktree: "it is not known to be the one made for this ticket",
  busy: "something else was working in it",
  changed: "it changed while it was being cleaned up",
  workspace_gone: "its workspace is gone",
  failed: "deleting it failed",
  not_fetched: "its last commits could not be taken over",
  lost: "contact was lost before it could clean up",
};
/** What was left on the machine and why, in one line. */
export function keptText(ticket: Remote, t: Translate): string {
  const kept = ticket.remote?.kept;
  if (!kept) return "";
  const why = KEPT[kept.reason ?? ""] ? t(KEPT[kept.reason!]!) : (kept.message ?? "");
  const line = t("The work directory was kept on {machine}", { machine: machineName(ticket, t) });
  const files = kept.files ?? [];
  const named = files.slice(0, 3).join(", ") + (files.length > 3 ? " …" : "");
  return [why ? t("{what}: {why}", { what: line, why }) : line, named].filter(Boolean).join(" · ");
}

/** Which of several workspaces there it runs in, and by what rule; nothing where there was no choice. */
export function workspaceChoice(ticket: Remote, t: Translate): string {
  const others = ticket.remote?.other_workspaces ?? [];
  if (!others.length) return "";
  return t(
    "{n} workspaces there have this repository. This one was chosen for having the starting commit and most of the same history. Others: {names}",
    { n: String(others.length + 1), names: others.map(other => other.name).join(", ") },
  );
}

/** Where its approvals and its conversation are, when they do not open here. */
export function openHint(ticket: Remote, t: Translate): string {
  const remote = ticket.remote;
  if (!remote || remote.can_open || !remote.session_id || remote.state === "closed") return "";
  // Another grant does not bring back a run that machine no longer ties to this one.
  if (remoteKind(remote) === "lost") return "";
  const machine = machineName(ticket, t);
  return remoteKind(remote) === "approval"
    ? t(
        "Decide it on {machine}. To do that from here, choose Full control for this machine in Settings → Machines there.",
        {
          machine,
        },
      )
    : t(
        "Its session opens on {machine} only. To open it here, choose Full control for this machine in Settings → Machines there.",
        {
          machine,
        },
      );
}

/** What a queued ticket waits for of its machine; undefined for the waits any ticket has. */
export function machineWaiting(waiting: Pick<Waiting, "kind">, machine: string, t: Translate): string | undefined {
  switch (waiting.kind) {
    case "machine":
      return t("Waiting for {machine}: another ticket is being sent there", { machine });
    case "machine_away":
      return t("Waiting for {machine}: it is out of reach", { machine });
    case "machine_endpoint":
      return t("Waiting for {machine}: the endpoint there cannot run it now", { machine });
    case "machine_slots":
      return t("Waiting for {machine}: no slot is free there", { machine });
    default:
      return undefined;
  }
}

/** Fixed sentences about a machine, whose name leads or is inside: looked up with the name taken out. */
const HELD: readonly (readonly [RegExp, string])[] = [
  [
    /^(.+) has no workspace with this repository\. Add the repository there as a workspace first; it is not cloned for you\.$/,
    "{machine} has no workspace with this repository. Add the repository there as a workspace first; it is not cloned for you.",
  ],
  [
    /^(.+): (.+)\. Pair the two machines again, or change the ticket's machine\.$/,
    "{machine}: {why}. Pair the two machines again, or change the ticket's machine.",
  ],
  [/^(.+) could not start it: ([^]+)$/, "{machine} could not start it: {why}"],
  [/^The code cannot be sent to (.+?): ([^]+)$/, "The code cannot be sent to {machine}: {why}"],
];
/** What holds a ticket back that is to go to a machine, in the page's language when it is one of those. */
export function machineHeld(text: string, t: Translate): string | undefined {
  for (const [pattern, key] of HELD) {
    const found = pattern.exec(text);
    if (found) return t(key, { machine: found[1]!, why: found[2] ?? "" });
  }
  return undefined;
}

/** The server's `at_work`: a worker that can be asked and is in its turn. */
const atWork = (remote: TicketRemote) =>
  remote.reachable &&
  remote.state === "running" &&
  ["starting", "running", "waiting_for_approval"].includes(remote.status);

/** What the person can decide about a run that does not simply go on; undefined while nothing is theirs to decide. */
export interface RemoteChoices {
  goOn: boolean;
  resend: UncertainMessage[];
  restart: boolean;
  cancel: boolean;
}
export function remoteChoices(
  ticket: Pick<Ticket, "machine" | "remote" | "stage" | "stall" | "session_id" | "restarts" | "waiting_for"> &
    Partial<Pick<Ticket, "blocked" | "start_error">>,
): RemoteChoices | undefined {
  if (!ticket.machine) return undefined;
  if (ticket.stage === "queued") {
    // Sent out anew, and held up: it may go elsewhere still. One that was never sent out is changed by its plan.
    const held = ticket.blocked || ticket.start_error || ticket.waiting_for?.kind.startsWith("machine");
    const again = !!ticket.session_id || !!ticket.restarts?.length;
    return held && again ? { goOn: false, resend: [], restart: true, cancel: true } : undefined;
  }
  const remote = ticket.remote;
  const review = ticket.stage === "review";
  if ((ticket.stage !== "running" && !review) || !remote) return undefined;
  const kind = remoteKind(remote);
  // That was decided: nothing more until it is known what came of it.
  if (kind === "continuing") return undefined;
  const gone = kind === "lost" || kind === "refused" || (kind === "away" && !!remote.long_away);
  const cut = kind === "interrupted" || kind === "uncertain";
  // Out of reach it takes no message, whatever it did before.
  const told = cut && !!remote.can_continue;
  // Nothing holds up a ticket that was handed over, so its rework says itself that it ended badly.
  const ended =
    ["failed", "cancelled", "start_failed"].includes(kind) || (kind === "undelivered" && !remote.messages?.waiting);
  const stuck = review ? ended : !!ticket.stall && !ticket.stall.pending_failover && kind !== "away";
  const choices = {
    goOn: kind === "interrupted" && told,
    resend: cut ? (remote.messages?.uncertain ?? []) : [],
    // In review the server takes it from no worker that is at work.
    restart: (gone || cut || stuck) && !(review && atWork(remote)),
    cancel: gone,
  };
  return choices.restart || choices.resend.length ? choices : undefined;
}

const short = (commit: string) => commit.slice(0, 10);
/** What a ticket sent out anew goes on from, and what of its last run is not here: read before that is confirmed. */
export function leftThere(ticket: Remote, t: Translate): string[] {
  const machine = machineName(ticket, t);
  const remote = ticket.remote;
  if (!remote) return [t("Nothing is known to be left there.")];
  const kind = remoteKind(remote);
  const lines = [
    remote.head
      ? t("The new worker starts from the last commit fetched to here, {commit}.", { commit: short(remote.head) })
      : t("No commit of it was fetched to here. The new worker starts where this one did."),
  ];
  const there = remote.head_there;
  if (there && there !== remote.base && there !== remote.head)
    lines.push(t("{machine} has commits up to {commit} that are not here.", { machine, commit: short(there) }));
  if ((remote.uncommitted ?? 0) > 0)
    lines.push(t("{n} files there are not committed, and are not carried over.", { n: String(remote.uncommitted) }));
  if (kind === "lost") lines.push(t("Contact is lost, so whatever else it did stays there."));
  else if (!remote.reachable)
    lines.push(
      t(
        "{machine} cannot be asked now, so there may be more. Once it can, it is told to stop, and commits not here yet go to the branch {branch}.",
        { machine, branch: `tendly/late-${remote.run_id}` },
      ),
    );
  else
    lines.push(
      t("It is told to stop. Commits not here yet go to the branch {branch}, not into the ticket.", {
        branch: `tendly/late-${remote.run_id}`,
      }),
    );
  if (remote.messages?.uncertain.length)
    lines.push(t("A message it may have got is not given to the new worker. Say it again if that one is to know."));
  return lines;
}
