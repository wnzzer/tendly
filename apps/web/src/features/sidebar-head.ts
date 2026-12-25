/**
 * What stood above the sidebar's workspaces when it was last seen: the search
 * field, and how many super agents had a row. The next cold start holds that
 * room from its first frame, so the workspaces do not move down as each answer
 * arrives. Only a count and a yes or no are kept.
 */
export interface SidebarHead {
  /** Rows under the super agent's entry. */
  agents: number;
  /** The search field, which a page without workspaces does not have. */
  search: boolean;
}
const KEY = "tendly:sidebar-head";
/** More than this is not a remembered layout but a damaged one. */
const MOST = 50;

/** `undefined`: never seen in this browser, so there is nothing to go by. */
export function readSidebarHead(storage?: Pick<Storage, "getItem">): SidebarHead | undefined {
  try {
    const saved = JSON.parse(storage?.getItem(KEY) ?? "null") as Partial<SidebarHead> | null;
    if (!saved || typeof saved.search !== "boolean") return undefined;
    const { agents, search } = saved;
    return Number.isInteger(agents) && agents! >= 0 && agents! <= MOST ? { agents: agents!, search } : undefined;
  } catch {
    return undefined;
  }
}
export function saveSidebarHead(head: SidebarHead, storage?: Pick<Storage, "setItem">) {
  try {
    storage?.setItem(KEY, JSON.stringify(head));
  } catch {
    /* The next start waits for the answers instead. */
  }
}
