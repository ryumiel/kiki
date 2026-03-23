import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LaunchReadinessView } from "../components/views/LaunchReadinessView";
import type { UnifiedState } from "../core/coreApi";
import type { PttState } from "../core/pttApi";
import type { AudioHealthPayload } from "../stores/types";
import { useUiStore } from "../stores/uiStore";
import { useWorldStore } from "../stores/worldStore";

// Mock Tauri window API
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ hide: vi.fn(), minimize: vi.fn() }),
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
  startPttListening: vi.fn().mockResolvedValue(undefined),
  stopPttListening: vi.fn().mockResolvedValue(undefined),
  pollCapturedBinding: vi.fn().mockResolvedValue(null),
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
      dcsBios: { connected: false, stale: false, epoch: 0 },
      vaicomState: { connected: false, stale: false, epoch: 0 },
      vaicomEvents: { connected: false, stale: false, epoch: 0 },
      dcsLua: { connected: false, stale: false, epoch: 0 },
      rio: { connected: false, stale: false, epoch: 0 },
    },
    snapshot: { kinematics: {}, phase: "startup", phase_confidence: 0 },
    audio: undefined,
    engine: {},
    fuel: {},
    controls: {},
    systems: {},
    warnings: {},
    armament: {},
    identity: {},
    power_state: null,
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

function setup(
  coreState: UnifiedState | null = null,
  audioHealth: AudioHealthPayload | null = null,
) {
  useWorldStore.setState({
    coreState,
    coreConnected: coreState !== null,
    processStatus: [],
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
});

describe("LaunchReadinessView — rendering", () => {
  it("renders loading state when no data", () => {
    setup(null, null);
    render(<LaunchReadinessView />);
    expect(screen.getByText("Waiting for data...")).toBeDefined();
  });

  it("renders all checks when coreState present", () => {
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    expect(screen.getByText("Core API")).toBeDefined();
    expect(screen.getByText("Audio Capture")).toBeDefined();
    expect(screen.getByText("PTT Bindings")).toBeDefined();
  });

  it("shows 'All Systems Go' when all checks pass", () => {
    setup(
      makeState({
        status: {
          dcsBios: { connected: true, stale: false, epoch: 0 },
          vaicomState: { connected: true, stale: false, epoch: 0 },
          vaicomEvents: { connected: true, stale: false, epoch: 0 },
          dcsLua: { connected: true, stale: false, epoch: 0 },
          rio: { connected: true, stale: false, epoch: 0 },
        },
      }),
      makeAudioHealth({
        is_running: true,
        capture_active: true,
        rms_level: 0.5,
      }),
    );
    useWorldStore.setState({
      pttState: makePttState(),
    });
    render(<LaunchReadinessView />);
    expect(screen.getByText("All Systems Go")).toBeDefined();
  });

  it("shows failure count when checks fail", () => {
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    const summary = screen.getByText(/issue.*detected/);
    expect(summary).toBeDefined();
  });
});

describe("LaunchReadinessView — Go Fly button", () => {
  it("Go Fly button is hidden when not allOk", () => {
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    expect(screen.queryByText(/Go Fly/)).toBeNull();
  });

  it("Go Fly button appears when allOk", () => {
    setup(
      makeState({
        status: {
          dcsBios: { connected: true, stale: false, epoch: 0 },
          vaicomState: { connected: true, stale: false, epoch: 0 },
          vaicomEvents: { connected: true, stale: false, epoch: 0 },
          dcsLua: { connected: true, stale: false, epoch: 0 },
          rio: { connected: true, stale: false, epoch: 0 },
        },
      }),
      makeAudioHealth({
        is_running: true,
        capture_active: true,
        rms_level: 0.5,
      }),
    );
    useWorldStore.setState({
      pttState: makePttState(),
    });
    render(<LaunchReadinessView />);
    expect(screen.getByText(/Go Fly/)).toBeDefined();
  });
});

describe("LaunchReadinessView — click handlers (deep-link)", () => {
  it("clicking Audio Capture navigates to settings with audio scroll target", () => {
    const setActiveTab = vi.fn();
    const setSettingsScrollTarget = vi.fn();
    useUiStore.setState({ setActiveTab, setSettingsScrollTarget });
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    const audioCapture = screen
      .getByText("Audio Capture")
      .closest(".launch-readiness-check-item");
    expect(audioCapture).not.toBeNull();
    if (!audioCapture) {
      throw new Error("Missing Audio Capture row");
    }
    fireEvent.click(audioCapture);
    expect(setSettingsScrollTarget).toHaveBeenCalledWith("audio");
    expect(setActiveTab).toHaveBeenCalledWith("settings");
  });

  it("clicking PTT Bindings navigates to settings with ptt scroll target", () => {
    const setActiveTab = vi.fn();
    const setSettingsScrollTarget = vi.fn();
    useUiStore.setState({ setActiveTab, setSettingsScrollTarget });
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    const pttItem = screen
      .getByText("PTT Bindings")
      .closest(".launch-readiness-check-item");
    expect(pttItem).not.toBeNull();
    if (!pttItem) {
      throw new Error("Missing PTT Bindings row");
    }
    fireEvent.click(pttItem);
    expect(setSettingsScrollTarget).toHaveBeenCalledWith("ptt");
    expect(setActiveTab).toHaveBeenCalledWith("settings");
  });

  it("clicking DCS-BIOS navigates to telemetry tab", () => {
    const setActiveTab = vi.fn();
    useUiStore.setState({ setActiveTab });
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    const dcsItem = screen
      .getByText("DCS-BIOS")
      .closest(".launch-readiness-check-item");
    expect(dcsItem).not.toBeNull();
    if (!dcsItem) {
      throw new Error("Missing DCS-BIOS row");
    }
    fireEvent.click(dcsItem);
    expect(setActiveTab).toHaveBeenCalledWith("telemetry");
  });
});

describe("LaunchReadinessView — mic test button", () => {
  it("renders Test Mic button", () => {
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    expect(screen.getByText("Test Mic")).toBeDefined();
  });

  it("shows recording indicator when mic test active", async () => {
    setup(makeState(), makeAudioHealth());
    render(<LaunchReadinessView />);
    const btn = screen.getByText("Test Mic");
    fireEvent.click(btn);
    expect(screen.getByText(/Recording/)).toBeDefined();
  });
});

describe("SettingsView — scroll-to behavior", () => {
  it("scrolls to settings section when settingsScrollTarget is set", async () => {
    // Mock getElementById
    const mockEl = document.createElement("div");
    mockEl.scrollIntoView = vi.fn();
    const getSpy = vi.spyOn(document, "getElementById").mockReturnValue(mockEl);

    const { SettingsView } = await import("../components/views/SettingsView");
    useUiStore.setState({ settingsScrollTarget: "audio" });

    render(<SettingsView onRioRestart={async () => {}} />);

    await new Promise((r) => setTimeout(r, 50));
    expect(getSpy).toHaveBeenCalledWith("settings-audio");
    expect(mockEl.scrollIntoView).toHaveBeenCalled();
    getSpy.mockRestore();
  });
});
