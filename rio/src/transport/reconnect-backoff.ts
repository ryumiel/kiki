import type { Logger } from "../logging";
import { addJitter } from "./jitter";

/**
 * Options for {@link ReconnectBackoff}. All numeric fields are optional and
 * default to the values historically hard-coded across rio's four reconnect
 * sites (xAI WS, coordinator control, coordinator audio, Core SSE).
 */
export interface ReconnectBackoffOptions {
  /** Initial delay in milliseconds. Default: 3000. */
  baseMs?: number;
  /** Hard cap on the stored delay and on the jittered setTimeout argument. Default: 30000. */
  maxMs?: number;
  /** Exponential escalation factor applied per {@link ReconnectBackoff.schedule} call. Default: 1.5. */
  multiplier?: number;
  /**
   * Stability gate window in milliseconds. Zero disables the gate and makes
   * {@link ReconnectBackoff.markStable} reset `currentDelay` synchronously —
   * matching the pre-extraction behavior of every caller today. A positive
   * value defers the reset until a connection has been stable for that many
   * milliseconds without a redisconnect, letting rapid-reconnect storms
   * preserve their escalated delay. Issue #87 enables this per site.
   * Default: 0 (disabled).
   */
  stabilityMs?: number;
  /** Jitter spread passed to {@link addJitter}. Default: 0.5 (±50%). */
  jitterFactor?: number;
  /**
   * Optional discriminator appended to log fields as `name`. Required when
   * one logger namespace hosts multiple backoff instances (coordinator's
   * control + audio) so operators can tell the lines apart.
   */
  name?: string;
  /** Logger instance; when absent the class logs nothing. */
  logger?: Logger;
}

/**
 * Shared exponential-backoff reconnect scheduler with an optional stability
 * gate. Owns the delay state, reconnect timer, and (when enabled) the
 * stability timer; callers drive connect attempts from inside the `fn`
 * passed to {@link ReconnectBackoff.schedule} and signal a stable connection
 * via {@link ReconnectBackoff.markStable}.
 *
 * The class deliberately knows nothing about HTTP, WebSockets, tokens, or
 * fatal classification. Those remain in the callers.
 *
 * ## Design notes
 *
 * - `schedule(fn)` takes a `() => void`, not `() => Promise<void>`. Three of
 *   four call sites signal success via event handlers (`on('open')`), not
 *   promises, and forcing them through a Promise wrapper would be friction.
 * - `stop()` and `resume()` are asymmetric on purpose: `stop()` resets delay
 *   to base (teardown), `resume()` preserves the escalation ladder so a
 *   caller-driven `connect()` mid-cycle does not collapse backoff to 3s.
 * - `markStable()` is named for vocabulary symmetry with callers'
 *   `markFatal()`, and to match the "stability gate" vocabulary of #87.
 */
export class ReconnectBackoff {
  private readonly baseMs: number;
  private readonly maxMs: number;
  private readonly multiplier: number;
  private readonly stabilityMs: number;
  private readonly jitterFactor: number;
  private readonly name?: string;
  private readonly logger?: Logger;

  private _currentDelay: number;
  private _active = false;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private stabilityTimer: ReturnType<typeof setTimeout> | null = null;
  /**
   * Generation counter for the stability gate. Under `stabilityMs === 0`
   * this field is unused because no stability timer is ever armed. Under
   * `stabilityMs > 0` it is the **primary** protection against an
   * already-fired-but-not-yet-dispatched stability callback: a real Node
   * event-loop corner case where a stability timer's tick has been queued
   * before synchronous code reaches `clearTimeout`, and the callback runs
   * anyway against a stale cycle. `clearTimeout` is synchronous and cannot
   * reach an already-dispatched callback; the generation check in the
   * callback is what prevents the stale callback from resetting the new
   * cycle's delay.
   *
   * Every cancellation path — {@link schedule}, {@link markStable},
   * {@link stop}, {@link resume} — must bump this counter whenever it
   * clears `stabilityTimer`. {@link invalidateStabilityTimer} is the only
   * method that should touch `stabilityTimer` (clear) + this field (bump)
   * together, and every cancellation path goes through it.
   */
  private stabilityGeneration = 0;

  constructor(options: ReconnectBackoffOptions = {}) {
    this.baseMs = options.baseMs ?? 3000;
    this.maxMs = options.maxMs ?? 30000;
    this.multiplier = options.multiplier ?? 1.5;
    this.stabilityMs = options.stabilityMs ?? 0;
    this.jitterFactor = options.jitterFactor ?? 0.5;
    if (options.name !== undefined) {
      this.name = options.name;
    }
    this.logger = options.logger;
    this._currentDelay = this.baseMs;
  }

  /**
   * Current stored delay in milliseconds (pre-jitter). Exposed for
   * observability and test assertions; no production caller should branch on
   * this value.
   *
   * @internal
   */
  get currentDelay(): number {
    return this._currentDelay;
  }

  /**
   * Whether scheduling is enabled. `true` after {@link resume}, `false`
   * after {@link stop} (and by default at construction). Exposed for
   * observability and test assertions; no production caller should branch on
   * this value.
   *
   * @internal
   */
  get active(): boolean {
    return this._active;
  }

  /**
   * Invalidate any pending stability timer: clear the handle AND bump
   * {@link stabilityGeneration} so that an already-queued (but not yet
   * dispatched) stability callback sees a generation mismatch and no-ops.
   *
   * `clearTimeout` cannot stop a callback that Node has already queued for
   * execution — a real event-loop corner case where a timer's tick fires
   * between synchronous code reaching this method and the callback actually
   * running. Bumping the generation is the only defense that survives that
   * race.
   *
   * The bump is unconditional (happens even when `stabilityTimer === null`),
   * which is harmless: the generation is just a counter used to distinguish
   * cycles, and every cancellation path is free to invalidate. This also
   * makes {@link schedule}, {@link stop}, and {@link resume} safe against a
   * stale callback from *any* prior cycle, not only the one whose timer
   * handle they happen to be holding.
   */
  private invalidateStabilityTimer(): void {
    if (this.stabilityTimer !== null) {
      clearTimeout(this.stabilityTimer);
      this.stabilityTimer = null;
    }
    this.stabilityGeneration += 1;
  }

  /**
   * Arm a reconnect timer that will invoke `fn` after the current jittered
   * delay. No-op when the backoff is inactive or a timer is already pending.
   *
   * Semantics:
   * 1. If `!active` or a reconnect timer is already pending, returns
   *    immediately (no-op). This dedup guard lets callers call from multiple
   *    handlers on the same failure (`on('end')` + `on('error')`) without
   *    double-stepping the delay.
   * 2. Invalidates any pending stability timer — a disconnect inside the
   *    stability window means the connection was NOT stable, so the
   *    escalated delay must be preserved. Goes through
   *    {@link invalidateStabilityTimer} so any already-queued stability
   *    callback is stamped stale via the generation bump, not merely
   *    `clearTimeout`'d.
   * 3. Uses the current delay to compute a jittered `setTimeout` argument,
   *    then escalates the stored delay by `multiplier` (capped at `maxMs`).
   *    The ordering is load-bearing: the first retry uses `baseMs ± jitter`,
   *    the second uses `baseMs * multiplier ± jitter`, etc. This matches
   *    the pre-extraction behavior at every caller site.
   * 4. When the timer fires, `fn` runs inside a try/catch. Synchronous
   *    throws (e.g., `reloadIpcToken()` file-read failure, `new URL()`
   *    parse failure) are absorbed and the next retry is scheduled with the
   *    already-escalated delay — a backoff-and-retry is the correct response
   *    to a transient token-file race.
   *
   * Note: `fn` is typed as `() => void`, not `() => Promise<void>`. If a
   * caller passes a promise-returning function, **async rejections from that
   * promise are NOT observed by this class** — only synchronous throws are
   * caught by the try/catch around `fn()`. Promise-returning callers must
   * attach their own `.catch(...)` to avoid unhandled rejections.
   */
  schedule(fn: () => void): void {
    if (!this._active) return;
    if (this.reconnectTimer !== null) return;

    // A disconnect inside the stability window means the connection was NOT
    // stable — preserve the escalated delay by invalidating any pending
    // stability-timer reset. The helper bumps `stabilityGeneration` so a
    // stability callback that was already queued for dispatch before we
    // reached this point no-ops instead of collapsing the escalated delay
    // back to `baseMs`.
    this.invalidateStabilityTimer();

    const delay = this._currentDelay;
    const jittered = Math.min(addJitter(delay, this.jitterFactor), this.maxMs);

    // Escalate AFTER computing jittered so the first scheduled retry uses
    // the base delay, the second uses `base * multiplier`, etc.
    this._currentDelay = Math.min(
      this._currentDelay * this.multiplier,
      this.maxMs,
    );

    this.logger?.info(
      {
        delayMs: delay,
        jitteredMs: jittered,
        ...(this.name !== undefined ? { name: this.name } : {}),
      },
      "Scheduling reconnect",
    );

    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      try {
        fn();
      } catch (err) {
        this.logger?.warn(
          {
            err,
            ...(this.name !== undefined ? { name: this.name } : {}),
          },
          "Reconnect callback threw synchronously; rescheduling",
        );
        // Retry with the already-escalated delay. reconnectTimer is null at
        // this point (set above on timer fire), so dedup does not block.
        this.schedule(fn);
      }
    }, jittered);
  }

  /**
   * Signal that the connection is stable. With `stabilityMs === 0` this
   * resets `currentDelay` to `baseMs` synchronously — guaranteeing the
   * caller invariant "after `markStable()`, the next synchronous read of
   * `currentDelay` shows `baseMs`", which several existing site tests rely
   * on. With `stabilityMs > 0` it arms the stability timer; a subsequent
   * {@link schedule} call (caused by a mid-window disconnect) cancels the
   * timer and preserves the escalated delay.
   *
   * No-op when `!active`, which handles the race where `stop()` ran while
   * a connect was in-flight and its `.then(() => markStable())` callback
   * fires against a torn-down backoff.
   */
  markStable(): void {
    if (!this._active) return;

    if (this.stabilityMs === 0) {
      // Synchronous reset. No `setTimeout(fn, 0)` deferral — tests and
      // callers rely on being able to read `currentDelay === baseMs`
      // immediately after this call returns.
      this._currentDelay = this.baseMs;
      return;
    }

    // Invalidate any prior stability cycle (clear the timer handle and
    // bump the generation so a stale queued callback no-ops). The helper
    // bumps unconditionally, so this also covers the "no timer was armed"
    // case — harmless because the generation is just a cycle discriminator.
    this.invalidateStabilityTimer();
    const generation = this.stabilityGeneration;
    this.stabilityTimer = setTimeout(() => {
      this.stabilityTimer = null;
      // Generation check: defense against an already-dispatched-but-not-yet-
      // run callback that `clearTimeout` could not cancel in time. A newer
      // `markStable` cycle bumps `stabilityGeneration`; the stale callback
      // sees the mismatch and no-ops.
      if (generation !== this.stabilityGeneration) return;
      if (!this._active) return;
      this._currentDelay = this.baseMs;
    }, this.stabilityMs);
  }

  /**
   * Fully tear down scheduling: cancel both timers, reset `currentDelay` to
   * `baseMs`, set `active` to false. Idempotent — a second call is a no-op.
   * Used by caller `disconnect()` and `markFatal()`/`latchReconnect()`.
   */
  stop(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    // Go through the helper so any already-queued stability callback is
    // invalidated by the generation bump. `_active = false` below is a
    // secondary defense — a stale callback would also hit the `!_active`
    // guard at the top of the stability setTimeout body — but the
    // generation bump keeps the defense explicit and independent of the
    // `active` flag.
    this.invalidateStabilityTimer();
    this._active = false;
    this._currentDelay = this.baseMs;
  }

  /**
   * Re-enable scheduling. Cancels any pending reconnect timer (a
   * caller-driven `connect()` supersedes a scheduled retry) and any pending
   * stability timer (the prior cycle's stability tracking is invalidated
   * by the caller-driven reset). Unlike {@link stop}, does NOT touch
   * `currentDelay` — a re-entry mid-cycle must not collapse the escalation
   * ladder. This asymmetry is load-bearing for callers' regression tests
   * that assert the delay survives a manual `connect()`.
   */
  resume(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    // Invalidate any pending stability timer so the prior cycle's stability
    // tracking cannot reset the escalation ladder after the caller has
    // explicitly re-entered the connect flow. Under `stabilityMs === 0` the
    // helper runs against a null timer (still bumps the generation — cheap
    // and harmless). Under `stabilityMs > 0` (once #87 enables it per site)
    // the generation bump prevents a late stability callback — including
    // one that was already queued before we reached `clearTimeout` — from
    // resetting `_currentDelay` after `_active = true` below.
    this.invalidateStabilityTimer();
    this._active = true;
    // Intentionally does NOT touch _currentDelay.
  }
}
