import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Logger } from "../logging";
import { ReconnectBackoff } from "./reconnect-backoff";

type MockLogger = Logger & {
  info: ReturnType<typeof vi.fn>;
  warn: ReturnType<typeof vi.fn>;
  error: ReturnType<typeof vi.fn>;
  debug: ReturnType<typeof vi.fn>;
  fatal: ReturnType<typeof vi.fn>;
};

function createMockLogger(): MockLogger {
  return {
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
    debug: vi.fn(),
    fatal: vi.fn(),
  } as unknown as MockLogger;
}

describe("ReconnectBackoff", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  describe("schedule", () => {
    it("arms a timer that fires after the jittered delay", () => {
      // Math.random=0.5 → addJitter returns exactly `delay` (zero effective jitter).
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const fn = vi.fn();
      const backoff = new ReconnectBackoff();
      backoff.resume();

      backoff.schedule(fn);
      expect(fn).not.toHaveBeenCalled();

      vi.advanceTimersByTime(2999);
      expect(fn).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(fn).toHaveBeenCalledTimes(1);
    });

    it("is a no-op when the backoff is inactive", () => {
      const fn = vi.fn();
      const backoff = new ReconnectBackoff();
      // Not calling resume() — active defaults to false.

      backoff.schedule(fn);

      expect(vi.getTimerCount()).toBe(0);
      vi.advanceTimersByTime(60_000);
      expect(fn).not.toHaveBeenCalled();
    });

    it("dedupes: a second schedule while the timer is pending is a no-op and the first fn wins", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();
      backoff.resume();

      const first = vi.fn();
      const second = vi.fn();
      backoff.schedule(first);
      expect(backoff.currentDelay).toBe(4500);
      expect(vi.getTimerCount()).toBe(1);

      backoff.schedule(second);
      // Delay did not step twice, timer count unchanged.
      expect(backoff.currentDelay).toBe(4500);
      expect(vi.getTimerCount()).toBe(1);

      // When the timer fires, only the first fn should run — proving the
      // dedup is "first scheduled wins", not a silent last-scheduled-wins
      // (where the later call would overwrite the pending callback).
      vi.runOnlyPendingTimers();
      expect(first).toHaveBeenCalledTimes(1);
      expect(second).not.toHaveBeenCalled();
    });

    it("escalates currentDelay by the multiplier on each schedule call", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();
      backoff.resume();

      backoff.schedule(() => {});
      expect(backoff.currentDelay).toBe(4500); // 3000 * 1.5
      vi.runOnlyPendingTimers();

      backoff.schedule(() => {});
      expect(backoff.currentDelay).toBe(6750); // 4500 * 1.5
      vi.runOnlyPendingTimers();

      backoff.schedule(() => {});
      expect(backoff.currentDelay).toBe(10125); // 6750 * 1.5
    });

    it("caps currentDelay at maxMs after enough escalations", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();
      backoff.resume();

      for (let i = 0; i < 20; i++) {
        backoff.schedule(() => {});
        vi.runOnlyPendingTimers();
      }
      expect(backoff.currentDelay).toBe(30000);
    });

    it("caps in one step when base is already close to the cap", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff({ baseMs: 25000, maxMs: 30000 });
      backoff.resume();

      backoff.schedule(() => {});
      // 25000 * 1.5 = 37500 → capped to 30000.
      expect(backoff.currentDelay).toBe(30000);
    });

    it("clamps the jittered setTimeout argument at maxMs even in the worst-case jitter", () => {
      // Math.random=1.0 → addJitter returns delay * 1.5, which at cap would
      // yield 45000 without the class-side clamp.
      vi.spyOn(Math, "random").mockReturnValue(1.0);
      const fn = vi.fn();
      const backoff = new ReconnectBackoff({ baseMs: 25000, maxMs: 30000 });
      backoff.resume();

      backoff.schedule(fn);

      // Without the class clamp the timer would fire at 37500ms, not 30000.
      vi.advanceTimersByTime(30000);
      expect(fn).toHaveBeenCalledTimes(1);
    });

    it("supports re-entrant schedule from inside the fn callback", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();
      backoff.resume();

      let calls = 0;
      const fn = (): void => {
        calls += 1;
        if (calls < 3) {
          backoff.schedule(fn);
        }
      };

      backoff.schedule(fn);
      vi.runOnlyPendingTimers();
      vi.runOnlyPendingTimers();
      vi.runOnlyPendingTimers();
      expect(calls).toBe(3);
    });

    it("catches a synchronous throw in fn, logs a warning, and retries with the escalated delay", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const log = createMockLogger();
      const backoff = new ReconnectBackoff({ logger: log });
      backoff.resume();

      let calls = 0;
      const fn = vi.fn(() => {
        calls += 1;
        if (calls === 1) {
          throw new Error("reloadIpcToken failed");
        }
      });

      backoff.schedule(fn);
      // currentDelay escalated 3000 → 4500; timer armed at 3000.
      expect(backoff.currentDelay).toBe(4500);

      // Fire: fn throws, catch logs warn, schedules again with currentDelay=4500.
      vi.runOnlyPendingTimers();

      expect(fn).toHaveBeenCalledTimes(1);
      expect(log.warn).toHaveBeenCalledWith(
        expect.objectContaining({ err: expect.any(Error) }),
        expect.stringContaining("threw synchronously"),
      );
      // The retry schedule escalated again: 4500 → 6750, timer armed at 4500.
      expect(backoff.currentDelay).toBe(6750);

      vi.runOnlyPendingTimers();
      expect(fn).toHaveBeenCalledTimes(2);
    });

    it("emits Scheduling reconnect log with delayMs and jitteredMs fields", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const log = createMockLogger();
      const backoff = new ReconnectBackoff({ logger: log });
      backoff.resume();

      backoff.schedule(() => {});

      expect(log.info).toHaveBeenCalledWith(
        expect.objectContaining({ delayMs: 3000, jitteredMs: 3000 }),
        "Scheduling reconnect",
      );
      // No name field when options.name was not provided — not even `undefined`.
      expect(log.info.mock.calls[0][0]).not.toHaveProperty("name");
    });

    it("includes the name field in log when options.name is provided", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const log = createMockLogger();
      const backoff = new ReconnectBackoff({ logger: log, name: "control" });
      backoff.resume();

      backoff.schedule(() => {});

      const fields = log.info.mock.calls[0][0] as Record<string, unknown>;
      expect(fields).toMatchObject({
        delayMs: 3000,
        jitteredMs: 3000,
        name: "control",
      });
    });
  });

  describe("markStable", () => {
    it("with stabilityMs=0 resets currentDelay synchronously", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();
      backoff.resume();

      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      expect(backoff.currentDelay).toBe(6750);

      backoff.markStable();
      // Synchronous reset — no setTimeout deferral.
      expect(backoff.currentDelay).toBe(3000);
    });

    it("with stabilityMs=0 never defers via setTimeout", () => {
      const backoff = new ReconnectBackoff();
      backoff.resume();
      // Clear any timers from the resume() call (there should be none).
      const before = vi.getTimerCount();

      backoff.markStable();
      // Timer count unchanged — no stability timer was armed.
      expect(vi.getTimerCount()).toBe(before);
    });

    it("is a no-op after stop()", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();
      backoff.resume();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      expect(backoff.currentDelay).toBe(6750);

      backoff.stop();
      // stop() already reset to base; markStable should not be able to
      // mutate anything on a stopped backoff.
      expect(backoff.currentDelay).toBe(3000);
      backoff.markStable();
      expect(backoff.currentDelay).toBe(3000);
      expect(backoff.active).toBe(false);
    });
  });

  describe("stop", () => {
    it("cancels the pending reconnect timer, sets active=false, resets currentDelay to base", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();
      backoff.resume();
      backoff.schedule(() => {});

      expect(vi.getTimerCount()).toBe(1);
      expect(backoff.currentDelay).toBe(4500);
      expect(backoff.active).toBe(true);

      backoff.stop();

      expect(vi.getTimerCount()).toBe(0);
      expect(backoff.currentDelay).toBe(3000);
      expect(backoff.active).toBe(false);
    });

    it("is idempotent — a second stop is a no-op", () => {
      const backoff = new ReconnectBackoff();
      backoff.resume();

      backoff.stop();
      expect(() => backoff.stop()).not.toThrow();
      expect(backoff.active).toBe(false);
      expect(backoff.currentDelay).toBe(3000);
    });
  });

  describe("resume", () => {
    it("cancels a pending reconnect timer and sets active=true", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();
      backoff.resume();
      const fn = vi.fn();
      backoff.schedule(fn);

      expect(vi.getTimerCount()).toBe(1);

      backoff.resume();
      expect(vi.getTimerCount()).toBe(0);
      expect(backoff.active).toBe(true);

      // Confirm the old fn was cancelled.
      vi.advanceTimersByTime(60_000);
      expect(fn).not.toHaveBeenCalled();
    });

    it("preserves currentDelay across re-entries (asymmetric with stop)", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();
      backoff.resume();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      expect(backoff.currentDelay).toBe(6750);

      // resume() mid-cycle must NOT collapse the escalation ladder — this is
      // the regression invariant that xai-realtime.test.ts:1111 protects.
      backoff.resume();
      expect(backoff.currentDelay).toBe(6750);
    });

    it("stop then resume then schedule starts from base delay", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();
      backoff.resume();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      expect(backoff.currentDelay).toBe(6750);

      backoff.stop();
      backoff.resume();
      expect(backoff.currentDelay).toBe(3000);

      backoff.schedule(() => {});
      expect(backoff.currentDelay).toBe(4500);
    });
  });

  describe("lifecycle — repeated stop/resume/schedule cycles", () => {
    it("does not leak timers across many cycles", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff();

      for (let i = 0; i < 10; i++) {
        backoff.resume();
        backoff.schedule(() => {});
        expect(vi.getTimerCount()).toBe(1);
        backoff.stop();
        expect(vi.getTimerCount()).toBe(0);
      }
    });
  });

  describe("stability gate (stabilityMs > 0)", () => {
    it("full cycle: schedule → fire → markStable → timer fires → currentDelay resets to base", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff({ stabilityMs: 5000 });
      backoff.resume();

      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      expect(backoff.currentDelay).toBe(6750);

      backoff.markStable();
      // Still escalated — stability timer has not fired yet.
      expect(backoff.currentDelay).toBe(6750);

      vi.advanceTimersByTime(4999);
      expect(backoff.currentDelay).toBe(6750);
      vi.advanceTimersByTime(1);
      expect(backoff.currentDelay).toBe(3000);
    });

    it("mid-window disconnect cancels the stability timer and preserves the escalated delay", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff({ stabilityMs: 5000 });
      backoff.resume();

      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      expect(backoff.currentDelay).toBe(6750);

      backoff.markStable();
      vi.advanceTimersByTime(2500); // half the stability window

      // Simulate a disconnect — schedule arms a new reconnect timer, which
      // must cancel the in-flight stability timer and preserve the escalated
      // delay.
      backoff.schedule(() => {});

      // The schedule call already stepped the delay (6750 → 10125). The
      // essential invariant is that the stability timer did NOT fire before
      // being cancelled, so the delay did not collapse to base (3000).
      expect(backoff.currentDelay).toBe(10125);

      // Advance past where the stability timer would have fired — confirm
      // the delay is still not base (the timer was indeed cancelled).
      vi.advanceTimersByTime(10_000);
      // The delay may have been further affected by the reconnect timer
      // firing, but the key assertion is that the stability timer did not
      // reset it to base during the advance.
      expect(backoff.currentDelay).not.toBe(3000);
    });

    it("calling markStable twice within the window restarts the timer (end state is one reset)", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff({ stabilityMs: 5000 });
      backoff.resume();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      expect(backoff.currentDelay).toBe(6750);

      backoff.markStable(); // generation 1
      vi.advanceTimersByTime(2500);
      expect(backoff.currentDelay).toBe(6750);

      backoff.markStable(); // generation 2, cancels the first timer
      vi.advanceTimersByTime(2500); // would have fired timer 1 at this point
      expect(backoff.currentDelay).toBe(6750); // first timer was cancelled

      vi.advanceTimersByTime(2500); // now timer 2 fires (total 5000 after second markStable)
      expect(backoff.currentDelay).toBe(3000);
    });

    it("stop() clears the stability timer", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff({ stabilityMs: 5000 });
      backoff.resume();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();

      backoff.markStable();
      expect(vi.getTimerCount()).toBe(1);

      backoff.stop();
      expect(vi.getTimerCount()).toBe(0);
      expect(backoff.currentDelay).toBe(3000);
    });

    it("generation counter prevents a stale dispatched callback from resetting a new cycle", () => {
      // Reach into internals to simulate the Node event-loop corner case
      // where a stability timer's callback has been queued before
      // clearTimeout could reach it. Under vi.useFakeTimers this race is
      // not directly observable, so we bump the generation externally and
      // advance time to fire the still-armed (pre-bump) stability timer.
      // The captured generation in its closure no longer matches
      // this.stabilityGeneration, so the callback must no-op.
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff({ stabilityMs: 5000 });
      backoff.resume();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      expect(backoff.currentDelay).toBe(6750);

      backoff.markStable(); // bumps generation

      const internals = backoff as unknown as { stabilityGeneration: number };
      // Simulate a newer markStable cycle bumping the generation further.
      internals.stabilityGeneration = 999;

      vi.advanceTimersByTime(5000); // fire the original (pre-bump) timer

      // The stale callback saw generation mismatch and no-opped.
      expect(backoff.currentDelay).toBe(6750);
    });

    // Regression tests for the queued-callback cancellation race: every
    // cancellation path must bump `stabilityGeneration`, not merely
    // `clearTimeout` the handle. `clearTimeout` cannot stop a callback
    // that Node has already queued for execution, so a bare clear leaves
    // the queued callback free to pass the generation check and
    // collapse `_currentDelay` back to base after the new cycle has
    // escalated it. Each test uses the internals escape hatch to assert
    // the generation bump directly; the downstream effect (stale callback
    // no-ops on mismatch) is already covered by the "generation counter
    // prevents a stale dispatched callback from resetting a new cycle"
    // test above.
    //
    // Bug discovered during the PR review gate for #105, flagged by both
    // Codex and the Copilot PR reviewer.

    it("schedule() bumps stabilityGeneration when cancelling a pending stability timer", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff({ stabilityMs: 5000 });
      backoff.resume();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();

      backoff.markStable(); // arms stability timer
      const internals = backoff as unknown as { stabilityGeneration: number };
      const genBefore = internals.stabilityGeneration;

      // Disconnect path: schedule() must invalidate the stability cycle
      // via a generation bump, not merely clearTimeout the handle.
      backoff.schedule(() => {});

      expect(internals.stabilityGeneration).toBeGreaterThan(genBefore);
    });

    it("resume() bumps stabilityGeneration when cancelling a pending stability timer", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff({ stabilityMs: 5000 });
      backoff.resume();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();

      backoff.markStable(); // arms stability timer
      const internals = backoff as unknown as { stabilityGeneration: number };
      const genBefore = internals.stabilityGeneration;

      // Caller-driven connect re-entry: resume() must invalidate the
      // stability cycle so a stale callback cannot collapse the
      // preserved escalation ladder after `_active = true`.
      backoff.resume();

      expect(internals.stabilityGeneration).toBeGreaterThan(genBefore);
    });

    it("stop() bumps stabilityGeneration when cancelling a pending stability timer", () => {
      vi.spyOn(Math, "random").mockReturnValue(0.5);
      const backoff = new ReconnectBackoff({ stabilityMs: 5000 });
      backoff.resume();
      backoff.schedule(() => {});
      vi.runOnlyPendingTimers();

      backoff.markStable(); // arms stability timer
      const internals = backoff as unknown as { stabilityGeneration: number };
      const genBefore = internals.stabilityGeneration;

      // Teardown path. Here the generation bump is defense-in-depth —
      // `_active = false` is the primary guard — but we still want the
      // bump for explicitness and to keep the defense independent of
      // the active flag.
      backoff.stop();

      expect(internals.stabilityGeneration).toBeGreaterThan(genBefore);
    });
  });
});
