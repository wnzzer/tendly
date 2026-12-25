import { processLimitText } from "./process-limit";

type Translate = (key: string, values?: Record<string, string>) => string;

/** The server's refusal of an endpoint, which names it and why. */
const ENDPOINT_REFUSED =
  "Endpoint {endpoint} cannot be used: {reason}. Choose another endpoint, or fix it in Settings → Endpoint profiles.";
const REFUSED =
  /^Endpoint (.+?) cannot be used: (.+)\. Choose another endpoint, or fix it in Settings → Endpoint profiles\.$/;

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
