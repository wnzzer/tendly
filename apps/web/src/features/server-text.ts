import { processLimitText } from "./process-limit";

type Translate = (key: string, values?: Record<string, string>) => string;

/** The server's refusal of an endpoint, which names it and why. */
const ENDPOINT_REFUSED =
  "Endpoint {endpoint} cannot be used: {reason}. Choose another endpoint, or fix it in Settings → Endpoint profiles.";
const REFUSED =
  /^Endpoint (.+?) cannot be used: (.+)\. Choose another endpoint, or fix it in Settings → Endpoint profiles\.$/;

/** Other fixed sentences of the server with a machine's name, or what that said, inside. */
const NAMED: readonly (readonly [RegExp, string])[] = [
  [
    /^This worktree belongs to a ticket from (?<machine>.+), which has not taken the result yet\. Cancel the ticket there, or unpair that machine in Settings → Machines; then this can be cleaned up\.$/,
    "This worktree belongs to a ticket from {machine}, which has not taken the result yet. Cancel the ticket there, or unpair that machine in Settings → Machines; then this can be cleaned up.",
  ],
  [
    /^This branch belongs to a ticket from (?<machine>.+), which has not taken the result yet\. Cancel the ticket there, or unpair that machine in Settings → Machines; then this can be cleaned up\.$/,
    "This branch belongs to a ticket from {machine}, which has not taken the result yet. Cancel the ticket there, or unpair that machine in Settings → Machines; then this can be cleaned up.",
  ],
  [
    /^Contact with (?<machine>.+) is lost, so the run there cannot be gone on with\. Restart the ticket, or cancel it\.$/,
    "Contact with {machine} is lost, so the run there cannot be gone on with. Restart the ticket, or cancel it.",
  ],
  [
    /^(?<machine>.+?): (?<why>.*) Put that right first, or restart the ticket elsewhere\.$/,
    "{machine}: {why} Put that right first, or restart the ticket elsewhere.",
  ],
  [/^The ticket's run on (?<machine>.+) is not going on now\.$/, "The ticket's run on {machine} is not going on now."],
  [
    /^The worker's session was deleted on (?<machine>.+), so there is nothing to go on with\. Restart the ticket, or cancel it\.$/,
    "The worker's session was deleted on {machine}, so there is nothing to go on with. Restart the ticket, or cancel it.",
  ],
];

/** The part after the server's own "…：" is what a client said, so it is looked up on its own. */
function line(text: string, t: Translate): string {
  const known = t(text.trim());
  if (known !== text.trim()) return known;
  const limit = processLimitText(text, t);
  if (limit) return limit;
  const refused = REFUSED.exec(text.trim());
  if (refused && t(ENDPOINT_REFUSED) !== ENDPOINT_REFUSED)
    return t(ENDPOINT_REFUSED)
      .replace("{endpoint}", () => refused[1]!)
      .replace("{reason}", () => line(refused[2]!, t));
  for (const [pattern, key] of NAMED) {
    const named = pattern.exec(text.trim())?.groups;
    if (named && t(key) !== key)
      return t(key).replace(/\{(\w+)\}/g, (_, name: string) =>
        name === "why" ? line(named[name]!, t) : (named[name] ?? ""),
      );
  }
  const at = text.indexOf("：");
  return at < 0 ? text : text.slice(0, at + 1) + line(text.slice(at + 1).trim(), t);
}

/**
 * What the server says about a ticket or an endpoint. It writes fixed sentences
 * in English and passes on what clients print: a known sentence is shown in the
 * page's language, anything else exactly as written. Only for the server's
 * words; a worker's report or question is never looked up.
 */
export function serverText(source: string | null | undefined, t: Translate): string {
  if (!source) return "";
  const whole = t(source);
  if (whole !== source) return whole;
  return source
    .split("\n")
    .map(entry => line(entry, t))
    .join("\n");
}

/** Too long to show whole under a ticket's title, so it folds after its first lines. */
export const isLongText = (text: string) => text.length > 320 || text.split("\n").length > 5;
