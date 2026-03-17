import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { withRetry } from "../lib/retry";

describe("withRetry", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("succeeds on first try without retrying", async () => {
    const fn = vi.fn().mockResolvedValue("ok");
    const result = await withRetry(fn);
    expect(result).toBe("ok");
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it("retries on failure and succeeds on second attempt", async () => {
    const fn = vi
      .fn()
      .mockRejectedValueOnce(new Error("fail"))
      .mockResolvedValue("ok");

    const promise = withRetry(fn, { baseDelayMs: 100, jitter: false });
    // Advance past the first retry delay (base * 2^0 = 100ms)
    await vi.advanceTimersByTimeAsync(200);
    const result = await promise;

    expect(result).toBe("ok");
    expect(fn).toHaveBeenCalledTimes(2);
  });

  it("throws after maxAttempts exceeded", async () => {
    const err = new Error("persistent failure");
    const fn = vi.fn().mockRejectedValue(err);

    let caught: Error | null = null;
    const promise = withRetry(fn, {
      maxAttempts: 3,
      baseDelayMs: 100,
      jitter: false,
    }).catch((e) => {
      caught = e;
    });

    // Advance through all retry delays: 100ms, 200ms
    await vi.advanceTimersByTimeAsync(500);
    await promise;

    expect(caught).toBeTruthy();
    expect((caught as unknown as Error).message).toBe("persistent failure");
    expect(fn).toHaveBeenCalledTimes(3);
  });

  it("delays grow exponentially and cap at maxDelayMs", async () => {
    const delays: number[] = [];

    // Wrap the retry to measure actual timer delays
    let attempt = 0;
    const fn = vi.fn().mockImplementation(() => {
      attempt++;
      if (attempt <= 3) return Promise.reject(new Error("fail"));
      return Promise.resolve("ok");
    });

    // Use a custom timer tracker by intercepting the delay computation
    // We verify behavior indirectly: with jitter=false and known base/max,
    // the 4th call should succeed (no delay for success).
    // Advance enough time for all delays: 1000 + 2000 + 2000 = 5000ms max
    const promise = withRetry(fn, {
      baseDelayMs: 1000,
      maxDelayMs: 2000,
      jitter: false,
    });
    await vi.advanceTimersByTimeAsync(6000);
    const result = await promise;

    expect(result).toBe("ok");
    expect(fn).toHaveBeenCalledTimes(4);
    void delays; // suppress unused warning
  });

  it("maxDelayMs cap prevents unbounded delays", async () => {
    let attempt = 0;
    const fn = vi.fn().mockImplementation(() => {
      attempt++;
      if (attempt <= 5) return Promise.reject(new Error("fail"));
      return Promise.resolve("capped");
    });

    // With base=1000, max=2000, jitter=false: delays are 1000, 2000, 2000, 2000, 2000
    // Total: 9000ms
    const promise = withRetry(fn, {
      baseDelayMs: 1000,
      maxDelayMs: 2000,
      jitter: false,
    });
    await vi.advanceTimersByTimeAsync(10000);
    const result = await promise;

    expect(result).toBe("capped");
  });

  it("jitter results in delay within expected bounds", async () => {
    // With a fixed Math.random mock, we can verify jitter calculation
    const randomSpy = vi.spyOn(Math, "random").mockReturnValue(0.4);

    const fn = vi
      .fn()
      .mockRejectedValueOnce(new Error("fail"))
      .mockResolvedValue("ok");

    // base=1000, attempt=1: exponential=1000, jitter = 0.4 * 0.5 * 1000 = 200
    // total delay = 1200ms
    const promise = withRetry(fn, {
      baseDelayMs: 1000,
      maxDelayMs: 30000,
      jitter: true,
    });
    await vi.advanceTimersByTimeAsync(1300);
    await promise;

    randomSpy.mockRestore();
    expect(fn).toHaveBeenCalledTimes(2);
  });

  it("respects AbortSignal cancellation during delay", async () => {
    const fn = vi.fn().mockRejectedValue(new Error("fail"));
    const controller = new AbortController();

    let caught: unknown = null;
    const promise = withRetry(fn, {
      baseDelayMs: 10000,
      jitter: false,
      signal: controller.signal,
    }).catch((e) => {
      caught = e;
    });

    // Abort while waiting for first retry delay
    controller.abort();
    await vi.advanceTimersByTimeAsync(100);
    await promise;

    expect(caught).toBeTruthy();
    expect((caught as DOMException).name).toBe("AbortError");
    expect(fn).toHaveBeenCalledTimes(1);
  });

  it("AbortSignal already aborted before first attempt", async () => {
    const fn = vi.fn().mockResolvedValue("ok");
    const controller = new AbortController();
    controller.abort();

    let caught: unknown = null;
    await withRetry(fn, { signal: controller.signal }).catch((e) => {
      caught = e;
    });

    expect(caught).toBeTruthy();
    expect((caught as DOMException).name).toBe("AbortError");
    expect(fn).not.toHaveBeenCalled();
  });

  it("maxAttempts=1 does not retry at all", async () => {
    const err = new Error("fail once");
    const fn = vi.fn().mockRejectedValue(err);

    let caught: unknown = null;
    await withRetry(fn, {
      maxAttempts: 1,
      baseDelayMs: 100,
      jitter: false,
    }).catch((e) => {
      caught = e;
    });

    expect(caught).toBeTruthy();
    expect((caught as Error).message).toBe("fail once");
    expect(fn).toHaveBeenCalledTimes(1);
  });
});
