type Translate = (key: string) => string;

/** Stands in for an error whose words this page has no translation for. */
export const UNKNOWN_ERROR = "The client or endpoint reported an error; see the original message";

const HAN = /[\u3400-\u9fff]/;
/** A sentence in English, not a name, a model ID or a path on its own. */
const isEnglish = (text: string) => !HAN.test(text) && /[A-Za-z]{2,}\S*\s+\S*[A-Za-z]/.test(text);

/** The server's refusal of an endpoint, which names it and why. */
const ENDPOINT_REFUSED =
  "Endpoint {endpoint} cannot be used: {reason}. Choose another endpoint, or fix it in Settings → Endpoint profiles.";
const REFUSED =
  /^Endpoint (.+?) cannot be used: (.+)\. Choose another endpoint, or fix it in Settings → Endpoint profiles\.$/;

/** The part after the server's own "…：" is what a client said, so it is looked up on its own. */
function line(text: string, t: Translate): { text: string; unknown: boolean } {
  const known = t(text);
  if (known !== text) return { text: known, unknown: false };
  const refused = REFUSED.exec(text);
  if (refused && t(ENDPOINT_REFUSED) !== ENDPOINT_REFUSED) {
    const reason = line(refused[2]!, t);
    const said = t(ENDPOINT_REFUSED)
      .replace("{endpoint}", () => refused[1]!)
      .replace("{reason}", () => reason.text);
    return { text: said, unknown: reason.unknown };
  }
  const at = text.indexOf("：");
  if (at >= 0) {
    const said = line(text.slice(at + 1).trim(), t);
    return { text: text.slice(0, at + 1) + said.text, unknown: said.unknown };
  }
  // In English there is nothing to translate into, so the original stands.
  if (isEnglish(text) && t(UNKNOWN_ERROR) !== UNKNOWN_ERROR) return { text: t(UNKNOWN_ERROR), unknown: true };
  return { text, unknown: false };
}

/**
 * What the server says about a ticket or an endpoint, in the page's language.
 * It writes fixed sentences in English and passes on what clients print. A
 * known sentence is translated; an unknown one becomes a short summary, with
 * `original` for a tooltip or the details. Only for the server's words: a
 * worker's report or question is shown as written.
 */
export function serverText(source: string | null | undefined, t: Translate): { text: string; original?: string } {
  if (!source) return { text: "" };
  const whole = t(source);
  if (whole !== source) return { text: whole };
  const lines = source
    .split("\n")
    .filter(entry => entry.trim())
    .map(entry => line(entry.trim(), t));
  const text = [...new Set(lines.map(entry => entry.text))].join("\n");
  return lines.some(entry => entry.unknown) ? { text, original: source } : { text };
}
/** The same for a tooltip, which has room for the original too. */
export function serverTip(source: string | null | undefined, t: Translate): string {
  const { text, original } = serverText(source, t);
  return [text, original].filter(Boolean).join("\n");
}
