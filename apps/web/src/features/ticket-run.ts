/**
 * What a ticket's card says about whether its worker is running, and what it
 * has spent. Every figure is the server's (`run` and `/api/orchestrator/usage`,
 * built from the client's own events); nothing here estimates a count the
 * client did not report.
 */
import type { Ticket } from "./orchestrator";
import { remoteSilent } from "./ticket-remote";

/**
 * The server's token sum for one ticket, over every worker session it has had
 * and the reviewer and verifier sessions they started.
 */
export interface TicketTokens {
  available: boolean;
  input: number;
  output: number;
  cached: number;
  total: number;
  today?: { since: string; available: boolean; total: number; undated: number };
  /** Sessions summed: the workers and the reviewers and verifiers they started. */
  sessions: number;
  measured_sessions: number;
  /** The reviewers' and verifiers' share of the sums. */
  review?: { input: number; output: number; cached: number; total: number; sessions: number };
  unmeasured: { session_id: string; provider: string; reason: "terminal_session" | "no_turn_reported" }[];
}

/** 842 · 1.2k · 12k · 340k · 1.2M */
export function formatTokens(count: number): string {
  if (!Number.isFinite(count) || count < 0) return "—";
  if (count < 1000) return String(Math.round(count));
  const scaled = (value: number, unit: string) =>
    `${value < 10 ? value.toFixed(1).replace(/\.0$/, "") : Math.round(value)}${unit}`;
  if (count < 999_500) return scaled(count / 1000, "k");
  return scaled(count / 1_000_000, "M");
}

/** 45s · 3m 12s · 1h 05m */
export function elapsedText(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ${String(seconds % 60).padStart(2, "0")}s`;
  return `${Math.floor(minutes / 60)}h ${String(minutes % 60).padStart(2, "0")}m`;
}

export type RunKind = "working" | "starting" | "approval" | "idle" | "stopped";
export interface TicketRun {
  kind: RunKind;
  /** A turn in progress: the tool it is in, by name only. */
  tool?: string;
  /** Epoch ms the running turn began. */
  since?: number;
}

/**
 * Whether the worker of a ticket in flight is working, and in what. Only a
 * ticket that has a worker and is running or in review says anything.
 */
export function ticketRun(ticket: Ticket): TicketRun | undefined {
  if (!ticket.session_id || (ticket.stage !== "running" && ticket.stage !== "review")) return undefined;
  // On a machine that cannot be asked: what it did last is not what it does now.
  if (remoteSilent(ticket)) return undefined;
  switch (ticket.activity) {
    case "working": {
      const started = ticket.run?.turn_started_at ? Date.parse(ticket.run.turn_started_at) : NaN;
      return {
        kind: "working",
        tool: ticket.run?.tool ?? undefined,
        since: Number.isFinite(started) ? started : undefined,
      };
    }
    case "starting":
      return { kind: "starting" };
    case "waiting_for_approval":
      return { kind: "approval" };
    case "idle":
      return { kind: "idle" };
    case "stopped":
      return { kind: "stopped" };
    default:
      return undefined;
  }
}

/**
 * Whether the chip is itself saying the worker is on a turn. A row shows its
 * state word always, but beside a chip that already names the turn the word
 * would repeat it, so it stands down while this is true (ACT-DES §7.4).
 */
export function runChipSaysRunning(ticket: Ticket): boolean {
  const kind = ticketRun(ticket)?.kind;
  return kind === "working" || kind === "starting";
}

/** Why a ticket's tokens are missing or partial, as an English sentence to translate. */
export function tokensReason(reason: TokensText["reason"]): string {
  return reason === "terminal_session"
    ? "a terminal-mode worker, whose client reports no token counts"
    : "a worker whose client has not reported a finished turn yet";
}

/** What a ticket has spent, spelled out: for a tooltip, where there is room for it. */
export function tokensSummary(
  tokens: TicketTokens | undefined,
  t: (source: string, values?: Record<string, string | number>) => string,
): string {
  if (!tokens) return "";
  const reason = t(tokensReason(tokens.unmeasured[0]?.reason));
  if (!tokens.available) return t("Tokens unavailable: {reason}", { reason });
  const counted = t("Tokens: {input} in (of which {cached} cached) · {output} out · {sessions} session(s)", {
    input: formatTokens(tokens.input),
    cached: formatTokens(tokens.cached),
    output: formatTokens(tokens.output),
    sessions: tokens.sessions,
  });
  const review = tokens.review;
  const base = review?.sessions
    ? `${counted} · ${t("of which review {review} ({n} session(s))", { review: formatTokens(review.total), n: review.sessions })}`
    : counted;
  return tokens.unmeasured.length
    ? `${base} · ${t("Excludes {n} session(s) with no count: {reason}", { n: tokens.unmeasured.length, reason })}`
    : base;
}

export interface TokensText {
  /** "12k", or "—" when no worker of the ticket could be measured. */
  text: string;
  /** Some worker session of the ticket was not measured, so the sum is a floor. */
  partial: boolean;
  /** Why it is "—" or partial, as an English sentence to translate; absent when complete. */
  reason?: "terminal_session" | "no_turn_reported";
}

export function ticketTokensText(tokens: TicketTokens | undefined): TokensText | undefined {
  if (!tokens) return undefined;
  const missing = tokens.unmeasured[0]?.reason;
  if (!tokens.available) return { text: "—", partial: false, reason: missing };
  return { text: formatTokens(tokens.total), partial: tokens.unmeasured.length > 0, reason: missing };
}
