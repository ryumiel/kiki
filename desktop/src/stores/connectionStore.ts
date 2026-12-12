import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import type { CommsChangedPayload } from "../contracts/CommsChangedPayload";
import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import type { FlightContextChangedPayload } from "../contracts/FlightContextChangedPayload";
import type { AudioHealthSnapshot, UnifiedState } from "../core/coreApi";
import * as coreApi from "../core/coreApi";
import * as processApi from "../core/processApi";
import type { CapturedBinding, PttState } from "../core/pttApi";
import * as pttApi from "../core/pttApi";
import * as statusApi from "../core/statusApi";
import { useConnectivityStore } from "./connectivityStore";
import { useFlightStore } from "./flightStore";
import { showToast } from "./toastStore";
import type { AudioHealthPayload } from "./types";
import { coreId, useWorldStore } from "./worldStore";

const HEARTBEAT_TIMEOUT_MS = 30_000;
const BASE_RETRY_DELAY_MS = 1_000;
const MAX_RETRY_DELAY_MS = 30_000;

type Phase = "idle" | "hydrating" | "connected" | "reconnecting";

interface FocusedEvents {
  comms?: CommsChangedPayload | null;
  audioHealth?: AudioHealthPayload;
}

interface BufferedRaw {
  raw: UnifiedState;
  clearCommsAt?: number;
  audio?: { revision: number; value: AudioHealthSnapshot };
}

interface PendingEvents extends FocusedEvents {
  generation: number;
  rawStates?: Map<string | undefined, BufferedRaw>;
  connectivity?: ConnectivityChangedPayload;
  processStatus?: processApi.ProcessStatus[];
  flightContext?: FlightContextChangedPayload;
  pttState?: PttState;
}

interface HydrationSnapshot {
  rawState: UnifiedState;
  connectivity: ConnectivityChangedPayload;
  processStatus: processApi.ProcessStatus[];
  comms: CommsChangedPayload;
  flightContext: FlightContextChangedPayload;
  pttState: PttState;
}

export interface ConnectionState {
  coreConnected: boolean;
  reconnecting: boolean;
  reconnectAttempt: number;
  retryController: AbortController | null;
  hydratedOnce: boolean;

  initialize: () => Promise<() => void>;
  retryNow: () => void;
  reset: () => void;
}

const initialState = {
  coreConnected: false,
  reconnecting: false,
  reconnectAttempt: 0,
  retryController: null,
  hydratedOnce: false,
};

let activeInitializeSession = 0;

function commitHydration(
  snapshot: HydrationSnapshot,
  beforeRawCommit?: () => void,
) {
  const flightStore = useFlightStore.getState();

  useConnectivityStore
    .getState()
    .commitHydratedConnectivity(snapshot.connectivity);
  useConnectivityStore
    .getState()
    .commitHydratedProcessStatus(snapshot.processStatus);
  flightStore.commitHydratedComms(snapshot.comms);
  flightStore.commitHydratedFlightContext(snapshot.flightContext);
  flightStore.commitHydratedPttState(snapshot.pttState);
  return commitRawStateWithFocusedEffects(
    snapshot.rawState,
    "snapshot",
    beforeRawCommit,
  );
}

function adaptAudioHealthSnapshot(
  audio: AudioHealthSnapshot,
): AudioHealthPayload {
  return {
    is_running: audio.capture_active,
    is_ptt_active: audio.ptt_active,
    device_name: audio.device_name ?? null,
    rms_level: audio.rms_level,
    capture_active: audio.capture_active,
    dropped_drain_chunks: audio.dropped_drain_chunks,
    dropped_drain_chunks_16k: audio.dropped_drain_chunks_16k,
    error_flag: audio.error_flag,
    last_error: audio.last_error ?? null,
    mixer_error_flag: audio.mixer_error_flag,
    mixer_last_error: audio.mixer_last_error ?? null,
  };
}

function commitRawStateWithFocusedEffects(
  rawState: UnifiedState,
  source: "snapshot" | "event",
  beforeCommit?: () => void,
) {
  return useWorldStore.getState().commitRawState(
    rawState,
    () => {
      const flightStore = useFlightStore.getState();
      if (!rawState.comms) {
        flightStore.clearComms();
      }
      if (rawState.audio) {
        flightStore.commitHydratedAudioHealth(
          adaptAudioHealthSnapshot(rawState.audio),
        );
      }
      beforeCommit?.();
    },
    source,
  );
}

function bufferRaw(pending: PendingEvents, raw: UnifiedState) {
  const id = coreId(raw);
  const current = useWorldStore.getState().coreState;
  if (current && id === coreId(current) && raw.revision < current.revision)
    return;
  pending.rawStates ??= new Map();
  const previous = pending.rawStates.get(id);
  if (previous && raw.revision < previous.raw.revision) return;
  // Fold effects in arrival order. A later raw event may leave either field
  // untouched. Only the selected instance can publish the accumulated values.
  const candidate = previous ?? { raw };
  candidate.raw = raw;
  if (id && !raw.comms) candidate.clearCommsAt = raw.revision;
  if (id && raw.audio)
    candidate.audio = { revision: raw.revision, value: raw.audio };
  pending.rawStates.set(id, candidate);
}

function bufferFocused(pending: PendingEvents, update: FocusedEvents) {
  // A snapshot may identify an instance that has not sent a raw event yet.
  Object.assign(pending, update);
  for (const candidate of pending.rawStates?.values() ?? []) {
    if (update.comms) candidate.clearCommsAt = undefined;
    if (update.audioHealth) candidate.audio = undefined;
  }
}

function commitBufferedRaw(
  candidate: BufferedRaw,
  pending: PendingEvents,
  snapshot?: UnifiedState,
) {
  // Legacy hydration gives focused events precedence over raw effects.
  if (!coreId(candidate.raw)) {
    return commitRawStateWithFocusedEffects(candidate.raw, "event", () =>
      applyPendingFocusedEvents(pending),
    );
  }
  // A qualifying final revision can carry effects from an earlier event.
  // Check each one against the same baseline as the raw state.
  const world = useWorldStore.getState();
  const floor = snapshot?.revision ?? world._worldRevision;
  return world.commitRawState(
    candidate.raw,
    () => {
      const clear =
        candidate.clearCommsAt !== undefined && candidate.clearCommsAt >= floor;
      const audio = candidate.audio;
      applyPendingFocusedEvents({
        comms: clear
          ? null
          : (pending.comms ?? (snapshot && !snapshot.comms ? null : undefined)),
        audioHealth:
          audio && audio.revision >= floor
            ? adaptAudioHealthSnapshot(audio.value)
            : (pending.audioHealth ??
              (snapshot?.audio
                ? adaptAudioHealthSnapshot(snapshot.audio)
                : undefined)),
      });
    },
    snapshot ? "snapshot" : "event",
  );
}

function applyPendingEvents(
  pending: PendingEvents | null,
  generation: number,
  pendingFocusedAppliedDuringHydration = false,
) {
  if (!pending || pending.generation !== generation) {
    return;
  }

  const connectivityStore = useConnectivityStore.getState();
  const flightStore = useFlightStore.getState();
  let pendingFocusedAppliedBeforeRawCommit =
    pendingFocusedAppliedDuringHydration;

  const candidate = pending.rawStates?.get(
    coreId(useWorldStore.getState().coreState),
  );
  if (candidate) {
    pendingFocusedAppliedBeforeRawCommit =
      commitBufferedRaw(candidate, pending) ||
      pendingFocusedAppliedBeforeRawCommit;
  }
  if (pending.connectivity) {
    connectivityStore.applyConnectivityEvent(pending.connectivity, true);
  }
  if (pending.processStatus) {
    connectivityStore.applyProcessStatusEvent(pending.processStatus, true);
  }
  if (pending.comms && !pendingFocusedAppliedBeforeRawCommit) {
    flightStore.applyCommsEvent(pending.comms, true);
  }
  if (pending.flightContext) {
    flightStore.applyFlightContextEvent(pending.flightContext, true);
  }
  if (pending.pttState) {
    flightStore.applyPttStateEvent(pending.pttState, true);
  }
  if (pending.audioHealth && !pendingFocusedAppliedBeforeRawCommit) {
    flightStore.applyAudioHealthEvent(pending.audioHealth);
  }
}

function applyPendingFocusedEvents(pending: FocusedEvents) {
  const flightStore = useFlightStore.getState();
  if (pending.comms === null) {
    flightStore.clearComms();
  } else if (pending.comms) {
    flightStore.applyCommsEvent(pending.comms, true);
  }
  if (pending.audioHealth) {
    flightStore.applyAudioHealthEvent(pending.audioHealth);
  }
}

function hasPendingFocusedEvents(pending: PendingEvents | null) {
  return Boolean(pending?.comms || pending?.audioHealth);
}

async function fetchHydrationSnapshot(): Promise<HydrationSnapshot> {
  const [
    rawState,
    connectivity,
    processStatus,
    comms,
    flightContext,
    pttState,
  ] = await Promise.all([
    coreApi.getState(),
    statusApi.getConnectivity(),
    processApi.getProcessStatus(),
    statusApi.getComms(),
    statusApi.getFlightContext(),
    pttApi.getPttState(),
  ]);

  return {
    rawState,
    connectivity,
    processStatus,
    comms,
    flightContext,
    pttState,
  };
}

export const useConnectionStore = create<ConnectionState>((set, get) => ({
  ...initialState,

  retryNow: () => {
    get().retryController?.abort();
  },

  reset: () => {
    activeInitializeSession++;
    get().retryController?.abort();
    set(initialState);
  },

  initialize: async () => {
    const sessionId = ++activeInitializeSession;
    const unlisteners: (() => void)[] = [];
    let heartbeatTimer: ReturnType<typeof setTimeout> | null = null;
    let firstHeartbeatReceived = false;
    let disposed = false;
    let phase: Phase = "idle";
    let generation = 0;
    let pendingEvents: PendingEvents | null = null;
    let retryLoopRunning = false;
    let ownedRetryController: AbortController | null = null;
    let confirmation: { pending: PendingEvents } | null = null;

    async function confirmInstance(pending: PendingEvents) {
      const request = { pending };
      confirmation = request;
      let snapshot: UnifiedState;
      try {
        snapshot = await coreApi.getState();
      } catch {
        // Keep the current owner. A later event can retry confirmation.
        if (confirmation === request) confirmation = null;
        return;
      }
      if (!ownsSession() || confirmation !== request) return;
      confirmation = null;
      const id = coreId(snapshot);
      if (!id || id === coreId(useWorldStore.getState().coreState)) return;
      const candidate = pending.rawStates?.get(id);
      if (candidate && candidate.raw.revision >= snapshot.revision) {
        commitBufferedRaw(candidate, pending, snapshot);
      } else {
        commitRawStateWithFocusedEffects(snapshot, "snapshot", () =>
          applyPendingFocusedEvents(pending),
        );
      }
    }

    function receiveRaw(raw: UnifiedState) {
      const id = coreId(raw);
      if (!id || id === coreId(useWorldStore.getState().coreState)) {
        commitRawStateWithFocusedEffects(raw, "event");
        return;
      }
      const pending = confirmation?.pending ?? { generation };
      const alreadyChecking = pending.rawStates?.has(id);
      bufferRaw(pending, raw);
      if (!alreadyChecking) void confirmInstance(pending);
    }

    function ownsSession() {
      return activeInitializeSession === sessionId && !disposed;
    }

    function clearHeartbeatTimer() {
      if (heartbeatTimer !== null) {
        clearTimeout(heartbeatTimer);
        heartbeatTimer = null;
      }
    }

    function ensurePending(): PendingEvents {
      if (!pendingEvents || pendingEvents.generation !== generation) {
        pendingEvents = { generation };
      }
      return pendingEvents;
    }

    function acceptingBufferedEvents() {
      return phase === "hydrating" || phase === "reconnecting";
    }

    function resetHeartbeatTimer() {
      clearHeartbeatTimer();
      heartbeatTimer = setTimeout(() => {
        if (!ownsSession()) {
          return;
        }
        heartbeatTimer = null;
        if (get().coreConnected) {
          confirmation = null;
          generation++;
          pendingEvents = { generation };
          phase = "reconnecting";
          set({
            coreConnected: false,
            reconnecting: true,
            reconnectAttempt: 0,
          });
          startReconnectionLoop();
        }
      }, HEARTBEAT_TIMEOUT_MS);
    }

    async function hydrateActiveGeneration(
      activeGeneration: number,
      showRestoredToast: boolean,
    ): Promise<boolean> {
      phase = get().reconnecting ? "reconnecting" : "hydrating";
      if (!pendingEvents || pendingEvents.generation !== activeGeneration) {
        pendingEvents = { generation: activeGeneration };
      }

      try {
        const snapshot = await fetchHydrationSnapshot();
        if (!ownsSession() || activeGeneration !== generation) {
          return false;
        }

        const pendingFocusedAppliedDuringHydration =
          commitHydration(snapshot, () => {
            if (pendingEvents?.generation === activeGeneration) {
              applyPendingFocusedEvents(pendingEvents);
            }
          }) && hasPendingFocusedEvents(pendingEvents);
        applyPendingEvents(
          pendingEvents,
          activeGeneration,
          pendingFocusedAppliedDuringHydration,
        );
        const buffered = pendingEvents;
        pendingEvents = null;
        phase = "connected";
        const current = coreId(useWorldStore.getState().coreState);
        const states = buffered.rawStates;
        if (
          states &&
          Array.from(states.keys()).some((id) => id && id !== current)
        ) {
          void confirmInstance(buffered);
        }
        set({
          coreConnected: true,
          reconnecting: false,
          reconnectAttempt: 0,
          retryController: null,
          hydratedOnce: true,
        });
        if (showRestoredToast) {
          showToast("success", "Connection restored");
        }
        if (firstHeartbeatReceived) {
          resetHeartbeatTimer();
        }
        return true;
      } catch {
        if (ownsSession() && activeGeneration === generation) {
          phase = "reconnecting";
          set({
            coreConnected: false,
            reconnecting: true,
          });
        }
        return false;
      }
    }

    async function waitForRetryDelay(
      attempt: number,
      controller: AbortController,
    ) {
      const exponential = BASE_RETRY_DELAY_MS * 2 ** (attempt - 1);
      const baseDelay = Math.min(exponential, MAX_RETRY_DELAY_MS);
      const delay = baseDelay + Math.random() * baseDelay * 0.5;

      await new Promise<void>((resolve) => {
        if (controller.signal.aborted) {
          resolve();
          return;
        }
        const timer = setTimeout(resolve, delay);
        const onAbort = () => {
          clearTimeout(timer);
          resolve();
        };
        controller.signal.addEventListener("abort", onAbort, { once: true });
      });
    }

    async function startReconnectionLoop() {
      if (retryLoopRunning || !ownsSession()) {
        return;
      }
      retryLoopRunning = true;
      phase = "reconnecting";
      let controller = new AbortController();
      ownedRetryController = controller;
      let attempt = 0;
      set({
        reconnecting: true,
        retryController: controller,
      });

      try {
        while (ownsSession() && generation > 0) {
          if (controller.signal.aborted) {
            controller = new AbortController();
            ownedRetryController = controller;
            set({ retryController: controller });
          }

          attempt++;
          set({ reconnectAttempt: attempt });
          const connected = await hydrateActiveGeneration(generation, true);
          if (connected) {
            return;
          }
          if (!ownsSession()) {
            return;
          }
          await waitForRetryDelay(attempt, controller);
        }
      } finally {
        retryLoopRunning = false;
      }
    }

    function applyOrBuffer<T>(
      apply: (payload: T) => void,
      buffer: (pending: PendingEvents, payload: T) => void,
      payload: T,
    ) {
      if (!ownsSession()) {
        return;
      }
      if (phase === "connected" && get().coreConnected) {
        apply(payload);
      } else if (acceptingBufferedEvents()) {
        buffer(ensurePending(), payload);
      }
    }

    unlisteners.push(
      await listen<null>("core-heartbeat", () => {
        if (!ownsSession()) {
          return;
        }
        if (!firstHeartbeatReceived) {
          firstHeartbeatReceived = true;
        }
        resetHeartbeatTimer();
      }),
    );

    unlisteners.push(
      await listen<UnifiedState>("world-model-changed", (event) => {
        applyOrBuffer(receiveRaw, bufferRaw, event.payload);
      }),
    );

    unlisteners.push(
      await listen<ConnectivityChangedPayload>(
        "connectivity-changed",
        (event) => {
          applyOrBuffer(
            (payload) =>
              useConnectivityStore
                .getState()
                .applyConnectivityEvent(payload, true),
            (pending, payload) => {
              pending.connectivity = payload;
            },
            event.payload,
          );
        },
      ),
    );

    unlisteners.push(
      await listen<processApi.ProcessStatus[]>(
        "process-status-changed",
        (event) => {
          applyOrBuffer(
            (payload) =>
              useConnectivityStore
                .getState()
                .applyProcessStatusEvent(payload, true),
            (pending, payload) => {
              pending.processStatus = payload;
            },
            event.payload,
          );
        },
      ),
    );

    unlisteners.push(
      await listen<CommsChangedPayload>("comms-changed", (event) => {
        if (confirmation)
          bufferFocused(confirmation.pending, { comms: event.payload });
        applyOrBuffer(
          (payload) => useFlightStore.getState().applyCommsEvent(payload, true),
          (pending, payload) => {
            bufferFocused(pending, { comms: payload });
          },
          event.payload,
        );
      }),
    );

    unlisteners.push(
      await listen<FlightContextChangedPayload>(
        "flight-context-changed",
        (event) => {
          applyOrBuffer(
            (payload) =>
              useFlightStore.getState().applyFlightContextEvent(payload, true),
            (pending, payload) => {
              pending.flightContext = payload;
            },
            event.payload,
          );
        },
      ),
    );

    unlisteners.push(
      await listen<PttState>("ptt-state-changed", (event) => {
        applyOrBuffer(
          (payload) =>
            useFlightStore.getState().applyPttStateEvent(payload, true),
          (pending, payload) => {
            pending.pttState = payload;
          },
          event.payload,
        );
      }),
    );

    unlisteners.push(
      await listen<AudioHealthPayload>("audio-health", (event) => {
        if (confirmation)
          bufferFocused(confirmation.pending, { audioHealth: event.payload });
        // Audio is useful once connected but is not part of the required
        // hydration tuple, so buffering it here must never gate Core lifecycle.
        applyOrBuffer(
          (payload) => useFlightStore.getState().applyAudioHealthEvent(payload),
          (pending, payload) => {
            bufferFocused(pending, { audioHealth: payload });
          },
          event.payload,
        );
      }),
    );

    unlisteners.push(
      await listen<CapturedBinding>("ptt-binding-captured", (event) => {
        if (!ownsSession()) {
          return;
        }
        void useFlightStore.getState().persistCapturedBinding(event.payload);
      }),
    );

    generation++;
    const connected = await hydrateActiveGeneration(generation, false);
    if (!connected && ownsSession()) {
      startReconnectionLoop();
    }

    return () => {
      disposed = true;
      generation++;
      phase = "idle";
      pendingEvents = null;
      clearHeartbeatTimer();
      if (activeInitializeSession === sessionId) {
        get().retryController?.abort();
        activeInitializeSession++;
        set({
          coreConnected: false,
          reconnecting: false,
          reconnectAttempt: 0,
          retryController: null,
        });
      } else {
        ownedRetryController?.abort();
      }
      unlisteners.forEach((unlisten) => {
        unlisten();
      });
    };
  },
}));
