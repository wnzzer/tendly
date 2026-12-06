/**
 * The directories Tendly found but does not manage, as the preferences list
 * them. The server names paths only, with no sizes, so nothing here is ranked
 * by size: directories that share a parent (the leftovers under the temp
 * directory, dozens at a time) fold into one entry that names the parent and
 * counts them, and a directory alone in its parent stays a line of its own.
 */
export interface UnmanagedEntry {
  /** The directory itself, or the parent its `names` are in. */
  path: string;
  /** The directories folded into this entry, by name; empty for one directory. */
  names: string[];
}

/** How many entries show before the rest are asked for. */
export const UNMANAGED_SHOWN = 5;

function split(path: string): [parent: string, name: string] {
  const end = path.replace(/[\\/]+$/, "");
  const cut = Math.max(end.lastIndexOf("/"), end.lastIndexOf("\\"));
  return cut < 0 ? ["", end] : [end.slice(0, cut + 1), end.slice(cut + 1)];
}

/** Entries in the order the server listed them, a folded one where its first directory was. */
export function groupUnmanaged(paths: readonly string[]): UnmanagedEntry[] {
  const siblings = new Map<string, string[]>();
  for (const path of paths) {
    const [parent, name] = split(path);
    siblings.set(parent, [...(siblings.get(parent) ?? []), name]);
  }
  const entries: UnmanagedEntry[] = [];
  const folded = new Set<string>();
  for (const path of paths) {
    const [parent] = split(path);
    const names = siblings.get(parent) ?? [];
    if (!parent || names.length < 2) entries.push({ path, names: [] });
    else if (!folded.has(parent)) {
      folded.add(parent);
      entries.push({ path: parent, names });
    }
  }
  return entries;
}
