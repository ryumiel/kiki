import "@testing-library/jest-dom/vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LaunchReadinessView } from "../components/views/LaunchReadinessView";
import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import * as audioApi from "../core/audioApi";
import type { UnifiedState } from "../core/coreApi";
import type { PttState } from "../core/pttApi";
import { useConnectionStore } from "../stores/connectionStore";
import { useConnectivityStore } from "../stores/connectivityStore";
import { useFlightStore } from "../stores/flightStore";
import type { AudioHealthPayload } from "../stores/types";
import { useUiStore } from "../stores/uiStore";
import {
  audioCases,
  connectionCases,
  setReadyChecks,
} from "./readinessFixtures";

const openSettings = vi.hoisted(() => vi.fn());
const settingsAction = vi.hoisted(() => vi.fn());
const hideWindow = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    listen: async () => () => {},
  }),
}));

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
  invoke: async (command: string, args: unknown) => {
    if (command === "hide_window") return hideWindow();
    if (command === "get_settings_presentation_visibility")
      return { visible: true, revision: 0 };
    if (command === "open_settings_session") return openSettings();
    if (command === "retire_settings_view") return;
    if (command === "settings_action") return settingsAction(args);
    throw new Error("Unavailable in the Launch Readiness fixture");
  },
}));

// Mock VR API (unavailable in tests)
vi.mock("../core/vrApi", () => ({
  getVrHealth: vi.fn().mockRejectedValue(new Error("VR unavailable")),
}));

// Mock audio API
vi.mock("../core/audioApi", () => ({
  startAudioCapture: vi.fn().mockResolvedValue(undefined),
  stopAudioCapture: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("../core/settingsApi", () => ({
  getSettings: vi.fn().mockResolvedValue({
    audio: {
      input_device: null,
      output_device: null,
      input_volume: 0.7,
      output_volume: 0.8,
      rio_volume: 1.0,
      sfx_volume: 1.0,
      system_volume: 1.0,
    },
  }),
  saveSettings: vi.fn().mockResolvedValue(undefined),
  getAllConfigKeys: vi.fn().mockResolvedValue([]),
  setEnvValue: vi.fn().mockResolvedValue(undefined),
  detectDcsPaths: vi.fn().mockResolvedValue({
    install_path: null,
    saved_games_path: null,
  }),
}));

vi.mock("../core/pttApi", () => ({
  getAvailableAircraft: vi.fn().mockResolvedValue([]),
  getAircraftTxSlots: vi.fn().mockResolvedValue([]),
  getAircraftPttBindings: vi.fn().mockResolvedValue({}),
  setPttBinding: vi.fn().mockResolvedValue(undefined),
  simulatePtt: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

function makeState(overrides: Partial<UnifiedState> = {}): UnifiedState {
  return {
    version: "1.0",
    revision: 1,
    status: {
      dcs_bios: { connected: false, stale: false, epoch: 0 },
      vaicom_state: { connected: false, stale: false, epoch: 0 },
      vaicom_events: { connected: false, stale: false, epoch: 0 },
      dcs_lua: { connected: false, stale: false, epoch: 0 },
      rio: { connected: false, stale: false, epoch: 0 },
    },
    snapshot: { phase: "Startup", phase_confidence: 0 },
    audio: undefined,
    bios: {},
    lua: {},
    derived: { power_state: "unknown", phase: "Startup", phase_confidence: 0 },
    ...overrides,
  };
}

function makeAudioHealth(
  overrides: Partial<AudioHealthPayload> = {},
): AudioHealthPayload {
  return {
    is_running: false,
    is_ptt_active: false,
    device_name: null,
    rms_level: 0,
    capture_active: false,
    dropped_drain_chunks: 0,
    dropped_drain_chunks_16k: 0,
    error_flag: false,
    last_error: null,
    mixer_error_flag: false,
    mixer_last_error: null,
    ...overrides,
  };
}

function makePttState(overrides: Partial<PttState> = {}): PttState {
  return {
    active_channel: null,
    bindings: {
      TX1: {
        display_name: "Space",
        button: {
          device_uuid: null,
          device_name: "Keyboard",
          button_code: 32,
        },
      },
      TX2: {
        display_name: "Unbound",
        button: {
          device_uuid: null,
          device_name: "Keyboard",
          button_code: 0,
        },
      },
      TX3: {
        display_name: "Unbound",
        button: {
          device_uuid: null,
          device_name: "Keyboard",
          button_code: 0,
        },
      },
      TX4: {
        display_name: "Unbound",
        button: {
          device_uuid: null,
          device_name: "Keyboard",
          button_code: 0,
        },
      },
    },
    is_listening: false,
    listening_channel: null,
    ...overrides,
  };
}

function connectivityFromState(
  coreState: UnifiedState | null,
): ConnectivityChangedPayload | null {
  if (!coreState) {
    return null;
  }
  return {
    dcs_bios: coreState.status.dcs_bios,
    vaicom_state: coreState.status.vaicom_state,
    vaicom_events: coreState.status.vaicom_events,
    dcs_lua: coreState.status.dcs_lua,
    rio: coreState.status.rio,
  };
}

function setup(
  coreState: UnifiedState | null = null,
  audioHealth: AudioHealthPayload | null = null,
) {
  useConnectionStore.setState({
    coreConnected: coreState !== null,
    hydratedOnce: coreState !== null,
  });
  useConnectivityStore.setState({
    connectivity: connectivityFromState(coreState),
    processStatus: [],
  });
  useFlightStore.setState({
    pttState: null,
    audioHealth,
  });
  useUiStore.setState({
    settingsScrollTarget: null,
    activeTab: "launch-readiness",
  });
}

beforeEach(() => {
  cleanup();
  vi.clearAllMocks();
  useUiStore.setState(useUiStore.getInitialState());
  useConnectionStore.getState().reset();
  useConnectivityStore.getState().reset();
  useFlightStore.getState().reset();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("LaunchReadinessView — rendering", () => {
  it.each(connectionCases)("shows $name distinctly", ({
    coreConnected,
    hydratedOnce,
  }) => {
    setup();
    useConnectionStore.setState({ coreConnected, hydratedOnce });
    render(<LaunchReadinessView />);

    if (hydratedOnce) {
      expect(screen.getByText("Unreachable")).toBeInTheDocument();
    } else {
      expect(screen.getByRole("status")).toHaveTextContent(
        "Waiting for the first Core health update",
      );
      expect(screen.queryByText("Core API")).not.toBeInTheDocument();
    }
    expect(
      screen.queryByRole("button", { name: /Go Fly|microphone test/i }),
    ).not.toBeInTheDocument();
  });

  it("renders all checks when coreState present", () => {
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    expect(screen.getByText("Core API")).toBeDefined();
    expect(screen.getByText("Audio Capture")).toBeDefined();
    expect(screen.getByText("PTT Bindings")).toBeDefined();
  });

  it("keeps Go Fly enabled while reporting VR advisories", () => {
    setup(
      makeState({
        status: {
          dcs_bios: { connected: true, stale: false, epoch: 0 },
          vaicom_state: { connected: true, stale: false, epoch: 0 },
          vaicom_events: { connected: true, stale: false, epoch: 0 },
          dcs_lua: { connected: true, stale: false, epoch: 0 },
          rio: { connected: true, stale: false, epoch: 0 },
        },
      }),
      makeAudioHealth({
        is_running: true,
        capture_active: true,
        rms_level: 0.5,
      }),
    );
    useFlightStore.setState({ pttState: makePttState() });
    render(<LaunchReadinessView />);
    expect(screen.getByText("Ready with advisories")).toBeDefined();
    expect(screen.getByText(/Go Fly/)).toBeDefined();
  });

  it("reports a managed hide failure and lets the pilot retry Go Fly", async () => {
    setReadyChecks({ capture_active: true, rms_level: 0.42 }, false);
    hideWindow.mockRejectedValueOnce({
      message: "The window is still visible.",
    });
    render(<LaunchReadinessView />);
    const button = screen.getByRole("button", { name: /Go Fly/ });
    fireEvent.click(button);
    expect(button).toBeDisabled();
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /window is still visible.*try Go Fly again/i,
    );
    fireEvent.click(button);
    await waitFor(() => expect(button).toBeEnabled());
    expect(hideWindow).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("shows failure count when checks fail", () => {
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    const summary = screen.getByText(/issue.*detected/);
    expect(summary).toBeDefined();
  });
});

describe.each([
  false,
  true,
])("Launch Readiness audio checks with Rio blocked=%s", (rioBlocked) => {
  it.each(
    audioCases,
  )("shows $name and gates Go Fly on confirmed failures", (fixture) => {
    setReadyChecks(fixture.measurements, rioBlocked);
    render(<LaunchReadinessView />);

    for (const [label, detail, indicator] of [
      ["Audio Level", fixture.level, fixture.levelIndicator],
      ["Audio Drops", fixture.drops, fixture.dropsIndicator],
    ]) {
      const row = screen
        .getByText(label)
        .closest(".launch-readiness-check-item") as HTMLElement;
      expect(within(row).getByText(detail)).toBeVisible();
      expect(row.querySelector(".launch-readiness-indicator")).toHaveClass(
        indicator,
      );
    }

    const goFly = screen.queryByRole("button", { name: /Go Fly/ });
    if (
      rioBlocked ||
      fixture.levelIndicator === "error" ||
      fixture.dropsIndicator === "error"
    ) {
      expect(goFly).not.toBeInTheDocument();
    } else {
      expect(goFly).toBeEnabled();
    }

    const meter = screen.queryByRole("img", { name: /Audio level/ });
    if (
      fixture.measurements.capture_active &&
      "rms_level" in fixture.measurements
    ) {
      expect(meter).toBeVisible();
    } else {
      expect(meter).not.toBeInTheDocument();
    }
  });
});

describe("LaunchReadinessView — click handlers (deep-link)", () => {
  it.each([
    { name: /DCS-BIOS.*Open Telemetry/, tab: "telemetry", target: null },
    { name: /VAICOM.*Open Telemetry/, tab: "telemetry", target: null },
    {
      name: /Audio Capture.*Open Audio settings/,
      tab: "settings",
      target: "audio",
    },
    {
      name: /PTT Bindings.*Open Push-to-talk settings/,
      tab: "settings",
      target: "ptt",
    },
  ])("opens the destination named in $name", ({ name, tab, target }) => {
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    fireEvent.click(screen.getByRole("button", { name }));
    expect(useUiStore.getState().activeTab).toBe(tab);
    expect(useUiStore.getState().settingsScrollTarget).toBe(target);
  });
});

describe("LaunchReadinessView — mic test button", () => {
  it("hides the microphone test link during active capture", () => {
    setup(
      makeState(),
      makeAudioHealth({ is_running: true, capture_active: true }),
    );
    render(<LaunchReadinessView />);
    expect(
      screen.queryByRole("button", { name: /microphone test/i }),
    ).not.toBeInTheDocument();
  });

  it.each([
    false,
    true,
    null,
  ])("only navigates with capture running=%s, including after unmount and replacement", async (running) => {
    vi.useFakeTimers();
    setup(
      makeState(),
      running === null ? null : makeAudioHealth({ is_running: running }),
    );
    const view = render(<LaunchReadinessView />);
    fireEvent.click(
      screen.getByRole("button", {
        name: "Open microphone test in Settings",
      }),
    );
    expect(useUiStore.getState().activeTab).toBe("settings");
    expect(useUiStore.getState().settingsScrollTarget).toBe("microphone-test");
    expect(screen.getByText(/Select an input and choose Start/)).toBeDefined();
    view.unmount();
    useFlightStore.setState({
      audioHealth: makeAudioHealth({
        is_running: true,
        device_name: "Subsequent flight owner",
      }),
    });
    await act(async () => vi.advanceTimersByTimeAsync(4000));
    expect(audioApi.startAudioCapture).not.toHaveBeenCalled();
    expect(audioApi.stopAudioCapture).not.toHaveBeenCalled();
    expect(useFlightStore.getState().audioHealth?.is_running).toBe(true);
  });
});

describe("SettingsView — scroll-to behavior", () => {
  it.each([
    "audio",
    "microphone-test",
  ])("waits for the runtime Settings session before scrolling to %s without acquisition", async (target) => {
    let ready!: (session: unknown) => void;
    openSettings.mockImplementation(
      () =>
        new Promise((resolve) => {
          ready = resolve;
        }),
    );
    const mockEl = document.createElement("div");
    mockEl.scrollIntoView = vi.fn();
    const getSpy = vi.spyOn(document, "getElementById").mockReturnValue(mockEl);

    try {
      const { SettingsView } = await import("../components/views/SettingsView");
      useUiStore.setState({
        settingsScrollTarget: target,
        setSettingsScrollTarget:
          useUiStore.getInitialState().setSettingsScrollTarget,
      });
      render(<SettingsView active />);

      await waitFor(() => expect(openSettings).toHaveBeenCalled());
      expect(useUiStore.getState().settingsScrollTarget).toBe(target);
      expect(mockEl.scrollIntoView).not.toHaveBeenCalled();

      await act(async () =>
        ready({ session_id: "direct", temporary: "unsupported" }),
      );
      expect(getSpy).toHaveBeenCalledWith(`settings-${target}`);
      expect(mockEl.scrollIntoView).toHaveBeenCalledOnce();
      expect(useUiStore.getState().settingsScrollTarget).toBeNull();
    } finally {
      getSpy.mockRestore();
    }
    expect(document.getElementById("settings-audio")).not.toBeNull();
    expect(document.getElementById("settings-ptt")).not.toBeNull();
    expect(document.getElementById("settings-rio")).not.toBeNull();
    expect(
      document.getElementById("settings-microphone-test")?.textContent,
    ).toContain("Microphone test");
    expect(
      settingsAction.mock.calls.some(
        ([args]) => args.action.action === "acquire",
      ),
    ).toBe(false);
    expect(audioApi.startAudioCapture).not.toHaveBeenCalled();
    expect(audioApi.stopAudioCapture).not.toHaveBeenCalled();
  });
});
