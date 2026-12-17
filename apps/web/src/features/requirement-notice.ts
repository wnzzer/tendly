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
 * once its page is actually on screen (the list it comes from loads later), the
 * person has moved on from it, or the list came without it (its page is then
 * put away too), `taken` asks for them to be dropped, so
 * closing the page, switching away and coming back (or reloading) does not
 * open it again. A pane remounted before the page appeared still finds them
 * and opens it. The next notice, even for the same requirement, sets them
 * again and opens it again.
 */
export function useRequirementNotice(
  source: () => RequirementNotice,
  on: {
    show(id: string, ticket?: string): void;
    /** Put the page away: another brain, or a requirement the list does not have. */
    hide(): void;
    taken(): void;
    /** The requirement whose page is on screen. */
    rendered(): string | undefined;
    /** The requirement whose page is asked for, shown or still loading. */
    asked(): string | undefined;
    /** The latest request for the requirement list, counted (not reactive). */
    requested(): number;
    /** The request whose list came last. One asked after the notice and without its requirement means it is not coming. */
    listed(): number;
  },
) {
  let pending: string | undefined;
  /** The list requests already made when the notice came: theirs may predate its requirement. */
  let requestsBefore = 0;
  const settle = () => {
    if (!pending) return;
    const shown = on.rendered() === pending,
      dropped = on.asked() !== pending;
    if (!shown && !dropped && on.listed() <= requestsBefore) return;
    if (!shown && !dropped) on.hide();
    pending = undefined;
    on.taken();
  };
  watch(
    source,
    (next, before) => {
      if (next.requirement) {
        on.show(next.requirement, next.ticket);
        pending = next.requirement;
        requestsBefore = on.requested();
      } else if (before && next.brain !== before.brain) on.hide();
      if (!next.requirement && next.ticket) on.taken();
      settle();
    },
    { immediate: true },
  );
  watch(() => [on.rendered(), on.asked(), on.listed()], settle);
}
