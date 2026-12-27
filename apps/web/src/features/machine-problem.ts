/**
 * What the server says is wrong with a paired machine (crates/server/src/peers.rs,
 * remote_dispatch.rs), in the page's language. The reasons known here are told
 * by their words; of any other only the kind is said, with the words it came
 * with to unfold. Nothing is guessed.
 */
import { pairReason } from "./peers";

type Translate = (source: string, values?: Record<string, string>) => string;

const REASONS: readonly (readonly [RegExp, string])[] = [
  [
    /paired anew|does not know this run/i,
    "It was paired anew or its data was replaced, so it no longer knows this work.",
  ],
  [/not paired with this machine/i, "It is no longer paired with this machine."],
  [/no address this machine can reach|has no address/i, "It has no address this machine can reach."],
  [
    /does not accept this machine|lets this machine only look|does not let this machine/i,
    "It no longer lets this machine do that. In its Settings → Machines, let this machine start sessions too.",
  ],
  [/does not run tickets/i, "Its Tendly is too old for this. Update Tendly there."],
  [/different versions? of Tendly/i, "The two machines run different versions of Tendly. Update both."],
  [/no space left|disk (?:is )?full/i, "The disk is full."],
  [/timed out|did not answer/i, "It did not answer in time."],
  [
    /connection refused|nothing answered|could not be reached for the code|cannot be reached\.?$/i,
    "Nothing answered there. Check that the machine is on and that Tendly is running there.",
  ],
];

/** `original` only where the words are not known here: there they are all there is. */
export function machineProblem(problem: string | null | undefined, t: Translate): { text: string; original: string } {
  const said = problem?.trim() ?? "";
  if (!said) return { text: "", original: "" };
  const known = REASONS.find(([pattern]) => pattern.test(said))?.[1] ?? pairReason(said);
  return known === said
    ? { text: t("It gave a reason this page has no words for."), original: said }
    : { text: t(known), original: "" };
}
