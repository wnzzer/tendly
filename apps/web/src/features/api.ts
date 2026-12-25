import { useI18n } from "../i18n";
import { processLimitText } from "./process-limit";

export class ApiError extends Error {
  readonly status: number;
  constructor(message: string, status: number) {
    super(message);
    this.name = "ApiError";
    this.status = status;
  }
}

export class ApiConnectionError extends ApiError {
  readonly outcomeUnknown: boolean;
  constructor(method: string) {
    const outcomeUnknown = !["GET", "HEAD", "OPTIONS"].includes(method.toUpperCase());
    super(
      useI18n().t(
        outcomeUnknown
          ? "Connection was lost while sending the request. It may have reached the server; refresh its state before retrying."
          : "Cannot reach Tendly from this page. Check that this page's service is running and the address is correct, then retry.",
      ),
      0,
    );
    this.name = "ApiConnectionError";
    this.outcomeUnknown = outcomeUnknown;
  }
}
function aborted(cause: unknown, signal?: AbortSignal | null) {
  return signal?.aborted || (cause instanceof Error && cause.name === "AbortError");
}

/**
 * Sessions, workspaces and endpoints of paired machines, as a tab here came to
 * know them. Their ids are UUIDs, so one is on one machine; what is not in
 * here is this machine's, and goes where it always went.
 */
const remote = new Map<string, string>();
export function rememberRemote(machine: string, ids: readonly string[]) {
  for (const id of ids) remote.set(id, machine);
}
const OWNED = /^\/(?:sessions|workspaces|endpoint-profiles)\/([^/?#]+)/;
/** An API path, by way of the machine it belongs to. */
export function routed(path: string): string {
  const machine = remote.get(path.match(OWNED)?.[1] ?? "");
  return machine ? `/machines/${encodeURIComponent(machine)}${path}` : path;
}
/** Whether a session is on a paired machine, whose Tendly may be of another version than this page. */
export const onAnotherMachine = (sessionId: string) => remote.has(sessionId);
/** The same, for an address a socket, image or upload uses directly. */
export const routedUrl = (url: string) => (url.startsWith("/api/") ? `/api${routed(url.slice(4))}` : url);
/** A path that names no session, sent to the machine a session is on. */
export function onMachineOf(sessionId: string, path: string): string {
  const machine = remote.get(sessionId);
  return machine ? `/machines/${encodeURIComponent(machine)}${path}` : path;
}

/**
 * Refusals any page can meet, said in the page's own language. Everything else
 * keeps the server's words, which some callers read.
 */
const REFUSALS = [
  "What would be deleted has changed, so nothing was deleted. Look again and confirm.",
  "This worktree is being cleaned up. Try again in a moment.",
  "This worktree changed since it was shown. Check it again before deleting it.",
  "Not deleted: {path} is another Git checkout inside this worktree, or cannot be read. Move or remove it first.",
  "Its worktree has changes Git was told to hide.",
  "Its worktree has files Git ignores: {path}",
  "Not deleted: {path} in this worktree is the directory of a workspace in Tendly.",
];
export function refusal(message: string): string {
  const limit = processLimitText(message, useI18n().t);
  if (limit) return limit;
  for (const known of REFUSALS) {
    const [start = "", end] = known.split("{path}");
    if (end === undefined ? message === known : message.startsWith(start) && message.endsWith(end))
      return useI18n().t(
        known,
        end === undefined ? undefined : { path: message.slice(start.length, message.length - end.length) },
      );
  }
  return message;
}

/** Same-origin transport; Vite proxies /api during local development. */
export async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
  const method = init.method ?? "GET";
  // `request` adds the prefix itself: `/api/...` here would go to `/api/api/...`,
  // a 404 that callers tend to swallow. Fail loudly instead.
  if (path === "/api" || path.startsWith("/api/"))
    throw new Error(`request() takes a path without the /api prefix, got ${path}`);
  let response: Response;
  try {
    response = await fetch(`/api${routed(path)}`, {
      ...init,
      headers: {
        "X-Tendly-Client": "web",
        ...(init.body ? { "Content-Type": "application/json" } : {}),
        ...init.headers,
      },
    });
  } catch (cause) {
    if (aborted(cause, init.signal)) throw cause;
    // Never automatically replay a mutation: it may already have committed.
    throw new ApiConnectionError(method);
  }
  if (!response.ok) {
    let message = `Request failed (${response.status})`;
    try {
      const raw = await response.text();
      try {
        const body = JSON.parse(raw);
        message = body.error ?? body.message ?? message;
      } catch {
        if (raw.length < 1000 && !raw.startsWith("<!")) message = raw || message;
      }
    } catch {
      /* Retain the HTTP error when a response body is unavailable. */
    }
    throw new ApiError(refusal(String(message)), response.status);
  }
  if (response.status === 204) return undefined as T;
  try {
    return (await response.json()) as T;
  } catch (cause) {
    if (aborted(cause, init.signal)) throw cause;
    if (cause instanceof TypeError) throw new ApiConnectionError(method);
    throw new ApiError(
      useI18n().t(
        "The backend returned an unreadable response. Check that the page and backend belong to the same Tendly instance.",
      ),
      response.status,
    );
  }
}

export const json = (method: string, value?: unknown): RequestInit => ({
  method,
  ...(value === undefined ? {} : { body: JSON.stringify(value) }),
});
export const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error));
export const workspacePath = (id: string) => `/workspaces/${encodeURIComponent(id)}`;
export const sessionPath = (id: string) => `/sessions/${encodeURIComponent(id)}`;
/** A workspace URL in one of its checkouts: without one, the workspace directory; with one, the worktree a session works in. */
export const inCheckout = (url: string, checkout?: string | null) =>
  checkout ? `${url}${url.includes("?") ? "&" : "?"}checkout=${encodeURIComponent(checkout)}` : url;
export const assetUrl = (id: string, path: string, checkout?: string | null) =>
  inCheckout(`/api${routed(workspacePath(id))}/asset?path=${encodeURIComponent(path)}`, checkout);
export { providerLabel } from "./clients";
export const formatBytes = (bytes: number) =>
  bytes < 1024
    ? `${bytes} B`
    : bytes < 1024 ** 2
      ? `${(bytes / 1024).toFixed(1)} KB`
      : `${(bytes / 1024 ** 2).toFixed(1)} MB`;
