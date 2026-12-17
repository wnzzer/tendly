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
 * `orchestratorPane`). Shown as the pane mounts or when a new notice names one;
 * once its page is actually on screen (the list it comes from loads later) or
 * the person has moved on from it, `taken` asks for them to be dropped, so
 * closing the page, switching away and coming back (or reloading) does not
 * open it again. A pane remounted before the page appeared still finds them
 * and opens it. The next notice, even for the same requirement, sets them
 * again and opens it again.
 */
export function useRequirementNotice(
  source: () => RequirementNotice,
  on: {
    show(id: string, ticket?: string): void;
    brainChanged(): void;
    taken(): void;
    /** The requirement whose page is on screen. */
    rendered(): string | undefined;
    /** The requirement whose page is asked for, shown or still loading. */
    asked(): string | undefined;
  },
) {
  let pending: string | undefined;
  const settle = () => {
    if (!pending || (on.rendered() !== pending && on.asked() === pending)) return;
    pending = undefined;
    on.taken();
  };
  watch(
    source,
    (next, before) => {
      if (next.requirement) {
        on.show(next.requirement, next.ticket);
        pending = next.requirement;
      } else if (before && next.brain !== before.brain) on.brainChanged();
      if (!next.requirement && next.ticket) on.taken();
      settle();
    },
    { immediate: true },
  );
  watch(() => [on.rendered(), on.asked()], settle);
}
