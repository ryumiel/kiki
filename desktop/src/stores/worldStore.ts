import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import type { UnifiedState } from "../core/coreApi";
import * as coreApi from "../core/coreApi";
import type { ProcessStatus } from "../core/processApi";
import type { CapturedBinding, PttState } from "../core/pttApi";
import * as pttApi from "../core/pttApi";
import { withRetry } from "../lib/retry";
import { showToast } from "./toastStore";
import type { AudioHealthPayload } from "./types";

/** Milliseconds without a heartbeat before treating core as disconnected. */
const HEARTBEAT_TIMEOUT_MS = 30_000;

export interface WorldState {
  // Server-authoritative world model
  coreState: UnifiedState | null;
  coreConnected: boolean;
  processStatus: ProcessStatus[];
  pttState: PttState | null;
  audioHealth: AudioHealthPayload | null;

  // Internal revision tracking for race-condition prevention
  _worldRevision: number;

  // Reconnection state
  reconnecting: boolean;
  reconnectAttempt: number;
  retryController: AbortController | null;

  // Actions
  initialize: () => Promise<() => void>;
  retryNow: () => void;
}

export const useWorldStore = create<WorldState>((set, get) => ({
  coreState: null,
  coreConnected: false,
  processStatus: [],
  pttState: null,
  audioHealth: null,
  _worldRevision: 0,

  reconnecting: false,
  reconnectAttempt: 0,
  retryController: null,

  retryNow: () => {
    const { retryController } = get();
    // Abort the current backoff wait
    retryController?.abort();
    // A new controller will be created by the reconnection loop
  },

  initialize: async () => {
    const unlisteners: (() => void)[] = [];

    // Heartbeat state (module-scoped to survive store reference changes)
    let heartbeatTimer: ReturnType<typeof setTimeout> | null = null;
    let firstHeartbeatReceived = false;

    /** Start or reset the heartbeat watchdog timer. */
    function resetHeartbeatTimer() {
      if (heartbeatTimer !== null) {
        clearTimeout(heartbeatTimer);
      }
      heartbeatTimer = setTimeout(() => {
        heartbeatTimer = null;
        const state = get();
        // Only trigger disconnect if we were previously connected
        if (state.coreConnected) {
          set({
            coreConnected: false,
            reconnecting: true,
            reconnectAttempt: 0,
          });
          startReconnectionLoop();
        }
      }, HEARTBEAT_TIMEOUT_MS);
    }

    /** Exponential backoff reconnection loop. Runs until connected or aborted. */
    async function startReconnectionLoop() {
      // Create a fresh AbortController for this reconnection attempt series
      let controller = new AbortController();
      set({ retryController: controller });

      let attempt = 0;
      while (true) {
        if (controller.signal.aborted) {
          // "Retry Now" was pressed — restart with a new controller
          const newController = new AbortController();
          controller = newController;
          set({ retryController: newController, reconnectAttempt: attempt });
          // Immediately attempt reconnect (no delay)
          try {
            const state = await coreApi.getState();
            const current = get()._worldRevision;
            if (state.revision >= current) {
              set({
                coreState: state,
                coreConnected: true,
                _worldRevision: state.revision,
                reconnecting: false,
                reconnectAttempt: 0,
                retryController: null,
              });
              showToast("success", "Connection restored");
              resetHeartbeatTimer();
            }
            return;
          } catch {
            // Failed after retry-now, continue loop with fresh controller
            attempt++;
            set({ reconnectAttempt: attempt, retryController: controller });
            // Fall through to continue loop with exponential backoff
          }
        }

        try {
          attempt++;
          set({ reconnectAttempt: attempt });

          const state = await coreApi.getState();
          const current = get()._worldRevision;
          if (state.revision >= current) {
            set({
              coreState: state,
              coreConnected: true,
              _worldRevision: state.revision,
              reconnecting: false,
              reconnectAttempt: 0,
              retryController: null,
            });
            showToast("success", "Connection restored");
            resetHeartbeatTimer();
          }
          return;
        } catch {
          // Wait with exponential backoff before next attempt
          const baseDelay = 1000;
          const maxDelay = 30_000;
          const exponential = baseDelay * 2 ** (attempt - 1);
          let delay = Math.min(exponential, maxDelay);
          delay = delay + Math.random() * delay * 0.5;

          await new Promise<void>((resolve) => {
            const timer = setTimeout(resolve, delay);
            const onAbort = () => {
              clearTimeout(timer);
              resolve(); // resolve so loop continues and checks abort flag
            };
            controller.signal.addEventListener("abort", onAbort, {
              once: true,
            });
          });
        }
      }
    }

    // Subscribe to core-heartbeat events
    const unlistenHeartbeat = await listen<null>("core-heartbeat", () => {
      if (!firstHeartbeatReceived) {
        firstHeartbeatReceived = true;
        // Only start the watchdog timer after the first heartbeat received.
        // This prevents false disconnect during Vosk model load (5-10s).
      }
      resetHeartbeatTimer();
    });
    unlisteners.push(unlistenHeartbeat);

    // Subscribe to world-model-changed push events
    const unlistenWorld = await listen<UnifiedState>(
      "world-model-changed",
      (event) => {
        const incoming = event.payload;
        const current = get()._worldRevision;

        // Flicker prevention: while reconnecting, ignore world-model-changed events
        // that would set coreConnected: true. The reconnection state machine owns
        // the transition back to connected.
        if (get().reconnecting) {
          return;
        }

        // Revision-gated merge: only apply if newer or same (server is authoritative)
        if (incoming.revision >= current) {
          set({
            coreState: incoming,
            coreConnected: true,
            _worldRevision: incoming.revision,
          });
        }
      },
    );
    unlisteners.push(unlistenWorld);

    // Subscribe to process-status-changed push events
    const unlistenProcess = await listen<ProcessStatus[]>(
      "process-status-changed",
      (event) => {
        set({ processStatus: event.payload });
      },
    );
    unlisteners.push(unlistenProcess);

    // Subscribe to ptt-state-changed push events
    const unlistenPtt = await listen<PttState>("ptt-state-changed", (event) => {
      set({ pttState: event.payload });
    });
    unlisteners.push(unlistenPtt);

    // Subscribe to audio-health push events
    const unlistenAudio = await listen<AudioHealthPayload>(
      "audio-health",
      (event) => {
        set({ audioHealth: event.payload });
      },
    );
    unlisteners.push(unlistenAudio);

    // Subscribe to ptt-binding-captured push events
    // When a joystick button is captured during PTT bind mode, persist the binding.
    // Note: AudioPttTab also listens for this event and re-saves with an explicit
    // aircraftId when the settings panel is open. The double-write is harmless
    // (identical data) and avoids coupling the store to component-level state.
    const unlistenCaptured = await listen<CapturedBinding>(
      "ptt-binding-captured",
      async (event) => {
        const { channel, binding } = event.payload;
        try {
          await pttApi.setPttBinding(channel, binding);
        } catch (e) {
          console.error("Failed to persist captured PTT binding:", e);
          showToast("error", "Failed to persist captured PTT binding");
        }
      },
    );
    unlisteners.push(unlistenCaptured);

    // Initial fetch with retry (maxAttempts=3, maxDelayMs=5000 — ~7s total)
    // Shorter than the reconnection loop to fail fast on startup.
    try {
      const state = await withRetry(() => coreApi.getState(), {
        maxAttempts: 3,
        baseDelayMs: 1000,
        maxDelayMs: 5000,
      });
      const current = get()._worldRevision;
      if (state.revision >= current) {
        set({
          coreState: state,
          coreConnected: true,
          _worldRevision: state.revision,
        });
      }
    } catch {
      set({ coreConnected: false, coreState: null });
    }

    return () => {
      // Clean up heartbeat timer and abort any pending reconnection
      if (heartbeatTimer !== null) {
        clearTimeout(heartbeatTimer);
      }
      get().retryController?.abort();
      unlisteners.forEach((u) => {
        u();
      });
    };
  },
}));
