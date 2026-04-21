import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// Mock Tauri APIs before importing the store
const eventHandlers: Record<string, ((event: { payload: unknown }) => void)[]> =
  {};

vi.mock("@tauri-apps/api/event", () => {
  return {
    listen: vi.fn(
      (eventName: string, handler: (e: { payload: unknown }) => void) => {
        if (!eventHandlers[eventName]) {
          eventHandlers[eventName] = [];
        }
        eventHandlers[eventName].push(handler);
        return Promise.resolve(() => {
          eventHandlers[eventName] =
            eventHandlers[eventName]?.filter((h) => h !== handler) ?? [];
        });
      },
    ),
  };
});

vi.mock("../core/coreApi", () => ({
  getState: vi.fn(),
}));

vi.mock("../core/pttApi", () => ({
  setPttBinding: vi.fn(),
}));

vi.mock("../stores/toastStore", () => ({
  showToast: vi.fn(),
}));

import type { UnifiedState } from "../core/coreApi";
import * as coreApi from "../core/coreApi";
import { showToast } from "../stores/toastStore";
import { useWorldStore } from "../stores/worldStore";

const mockedGetState = vi.mocked(coreApi.getState);
const mockedShowToast = vi.mocked(showToast);

function emitEvent(eventName: string, payload: unknown) {
  (eventHandlers[eventName] ?? []).forEach((h) => {
    h({ payload });
  });
}

function clearHandlers() {
  for (const key of Object.keys(eventHandlers)) {
    delete eventHandlers[key];
  }
}

function makeUnifiedState(revision = 1): UnifiedState {
  return {
    version: "1.0",
    revision,
    status: {
      dcs_bios: { connected: false, stale: false, epoch: 0 },
      vaicom_state: { connected: false, stale: false, epoch: 0 },
      vaicom_events: { connected: false, stale: false, epoch: 0 },
      dcs_lua: { connected: false, stale: false, epoch: 0 },
      rio: { connected: false, stale: false, epoch: 0 },
    },
    snapshot: { phase: "startup", phase_confidence: 0 },
    bios: {},
    lua: {},
    derived: { power_state: "unknown", phase: "unknown", phase_confidence: 0 },
  };
}

/** Create a promise that will never resolve unless aborted — used to pause reconnect loop. */
function makeNeverResolving(): Promise<never> {
  return new Promise(() => {
    /* intentionally never resolves */
  });
}

describe("worldStore — heartbeat and reconnection", () => {
  let cleanup: (() => void) | null = null;

  beforeEach(() => {
    vi.useFakeTimers();
    clearHandlers();
    useWorldStore.setState({
      coreState: null,
      coreConnected: false,
      processStatus: [],
      pttState: null,
      audioHealth: null,
      _worldRevision: 0,
      reconnecting: false,
      reconnectAttempt: 0,
      retryController: null,
    });
    mockedGetState.mockReset();
    mockedShowToast.mockReset();
    cleanup = null;
  });

  afterEach(() => {
    // Abort any running reconnection loop before clearing timers
    useWorldStore.getState().retryController?.abort();
    if (cleanup) {
      cleanup();
      cleanup = null;
    }
    vi.clearAllTimers();
    vi.useRealTimers();
  });

  it("heartbeat timeout does NOT start before first heartbeat received", async () => {
    mockedGetState.mockResolvedValue(makeUnifiedState());

    const cleanupFn = await useWorldStore.getState().initialize();
    cleanup = cleanupFn;

    expect(useWorldStore.getState().coreConnected).toBe(true);

    // Advance 31s without any heartbeat — timer was never armed so no disconnect
    await vi.advanceTimersByTimeAsync(31_000);

    expect(useWorldStore.getState().reconnecting).toBe(false);
    expect(useWorldStore.getState().coreConnected).toBe(true);
  });

  it("heartbeat resets the watchdog timer — no disconnect if beats arrive within 30s", async () => {
    mockedGetState.mockResolvedValue(makeUnifiedState());

    const cleanupFn = await useWorldStore.getState().initialize();
    cleanup = cleanupFn;

    emitEvent("core-heartbeat", null);
    expect(useWorldStore.getState().coreConnected).toBe(true);

    // Advance 25s, reset timer with another heartbeat
    await vi.advanceTimersByTimeAsync(25_000);
    emitEvent("core-heartbeat", null);

    // Advance another 25s — still within 30s of last heartbeat, no disconnect
    await vi.advanceTimersByTimeAsync(25_000);

    expect(useWorldStore.getState().reconnecting).toBe(false);
    expect(useWorldStore.getState().coreConnected).toBe(true);
  });

  it("heartbeat timeout after 30s sets reconnecting=true and coreConnected=false", async () => {
    // Initial fetch succeeds; reconnect loop hangs (never resolves) so we can observe state
    mockedGetState
      .mockResolvedValueOnce(makeUnifiedState(1))
      .mockReturnValue(makeNeverResolving());

    const cleanupFn = await useWorldStore.getState().initialize();
    cleanup = cleanupFn;

    expect(useWorldStore.getState().coreConnected).toBe(true);

    // Arm the heartbeat watchdog
    emitEvent("core-heartbeat", null);

    // Advance 30+ seconds — watchdog fires, sets reconnecting=true
    await vi.advanceTimersByTimeAsync(31_000);

    // The reconnect loop calls getState (which hangs) — state should be reconnecting
    expect(useWorldStore.getState().reconnecting).toBe(true);
    expect(useWorldStore.getState().coreConnected).toBe(false);
  });

  it("world-model-changed is ignored while reconnecting (no flicker)", async () => {
    mockedGetState
      .mockResolvedValueOnce(makeUnifiedState(1))
      .mockReturnValue(makeNeverResolving());

    const cleanupFn = await useWorldStore.getState().initialize();
    cleanup = cleanupFn;

    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(31_000);

    expect(useWorldStore.getState().reconnecting).toBe(true);
    expect(useWorldStore.getState().coreConnected).toBe(false);

    // Stale push from previous connection — must be ignored
    emitEvent("world-model-changed", makeUnifiedState(2));

    expect(useWorldStore.getState().coreConnected).toBe(false);
    expect(useWorldStore.getState().reconnecting).toBe(true);
  });

  it("successful reconnection clears state and shows toast", async () => {
    // Initial fetch ok; reconnect: first attempt fails (causes delay), second succeeds
    mockedGetState
      .mockResolvedValueOnce(makeUnifiedState(1)) // initial
      .mockRejectedValueOnce(new Error("down")) // reconnect attempt 1
      .mockResolvedValue(makeUnifiedState(2)); // reconnect attempt 2+

    const cleanupFn = await useWorldStore.getState().initialize();
    cleanup = cleanupFn;

    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(31_000);

    // After timeout: reconnect loop starts. Attempt 1 fails immediately.
    // Loop now waits for backoff delay (1000ms base, attempt=1, with jitter up to 1500ms).
    // Advance well past that delay:
    await vi.advanceTimersByTimeAsync(2_000);

    // Let microtasks settle (promise chains from async functions)
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();

    expect(useWorldStore.getState().reconnecting).toBe(false);
    expect(useWorldStore.getState().coreConnected).toBe(true);
    expect(mockedShowToast).toHaveBeenCalledWith(
      "success",
      "Connection restored",
    );
  });

  it("reconnectAttempt increments on each failed retry", async () => {
    mockedGetState
      .mockResolvedValueOnce(makeUnifiedState(1)) // initial
      .mockRejectedValueOnce(new Error("down")) // attempt 1 fails
      .mockReturnValue(makeNeverResolving()); // attempt 2 hangs

    const cleanupFn = await useWorldStore.getState().initialize();
    cleanup = cleanupFn;

    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(31_000);

    // Attempt 1 fires (getState rejects immediately), increments attempt to 1
    // Then waits backoff delay before attempt 2
    await vi.advanceTimersByTimeAsync(2_000);
    await Promise.resolve();
    await Promise.resolve();

    expect(useWorldStore.getState().reconnectAttempt).toBeGreaterThanOrEqual(1);
  });
});
