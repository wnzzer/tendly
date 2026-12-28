import type { InjectionKey, Ref } from "vue";
import type { PaneNode, ProviderKind } from "@tendly/protocol";
import { machineProblem } from "./machine-problem";

/** Under a paired machine's session: what needs this machine's own dialogs is not offered. */
export const IS_REMOTE_PANE: InjectionKey<boolean> = Symbol("remote-pane");
/** Goes up each time that machine answers again after it did not: what gave up meanwhile connects anew. */
export const REMOTE_RETURNS: InjectionKey<Readonly<Ref<number>>> = Symbol("remote-returns");

/**
 * The tab for a session of a paired machine. It says `remote_session_id`, not
 * `session_id`: the canvas holds this machine's sessions under that name, and
 * the server refuses one it does not know.
 */
export function remotePane(
  machine: { id: string; name: string },
  session: { id: string; title: string; provider: string },
): PaneNode {
  return {
    type: "pane",
    id: `remote-${session.id}`,
    kind: session.provider === "terminal" ? "terminal" : "agent_chat",
    title: session.title,
    metadata: {
      machine_id: machine.id,
      machine_name: machine.name,
      remote_session_id: session.id,
      provider: session.provider as ProviderKind,
    },
  };
}

/** Why a file of a paired machine cannot be shown here, in the page's language; words not known here as they came. */
export function remoteFileProblem(
  message: string,
  machine: string,
  t: (source: string, values?: Record<string, string>) => string,
): string {
  // The proxy there names what it does not pass on: before this version, a file was not among it.
  if (/not part of a session/i.test(message))
    return t("Tendly on {machine} is too old to show its files here. Update it there, then try again.", { machine });
  if (/outside the folders/i.test(message))
    return t("{machine} does not let this file be read from here. Open it on that computer.", { machine });
  const said = machineProblem(message, t);
  return said.original || said.text;
}
