/**
 * Apply symmetric jitter to a delay value.
 * Result range: [0.5 * delay, 1.5 * delay] with default factor (inclusive due to rounding).
 * Output is clamped to a minimum of 0 (for non-negative delay, only relevant when factor > 1).
 * @param delay  Non-negative delay in milliseconds.
 * @param factor Jitter spread — 0.5 means ±50% of delay (default).
 */
export function addJitter(delay: number, factor = 0.5): number {
  const jitter = (Math.random() * 2 - 1) * factor * delay;
  return Math.max(0, Math.round(delay + jitter));
}
