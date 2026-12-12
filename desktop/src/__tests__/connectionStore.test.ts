import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { coreContext } from "./coreContext";

const eventHandlers: Record<string, ((event: { payload: unknown }) => void)[]> =
  {};

let pendingRegistration:
  | { channel: string; gate: ReturnType<typeof deferred<never>> }
  | undefined;

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    (eventName: string, handler: (event: { payload: unknown }) => void) => {
      if (pendingRegistration?.channel === eventName) {
        const { gate } = pendingRegistration;
        pendingRegistration = undefined;
        return gate.promise;
      }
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
}));

vi.mock("../core/coreApi", () => ({
  getState: vi.fn(),
}));

vi.mock("../core/statusApi", () => ({
  getConnectivity: vi.fn(),
  getComms: vi.fn(),
  getFlightContext: vi.fn(),
}));

vi.mock("../core/processApi", () => ({
  getProcessStatus: vi.fn(),
}));

vi.mock("../core/pttApi", () => ({
  getPttState: vi.fn(),
  setPttBinding: vi.fn(),
}));

vi.mock("../stores/toastStore", () => ({
  showToast: vi.fn(),
}));

import type { CommsChangedPayload } from "../contracts/CommsChangedPayload";
import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import type { FlightContextChangedPayload } from "../contracts/FlightContextChangedPayload";
import type { AudioHealthSnapshot, UnifiedState } from "../core/coreApi";
import * as coreApi from "../core/coreApi";
import type { ProcessStatus } from "../core/processApi";
import * as processApi from "../core/processApi";
import type { PttBinding, PttState } from "../core/pttApi";
import * as pttApi from "../core/pttApi";
import * as statusApi from "../core/statusApi";
import { useConnectionStore } from "../stores/connectionStore";
import { useConnectivityStore } from "../stores/connectivityStore";
import { useFlightStore } from "../stores/flightStore";
import { showToast } from "../stores/toastStore";
import type { AudioHealthPayload } from "../stores/types";
import { useWorldStore } from "../stores/worldStore";

const mockedGetState = vi.mocked(coreApi.getState);
const mockedGetConnectivity = vi.mocked(statusApi.getConnectivity);
const mockedGetProcessStatus = vi.mocked(processApi.getProcessStatus);
const mockedGetComms = vi.mocked(statusApi.getComms);
const mockedGetFlightContext = vi.mocked(statusApi.getFlightContext);
const mockedGetPttState = vi.mocked(pttApi.getPttState);
const mockedSetPttBinding = vi.mocked(pttApi.setPttBinding);
const mockedShowToast = vi.mocked(showToast);

function emitEvent(eventName: string, payload: unknown) {
  (eventHandlers[eventName] ?? []).forEach((handler) => {
    handler({ payload });
  });
}

function clearHandlers() {
  for (const key of Object.keys(eventHandlers)) {
    delete eventHandlers[key];
  }
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function flushPromises() {
  return Promise.resolve().then(() => Promise.resolve());
}

async function waitForListeners() {
  // Registration is complete once the first snapshot request starts.
  await vi.advanceTimersByTimeAsync(0);
  expect(mockedGetState).toHaveBeenCalled();
}

function makeUnifiedState(
  revision = 1,
  overrides: Partial<Pick<UnifiedState, "audio" | "comms">> = {},
): UnifiedState {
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
    snapshot: { phase: "Startup", phase_confidence: 0 },
    bios: {},
    lua: {},
    derived: { power_state: "unknown", phase: "Startup", phase_confidence: 0 },
    ...overrides,
  };
}

function makeConnectivity(connected = true): ConnectivityChangedPayload {
  return {
    dcs_bios: { connected, stale: false, epoch: 1 },
    vaicom_state: { connected, stale: false, epoch: 1 },
    vaicom_events: { connected, stale: false, epoch: 1 },
    dcs_lua: { connected, stale: false, epoch: 1 },
    rio: { connected, stale: false, epoch: 1 },
  };
}

function makeProcessStatus(name = "core"): ProcessStatus[] {
  return [{ name, state: "Running", pid: 42, uptime_seconds: 10 }];
}

function makeComms(radioName = "ARC-159"): CommsChangedPayload {
  return {
    mission: {},
    player: {},
    radios: [{ name: radioName, frequency_mhz: 305, modulation: "AM" }],
    recipients: {},
  } as CommsChangedPayload;
}

function makeRawComms(radioName = "ARC-159"): UnifiedState["comms"] {
  return makeComms(radioName) as UnifiedState["comms"];
}

function makeFlightContext(phase = "Startup"): FlightContextChangedPayload {
  return {
    phase,
    phase_confidence: 0.75,
    power_state: "unknown",
    altitude_ft: null,
    ias_kts: null,
    aircraft_type: "F-14",
  } as FlightContextChangedPayload;
}

function makePttState(active = false): PttState {
  return {
    active_channel: active ? "TX1" : null,
    bindings: {
      TX1: makeBinding("TX1"),
      TX2: makeBinding("TX2"),
      TX3: makeBinding("TX3"),
      TX4: makeBinding("TX4"),
    },
    is_listening: false,
    listening_channel: null,
  };
}

function makeBinding(label: string): PttBinding {
  return {
    button: {
      device_uuid: null,
      device_name: "Stick",
      button_code: label.length,
    },
    display_name: label,
  };
}

function makeAudioHealth(rms = 0.5): AudioHealthPayload {
  return {
    is_running: true,
    is_ptt_active: false,
    device_name: "Mic",
    rms_level: rms,
    capture_active: true,
    dropped_drain_chunks: 0,
    dropped_drain_chunks_16k: 0,
    error_flag: false,
    last_error: null,
    mixer_error_flag: false,
    mixer_last_error: null,
  };
}

function makeRawAudio(
  overrides: Partial<AudioHealthSnapshot> = {},
): AudioHealthSnapshot {
  return {
    capture_active: true,
    device_name: "Raw Mic",
    rms_level: 0.7,
    ptt_active: true,
    dropped_spsc_samples: 123,
    dropped_drain_chunks: 2,
    dropped_drain_chunks_16k: 3,
    error_flag: true,
    last_error: "capture failed",
    mixer_error_flag: true,
    mixer_last_error: "mixer failed",
    ...overrides,
  };
}

function instance(id: string, revision: number): UnifiedState {
  return { ...makeUnifiedState(revision), context: coreContext(id) };
}

function mockHydration(revision = 1) {
  mockedGetState.mockResolvedValue(
    makeUnifiedState(revision, { comms: makeRawComms() }),
  );
  mockedGetConnectivity.mockResolvedValue(makeConnectivity());
  mockedGetProcessStatus.mockResolvedValue(makeProcessStatus());
  mockedGetComms.mockResolvedValue(makeComms());
  mockedGetFlightContext.mockResolvedValue(makeFlightContext());
  mockedGetPttState.mockResolvedValue(makePttState());
}

describe("connectionStore lifecycle and staged hydration", () => {
  let cleanup: (() => void) | null = null;

  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(Math, "random").mockReturnValue(0);
    pendingRegistration = undefined;
    clearHandlers();
    useConnectionStore.getState().reset();
    useConnectivityStore.getState().reset();
    useFlightStore.getState().reset();
    useWorldStore.getState().reset();
    vi.clearAllMocks();
    cleanup = null;
  });

  afterEach(() => {
    cleanup?.();
    useConnectionStore.getState().retryController?.abort();
    vi.clearAllTimers();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("confirms a live replacement and ignores late lookups and rejected raw effects", async () => {
    mockHydration();
    const late = deferred<UnifiedState>();
    const current = deferred<UnifiedState>();
    const b = { ...instance("B", 1), audio: makeRawAudio() };
    mockedGetState
      .mockResolvedValueOnce(instance("A", 100))
      .mockReturnValueOnce(late.promise)
      .mockReturnValueOnce(current.promise)
      .mockResolvedValue(b);
    cleanup = await useConnectionStore.getState().initialize();
    emitEvent("world-model-changed", instance("other", 201));
    emitEvent("world-model-changed", b);
    emitEvent("world-model-changed", instance("B", 0));
    expect(useWorldStore.getState().coreState?.revision).toBe(100);
    emitEvent("comms-changed", makeComms("Focused"));
    emitEvent("audio-health", makeAudioHealth(0.9));
    emitEvent("world-model-changed", {
      ...instance("A", 101),
      audio: makeRawAudio(),
    });
    current.resolve(instance("B", 0));
    await flushPromises();
    expect(useWorldStore.getState().coreState).toBe(b);
    late.resolve(instance("A", 101));
    await flushPromises();
    emitEvent("world-model-changed", {
      ...instance("A", 101),
      audio: makeRawAudio(),
    });
    emitEvent(
      "world-model-changed",
      makeUnifiedState(300, { audio: makeRawAudio() }),
    );
    emitEvent("world-model-changed", instance("B", 0));
    await flushPromises();
    expect(useWorldStore.getState().coreState).toBe(b);
    expect(useFlightStore.getState().comms?.radios[0]?.name).toBe("Focused");
    expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.9);
  });

  it("preserves focused events when only the snapshot identifies the replacement", async () => {
    mockHydration();
    const lookup = deferred<UnifiedState>();
    mockedGetState
      .mockResolvedValueOnce(instance("A", 100))
      .mockReturnValueOnce(lookup.promise);
    cleanup = await useConnectionStore.getState().initialize();
    emitEvent("world-model-changed", instance("retired", 20));
    emitEvent("comms-changed", makeComms("Focused"));
    emitEvent("audio-health", makeAudioHealth(0.9));
    const b = { ...instance("B", 1), audio: makeRawAudio() };
    lookup.resolve(b);
    await flushPromises();
    expect(useWorldStore.getState().coreState).toBe(b);
    expect(useFlightStore.getState().comms?.radios[0]?.name).toBe("Focused");
    expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.9);
  });

  it.each([
    "A",
    "B",
  ])("orders reconnect effects when hydration reads %s", async (id) => {
    mockHydration();
    const lookup = deferred<UnifiedState>();
    const b = { ...instance("B", 2), audio: makeRawAudio() };
    mockedGetState
      .mockResolvedValueOnce(instance("A", 100))
      .mockReturnValueOnce(lookup.promise)
      .mockResolvedValue(b);
    cleanup = await useConnectionStore.getState().initialize();
    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(30_000);
    emitEvent("world-model-changed", instance("B", 1));
    emitEvent("comms-changed", makeComms("Earlier"));
    emitEvent("audio-health", makeAudioHealth(0.9));
    emitEvent("world-model-changed", b);
    lookup.resolve(instance(id, id === "A" ? 100 : 1));
    await vi.advanceTimersByTimeAsync(0);
    expect(useWorldStore.getState().coreState).toBe(b);
    expect(useFlightStore.getState().comms).toBeNull();
    expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.7);
  });

  it.each([
    "early",
    "delayed",
    "reconnect A",
    "reconnect B",
  ])("keeps the latest effect per field across B2 and B3 (%s)", async (mode) => {
    mockHydration();
    const lookup = deferred<UnifiedState>();
    const b1 = instance("B", 1);
    const b3 = { ...instance("B", 3), comms: makeRawComms() };
    mockedGetState
      .mockResolvedValueOnce(instance("A", 100))
      .mockReturnValueOnce(lookup.promise)
      .mockResolvedValue(b1);
    cleanup = await useConnectionStore.getState().initialize();
    if (mode.startsWith("reconnect")) {
      emitEvent("core-heartbeat", null);
      await vi.advanceTimersByTimeAsync(30_000);
    }
    emitEvent("world-model-changed", b1);
    if (mode === "early") {
      lookup.resolve(b1);
      await flushPromises();
    }
    emitEvent("comms-changed", makeComms("Earlier"));
    emitEvent("audio-health", makeAudioHealth(0.9));
    emitEvent("world-model-changed", {
      ...instance("B", 2),
      audio: makeRawAudio(),
    });
    emitEvent("world-model-changed", b3);
    if (mode !== "early")
      lookup.resolve(mode === "reconnect A" ? instance("A", 100) : b1);
    await vi.advanceTimersByTimeAsync(0);
    expect(useWorldStore.getState().coreState).toBe(b3);
    expect(useFlightStore.getState().comms).toBeNull();
    expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.7);
  });

  it.each([
    false,
    true,
  ])("ignores the effects of a lower buffered revision (reconnect %s)", async (reconnect) => {
    mockHydration();
    const lookup = deferred<UnifiedState>();
    const b3 = { ...instance("B", 3), audio: makeRawAudio({ rms_level: 0.6 }) };
    mockedGetState
      .mockResolvedValueOnce(instance("A", 100))
      .mockReturnValueOnce(lookup.promise)
      .mockResolvedValue(b3);
    cleanup = await useConnectionStore.getState().initialize();
    if (reconnect) {
      emitEvent("core-heartbeat", null);
      await vi.advanceTimersByTimeAsync(30_000);
    }
    emitEvent("world-model-changed", instance("B", 1));
    emitEvent("comms-changed", makeComms("Focused"));
    emitEvent("audio-health", makeAudioHealth(0.9));
    emitEvent("world-model-changed", {
      ...instance("B", 2),
      audio: makeRawAudio(),
    });
    lookup.resolve(reconnect ? instance("A", 100) : b3);
    await vi.advanceTimersByTimeAsync(0);
    expect(useWorldStore.getState().coreState).toBe(b3);
    expect(useFlightStore.getState().comms?.radios[0]?.name).toBe("Focused");
    expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.9);
  });

  it.each([
    "early",
    "delayed",
    "reconnect A",
    "reconnect B",
  ])("rejects intermediate effects below the confirmed revision (%s)", async (mode) => {
    for (const revision of [3, 4]) {
      mockHydration();
      const lookup = deferred<UnifiedState>();
      const snapshot = instance("B", 3);
      const last = { ...instance("B", revision), comms: makeRawComms() };
      mockedGetState
        .mockResolvedValueOnce(instance("A", 100))
        .mockReturnValueOnce(lookup.promise)
        .mockResolvedValue(snapshot);
      cleanup = await useConnectionStore.getState().initialize();
      if (mode.startsWith("reconnect")) {
        emitEvent("core-heartbeat", null);
        await vi.advanceTimersByTimeAsync(30_000);
      }
      emitEvent("world-model-changed", instance("B", 1));
      if (mode === "early") {
        lookup.resolve(snapshot);
        await flushPromises();
      }
      emitEvent("comms-changed", makeComms("Focused"));
      emitEvent("audio-health", makeAudioHealth(0.9));
      emitEvent("world-model-changed", {
        ...instance("B", 2),
        audio: makeRawAudio(),
      });
      emitEvent("world-model-changed", last);
      if (mode !== "early")
        lookup.resolve(mode === "reconnect A" ? instance("A", 100) : snapshot);
      await vi.advanceTimersByTimeAsync(0);
      expect(useWorldStore.getState().coreState).toBe(last);
      expect(useFlightStore.getState().comms?.radios[0]?.name).toBe("Focused");
      expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.9);
      cleanup();
      cleanup = null;
    }
  });

  it("orders focused effects around newer events from the replacement", async () => {
    mockHydration();
    const lookup = deferred<UnifiedState>();
    const b = { ...instance("B", 2), audio: makeRawAudio() };
    mockedGetState
      .mockResolvedValueOnce(instance("A", 100))
      .mockReturnValueOnce(lookup.promise);
    cleanup = await useConnectionStore.getState().initialize();
    emitEvent("world-model-changed", instance("B", 1));
    emitEvent("comms-changed", makeComms("Earlier"));
    emitEvent("audio-health", makeAudioHealth(0.9));
    emitEvent("world-model-changed", b);
    lookup.resolve(b);
    await flushPromises();
    expect(useWorldStore.getState().coreState).toBe(b);
    expect(useFlightStore.getState().comms).toBeNull();
    expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.7);
  });

  it("keeps current raw effects when a late event triggers a lookup", async () => {
    mockHydration();
    const lookup = deferred<UnifiedState>();
    const b = { ...instance("B", 2), audio: makeRawAudio() };
    mockedGetState
      .mockResolvedValueOnce(instance("B", 1))
      .mockReturnValueOnce(lookup.promise);
    cleanup = await useConnectionStore.getState().initialize();
    emitEvent("world-model-changed", instance("A", 101));
    emitEvent("comms-changed", makeComms("Focused"));
    emitEvent("audio-health", makeAudioHealth(0.9));
    emitEvent("world-model-changed", b);
    lookup.resolve(b);
    await flushPromises();
    expect(useWorldStore.getState().coreState).toBe(b);
    expect(useFlightStore.getState().comms).toBeNull();
    expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.7);
  });

  it.each([
    "A",
    "B",
  ])("keeps buffered B when reconnect initially reads %s", async (snapshotId) => {
    mockHydration();
    const reconnect = deferred<UnifiedState>();
    const b = instance("B", 1);
    mockedGetState
      .mockResolvedValueOnce(instance("A", 100))
      .mockReturnValueOnce(reconnect.promise)
      .mockResolvedValue(b);
    cleanup = await useConnectionStore.getState().initialize();
    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(30_000);
    emitEvent("world-model-changed", b);
    emitEvent("world-model-changed", instance("B", 0));
    emitEvent("world-model-changed", instance("A", 101));
    emitEvent("comms-changed", makeComms("Buffered"));
    reconnect.resolve(instance(snapshotId, snapshotId === "A" ? 100 : 0));
    await vi.advanceTimersByTimeAsync(0);
    expect(useWorldStore.getState().coreState).toBe(b);
    expect(useFlightStore.getState().comms?.radios[0]?.name).toBe("Buffered");
  });

  it("keeps legacy input until a lookup identifies the current runtime", async () => {
    mockHydration(100);
    cleanup = await useConnectionStore.getState().initialize();
    emitEvent("world-model-changed", makeUnifiedState(101));
    const b = instance("B", 1);
    mockedGetState
      .mockRejectedValueOnce(new Error("unavailable"))
      .mockResolvedValue(b);
    emitEvent("world-model-changed", b);
    await flushPromises();
    expect(useWorldStore.getState().coreState?.revision).toBe(101);
    emitEvent("world-model-changed", b);
    await flushPromises();
    emitEvent("world-model-changed", makeUnifiedState(102));
    expect(useWorldStore.getState().coreState).toBe(b);
  });

  it("does not arm the heartbeat watchdog before the first heartbeat", async () => {
    mockHydration();

    cleanup = await useConnectionStore.getState().initialize();
    await vi.advanceTimersByTimeAsync(31_000);

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(useConnectionStore.getState().reconnecting).toBe(false);
  });

  it("resets the heartbeat watchdog when heartbeats arrive within 30s", async () => {
    mockHydration();

    cleanup = await useConnectionStore.getState().initialize();
    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(25_000);
    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(25_000);

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(useConnectionStore.getState().reconnecting).toBe(false);
  });

  it("starts reconnecting after heartbeat timeout and ignores raw flicker events", async () => {
    mockHydration(1);
    mockedGetState.mockResolvedValueOnce(makeUnifiedState(1));
    mockedGetConnectivity.mockResolvedValueOnce(makeConnectivity());
    mockedGetProcessStatus.mockResolvedValueOnce(makeProcessStatus());
    mockedGetComms.mockResolvedValueOnce(makeComms());
    mockedGetFlightContext.mockResolvedValueOnce(makeFlightContext());
    mockedGetPttState.mockResolvedValueOnce(makePttState());
    mockedGetState.mockReturnValue(new Promise(() => {}));

    cleanup = await useConnectionStore.getState().initialize();
    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(31_000);
    emitEvent("world-model-changed", makeUnifiedState(2));

    expect(useConnectionStore.getState().coreConnected).toBe(false);
    expect(useConnectionStore.getState().reconnecting).toBe(true);
    expect(useWorldStore.getState().coreState?.revision).toBe(1);
  });

  it("increments reconnect attempts and shows a success toast on reconnection", async () => {
    mockHydration(1);
    cleanup = await useConnectionStore.getState().initialize();

    mockedGetState
      .mockRejectedValueOnce(new Error("down"))
      .mockResolvedValue(makeUnifiedState(2));
    mockedGetConnectivity.mockResolvedValue(makeConnectivity());
    mockedGetProcessStatus.mockResolvedValue(makeProcessStatus("rio"));
    mockedGetComms.mockResolvedValue(makeComms("UHF"));
    mockedGetFlightContext.mockResolvedValue(makeFlightContext("Taxi"));
    mockedGetPttState.mockResolvedValue(makePttState(true));

    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(30_000);
    await flushPromises();

    expect(useConnectionStore.getState().reconnectAttempt).toBe(1);
    await vi.advanceTimersByTimeAsync(1_000);
    await flushPromises();

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(useConnectionStore.getState().reconnecting).toBe(false);
    expect(useWorldStore.getState().coreState?.revision).toBe(2);
    expect(mockedShowToast).toHaveBeenCalledWith(
      "success",
      "Connection restored",
    );
  });

  it("retryNow aborts backoff and starts the next attempt immediately", async () => {
    mockHydration(1);
    cleanup = await useConnectionStore.getState().initialize();

    mockedGetState
      .mockRejectedValueOnce(new Error("down"))
      .mockResolvedValue(makeUnifiedState(2));

    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(30_000);
    await flushPromises();
    expect(useConnectionStore.getState().reconnectAttempt).toBe(1);

    useConnectionStore.getState().retryNow();
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await flushPromises();

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(mockedGetState).toHaveBeenCalledTimes(3);
  });

  it("retryNow during in-flight reconnect skips the next backoff", async () => {
    mockHydration(1);
    cleanup = await useConnectionStore.getState().initialize();

    const reconnect = deferred<UnifiedState>();
    mockedGetState
      .mockReturnValueOnce(reconnect.promise)
      .mockResolvedValue(makeUnifiedState(2));

    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(30_000);
    await flushPromises();

    expect(useConnectionStore.getState().reconnectAttempt).toBe(1);
    useConnectionStore.getState().retryNow();
    reconnect.reject(new Error("still down"));
    await vi.advanceTimersByTimeAsync(0);
    await flushPromises();
    await flushPromises();
    await flushPromises();

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(mockedGetState).toHaveBeenCalledTimes(3);
  });

  it("keeps same-generation buffered events across failed reconnect attempts", async () => {
    mockHydration(1);
    cleanup = await useConnectionStore.getState().initialize();

    mockedGetState
      .mockRejectedValueOnce(new Error("down"))
      .mockResolvedValue(makeUnifiedState(2));
    mockedGetConnectivity.mockResolvedValue(makeConnectivity());
    mockedGetProcessStatus.mockResolvedValue(makeProcessStatus());
    mockedGetComms.mockResolvedValue(makeComms("Snapshot"));
    mockedGetFlightContext.mockResolvedValue(makeFlightContext("Snapshot"));
    mockedGetPttState.mockResolvedValue(makePttState());

    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(30_000);
    await flushPromises();

    emitEvent("world-model-changed", makeUnifiedState(3));
    emitEvent("comms-changed", makeComms("Buffered"));
    emitEvent("flight-context-changed", makeFlightContext("Cruise"));
    await vi.advanceTimersByTimeAsync(1_000);
    await flushPromises();

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(useWorldStore.getState().coreState?.revision).toBe(3);
    expect(useFlightStore.getState().comms?.radios[0]?.name).toBe("Buffered");
    expect(useFlightStore.getState().flightContext?.phase).toBe("Cruise");
  });

  it("prevents a stale overlapping initialize from committing or cleaning up the active session", async () => {
    const firstState = deferred<UnifiedState>();
    mockedGetState
      .mockReturnValueOnce(firstState.promise)
      .mockResolvedValue(makeUnifiedState(2));
    mockedGetConnectivity.mockResolvedValue(makeConnectivity());
    mockedGetProcessStatus.mockResolvedValue(makeProcessStatus());
    mockedGetComms.mockResolvedValue(makeComms());
    mockedGetFlightContext.mockResolvedValue(makeFlightContext());
    mockedGetPttState.mockResolvedValue(makePttState());

    const firstInitializing = useConnectionStore.getState().initialize();
    await waitForListeners();

    const activeCleanup = await useConnectionStore.getState().initialize();
    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(useWorldStore.getState().coreState?.revision).toBe(2);

    firstState.resolve(makeUnifiedState(1));
    const staleCleanup = await firstInitializing;
    await flushPromises();

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(useWorldStore.getState().coreState?.revision).toBe(2);

    staleCleanup();
    emitEvent("world-model-changed", makeUnifiedState(4));
    await flushPromises();

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(useWorldStore.getState().coreState?.revision).toBe(4);

    cleanup = activeCleanup;
  });

  it("ignores a stale heartbeat timeout after a newer initialize connects", async () => {
    const firstState = deferred<UnifiedState>();
    mockedGetState
      .mockReturnValueOnce(firstState.promise)
      .mockResolvedValue(makeUnifiedState(2));
    mockedGetConnectivity.mockResolvedValue(makeConnectivity());
    mockedGetProcessStatus.mockResolvedValue(makeProcessStatus());
    mockedGetComms.mockResolvedValue(makeComms());
    mockedGetFlightContext.mockResolvedValue(makeFlightContext());
    mockedGetPttState.mockResolvedValue(makePttState());

    const firstInitializing = useConnectionStore.getState().initialize();
    await waitForListeners();
    emitEvent("core-heartbeat", null);

    const activeCleanup = await useConnectionStore.getState().initialize();
    expect(useConnectionStore.getState().coreConnected).toBe(true);

    await vi.advanceTimersByTimeAsync(30_000);

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(useConnectionStore.getState().reconnecting).toBe(false);
    expect(useConnectionStore.getState().reconnectAttempt).toBe(0);

    firstState.resolve(makeUnifiedState(1));
    const staleCleanup = await firstInitializing;
    staleCleanup();

    cleanup = activeCleanup;
  });

  it("stages snapshots and buffered events until the complete tuple succeeds", async () => {
    const ptt = deferred<PttState>();
    mockedGetState.mockResolvedValue(makeUnifiedState(1));
    mockedGetConnectivity.mockResolvedValue(makeConnectivity());
    mockedGetProcessStatus.mockResolvedValue(makeProcessStatus());
    mockedGetComms.mockResolvedValue(makeComms());
    mockedGetFlightContext.mockResolvedValue(makeFlightContext());
    mockedGetPttState.mockReturnValue(ptt.promise);

    const initializing = useConnectionStore.getState().initialize();
    await waitForListeners();

    emitEvent("connectivity-changed", makeConnectivity(false));
    emitEvent("process-status-changed", makeProcessStatus("pending"));
    emitEvent("comms-changed", makeComms("Buffered"));
    emitEvent("flight-context-changed", makeFlightContext("Cruise"));
    emitEvent("ptt-state-changed", makePttState(true));
    emitEvent("audio-health", makeAudioHealth(0.9));
    emitEvent("world-model-changed", makeUnifiedState(2));

    expect(useWorldStore.getState().coreState).toBeNull();
    expect(useConnectivityStore.getState().connectivity).toBeNull();
    expect(useConnectivityStore.getState().processStatus).toEqual([]);
    expect(useFlightStore.getState().comms).toBeNull();
    expect(useFlightStore.getState().audioHealth).toBeNull();

    ptt.resolve(makePttState());
    cleanup = await initializing;

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(useWorldStore.getState().coreState?.revision).toBe(2);
    expect(
      useConnectivityStore.getState().connectivity?.dcs_bios.connected,
    ).toBe(false);
    expect(useConnectivityStore.getState().processStatus[0]?.name).toBe(
      "pending",
    );
    expect(useFlightStore.getState().comms?.radios[0]?.name).toBe("Buffered");
    expect(useFlightStore.getState().flightContext?.phase).toBe("Cruise");
    expect(useFlightStore.getState().pttState?.active_channel).toBe("TX1");
    expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.9);
  });

  it("clears hydrated comms when the accepted raw snapshot lacks comms", async () => {
    mockedGetState.mockResolvedValue(makeUnifiedState(1));
    mockedGetConnectivity.mockResolvedValue(makeConnectivity());
    mockedGetProcessStatus.mockResolvedValue(makeProcessStatus());
    mockedGetComms.mockResolvedValue(makeComms("Hydrated"));
    mockedGetFlightContext.mockResolvedValue(makeFlightContext());
    mockedGetPttState.mockResolvedValue(makePttState());

    cleanup = await useConnectionStore.getState().initialize();

    expect(useConnectionStore.getState().coreConnected).toBe(true);
    expect(useWorldStore.getState().coreState?.revision).toBe(1);
    expect(useFlightStore.getState().comms).toBeNull();
  });

  it("seeds hydrated audio from accepted raw snapshots before connected readiness is observable", async () => {
    const rawAudio = makeRawAudio({
      device_name: undefined,
      last_error: undefined,
      mixer_last_error: undefined,
    });
    mockedGetState.mockResolvedValue(
      makeUnifiedState(1, { audio: rawAudio, comms: makeRawComms() }),
    );
    mockedGetConnectivity.mockResolvedValue(makeConnectivity());
    mockedGetProcessStatus.mockResolvedValue(makeProcessStatus());
    mockedGetComms.mockResolvedValue(makeComms());
    mockedGetFlightContext.mockResolvedValue(makeFlightContext());
    mockedGetPttState.mockResolvedValue(makePttState());

    let audioWhenConnected: AudioHealthPayload | null = null;
    const unsubscribe = useConnectionStore.subscribe((state) => {
      if (state.coreConnected) {
        audioWhenConnected = useFlightStore.getState().audioHealth;
      }
    });

    cleanup = await useConnectionStore.getState().initialize();
    unsubscribe();

    expect(audioWhenConnected).toEqual({
      is_running: true,
      is_ptt_active: true,
      device_name: null,
      rms_level: 0.7,
      capture_active: true,
      dropped_drain_chunks: 2,
      dropped_drain_chunks_16k: 3,
      error_flag: true,
      last_error: null,
      mixer_error_flag: true,
      mixer_last_error: null,
    });
    expect(audioWhenConnected).not.toHaveProperty("dropped_spsc_samples");
  });

  it("clears populated comms on accepted connected raw snapshots without comms", async () => {
    mockHydration();
    cleanup = await useConnectionStore.getState().initialize();

    emitEvent("comms-changed", makeComms("Focused"));
    emitEvent("world-model-changed", makeUnifiedState(2));
    await flushPromises();

    expect(useWorldStore.getState().coreState?.revision).toBe(2);
    expect(useFlightStore.getState().comms).toBeNull();
  });

  it("does not clear comms for stale connected raw snapshots without comms", async () => {
    mockHydration(2);
    cleanup = await useConnectionStore.getState().initialize();

    emitEvent("comms-changed", makeComms("Focused"));
    emitEvent("world-model-changed", makeUnifiedState(1));
    await flushPromises();

    expect(useWorldStore.getState().coreState?.revision).toBe(2);
    expect(useFlightStore.getState().comms?.radios[0]?.name).toBe("Focused");
  });

  it("applies accepted raw focused effects before raw state subscribers are notified", async () => {
    mockHydration(1);
    cleanup = await useConnectionStore.getState().initialize();

    emitEvent("comms-changed", makeComms("Focused"));
    emitEvent("audio-health", makeAudioHealth(0.2));

    const observedWhenRawRevisionNotified: {
      comms: CommsChangedPayload | null;
      audio: AudioHealthPayload | null;
    } = { comms: null, audio: null };
    const unsubscribe = useWorldStore.subscribe((state) => {
      if (state.coreState?.revision === 2) {
        observedWhenRawRevisionNotified.comms = useFlightStore.getState().comms;
        observedWhenRawRevisionNotified.audio =
          useFlightStore.getState().audioHealth;
      }
    });

    emitEvent(
      "world-model-changed",
      makeUnifiedState(2, { audio: makeRawAudio({ rms_level: 0.8 }) }),
    );
    unsubscribe();

    expect(observedWhenRawRevisionNotified.comms).toBeNull();
    expect(observedWhenRawRevisionNotified.audio?.rms_level).toBe(0.8);
  });

  it("keeps same-generation buffered focused comms and audio ahead of raw hydration effects", async () => {
    const ptt = deferred<PttState>();
    mockedGetState.mockResolvedValue(
      makeUnifiedState(1, { audio: makeRawAudio(), comms: undefined }),
    );
    mockedGetConnectivity.mockResolvedValue(makeConnectivity());
    mockedGetProcessStatus.mockResolvedValue(makeProcessStatus());
    mockedGetComms.mockResolvedValue(makeComms("Hydrated"));
    mockedGetFlightContext.mockResolvedValue(makeFlightContext());
    mockedGetPttState.mockReturnValue(ptt.promise);

    const initializing = useConnectionStore.getState().initialize();
    await waitForListeners();

    emitEvent(
      "world-model-changed",
      makeUnifiedState(2, { audio: makeRawAudio({ rms_level: 0.1 }) }),
    );
    emitEvent("comms-changed", makeComms("Buffered"));
    emitEvent("audio-health", makeAudioHealth(0.9));

    const observedWhenHydrationRawRevisionNotified: {
      comms: CommsChangedPayload | null;
      audio: AudioHealthPayload | null;
    } = { comms: null, audio: null };
    const observedWhenPendingRawRevisionNotified: {
      comms: CommsChangedPayload | null;
      audio: AudioHealthPayload | null;
    } = { comms: null, audio: null };
    const unsubscribe = useWorldStore.subscribe((state) => {
      if (state.coreState?.revision === 1) {
        observedWhenHydrationRawRevisionNotified.comms =
          useFlightStore.getState().comms;
        observedWhenHydrationRawRevisionNotified.audio =
          useFlightStore.getState().audioHealth;
      }
      if (state.coreState?.revision === 2) {
        observedWhenPendingRawRevisionNotified.comms =
          useFlightStore.getState().comms;
        observedWhenPendingRawRevisionNotified.audio =
          useFlightStore.getState().audioHealth;
      }
    });

    ptt.resolve(makePttState());
    cleanup = await initializing;
    unsubscribe();

    expect(useWorldStore.getState().coreState?.revision).toBe(2);
    expect(
      observedWhenHydrationRawRevisionNotified.comms?.radios[0]?.name,
    ).toBe("Buffered");
    expect(observedWhenHydrationRawRevisionNotified.audio?.rms_level).toBe(0.9);
    expect(observedWhenPendingRawRevisionNotified.comms?.radios[0]?.name).toBe(
      "Buffered",
    );
    expect(observedWhenPendingRawRevisionNotified.audio?.rms_level).toBe(0.9);
    expect(useFlightStore.getState().comms?.radios[0]?.name).toBe("Buffered");
    expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.9);
  });

  it("does not partially commit domain or raw stores when required hydration fails", async () => {
    mockedGetState.mockResolvedValue(makeUnifiedState(1));
    mockedGetConnectivity.mockResolvedValue(makeConnectivity());
    mockedGetProcessStatus.mockResolvedValue(makeProcessStatus());
    mockedGetComms.mockRejectedValue(new Error("comms down"));
    mockedGetFlightContext.mockResolvedValue(makeFlightContext());
    mockedGetPttState.mockResolvedValue(makePttState());

    cleanup = await useConnectionStore.getState().initialize();

    expect(useConnectionStore.getState().coreConnected).toBe(false);
    expect(useConnectionStore.getState().reconnecting).toBe(true);
    expect(useWorldStore.getState().coreState).toBeNull();
    expect(useConnectivityStore.getState().connectivity).toBeNull();
    expect(useConnectivityStore.getState().processStatus).toEqual([]);
    expect(useFlightStore.getState().comms).toBeNull();
    expect(useFlightStore.getState().pttState).toBeNull();
  });

  it("applies events immediately while connected and routes captured bindings", async () => {
    mockHydration();
    cleanup = await useConnectionStore.getState().initialize();

    emitEvent("connectivity-changed", makeConnectivity(false));
    emitEvent("process-status-changed", makeProcessStatus("rio"));
    emitEvent("comms-changed", makeComms("Immediate"));
    emitEvent("flight-context-changed", makeFlightContext("Landing"));
    emitEvent("ptt-state-changed", makePttState(true));
    emitEvent("audio-health", makeAudioHealth(0.2));
    emitEvent(
      "world-model-changed",
      makeUnifiedState(3, { comms: makeRawComms() }),
    );
    emitEvent("ptt-binding-captured", {
      channel: "TX2",
      binding: makeBinding("Capture"),
    });
    await flushPromises();

    expect(
      useConnectivityStore.getState().connectivity?.dcs_bios.connected,
    ).toBe(false);
    expect(useConnectivityStore.getState().processStatus[0]?.name).toBe("rio");
    expect(useFlightStore.getState().comms?.radios[0]?.name).toBe("Immediate");
    expect(useFlightStore.getState().flightContext?.phase).toBe("Landing");
    expect(useFlightStore.getState().pttState?.active_channel).toBe("TX1");
    expect(useFlightStore.getState().audioHealth?.rms_level).toBe(0.2);
    expect(useWorldStore.getState().coreState?.revision).toBe(3);
    expect(mockedSetPttBinding).toHaveBeenCalledWith(
      "TX2",
      makeBinding("Capture"),
    );
  });

  it.each([
    "world-model-changed",
    "ptt-binding-captured",
  ])("removes subscriptions and cancels the watchdog when %s fails", async (channel) => {
    const gate = deferred<never>();
    pendingRegistration = { channel, gate };
    const setup = useConnectionStore.getState().initialize();
    await vi.advanceTimersByTimeAsync(0);
    expect(pendingRegistration).toBeUndefined();
    emitEvent("core-heartbeat", null);
    expect(vi.getTimerCount()).toBe(1);

    const failure = new Error("listen failed");
    gate.reject(failure);
    await expect(setup).rejects.toBe(failure);
    expect(Object.values(eventHandlers).flat()).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(0);
    const state = useConnectionStore.getState();
    await vi.advanceTimersByTimeAsync(31_000);
    expect(useConnectionStore.getState()).toBe(state);
    expect(mockedGetState).not.toHaveBeenCalled();
  });

  it("does not reconnect a pending replacement using the prior connected state", async () => {
    mockHydration();
    cleanup = await useConnectionStore.getState().initialize();
    expect(useConnectionStore.getState().coreConnected).toBe(true);
    const gate = deferred<never>();
    pendingRegistration = { channel: "ptt-binding-captured", gate };
    const replacement = useConnectionStore.getState().initialize();
    await vi.advanceTimersByTimeAsync(0);
    expect(pendingRegistration).toBeUndefined();
    emitEvent("core-heartbeat", null);
    await vi.advanceTimersByTimeAsync(31_000);

    const failure = new Error("replacement failed");
    gate.reject(failure);
    await expect(replacement).rejects.toBe(failure);
    expect(mockedGetState).toHaveBeenCalledTimes(1);
    expect(mockedShowToast).not.toHaveBeenCalled();
  });

  it("preserves newer listeners and hydration retry when an old registration fails", async () => {
    const gate = deferred<never>();
    pendingRegistration = { channel: "ptt-binding-captured", gate };
    const old = useConnectionStore.getState().initialize();
    await vi.advanceTimersByTimeAsync(0);
    expect(pendingRegistration).toBeUndefined();

    mockHydration(2);
    mockedGetState
      .mockRejectedValueOnce(new Error("offline"))
      .mockRejectedValueOnce(new Error("still offline"));
    cleanup = await useConnectionStore.getState().initialize();
    await vi.advanceTimersByTimeAsync(0);
    expect(eventHandlers["core-heartbeat"]).toHaveLength(2);
    const retry = useConnectionStore.getState().retryController;
    expect(retry?.signal.aborted).toBe(false);

    const failure = new Error("old registration failed");
    gate.reject(failure);
    await expect(old).rejects.toBe(failure);
    for (const handlers of Object.values(eventHandlers))
      expect(handlers).toHaveLength(1);
    expect(retry?.signal.aborted).toBe(false);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(useConnectionStore.getState().coreConnected).toBe(true);
    emitEvent("world-model-changed", makeUnifiedState(3));
    expect(useWorldStore.getState().coreState?.revision).toBe(3);
  });

  it("cleanup removes listeners, heartbeat timer, and retry controller", async () => {
    mockHydration();
    cleanup = await useConnectionStore.getState().initialize();
    emitEvent("core-heartbeat", null);

    const controller = new AbortController();
    const abortSpy = vi.spyOn(controller, "abort");
    useConnectionStore.setState({ retryController: controller });
    cleanup();
    cleanup = null;

    emitEvent("world-model-changed", makeUnifiedState(5));
    await vi.advanceTimersByTimeAsync(31_000);

    expect(abortSpy).toHaveBeenCalled();
    expect(useConnectionStore.getState().coreConnected).toBe(false);
    expect(useConnectionStore.getState().reconnecting).toBe(false);
    expect(useWorldStore.getState().coreState?.revision).toBe(1);
  });
});
