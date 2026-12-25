type Translate = (key: string, values?: Record<string, string>) => string;

/** The server's refusal to start one more client (crates/server/src/conversations/supervisor.rs). */
const REFUSED = /^At most (\d+) native chat processes can run at once \((\d+) running: ([^)]*)\)$/;

/** The same in words that say what to do about it; `undefined` for anything else. */
export function processLimitText(text: string, t: Translate): string | undefined {
  const [, limit, running, detail] = REFUSED.exec(text.trim()) ?? [];
  if (!limit || !running) return undefined;
  const idle = /\b(\d+) idle\b/.exec(detail ?? "")?.[1] ?? "0";
  return t(
    "Not started: {running} client processes are running on this machine, {idle} of them idle, and the limit is {limit}. Stop a session you no longer need, or raise the native process limit in Settings → Preferences.",
    { limit, running, idle },
  );
}
