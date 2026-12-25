import { ref } from "vue";
import { json, request } from "./api";
import type { BackendHealth } from "./backend-capabilities";

/** One version's release notes, newest first. */
export interface ReleaseNote {
  version: string;
  body: string;
}

/** GET/POST /api/update (crates/server/src/update.rs). */
export interface UpdateStatus {
  current: string;
  latest: string | null;
  available: boolean;
  /** Put on disk by an update, waiting for a restart. */
  installed: string | null;
  /** "manual" is a source build, which Tendly does not update. */
  method: "npm" | "file" | "manual";
  writable: boolean;
  command: string;
  restart: "daemon" | "supervisor" | "manual";
  running_sessions: number;
  /** Of those, ticket workers. Absent from a server older than the header hint. */
  running_workers?: number;
  check_error: string | null;
  /**
   * A newer release the official npm registry has and the configured one (a
   * lagging mirror) does not show yet. Absent from an older server.
   */
  mirror_behind?: string | null;
  /** Installs `mirror_behind` by hand from the official registry. */
  official_command?: string | null;
  /** The package registry updates and clients come from. */
  registry?: string;
  /** The one chosen here, rather than taken from the server's npm settings. */
  registry_choice?: string | null;
  /** Named by the server's environment, so it cannot be chosen here. */
  registry_fixed?: boolean;
  /** Release notes from `current` (exclusive) up to the target version, newest first. */
  release_notes?: ReleaseNote[];
}

/** Non-empty release notes ready to show, preserving newest-first order. */
export function visibleReleaseNotes(status: Pick<UpdateStatus, "release_notes"> | undefined): ReleaseNote[] {
  return (status?.release_notes ?? [])
    .map(entry => ({ version: entry.version.trim(), body: entry.body.trim() }))
    .filter(entry => entry.version && entry.body);
}

/**
 * The one thing the panel should offer. Ordered by what a person can act on:
 * a waiting restart beats a newer release, and an install the server cannot
 * touch is shown as a command before any version comparison.
 */
export type UpdateStage =
  "restart" | "manual" | "needs-permission" | "check-failed" | "available" | "mirror-behind" | "current";
export function updateStage(status: UpdateStatus): UpdateStage {
  if (status.installed) return "restart";
  if (status.method === "manual") return "manual";
  if (status.check_error) return "check-failed";
  if (!status.available) return status.mirror_behind ? "mirror-behind" : "current";
  return status.writable ? "available" : "needs-permission";
}

/**
 * What the top bar shows, if anything. It stays for as long as there is
 * something to do -- a newer release, or one installed and waiting for a
 * restart -- and is gone once the server runs the newest version. There is no
 * dismissing it: it costs one small icon, and only finishing the update
 * clears it. A release the user's npm mirror has not synced yet counts too:
 * it is the one case where "nothing to do" would be wrong. A failed check or an install that cannot update itself shows
 * nothing here; Settings → Updates explains those.
 */
export type UpdateHint = "restart" | "available" | "needs-permission" | "mirror-behind";
export function updateHint(status: UpdateStatus | undefined): UpdateHint | undefined {
  if (!status) return undefined;
  const stage = updateStage(status);
  return stage === "restart" || stage === "available" || stage === "needs-permission" || stage === "mirror-behind"
    ? stage
    : undefined;
}

/** The release page for a version, where its notes are. */
export const releaseNotesUrl = (version: string) =>
  `https://github.com/wnzzer/tendly/releases/tag/v${encodeURIComponent(version)}`;

/**
 * The last status any part of the page read, shared so the top bar and
 * Settings → Updates agree: installing from either turns both into "restart".
 */
export const sharedUpdate = ref<UpdateStatus>();

/** How often the top bar asks again; the server caches the registry answer for 10 minutes. */
export const UPDATE_POLL_MS = 30 * 60_000;

function shared(status: UpdateStatus) {
  sharedUpdate.value = status;
  return status;
}
export const readUpdate = (refresh = false) =>
  request<UpdateStatus>(`/update${refresh ? "?refresh=true" : ""}`).then(shared);
/** `official`: install the release the configured registry lacks, from registry.npmjs.org. */
export const installUpdate = (official = false) =>
  request<UpdateStatus>(`/update${official ? "?official=true" : ""}`, json("POST")).then(shared);
/** `null` goes back to the registry the server's npm settings name. */
export const chooseRegistry = (url: string | null) =>
  request<UpdateStatus>("/update/registry", json("PUT", { url })).then(shared);
export const restartForUpdate = () => request<{ restart: UpdateStatus["restart"] }>("/update/restart", json("POST"));

/**
 * Wait for the gateway to come back running `version`.
 *
 * Unanswered checks are the restart itself and say nothing. An answer from the
 * old version is the old process not yet gone, which a daemon restart shows
 * for a moment. Only the new version ends the wait; anything else until the
 * deadline is a restart that did not happen.
 */
export async function waitForVersion(
  version: string,
  health: () => Promise<BackendHealth>,
  {
    timeoutMs = 90_000,
    intervalMs = 1_000,
    sleep = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms)),
    now = () => Date.now(),
  } = {},
): Promise<boolean> {
  const deadline = now() + timeoutMs;
  while (now() < deadline) {
    await sleep(intervalMs);
    try {
      if ((await health()).version === version) return true;
    } catch {
      /* Down while restarting. */
    }
  }
  return false;
}
