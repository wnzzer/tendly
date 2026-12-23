type Translate = (key: string) => string;

/** The part after the server's own "…：" is what a client said, so it is looked up on its own. */
function line(text: string, t: Translate): string {
  const known = t(text.trim());
  if (known !== text.trim()) return known;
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
