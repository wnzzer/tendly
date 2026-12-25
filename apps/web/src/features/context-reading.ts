import { compactTokens, contextMeter, type ContextMeter, type ContextUsage } from "./context-meter";
import { windowSourceLabel } from "./model-limits";

type Translate = (key: string, values?: Record<string, string | number>) => string;

/** What the context ring says of its reading: one sentence for its label, and the same facts apart for its tip. */
export interface ContextReading {
  meter: ContextMeter;
  /** In full where another window is named beside it, so the two can be told apart. */
  used: string;
  /** Marked with `~` when the client assumed it. */
  window: string;
  /** Where the window came from. */
  source: string;
  /** The client's or the configured window, where it is not the one measured against. */
  note: string;
  label: string;
}

export function contextReading(
  t: Translate,
  usage?: ContextUsage,
  reported?: number,
  configured?: number,
): ContextReading | undefined {
  const meter = contextMeter(usage);
  if (!meter) return undefined;
  /** A window the client filled in itself, not one the model publishes. */
  const estimated = usage?.context_window_estimated === true;
  const note =
    reported && reported !== meter.window
      ? t("Client reports {tokens} tokens", { tokens: reported.toLocaleString() })
      : configured && configured !== meter.window
        ? t("Configured window {tokens} tokens", { tokens: configured.toLocaleString() })
        : "";
  const compare = (reported && reported !== meter.window) || (configured && configured !== meter.window);
  const format = (tokens: number) => (compare ? tokens.toLocaleString() : compactTokens(tokens));
  const used = format(meter.used),
    window = (estimated ? "~" : "") + format(meter.window);
  const known = usage?.context_window_source ? t(windowSourceLabel(usage.context_window_source)) : "";
  const summary = t("Context {percent}% · {used} of {window} tokens{estimate}", {
    percent: meter.percent,
    used,
    window,
    estimate: estimated ? t(" (the client's own estimate)") : known ? " " + t("({source})", { source: known }) : "",
  });
  return {
    meter,
    used,
    window,
    source: estimated ? t("the client's own estimate") : known || t(windowSourceLabel(undefined)),
    note,
    label: note ? summary + " · " + note : summary,
  };
}
