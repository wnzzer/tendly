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
    /connection it keeps to this machine is down/i,
    "{machine} is out of reach. It connects again by itself once it is back.",
  ],
  [/which a browser cannot use/i, "A browser cannot reach {machine}. Open its sessions here instead."],
  // An address where something answered and did not prove to be the paired machine (peer_route.rs).
  [
    /does not hold this pairing/i,
    "This address answers, but does not accept this pairing. Either the pairing was removed or made anew there, or another machine has this address now. If the address is right, remove it here and pair again.",
  ],
  [
    // Which of the two it is cannot be told from here.
    /hung up before it proved/i,
    "This address took the connection, then hung up before it showed which machine it is. Either the connection was cut, or the pairing was removed there. Check again first. If it stays so, look in Settings → Machines on that machine: only if this one is not listed there, remove it here and pair again.",
  ],
  [
    /connection broke while the two machines were checking/i,
    "The connection broke while the two machines were checking each other. Check again. If it stays so, check the network between them, and that Tendly keeps running there.",
  ],
  [
    /time for trying this machine's addresses ran out/i,
    "The time for trying its addresses ran out before this one answered. Check again. If it stays so, check the network between the two machines, and that Tendly is running there.",
  ],
  [
    /refused the connection \(403\)/i,
    "This address refused the connection (403). Tendly there may not be set to answer for this address (TENDLY_ALLOWED_ORIGINS), or a proxy in front of it refuses. Check both there.",
  ],
  [
    /takes no secure channel/i,
    "What answers at this address cannot make a secure connection. It is an older Tendly, or not Tendly at all. Update Tendly there, and check the address.",
  ],
  [
    /not as Tendly does, so no key/i,
    "Something else answers at this address, not Tendly. Check the address and port, and what uses that port there.",
  ],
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

/** The server puts the machine's name in front of these. */
const NAMED = /^(.+?) (?:cannot be reached: |is reached only by )/;

/** `original` only where the words are not known here: there they are all there is. */
export function machineProblem(problem: string | null | undefined, t: Translate): { text: string; original: string } {
  const said = problem?.trim() ?? "";
  if (!said) return { text: "", original: "" };
  const known = REASONS.find(([pattern]) => pattern.test(said))?.[1] ?? pairReason(said);
  return known === said
    ? { text: t("It gave a reason this page has no words for."), original: said }
    : { text: t(known, { machine: NAMED.exec(said)?.[1] ?? t("Another machine") }), original: "" };
}
