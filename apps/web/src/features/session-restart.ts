import { json, request, sessionPath } from "./api";

/**
 * Restarting a chat session on its endpoint's current configuration
 * (`/api/sessions/{id}/restart`, conversations/restart.rs). A running client
 * keeps the environment and context window it was launched with; the server
 * says what a restart would change, and the session header offers one.
 */
export interface RestartStatus {
  running: boolean;
  /** Mid-turn or waiting on an approval: a restart waits for the turn. */
  busy: boolean;
  /** A restart is waiting for the current turn to end. */
  pending: boolean;
  /** The conversation can be continued by a restarted client. */
  supported: boolean;
  /** Why it cannot, when it cannot. */
  reason?: string | null;
  /** What differs from what the client runs: `environment`, `context_window`, `proxy`, `endpoint`. */
  changes: string[];
}

export interface RestartResult {
  restart: "done" | "queued";
  changes?: string[];
  message?: string;
}

export function parseRestartStatus(value: unknown): RestartStatus | undefined {
  if (!value || typeof value !== "object") return undefined;
  const v = value as Record<string, unknown>;
  if (
    typeof v.running !== "boolean" ||
    typeof v.busy !== "boolean" ||
    typeof v.pending !== "boolean" ||
    typeof v.supported !== "boolean" ||
    !Array.isArray(v.changes) ||
    !v.changes.every(change => typeof change === "string")
  )
    return undefined;
  return {
    running: v.running,
    busy: v.busy,
    pending: v.pending,
    supported: v.supported,
    reason: typeof v.reason === "string" ? v.reason : null,
    changes: v.changes as string[],
  };
}

/** The application copy naming each change, translated by the caller. */
export const RESTART_CHANGE_LABELS: Readonly<Record<string, string>> = {
  environment: "environment variables",
  context_window: "context window",
  proxy: "proxy",
  endpoint: "endpoint address or key",
};

export function restartChangeLabels(changes: readonly string[]): string[] {
  return changes.map(change => RESTART_CHANGE_LABELS[change] ?? change.replace(/_/g, " "));
}

/**
 * What the session header shows: a restart waiting for its turn, the
 * endpoint's configuration having changed since the client started, or
 * nothing. A stopped session is not nagged: its next start is offered from
 * the menu, and only a running client is behind on the configuration.
 */
export function restartBanner(status: RestartStatus | undefined): "pending" | "changed" | undefined {
  if (!status) return undefined;
  if (status.pending) return "pending";
  if (status.running && status.supported && status.changes.length > 0) return "changed";
  return undefined;
}

/** Whether the menu offers a restart: a chat session a new client can continue. */
export function restartOffered(status: RestartStatus | undefined): boolean {
  return !!status?.supported && !status.pending;
}

/**
 * Whether a conversation event can change the restart status: the client's
 * life, a restart, and every turn event. A turn starting counts as well as
 * one ending, since `busy` (and so "restart after this turn") flips on both.
 */
export function movesRestartStatus(message: { type?: unknown }): boolean {
  return message.type === "restarted" || message.type === "ready" || message.type === "exit" || message.type === "turn";
}

export async function loadRestartStatus(id: string): Promise<RestartStatus | undefined> {
  return parseRestartStatus(await request<unknown>(`${sessionPath(id)}/restart`));
}

export function requestRestart(id: string, immediate = false): Promise<RestartResult> {
  return request<RestartResult>(`${sessionPath(id)}/restart`, json("POST", { immediate }));
}

export async function cancelRestart(id: string): Promise<RestartStatus | undefined> {
  return parseRestartStatus(await request<unknown>(`${sessionPath(id)}/restart`, { method: "DELETE" }));
}
