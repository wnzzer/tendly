/** What a failed turn says about itself, and whether asking again is safe. */
import type { ChatItem } from "./chat-model";

function lastIndex(items: readonly ChatItem[], match: (item: ChatItem) => boolean): number {
  let at = items.length - 1;
  while (at >= 0 && !match(items[at])) at--;
  return at;
}

/**
 * How the clients say that the model endpoint refused a turn. Each opens the
 * message, or the client's words quoted in it: a status in anything else, such
 * as an MCP server's or a model list's, is not the endpoint's answer.
 */
const ENDPOINT_ERRORS = [
  // The SDKs' own errors, which Pi passes on: a status, then the answer or its reason.
  /^([45]\d\d):? (?=[{["\p{Lu}\p{Lo}]|\1 |status code\b)/u,
  /^(?:(?:Azure )?OpenAI |Anthropic |Mistral |Google )?API error \(([45]\d\d)\)/i,
  /^(?:.*\bsaid: )?API Error:? Request rejected \(([45]\d\d)\)/i,
  /^Claude Code could not complete the turn \(HTTP ([45]\d\d)\)/,
  /^(?:.*\bsaid: )?(?:Failed to authenticate\. )?API Error:? ([45]\d\d)\b/i,
  /^Antigravity refused: [^:]*\bHTTP ([45]\d\d)\)/,
  /^(?:request failed:? )?HTTP(?: status)? ([45]\d\d)\b/i,
  /^(?:stream error: |exceeded retry limit, last )?(?:unexpected )?status(?: code)?:? ([45]\d\d)\b/i,
];

/** The HTTP status the model endpoint answered with, when the client's error is about that. */
export function endpointStatus(text: string): string | undefined {
  for (const said of ENDPOINT_ERRORS) {
    const status = said.exec(text.trim())?.[1];
    if (status) return status;
  }
  return undefined;
}

/** How a key starts, whatever its length; other secrets are told by a long run of letters and digits mixed. */
const KEY_START = /^(?:(?:sk|pk|rk|ak|xox[a-z]|gh[a-z]|glpat|github_pat)[-_]|AIza|eyJ)/;
/** What an endpoint quotes back of a key, whole or in part, hidden. Model names and request ids stay. */
function hideKeys(text: string): string {
  return text.replace(/[\w*+/=.~…-]{6,}(?<![.…])/g, word =>
    KEY_START.test(word) ||
    word.includes("***") ||
    word.split(/[^A-Za-z0-9]+/).some(run => run.length >= 16 && /\d/.test(run) && /[A-Za-z]/.test(run))
      ? "[redacted]"
      : word,
  );
}

const MAX_REASON = 160;
/**
 * Why the endpoint refused, in its own words: for a 4xx, where the request, the
 * key or the model is at fault and the number alone does not say which.
 */
export function endpointReason(text: string): string | undefined {
  const status = endpointStatus(text);
  if (!status?.startsWith("4")) return undefined;
  // What follows the last time the status is given is the endpoint's; before it, the client's.
  const given = [
    ...text.matchAll(
      /^\s*[45]\d\d\b|\b(?:HTTP|API Error:?|status(?: code)?:?) [45]\d\d\b|\bAPI Error:? (?:Request rejected )?\([45]\d\d\)/gi,
    ),
  ].at(-1);
  // An SDK's error may give it once more.
  const rest = given
    ? text.slice(given.index + given[0].length).replace(/^[\s:]*(?:[45]\d\d\b)?\s*(?:status code \(no body\))?/, "")
    : "";
  // A long answer is cut, perhaps inside its message.
  const quoted = /"message"\s*:\s*("(?:[^"\\]|\\.)*(?:"|$))/.exec(rest)?.[1];
  let reason = rest;
  if (quoted) {
    try {
      reason = JSON.parse(quoted) as string;
    } catch {
      reason = quoted.slice(1);
    }
  } else if (/^\W*[{[]/.test(rest)) return undefined;
  const line = hideKeys(
    reason
      .replace(/^[\s).:,·–—-]+/, "")
      .split("\n")[0]!
      .replace(/, (?:url|request id): .*$/i, "")
      .trim(),
  );
  if (!/\p{L}/u.test(line)) return undefined;
  const chars = Array.from(line);
  return chars.length > MAX_REASON ? `${chars.slice(0, MAX_REASON - 1).join("")}…` : line;
}

/** The error the conversation ends on: only that one still has something to do about it. */
export function lastFailure(items: readonly ChatItem[], turn: string): string | undefined {
  if (turn === "running") return undefined;
  const at = lastIndex(items, item => item.type === "error");
  return at >= 0 && !items.slice(at + 1).some(item => item.type === "message" || item.type === "tool")
    ? items[at].id
    : undefined;
}

/**
 * The message to send again after a failed turn, whose own error is `failed`
 * (conversationView's `turnError`): an error said after a turn that completed,
 * such as a refused model change, leaves nothing to send. Only when nothing was
 * done in that turn: a tool that ran, or was asked about, could otherwise run
 * twice. A turn steered midway, or opened with several messages, was more than
 * one message, so it is not offered either.
 */
export function retryMessage(items: readonly ChatItem[], turn: string, failed: string | undefined): string | undefined {
  if (turn === "running" || !failed) return undefined;
  const at = lastIndex(items, item => item.type === "message" && item.role === "user");
  const asked = items[at];
  if (asked?.type !== "message" || asked.steered || !asked.text.trim()) return undefined;
  const after = items.slice(at + 1);
  const error = after.findIndex(item => item.id === failed);
  // An answer after it: the conversation went on without this message.
  if (error < 0 || after.slice(error).some(item => item.type === "message")) return undefined;
  return after.some(item => item.type === "tool" || item.type === "approval") ? undefined : asked.text;
}
