/**
 * Apply symmetric jitter to a delay value.
 * Result range: [0.5 * delay, 1.5 * delay) with default factor.
 */
export function addJitter(delay: number, factor = 0.5): number {
  const jitter = (Math.random() * 2 - 1) * factor * delay;
  return Math.max(0, delay + jitter);
}
