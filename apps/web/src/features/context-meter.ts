/** Live context usage with the source of the window used for the meter. */
export interface ContextUsage {
  context_tokens?: number;
  context_window?: number;
  /**
   * The window is the client's own figure rather than one the model publishes.
   * Claude Code fills in a default (1M) for a model it does not recognise, and
   * that default is not a window the endpoint ever stated.
   */
  context_window_estimated?: boolean;
  /** Where the window came from (model-limits.ts `WindowSource`). */
  context_window_source?: string;
}
export interface ContextMeter {
  /** 0–1, clamped. A model may exceed its own reported window. */
  fraction: number;
  percent: number;
  used: number;
  window: number;
  level: "normal" | "high" | "full";
}

const usable = (value?: number) => typeof value === "number" && Number.isFinite(value) && value >= 0;

export function contextMeter(usage?: ContextUsage): ContextMeter | undefined {
  if (!usage || !usable(usage.context_tokens) || !usable(usage.context_window) || !usage.context_window)
    return undefined;
  const used = usage.context_tokens as number;
  const window = usage.context_window as number;
  const fraction = Math.min(1, used / window);
  return {
    fraction,
    // Rounded for display only; a nonzero share never rounds away to 0%.
    percent: used > 0 && fraction < 0.01 ? 1 : Math.round(fraction * 100),
    used,
    window,
    level: fraction >= 0.95 ? "full" : fraction >= 0.8 ? "high" : "normal",
  };
}

/** Compact count for a meter label: 1400 -> "1.4k", 200000 -> "200k". */
export function compactTokens(value: number): string {
  if (!Number.isFinite(value) || value < 0) return "0";
  if (value < 1000) return String(Math.round(value));
  if (value < 1_000_000) {
    const thousands = value / 1000;
    return `${thousands < 10 ? thousands.toFixed(1).replace(/\.0$/, "") : Math.round(thousands)}k`;
  }
  const millions = value / 1_000_000;
  return `${millions < 10 ? millions.toFixed(1).replace(/\.0$/, "") : Math.round(millions)}M`;
}

/**
 * Whether the pane should say the context was not reported: the client stated
 * a window but no reading of what fills it. A gateway that counts only when the
 * stream ends leaves the assistant message's placeholder zeros alone, and those
 * are not a reading -- showing them as "0%" would claim something no endpoint
 * said.
 */
export function unreportedContext(usage?: ContextUsage): boolean {
  return usage?.context_tokens === undefined && usage?.context_window !== undefined;
}

/**
 * The server's answer for a model's window in force: the smallest of the one
 * set for the endpoint or model, the one its environment (or the host's
 * settings.json) sets, and the published one, with where it came from. An
 * older server says `yours` for a window set for the model.
 */
export interface KnownWindow {
  context_window: number | null;
  source: "endpoint" | "model" | "environment" | "host_settings" | "yours" | "published" | null;
  configured?: { tokens: number; source: string } | null;
  /** The window the model is published with, for weighing a client's own figure. */
  published?: number | null;
}

/** Sources that are a setting (the person's or the environment's), not a published figure. */
const SET = new Set(["endpoint", "model", "environment", "host_settings", "yours"]);

/**
 * The usage to measure, against the window the user set for this model, else
 * what the client reports, else the published one. A client behind a gateway
 * can report a window its model does not have.
 */
export function measuredUsage<T extends ContextUsage>(
  usage: T | undefined,
  known: KnownWindow | undefined,
  provider?: string,
): T | undefined {
  if (!usage) return usage;
  // Codex reports its usable budget after reserving space. Pi reports the
  // active model's own window. Neither is an estimate of the published size.
  if ((provider === "codex" || provider === "pi") && usage.context_window) {
    return { ...usage, context_window_source: "client" };
  }
  // agy has no context override. Do not present a saved setting as active.
  if (provider === "gemini") return usage;
  // A setting is in force: the server already took the smallest of it and
  // the published window, so that is the denominator, whatever the client
  // assumed.
  const yours = !!known?.source && SET.has(known.source);
  const window = yours
    ? (known!.context_window ?? undefined)
    : (usage.context_window ?? known?.context_window ?? undefined);
  const source = yours
    ? known!.source!
    : usage.context_window === undefined && known?.context_window
      ? "published"
      : undefined;
  // A client's own figure stays the denominator -- it is what the client is
  // really running against -- but where the published window is known and says
  // otherwise, the figure is the client's estimate and is marked as one.
  const published = known?.published ?? undefined;
  const estimated =
    !yours && usage.context_window !== undefined && published !== undefined && published !== usage.context_window
      ? true
      : undefined;
  return {
    ...usage,
    context_window: window,
    ...(estimated ? { context_window_estimated: true } : {}),
    ...(source && window !== undefined ? { context_window_source: source } : {}),
  };
}
