/**
 * The super agent's mark, drawn on the same 24×24 grid and 1.65 stroke as the
 * other icons (Icon.vue). Three candidates were compared in
 * docs/assets/ui-refresh/super-agent-icons.png; `hub` is the one in use. To
 * try another, change SUPER_AGENT_ICON: every place the super agent appears
 * (sidebar, tabs, phone title, palette, its pane) reads it through
 * `<Icon name="superAgent">`.
 */
export const SUPER_AGENT_ICONS = {
  /** One lead node wired to three workers: reads as "coordinates others", clear at 16px. */
  hub: "M8.75 13a3.25 3.25 0 1 0 6.5 0a3.25 3.25 0 1 0 -6.5 0 M9.75 4.25a2.25 2.25 0 1 0 4.5 0a2.25 2.25 0 1 0 -4.5 0 M12 9.75L12 6.5 M2.5 18.5a2.25 2.25 0 1 0 4.5 0a2.25 2.25 0 1 0 -4.5 0 M9.41 14.96L6.54 17.14 M17 18.5a2.25 2.25 0 1 0 4.5 0a2.25 2.25 0 1 0 -4.5 0 M14.59 14.96L17.46 17.14",
  /** A core with workers on its orbit. */
  orbit:
    "M8.75 12a3.25 3.25 0 1 0 6.5 0a3.25 3.25 0 1 0 -6.5 0 M16.11 5.99a1.9 1.9 0 1 0 3.8 0a1.9 1.9 0 1 0 -3.8 0 M4.09 18.01a1.9 1.9 0 1 0 3.8 0a1.9 1.9 0 1 0 -3.8 0 M19.8 8.62A8.5 8.5 0 0 1 8.62 19.8 M4.2 15.38A8.5 8.5 0 0 1 15.38 4.2",
  /** An agent spark leading a row of workers. */
  lead: "M12 2.5l2 5.1 5.1 2-5.1 2L12 16.7l-2-5.1-5.1-2 5.1-2z M5.5 20.5h2 M11 20.5h2 M16.5 20.5h2",
} as const;

export type SuperAgentIcon = keyof typeof SUPER_AGENT_ICONS;
export const SUPER_AGENT_ICON: SuperAgentIcon = "hub";
