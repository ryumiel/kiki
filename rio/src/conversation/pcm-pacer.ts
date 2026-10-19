/** Pace mono PCM against a monotonic sample clock, rather than timer intervals.
 * A delayed event loop may catch up by at most 40 ms, so resuming after a
 * synthesis stall cannot burst an unbounded backlog into the native queue.
 */
export class PcmPacer {
  private deadline: number | undefined;
  constructor(
    private readonly sampleRate = 24_000,
    private readonly now: () => number = () => performance.now(),
  ) {
    if (!Number.isFinite(sampleRate) || sampleRate <= 0)
      throw new Error("PCM_SAMPLE_RATE_INVALID");
  }

  async wait(
    samples: number,
    signal: AbortSignal,
    current: () => boolean,
  ): Promise<boolean> {
    if (!Number.isSafeInteger(samples) || samples <= 0)
      throw new Error("PCM_SAMPLE_COUNT_INVALID");
    if (signal.aborted || !current()) return false;
    const now = this.now();
    this.deadline = Math.max(this.deadline ?? now, now - 40);
    // Timers may fire early. Recheck the monotonic deadline before admitting PCM.
    while (this.deadline > this.now()) {
      const alive = await new Promise<boolean>((resolve) => {
        const finish = (value: boolean) => {
          clearTimeout(timer);
          signal.removeEventListener("abort", abort);
          resolve(value);
        };
        const abort = () => finish(false);
        const timer = setTimeout(
          () => finish(true),
          this.deadline! - this.now(),
        );
        signal.addEventListener("abort", abort, { once: true });
        if (signal.aborted) abort();
      });
      if (!alive || signal.aborted || !current()) return false;
    }
    if (signal.aborted || !current()) return false;
    // A timer itself can be delayed by an event-loop stall. Bound that debt too.
    this.deadline = Math.max(this.deadline, this.now() - 40);
    this.deadline += (samples * 1000) / this.sampleRate;
    return true;
  }
}
