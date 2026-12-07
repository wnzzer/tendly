/**
 * Context windows the user set, by model (server model_limits.rs), and the
 * drafts a form holds before saving them. Keys are model IDs lowercased, as
 * the server keeps them.
 */
export type Limits = Record<string, number>;

export const FEWEST_TOKENS = 1_000,
  MOST_TOKENS = 100_000_000;

/** A window known for a model the user set none for: what the endpoint reported, or the published one. Shown, never applied. */
export interface KnownWindow {
  tokens: number;
  source: "endpoint" | "published";
}

export function limitKey(model: string): string {
  return model.trim().toLowerCase();
}

/** A typed window as a number: separators allowed, empty for none. */
export function windowValue(text: string): number | undefined {
  const plain = text.replace(/[,_\s]/g, "");
  return plain ? Number(plain) : undefined;
}

export function validWindow(text: string): boolean {
  const value = windowValue(text);
  return value === undefined || (Number.isInteger(value) && value >= FEWEST_TOKENS && value <= MOST_TOKENS);
}

/** The saved limits with the drafts applied, or undefined when nothing changes. */
export function nextLimits(saved: Limits, drafts: Record<string, string>): Limits | undefined {
  const next = { ...saved };
  for (const [model, text] of Object.entries(drafts)) {
    const value = windowValue(text);
    if (value === undefined) delete next[model];
    else next[model] = value;
  }
  const keys = new Set([...Object.keys(saved), ...Object.keys(next)]);
  return [...keys].some(key => saved[key] !== next[key]) ? next : undefined;
}

/** Where a window in force comes from (server model_limits.rs `Sourced`), and the client's own figure. */
export type WindowSource =
  "endpoint" | "model" | "environment" | "host_settings" | "published" | "catalog" | "client" | "yours";

export interface SourcedWindow {
  tokens: number;
  source: WindowSource;
}

/** The smallest of the windows known, with where it came from; undefined when none is. */
export function smallestWindow(
  candidates: readonly { tokens?: number | null; source: WindowSource }[],
): SourcedWindow | undefined {
  let best: SourcedWindow | undefined;
  for (const { tokens, source } of candidates)
    if (typeof tokens === "number" && Number.isFinite(tokens) && tokens > 0 && (!best || tokens < best.tokens))
      best = { tokens, source };
  return best;
}

/** The variables Claude Code reads a context limit from (server model_limits.rs `LIMIT_VARIABLES`). */
export const LIMIT_VARIABLES = ["CLAUDE_CODE_AUTO_COMPACT_WINDOW", "CLAUDE_CODE_MAX_CONTEXT_TOKENS"] as const;

/** The smallest limit an environment draft sets by a plain number. */
export function environmentLimit(rows: readonly { name: string; kind: string; value: string }[]): number | undefined {
  return smallestWindow(
    rows
      .filter(row => row.kind === "literal" && (LIMIT_VARIABLES as readonly string[]).includes(row.name.trim()))
      .map(row => ({
        tokens: /^\d+$/.test(row.value.trim()) ? Number(row.value.trim()) : undefined,
        source: "environment",
      })),
  )?.tokens;
}

/** How a source is named beside a window, untranslated (an i18n key). */
export function windowSourceLabel(source: WindowSource | string | null | undefined): string {
  switch (source) {
    case "endpoint":
      return "endpoint setting";
    case "model":
    case "yours":
      return "model setting";
    case "environment":
      return "environment variable";
    case "host_settings":
      return "host settings.json";
    case "catalog":
      return "endpoint reports";
    case "published":
      return "published";
    default:
      return "client";
  }
}
