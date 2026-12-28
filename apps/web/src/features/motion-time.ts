/**
 * The motion tokens of styles.css, in milliseconds, for what a script has to
 * time against them: a row dropped once it has closed up, a tab that glides.
 * motion.test.mjs holds the two together.
 */
export const MOTION = { fast: 140, normal: 260, slow: 360 } as const;
/** `--ease-out`. */
export const EASE_OUT = "cubic-bezier(0.3, 0.5, 0.3, 1)";
