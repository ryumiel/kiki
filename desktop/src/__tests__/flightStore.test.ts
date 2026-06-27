import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CommsChangedPayload } from "../contracts/CommsChangedPayload";
import type { FlightContextChangedPayload } from "../contracts/FlightContextChangedPayload";
import type { CapturedBinding, PttState } from "../core/pttApi";
import * as pttApi from "../core/pttApi";
import { useFlightStore } from "../stores/flightStore";
import { showToast } from "../stores/toastStore";
import type { AudioHealthPayload } from "../stores/types";

vi.mock("../core/pttApi", () => ({
  setPttBinding: vi.fn(),
}));

vi.mock("../stores/toastStore", () => ({
  showToast: vi.fn(),
}));

const mockedSetPttBinding = vi.mocked(pttApi.setPttBinding);
const mockedShowToast = vi.mocked(showToast);

function makeComms(title = "Case I"): CommsChangedPayload {
  return {
    mission: {
      title,
      theatre: "Caucasus",
      multiplayer: false,
    },
    player: {
      callsign: "Kiki 1-1",
      username: "pilot",
      coalition: "blue",
      airborne: true,
    },
    radios: [],
    recipients: {},
  };
}

function makeFlightContext(
  phase: FlightContextChangedPayload["phase"] = "Startup",
): FlightContextChangedPayload {
  return {
    phase,
    phase_confidence: 0.9,
    power_state: "running",
    altitude_ft: 1200,
    ias_kts: 250,
    aircraft_type: "F-14B",
  };
}

function makePttState(listening = false): PttState {
  return {
    active_channel: null,
    bindings: {
      TX1: {
        button: {
          device_uuid: "stick-1",
          device_name: "Stick",
          button_code: 1,
        },
        display_name: "Stick Button 1",
      },
      TX2: {
        button: {
          device_uuid: "stick-1",
          device_name: "Stick",
          button_code: 2,
        },
        display_name: "Stick Button 2",
      },
      TX3: {
        button: {
          device_uuid: "stick-1",
          device_name: "Stick",
          button_code: 3,
        },
        display_name: "Stick Button 3",
      },
      TX4: {
        button: {
          device_uuid: "stick-1",
          device_name: "Stick",
          button_code: 4,
        },
        display_name: "Stick Button 4",
      },
    },
    is_listening: listening,
    listening_channel: listening ? "TX1" : null,
  };
}

function makeAudioHealth(isRunning = true): AudioHealthPayload {
  return {
    is_running: isRunning,
    is_ptt_active: false,
    device_name: "Mic",
    rms_level: 0.2,
    capture_active: true,
    dropped_drain_chunks: 0,
    dropped_drain_chunks_16k: 0,
    error_flag: false,
    last_error: null,
    mixer_error_flag: false,
    mixer_last_error: null,
  };
}

function makeCapturedBinding(): CapturedBinding {
  return {
    channel: "TX1",
    binding: {
      button: {
        device_uuid: "stick-1",
        device_name: "Stick",
        button_code: 1,
      },
      display_name: "Stick Button 1",
    },
  };
}

beforeEach(() => {
  useFlightStore.getState().reset();
  mockedSetPttBinding.mockReset();
  mockedShowToast.mockReset();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("flightStore", () => {
  it("starts with domain-only initial state and null audio health", () => {
    const state = useFlightStore.getState();

    expect(state.comms).toBeNull();
    expect(state.flightContext).toBeNull();
    expect(state.pttState).toBeNull();
    expect(state.audioHealth).toBeNull();
  });

  it("commits staged hydrated comms, flight context, and PTT state", () => {
    const comms = makeComms();
    const flightContext = makeFlightContext();
    const pttState = makePttState();

    useFlightStore.getState().commitHydratedComms(comms);
    useFlightStore.getState().commitHydratedFlightContext(flightContext);
    useFlightStore.getState().commitHydratedPttState(pttState);

    expect(useFlightStore.getState().comms).toBe(comms);
    expect(useFlightStore.getState().flightContext).toBe(flightContext);
    expect(useFlightStore.getState().pttState).toBe(pttState);
  });

  it("clears comms without resetting flight context, PTT state, or audio", () => {
    const comms = makeComms();
    const flightContext = makeFlightContext();
    const pttState = makePttState();
    const audioHealth = makeAudioHealth();

    useFlightStore.getState().commitHydratedComms(comms);
    useFlightStore.getState().commitHydratedFlightContext(flightContext);
    useFlightStore.getState().commitHydratedPttState(pttState);
    useFlightStore.getState().applyAudioHealthEvent(audioHealth);

    useFlightStore.getState().clearComms();

    expect(useFlightStore.getState().comms).toBeNull();
    expect(useFlightStore.getState().flightContext).toBe(flightContext);
    expect(useFlightStore.getState().pttState).toBe(pttState);
    expect(useFlightStore.getState().audioHealth).toBe(audioHealth);
  });

  it("commits hydrated audio health without resetting comms, flight context, or PTT state", () => {
    const comms = makeComms();
    const flightContext = makeFlightContext();
    const pttState = makePttState();
    const audioHealth = makeAudioHealth();

    useFlightStore.getState().commitHydratedComms(comms);
    useFlightStore.getState().commitHydratedFlightContext(flightContext);
    useFlightStore.getState().commitHydratedPttState(pttState);

    useFlightStore.getState().commitHydratedAudioHealth(audioHealth);

    expect(useFlightStore.getState().audioHealth).toBe(audioHealth);
    expect(useFlightStore.getState().comms).toBe(comms);
    expect(useFlightStore.getState().flightContext).toBe(flightContext);
    expect(useFlightStore.getState().pttState).toBe(pttState);
  });

  it("applies gated comms, flight context, and PTT events only when allowed", () => {
    const initialComms = makeComms("Initial");
    const eventComms = makeComms("Event");
    const initialFlightContext = makeFlightContext("Startup");
    const eventFlightContext = makeFlightContext("Enroute");
    const initialPttState = makePttState(false);
    const eventPttState = makePttState(true);

    useFlightStore.getState().commitHydratedComms(initialComms);
    useFlightStore.getState().commitHydratedFlightContext(initialFlightContext);
    useFlightStore.getState().commitHydratedPttState(initialPttState);

    useFlightStore.getState().applyCommsEvent(eventComms, false);
    useFlightStore
      .getState()
      .applyFlightContextEvent(eventFlightContext, false);
    useFlightStore.getState().applyPttStateEvent(eventPttState, false);

    expect(useFlightStore.getState().comms).toBe(initialComms);
    expect(useFlightStore.getState().flightContext).toBe(initialFlightContext);
    expect(useFlightStore.getState().pttState).toBe(initialPttState);

    useFlightStore.getState().applyCommsEvent(eventComms, true);
    useFlightStore.getState().applyFlightContextEvent(eventFlightContext, true);
    useFlightStore.getState().applyPttStateEvent(eventPttState, true);

    expect(useFlightStore.getState().comms).toBe(eventComms);
    expect(useFlightStore.getState().flightContext).toBe(eventFlightContext);
    expect(useFlightStore.getState().pttState).toBe(eventPttState);
  });

  it("keeps audio health event-fed and non-gating", () => {
    const audioHealth = makeAudioHealth();

    expect(useFlightStore.getState().audioHealth).toBeNull();

    useFlightStore.getState().applyAudioHealthEvent(audioHealth);

    expect(useFlightStore.getState().audioHealth).toBe(audioHealth);
  });

  it("resets focused flight fields to null defaults", () => {
    useFlightStore.getState().commitHydratedComms(makeComms());
    useFlightStore.getState().commitHydratedFlightContext(makeFlightContext());
    useFlightStore.getState().commitHydratedPttState(makePttState());
    useFlightStore.getState().commitHydratedAudioHealth(makeAudioHealth());

    useFlightStore.getState().reset();

    expect(useFlightStore.getState().comms).toBeNull();
    expect(useFlightStore.getState().flightContext).toBeNull();
    expect(useFlightStore.getState().pttState).toBeNull();
    expect(useFlightStore.getState().audioHealth).toBeNull();
  });

  it("persists a captured binding with generic PTT binding API arguments", async () => {
    const capturedBinding = makeCapturedBinding();
    mockedSetPttBinding.mockResolvedValue();

    await useFlightStore.getState().persistCapturedBinding(capturedBinding);

    expect(mockedSetPttBinding).toHaveBeenCalledWith(
      capturedBinding.channel,
      capturedBinding.binding,
    );
    expect(mockedShowToast).not.toHaveBeenCalled();
  });

  it("shows the existing error toast when captured binding persistence fails", async () => {
    const error = new Error("write failed");
    const consoleError = vi
      .spyOn(console, "error")
      .mockImplementation(() => {});
    mockedSetPttBinding.mockRejectedValue(error);

    await useFlightStore
      .getState()
      .persistCapturedBinding(makeCapturedBinding());

    expect(consoleError).toHaveBeenCalledWith(
      "Failed to persist captured PTT binding:",
      error,
    );
    expect(mockedShowToast).toHaveBeenCalledWith(
      "error",
      "Failed to persist captured PTT binding",
    );
  });

  it("does not expose Core lifecycle fields or actions", () => {
    const state = useFlightStore.getState() as unknown as Record<
      string,
      unknown
    >;

    expect(state.coreConnected).toBeUndefined();
    expect(state.reconnecting).toBeUndefined();
    expect(state.reconnectAttempt).toBeUndefined();
    expect(state.retryNow).toBeUndefined();
    expect(state.retryController).toBeUndefined();
    expect(state.initialize).toBeUndefined();
  });
});
