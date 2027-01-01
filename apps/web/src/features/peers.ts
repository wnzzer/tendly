import type { ProviderKind } from "@tendly/protocol";
import { json, request } from "./api";

/** /api/peers (crates/server/src/peers.rs): other machines this one is paired with. */
export type Grant = "view" | "spawn" | "control";
export const GRANTS: readonly Grant[] = ["view", "spawn", "control"];
export const GRANT_LABELS: Record<Grant, string> = {
  view: "See its sessions",
  spawn: "Start sessions too",
  control: "Full control",
};
export const GRANT_NOTES: Record<Grant, string> = {
  view: "Workspace and session names and status. Never conversations.",
  spawn:
    "Also start sessions and follow them, and receive the code of tickets and run it: what its agents use a machine for.",
  control: "Also open this machine's window from there, signed in, with everything that allows.",
};

export interface Peer {
  id: string;
  name: string;
  /** The address it is reached at just now; while it is not, the one `problem` is about. */
  url: string | null;
  /** What that address is, or `borrowed` over the connection it keeps to this one, with no address; not from an older server. */
  via?: "lan" | "tailnet" | "other" | "borrowed" | null;
  /**
   * What stands in the way of the two using each other: `confirm`, the person
   * here has to allow it; `waiting`, the one there has to; `old`, its version
   * keeps no connection to this one. Not from an older server.
   */
  link?: "confirm" | "waiting" | "old" | null;
  /** Its Tailscale address, while it is reached at another one; not from an older server. */
  tailnet_url?: string;
  /** It said that it listens on loopback only, which is why it is reached over Tailscale. */
  loopback_only?: boolean;
  /** The two share a LAN, but this machine listens on loopback only: Tailscale is the only address of it that one may have. */
  back_by_tailnet?: boolean;
  /** Its addresses that did not do, and why: while it is reached another way only a LAN one. Not from an older server. */
  unused?: { url: string; via?: Peer["via"]; problem: string }[];
  /** What it may do here. */
  grant: Grant;
  /** What it lets this machine do there, as it last said. */
  granted: Grant | null;
  paired_at: string;
  /** `null` when it has no address this machine can reach. */
  online?: boolean | null;
  version?: string | null;
  problem?: string | null;
  /** Why it takes no tickets of this machine, or null when it does; absent while it is only away, and from an older server. */
  tickets_problem?: string | null;
  /** How many tickets of this machine it is at work on; absent when there are none. */
  tickets_running?: number;
}
/** Its server names the version in one of them; the rest are fixed. */
const TOO_OLD = /^Its version of Tendly \((.*)\) does not run tickets for another machine\. Update Tendly there\.$/;
/**
 * Whether tickets can be sent to it, and if not why and what to do. Nothing for
 * one that only calls here, nor from a server that does not say.
 */
export function ticketsLine(
  peer: Peer,
  t: (source: string, values?: Record<string, string>) => string,
): { ok: boolean; text: string } | undefined {
  if (peer.tickets_problem === null) return { ok: true, text: t("Takes tickets") };
  const why = peer.tickets_problem;
  if (why === undefined)
    return peer.online === false ? { ok: false, text: t("Takes no tickets now: it is out of reach") } : undefined;
  // Said in full where its problem is.
  if (/ could not be verified: /.test(why) && peer.problem)
    return { ok: false, text: t("Takes no tickets now: it is out of reach") };
  const old = TOO_OLD.exec(why);
  return {
    ok: false,
    text: t("Takes no tickets: {why}", {
      why: old ? t("its Tendly ({version}) is too old. Update Tendly there.", { version: old[1]! }) : t(why),
    }),
  };
}
export interface Peers {
  name: string;
  peers: Peer[];
}
export interface Invite {
  link: string;
  code: string;
  url: string;
  expires_in: number;
  /** The same invite at each address this machine has; not from an older server. */
  links?: InviteLink[];
  /** This machine listens on loopback only, so there is no LAN link. */
  loopback_only?: boolean;
}
export interface InviteLink {
  /** `page` is the address the page is open at, when it is none of the others. */
  kind: "public" | "lan" | "tailnet" | "page";
  url: string;
  link: string;
}
export interface Discovered {
  name: string;
  url: string;
  os: string;
  tendly: boolean;
  version: string | null;
  pairs: boolean;
  paired: boolean;
  /** Signed in to the same Tailscale account as this machine: it pairs without an invite. */
  mine: boolean;
}
export interface RemoteSession {
  id: string;
  title: string;
  provider: string;
  status: string;
  workspace_id: string;
  branch: string | null;
  activity: string;
  temporary?: boolean;
  /** `brain`: a super agent. Null for any other, and absent from an older version, which does not say. */
  role?: "brain" | null;
}
export interface RemoteSessions {
  name: string;
  grant: Grant;
  workspaces: { id: string; name: string }[];
  sessions: RemoteSession[];
}

const origin = () => (typeof location === "undefined" ? undefined : location.origin);
export const readPeers = () => request<Peers>("/peers");
export const invitePeer = (grant: Grant) => request<Invite>("/peers/invite", json("POST", { grant, origin: origin() }));
/**
 * Pair with another machine, however it was given: an invite link, an address
 * and the invite code apart (`192.168.0.5:28789` + `AB12CD34EF56`), or the
 * address alone of a machine of the same Tailscale account, which takes
 * `asked` as what this one may do there. The server reads them all one way.
 */
export const requestPairing = (pairing: { address: string; code?: string; grant: Grant; asked?: Grant }) =>
  request<Peer>("/peers", json("POST", { ...pairing, origin: origin() }));
/** Whether the machine at `address` could reach this one back, were it paired with. */
export const reachesBack = (address: string) =>
  request<{ back: boolean }>("/peers/back", json("POST", { address, origin: origin() }));
export const regrantPeer = (id: string, grant: Grant) =>
  request<Peer>(`/peers/${encodeURIComponent(id)}`, json("PUT", { grant }));
export const removePeer = (id: string) => request<void>(`/peers/${encodeURIComponent(id)}`, json("DELETE"));
export const peerSessions = (id: string) => request<RemoteSessions>(`/peers/${encodeURIComponent(id)}/sessions`);
/** `overTailnet`: at its Tailscale address, and not at the one this machine reaches it at. A ticket of its own each time. `superAgent`: the session is one. */
export const openPeer = (id: string, sessionId?: string, overTailnet = false, superAgent = false) =>
  request<{ url: string }>(
    `/peers/${encodeURIComponent(id)}/open`,
    json("POST", {
      ...(sessionId && { session_id: sessionId }),
      ...(superAgent && { super_agent: true }),
      ...(overTailnet && { over_tailnet: true }),
    }),
  );
/** Its own window, at this session, signed in by a ticket good once. Opened first so no popup blocker takes it. */
export async function openPeerWindow(id: string, sessionId?: string) {
  const tab = window.open("", "_blank");
  try {
    const { url } = await openPeer(id, sessionId);
    if (tab) {
      tab.opener = null;
      tab.location.href = url;
    } else window.location.href = url;
  } catch (cause) {
    tab?.close();
    throw cause;
  }
}
export const discoverPeers = () => request<Discovered[]>("/peers/discover");

/** An endpoint a ticket can be sent out on there. */
export interface PeerEndpoint {
  id: string;
  name: string;
  provider: ProviderKind;
  model?: string | null;
  usable: boolean;
  reason?: string | null;
}
/** `problem`: it could not be asked just now, and what a ticket has is checked before it is sent. */
export const peerEndpoints = (id: string) =>
  request<{ endpoints: PeerEndpoint[]; problem: string | null }>(`/peers/${encodeURIComponent(id)}/endpoints`);

/** GET /api/peers/sessions: every paired machine's sessions, each asked for at once. */
export interface MachineSessions {
  id: string;
  name: string;
  granted: Grant | null;
  /** `null` when it has no address this machine can reach. */
  online: boolean | null;
  problem?: string;
  workspaces: { id: string; name: string }[];
  sessions: RemoteSession[];
}
export const allPeerSessions = () => request<{ machines: MachineSessions[] }>("/peers/sessions");

/**
 * How a session there is doing, by the rule for the ones here (session-badge.ts):
 * a chat session says so itself, a terminal says only that it is open.
 */
export type RemoteState = "waiting" | "working" | "idle" | "open" | "failed" | "stopped";
export function remoteState(session: RemoteSession): RemoteState {
  if (session.status === "stopped" || session.status === "failed") return session.status;
  if (session.activity === "waiting_for_approval" || session.status === "waiting") return "waiting";
  if (session.activity === "working" || session.activity === "starting") return "working";
  if (session.status === "starting") return "working";
  if (session.status === "running" && session.provider === "terminal") return "open";
  return session.activity === "idle" || session.status === "running" ? "idle" : "stopped";
}
/** The word for each, a text key. */
export const REMOTE_STATE_LABELS: Record<RemoteState, string> = {
  waiting: "Needs you",
  working: "At work",
  idle: "Idle",
  open: "Terminal open",
  failed: "failed",
  stopped: "stopped",
};
export interface MachineRow extends RemoteSession {
  workspace: string;
  state: RemoteState;
}
/**
 * A machine as the sidebar shows it: the sessions the search matches, those
 * waiting or working first, the rest newest first as the machine listed them,
 * and how many more there are than fit.
 */
export function sidebarMachine(machine: MachineSessions, query = "", limit = 8) {
  const needle = query.trim().toLocaleLowerCase();
  const names = new Map(machine.workspaces.map(workspace => [workspace.id, workspace.name]));
  const all: MachineRow[] = machine.sessions
    .filter(session => !session.temporary)
    .map(session => ({ ...session, workspace: names.get(session.workspace_id) ?? "", state: remoteState(session) }));
  const matches =
    !needle || machine.name.toLocaleLowerCase().includes(needle)
      ? all
      : all.filter(
          row => row.title.toLocaleLowerCase().includes(needle) || row.workspace.toLocaleLowerCase().includes(needle),
        );
  const rank: Record<RemoteState, number> = { waiting: 0, working: 1, idle: 2, open: 2, failed: 2, stopped: 2 };
  const ordered = matches
    .map((row, index) => ({ row, index }))
    .sort((a, b) => rank[a.row.state] - rank[b.row.state] || a.index - b.index)
    .map(({ row }) => row);
  return {
    rows: ordered.slice(0, limit),
    more: Math.max(0, ordered.length - limit),
    waiting: all.filter(row => row.state === "waiting").length,
    working: all.filter(row => row.state === "working").length,
    /** A search that matches nothing here hides the machine. */
    hidden: Boolean(needle) && !matches.length,
  };
}

/**
 * What a machine found on the tailnet offers: pairing in one click when it is
 * the same account's, an invite when it is someone else's.
 */
export type FoundAction = "paired" | "update" | "pair" | "invite";
export function foundAction(machine: Discovered): FoundAction {
  if (machine.paired) return "paired";
  if (!machine.pairs) return "update";
  return machine.mine ? "pair" : "invite";
}

/** The one-time ticket a link from another paired machine carries (`#tendly-ticket=…`). */
export const TICKET_FRAGMENT = "tendly-ticket";
export function ticketFromHash(hash: string): string | null {
  const value = new URLSearchParams(hash.replace(/^#/, "")).get(TICKET_FRAGMENT);
  return value?.trim() || null;
}
/** How a machine is reached, as a key to translate and the host to put in it. */
export function reachedAt(peer: Pick<Peer, "url" | "via">): { key: string; host: string } | null {
  if (!peer.url) return null;
  let url: URL;
  try {
    url = new URL(peer.url);
  } catch {
    return { key: "{host}", host: peer.url };
  }
  if (peer.via === "lan") return { key: "LAN {host}", host: url.hostname };
  if (peer.via === "tailnet") return { key: "Tailscale {host}", host: url.hostname };
  return { key: "{host}", host: url.host };
}
/** Why a machine is reached the way it is, as keys to translate: only what the machines said themselves. */
export function routeNotes(peer: Pick<Peer, "loopback_only" | "back_by_tailnet">): string[] {
  const notes: string[] = [];
  if (peer.loopback_only) notes.push("It listens on itself only, so the LAN does not reach it.");
  if (peer.back_by_tailnet)
    notes.push(
      "This machine does not listen on the LAN, so that one uses it over Tailscale, or over the connection this machine makes.",
    );
  return notes;
}
/** How a machine stands, for its dot. One that waits to be allowed or updated is not away. */
export type PeerState = "online" | "offline" | "one-way";
export function peerState(peer: Pick<Peer, "online" | "link">): PeerState {
  if (peer.online) return "online";
  if (peer.link === "waiting" || peer.link === "old") return "one-way";
  return peer.online === false ? "offline" : "one-way";
}
/** Whether a browser can go to its window: over the connection between the two machines it cannot. */
export const opensWindow = (peer: Pick<Peer, "url" | "tailnet_url">): boolean => !!(peer.url || peer.tailnet_url);
/** The addresses of a machine that did not do, for a line each: a key to translate, the address, and why. */
export function unusedAddresses(
  peer: Pick<Peer, "online" | "unused" | "problem">,
): { key: string; at: { key: string; host: string }; problem: string }[] {
  return (peer.unused ?? []).flatMap(({ url, via, problem }) => {
    // The row says the reason once; `problem` of a machine begins with its name.
    const key = peer.online
      ? "{address} is not used: {why}"
      : peer.problem?.endsWith(problem)
        ? "Also tried {address}: the same"
        : "Also tried {address}: {why}";
    const at = reachedAt({ url, via });
    return at ? [{ key, at, problem }] : [];
  });
}
/** What each link of an invite is for, as a key to translate. */
export const INVITE_LINK_LABELS: Record<InviteLink["kind"], string> = {
  public: "Public address",
  lan: "On the same LAN",
  tailnet: "Over Tailscale",
  page: "The address open here",
};
/** The links of an invite; an older server gives one, and does not say what it is. */
export const inviteLinks = (invite: Invite): (Omit<InviteLink, "kind"> & { kind?: InviteLink["kind"] })[] =>
  invite.links?.length ? invite.links : [{ url: invite.url, link: invite.link }];
/** Whether to say why there is no LAN link: Tailscale is all there is, as this machine listens on loopback only. */
export const lacksLan = (invite: Invite): boolean =>
  !!invite.loopback_only && inviteLinks(invite).every(({ kind }) => kind === "tailnet");
/** Whether a pasted text is an invite link, its code inside, before asking the server. */
export function looksLikeInvite(text: string): boolean {
  try {
    return new URLSearchParams(new URL(text.trim()).hash.replace(/^#/, "")).has("tendly-pair");
  } catch {
    return false;
  }
}
/**
 * An invite link taken apart: the address to call (scheme, host and port) and
 * the code from its fragment. `null` for anything else, a link without a code
 * included, which stays as it is for the server to explain.
 */
export function splitInvite(text: string): { address: string; code: string } | null {
  try {
    const url = new URL(text.trim());
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
    const code = new URLSearchParams(url.hash.replace(/^#/, "")).get("tendly-pair")?.trim() ?? "";
    // The server takes letters and digits only; more than that is not just a link.
    return /^[0-9a-z]+$/i.test(code) ? { address: url.origin, code } : null;
  } catch {
    return null;
  }
}
/** Whether what was typed is enough to ask the server: an invite link, or an address and a code. */
export function readyToPair(address: string, code: string): boolean {
  return looksLikeInvite(address) || (address.trim() !== "" && code.trim() !== "");
}
/**
 * Whether what is being typed has got as far as a host, so that the field for
 * the code can come up beside it: `192.`, `box:`, `http://box.`. A name alone
 * may still be the start of anything.
 */
export function looksLikeAddress(text: string): boolean {
  return /[^\s.:][.:]/.test(text.trim().replace(/^https?(:\/{0,2})?/i, ""));
}
/**
 * What went wrong with a pairing, from the server's words (crates/server/src/
 * peers.rs): the field to put right, if it is one of them, and a line to say it.
 */
export function pairProblem(message: string): { field?: "address" | "code"; title: string } {
  if (/invite is not valid|not an invite code|no invite code|from different invites/i.test(message))
    return { field: "code", title: "This invite code does not work" };
  if (/cannot be reached/i.test(message)) return { field: "address", title: "That machine did not answer" };
  if (/not a link to Tendly|is from this machine|is this machine|paired already|is that Tendly/i.test(message))
    return { field: "address", title: "This address cannot be paired" };
  return { title: "Pairing did not go through" };
}

/**
 * The server's known reasons (crates/server/src/peers.rs), in words of this
 * page: the pattern each is told by, and the key it is said with. The ones a
 * machine adds its name to come as "host: …" or "host cannot be reached: …".
 */
const PAIR_REASONS: [RegExp, string][] = [
  [
    /something at its address answered 5\d\d/i,
    "Something answered at this address with a server error, as a proxy does while Tendly is not running behind it. Start Tendly there, then check again.",
  ],
  [/invite is not valid/i, "The invite may have expired or been used. Make a new one on the other machine."],
  [/no invite code in it/i, "The link has no invite code in it. Copy the whole link again."],
  [/from different invites/i, "The link and the code are from different invites. Use the ones made together."],
  [/not an invite code/i, "An invite code has only letters and digits. Check that all of it was copied."],
  [/not a link to Tendly/i, "This is not a Tendly address. It looks like http://192.168.0.5:28789."],
  [/Give the other machine's address/i, "Enter the other machine's address or invite link."],
  [/invite is from this machine/i, "This invite was made on this machine. Use it on the other one."],
  [/That is this machine/i, "This is this machine's own address."],
  [/paired already/i, "That machine is paired already. To pair again, remove it first."],
  [
    /could not reach this one back/i,
    "The other machine could not reach this one back. Turn on Remote access here first.",
  ],
  [
    /different versions? of Tendly/i,
    "The two machines run different versions of Tendly. Update both, then pair again.",
  ],
  [/answer was not readable/i, "Its answer could not be read. Update Tendly on both machines, then try again."],
  [
    /not signed in to the same Tailscale account/i,
    "The two machines use different Tailscale accounts, so an invite is needed.",
  ],
  [/no longer recognises this machine/i, "It no longer knows this machine. Remove it here and pair again."],
  [
    /did not answer in time/i,
    "It did not answer in time. Check that it is on, and that this machine can reach that network.",
  ],
  [
    /tailnet name is unknown to this machine/i,
    "This machine does not know its tailnet name. Start Tailscale here, signed in to the same tailnet, then try again.",
  ],
  [
    /name could not be found/i,
    "Its name could not be found. Check the address, and that this machine can reach that network.",
  ],
  [
    /Tendly is running there with Remote access on/i,
    "Nothing answered at this address. Check that Tendly is running there with Remote access on.",
  ],
  [
    /nothing answered at its address/i,
    "Nothing answered at this address. Check that Tendly is running there and can be reached from this network.",
  ],
  [
    /is that Tendly, and up to date/i,
    "Something answered, but not as Tendly does. Check the address, and update Tendly there.",
  ],
];
/** Why a pairing failed, as a key to translate; the server's own words when they are not known here. */
export const pairReason = (message: string): string =>
  PAIR_REASONS.find(([pattern]) => pattern.test(message))?.[1] ?? message;
