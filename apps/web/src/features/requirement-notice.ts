import { watch } from "vue";

export interface RequirementNotice {
  brain?: string;
  requirement?: string;
  ticket?: string;
}

/**
 * The requirement a notice opened the super agent's pane on, taken once.
 *
 * The pane carries `requirement_id` / `ticket_id` in its saved parameters (see
 * `orchestratorPane`). Shown as the pane mounts or when a new notice names one,
 * then `taken` asks for them to be dropped, so closing the page, switching away
 * and coming back (or reloading) does not open it again; the next notice, even
 * for the same requirement, sets them again and opens it again.
 */
export function useRequirementNotice(
  source: () => RequirementNotice,
  on: { show(id: string, ticket?: string): void; brainChanged(): void; taken(): void },
) {
  return watch(
    source,
    (next, before) => {
      if (next.requirement) on.show(next.requirement, next.ticket);
      else if (before && next.brain !== before.brain) on.brainChanged();
      if (next.requirement || next.ticket) on.taken();
    },
    { immediate: true },
  );
}
