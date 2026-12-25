import { ApiConnectionError, ApiError, errorMessage } from "./api";
import { useI18n } from "../i18n";

/** What a failed action says: a sentence for the person, and the words it came with. */
export interface Explained {
  text: string;
  original: string;
}

const statusOf = (cause: unknown) => (cause instanceof ApiError ? cause.status : undefined);
/** Lines a Git remote wrote are about its machine, not about the one Tendly runs on. */
const said = (cause: unknown) =>
  errorMessage(cause)
    .split("\n")
    .filter(line => !/^\s*remote:/i.test(line))
    .join("\n");

const SIGNED_OUT = "You are signed out. Sign in to Tendly in another tab, then try again here.";
const REMOTE_REFUSED =
  "The remote refused access. Check the SSH key or token Git uses on the machine Tendly runs on, and what that account may do there.";
const REMOTE_UNREACHABLE =
  "The machine Tendly runs on could not reach the remote. Check its network and the remote's address, then try again.";
const DISK_FULL = "The disk is full on the machine Tendly runs on. Free some space there, then try again.";
const NOT_PERMITTED =
  "The machine Tendly runs on does not permit it. Check the permissions of the file or folder, then try again.";
const REFUSED = "Tendly does not allow this. The original message says what was refused.";

/** The causes that are told for certain, by the words they come with; the first that fits is said. */
const KNOWN: [RegExp, string][] = [
  [/Tailscale is "/, "Tailscale is not connected on this machine. Connect it, then look again."],
  [
    /failed to connect to local tailscale|is tailscaled running|tailscaled not running/i,
    "Tailscale is not running on this machine. Start it, then look again.",
  ],
  [/was not found\. Set TENDLY_TAILSCALE_BIN/, "Tailscale was not found on this machine. Install it, then look again."],
  [
    /Permission denied \([^)]*(?:publickey|password)|Authentication failed for|could not read (?:Username|Password) for|returned error: 40[13]\b/i,
    REMOTE_REFUSED,
  ],
  [
    /Could not resolve host|(?:Failed|Couldn't|Could not) (?:to )?connect to |connect to host \S+ port \d+|Network is unreachable|No route to host/i,
    REMOTE_UNREACHABLE,
  ],
  [/no space left on device|disk (?:is )?full|not enough space on the disk|\bENOSPC\b/i, DISK_FULL],
  [/permission denied|operation not permitted|access is denied|\bE(?:ACCES|PERM)\b/i, NOT_PERMITTED],
];

const timedOut = (cause: unknown) =>
  (cause instanceof Error && cause.name === "TimeoutError") ||
  [408, 504].includes(statusOf(cause) ?? 0) ||
  /\btimed out\b|did not answer in time/i.test(said(cause));

/**
 * Why `action` ("save README.md", already in the page's language) did not work.
 * A cause that is known comes with what to do next; any other only says what
 * was not done, and nothing is guessed. `reads`: the action changes nothing, so
 * an answer that never came leaves nothing in doubt.
 */
export function explainError(action: string, cause: unknown, { reads = false } = {}): Explained {
  const { t } = useI18n();
  const original = errorMessage(cause);
  const failed = (next?: string) => ({
    text: next ? t("Could not {action}. {next}", { action, next: t(next) }) : t("Could not {action}.", { action }),
    original,
  });
  // Sent, but not answered: it may have been done all the same.
  const unsure = (next: string) => ({
    text: t("Could not confirm whether this worked: {action}. {next}", { action, next: t(next) }),
    original,
  });
  if (cause instanceof ApiConnectionError)
    return cause.outcomeUnknown && !reads
      ? unsure("The connection to Tendly was lost. Once it is back, check how things stand before trying again.")
      : failed("Tendly cannot be reached. Check the network and that Tendly is running, then try again.");
  if (statusOf(cause) === 401) return failed(SIGNED_OUT);
  const text = said(cause);
  const known = KNOWN.find(([pattern]) => pattern.test(text));
  if (known) return failed(known[1]);
  if (timedOut(cause))
    return reads
      ? failed("It took too long to answer. Try again in a moment.")
      : unsure("It took too long to answer. Check how things stand before trying again.");
  if (statusOf(cause) === 403) return failed(REFUSED);
  return failed();
}
