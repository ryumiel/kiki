/**
 * Generic exponential backoff retry utility.
 *
 * Delay formula: min(baseDelayMs * 2^attempt, maxDelayMs) + optional 0-50% jitter.
 * Respects AbortSignal for cancellation (used by "Retry Now" to abort current wait).
 */

export interface RetryOptions {
  /** Maximum number of attempts. Default: Infinity (retry forever). */
  maxAttempts?: number;
  /** Base delay in ms. Default: 1000. */
  baseDelayMs?: number;
  /** Maximum delay cap in ms. Default: 30000. */
  maxDelayMs?: number;
  /** Whether to add random jitter (0-50% of computed delay). Default: true. */
  jitter?: boolean;
  /** AbortSignal to cancel the retry loop. */
  signal?: AbortSignal;
}

/**
 * Executes `fn` with exponential backoff retry on failure.
 * Resolves with the first successful result, or rejects when maxAttempts exceeded
 * or the AbortSignal is triggered.
 */
export async function withRetry<T>(
  fn: () => Promise<T>,
  opts?: RetryOptions,
): Promise<T> {
  const maxAttempts = opts?.maxAttempts ?? Infinity;
  const baseDelayMs = opts?.baseDelayMs ?? 1000;
  const maxDelayMs = opts?.maxDelayMs ?? 30_000;
  const jitter = opts?.jitter ?? true;
  const signal = opts?.signal;

  let attempt = 0;

  while (true) {
    if (signal?.aborted) {
      throw new DOMException("Aborted", "AbortError");
    }

    try {
      return await fn();
    } catch (err) {
      attempt++;

      if (attempt >= maxAttempts) {
        throw err;
      }

      if (signal?.aborted) {
        throw new DOMException("Aborted", "AbortError");
      }

      // Compute delay: min(base * 2^attempt, max)
      const exponential = baseDelayMs * 2 ** (attempt - 1);
      let delay = Math.min(exponential, maxDelayMs);

      if (jitter) {
        // Add 0-50% random jitter
        delay = delay + Math.random() * 0.5 * delay;
      }

      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(resolve, delay);
        if (signal) {
          const onAbort = () => {
            clearTimeout(timer);
            reject(new DOMException("Aborted", "AbortError"));
          };
          if (signal.aborted) {
            onAbort();
          } else {
            signal.addEventListener("abort", onAbort, { once: true });
          }
        }
      });
    }
  }
}
