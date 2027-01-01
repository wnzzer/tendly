import { openPeer, remoteState, type MachineSessions, type RemoteState } from "./peers";

/**
 * The super agents of the paired machines, for the sidebar's own super agent
 * entry. Each stays that machine's: a click opens that machine's window on it,
 * signed in once, and nothing of it is kept or shown here but its name.
 */
export interface MachineAgent {
  key: string;
  machine: { id: string; name: string };
  /** Absent where it is not known which there are: that machine's first page is what opens. */
  session?: { id: string; title: string };
  /** `older`: its version does not say which of its sessions are super agents. */
  older?: boolean;
  /** `undefined` until the machines have answered. */
  online?: boolean;
  /** Whether it may be opened from here; only with full control. */
  allowed?: boolean;
  state?: RemoteState;
}

/** What each machine had when it last answered, so that one that is away still has its rows. */
export type KnownAgents = Record<string, { name: string; older?: boolean; agents: { id: string; title: string }[] }>;

/** What the machines say now, over what they said before; one no longer paired is forgotten. */
export function learnAgents(machines: readonly MachineSessions[], known: KnownAgents): KnownAgents {
  const next: KnownAgents = {};
  for (const machine of machines) {
    if (machine.online) {
      // Every session of a version that marks them has the mark, or null.
      const older = machine.sessions.some(session => session.role === undefined);
      const agents = machine.sessions
        .filter(session => session.role === "brain")
        .map(({ id, title }) => ({ id, title }));
      next[machine.id] = { name: machine.name, agents, ...(older && { older }) };
    } else if (known[machine.id]) next[machine.id] = { ...known[machine.id]!, name: machine.name };
  }
  return next;
}

/** A row for each, by machine. `machines` is absent until they have answered: then the rows are last time's. */
export function machineAgents(machines: readonly MachineSessions[] | undefined, known: KnownAgents): MachineAgent[] {
  const all = machines ?? Object.entries(known).map(([id, { name }]) => ({ id, name }) as MachineSessions);
  return all.flatMap((machine): MachineAgent[] => {
    const had = known[machine.id];
    const row = {
      key: machine.id,
      machine: { id: machine.id, name: machine.name },
      online: machines && !!machine.online,
      allowed: machines && machine.granted === "control",
    };
    // Away since before this browser first asked: it may have some, and is named once.
    if (!had) return machine.online === false ? [row] : [];
    if (had.older) return [{ ...row, older: true }];
    return had.agents.map(session => {
      const now = machine.online ? machine.sessions.find(({ id }) => id === session.id) : undefined;
      return { ...row, key: `${machine.id}/${session.id}`, session, state: now && remoteState(now) };
    });
  });
}

const KEY = "tendly:machine-agents";
export function readKnownAgents(storage?: Pick<Storage, "getItem">): KnownAgents {
  try {
    const saved = JSON.parse(storage?.getItem(KEY) ?? "null") as KnownAgents | null;
    if (!saved || typeof saved !== "object") return {};
    return Object.fromEntries(
      Object.entries(saved).filter(
        ([, entry]) =>
          typeof entry?.name === "string" &&
          Array.isArray(entry.agents) &&
          entry.agents.every(agent => typeof agent?.id === "string" && typeof agent.title === "string"),
      ),
    );
  } catch {
    return {};
  }
}
export function saveKnownAgents(known: KnownAgents, storage?: Pick<Storage, "setItem">) {
  try {
    storage?.setItem(KEY, JSON.stringify(known));
  } catch {
    /* The next start waits for the machines instead. */
  }
}

/** This browser does not get to the machine, though the one it is open on does. */
export class OutOfBrowserReach extends Error {}

const REACH_WAIT = 5000;
/**
 * Whether this browser gets to the machine `url` is of. Only that something
 * answers is learned, and the ticket in the link is not sent. Where the
 * browser does not let a page ask, as an HTTPS one of an HTTP address, it
 * is not known, and the window is left to try.
 */
export async function browserReaches(url: string, here = location.protocol): Promise<boolean> {
  const to = new URL("/api/health", url);
  if (here === "https:" && to.protocol !== "https:") return true;
  try {
    await fetch(to, {
      mode: "no-cors",
      cache: "no-store",
      credentials: "omit",
      signal: AbortSignal.timeout(REACH_WAIT),
    });
    return true;
  } catch {
    return false;
  }
}

/**
 * Opens that machine's window on its super agent. The tab is opened before
 * anything is asked for, so no popup blocker takes it, and closed again when
 * there is nowhere to go. `anyway`: without first looking whether this
 * browser gets there.
 */
export async function openMachineAgent({ machine, session, older }: MachineAgent, anyway = false): Promise<void> {
  const tab = window.open("", "_blank");
  try {
    const link = async (overTailnet: boolean) => (await openPeer(machine.id, session?.id, overTailnet, !!session)).url;
    let url = await link(false);
    // An older version answers only its own pages, so nothing is learned by asking.
    if (!anyway && !older && !(await browserReaches(url))) {
      const other = await link(true).catch(() => undefined);
      const elsewhere = other && new URL(other).origin !== new URL(url).origin;
      if (!elsewhere || !(await browserReaches(other))) throw new OutOfBrowserReach();
      url = other;
    }
    if (tab) {
      tab.opener = null;
      tab.location.href = url;
    } else window.location.href = url;
  } catch (cause) {
    tab?.close();
    throw cause;
  }
}
