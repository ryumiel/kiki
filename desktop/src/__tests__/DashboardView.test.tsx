import { cleanup, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { DashboardView } from "../components/views/DashboardView";
import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import type { FlightContextChangedPayload } from "../contracts/FlightContextChangedPayload";
import type { UnifiedState } from "../core/coreApi";
import type { ProcessStatus } from "../core/processApi";
import { useConnectionStore } from "../stores/connectionStore";
import { useConnectivityStore } from "../stores/connectivityStore";
import { useFlightStore } from "../stores/flightStore";
import { useSessionStore } from "../stores/sessionStore";
import { useWorldStore } from "../stores/worldStore";

// ── Mocks ─────────────────────────────────────────────────────────────────

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../core/processApi", () => ({
  startRio: vi.fn(),
  stopRio: vi.fn(),
  restartRio: vi.fn(),
  getProcessStatus: vi.fn(),
  getAppMode: vi.fn(),
}));

// ── Helpers ────────────────────────────────────────────────────────────────

function makeConnectivity(
  overrides: Partial<ConnectivityChangedPayload> = {},
): ConnectivityChangedPayload {
  return {
    dcs_bios: { connected: false, stale: false, epoch: 0 },
    vaicom_state: { connected: false, stale: false, epoch: 0 },
    vaicom_events: { connected: false, stale: false, epoch: 0 },
    dcs_lua: { connected: false, stale: false, epoch: 0 },
    rio: { connected: false, stale: false, epoch: 0 },
    ...overrides,
  };
}

function makeFlightContext(
  overrides: Partial<FlightContextChangedPayload> = {},
): FlightContextChangedPayload {
  return {
    phase: "Approach",
    phase_confidence: 0.82,
    power_state: "running",
    altitude_ft: 12345.6,
    ias_kts: 321.4,
    aircraft_type: "F-14B",
    ...overrides,
  };
}

function makeCoreState(overrides: Partial<UnifiedState> = {}): UnifiedState {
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
    bios: {},
    lua: {},
    derived: { power_state: "unknown", phase: "Startup", phase_confidence: 0 },
    ...overrides,
  };
}

function renderDashboard({
  processStatus = [],
  coreConnected = false,
  connectivity = makeConnectivity(),
  flightContext = null,
  coreState = null,
}: {
  processStatus?: ProcessStatus[];
  coreConnected?: boolean;
  connectivity?: ConnectivityChangedPayload | null;
  flightContext?: FlightContextChangedPayload | null;
  coreState?: UnifiedState | null;
} = {}) {
  useConnectionStore.setState({ coreConnected });
  useConnectivityStore.setState({ connectivity, processStatus });
  useFlightStore.setState({ flightContext });
  useWorldStore.setState({ coreState });
  useSessionStore.setState({ messages: [] });
  return render(<DashboardView />);
}

// ── Tests ─────────────────────────────────────────────────────────────────

describe("DashboardView — renderCoreServiceRow", () => {
  beforeEach(() => {
    cleanup();
    vi.clearAllMocks();
    useConnectionStore.getState().reset();
    useConnectivityStore.getState().reset();
    useFlightStore.getState().reset();
    useWorldStore.getState().reset();
  });

  it("shows Failed status with reason and error class when state is { Failed: string }", () => {
    renderDashboard({
      processStatus: [
        {
          name: "Core",
          state: { Failed: "segfault" },
          pid: null,
          uptime_seconds: null,
        },
      ],
    });
    const failedText = screen.getByText("Failed: segfault");
    expect(failedText).toBeDefined();
    expect(failedText.className).toContain("error");
  });

  it("shows Stopped with warning class and not Running when state is Stopped", () => {
    renderDashboard({
      processStatus: [
        { name: "Core", state: "Stopped", pid: null, uptime_seconds: null },
      ],
    });
    const stoppedText = screen.getByText("Stopped");
    expect(stoppedText).toBeDefined();
    expect(stoppedText.className).toContain("warning");
    expect(screen.queryByText("Running (in-process)")).toBeNull();
  });

  it("shows Running (in-process) with ok class when state is Running", () => {
    renderDashboard({
      processStatus: [
        { name: "Core", state: "Running", pid: null, uptime_seconds: null },
      ],
    });
    const runningText = screen.getByText("Running (in-process)");
    expect(runningText).toBeDefined();
    expect(runningText.className).toContain("ok");
  });

  it("shows Starting... with warning class when state is Starting", () => {
    renderDashboard({
      processStatus: [
        { name: "Core", state: "Starting", pid: null, uptime_seconds: null },
      ],
    });
    const startingText = screen.getByText("Starting...");
    expect(startingText).toBeDefined();
    expect(startingText.className).toContain("warning");
  });

  it("shows Stopping... with warning class when state is Stopping", () => {
    renderDashboard({
      processStatus: [
        { name: "Core", state: "Stopping", pid: null, uptime_seconds: null },
      ],
    });
    const stoppingText = screen.getByText("Stopping...");
    expect(stoppingText).toBeDefined();
    expect(stoppingText.className).toContain("warning");
  });

  it("shows Running (in-process) with ok class when no Core proc found", () => {
    renderDashboard();
    const runningText = screen.getByText("Running (in-process)");
    expect(runningText).toBeDefined();
    expect(runningText.className).toContain("ok");
  });

  it("renders flight context from flight store and WOW from raw state", () => {
    renderDashboard({
      coreConnected: true,
      flightContext: makeFlightContext(),
      coreState: makeCoreState({
        bios: {
          EXT_WOW_NOSE: false,
          EXT_WOW_LEFT: false,
          EXT_WOW_RIGHT: true,
        },
      }),
    });

    expect(screen.getByText("Approach (82%)")).toBeDefined();
    expect(screen.getByText("321.4 kts")).toBeDefined();
    expect(screen.getByText("12346 ft")).toBeDefined();
    expect(screen.getByText("running")).toBeDefined();
    expect(screen.getByText("On Ground")).toBeDefined();
  });
});
