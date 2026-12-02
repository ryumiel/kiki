import { RioProviderControls } from "../components/views/RioProviderControls";
import "@testing-library/jest-dom/vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  createProviderApplyStore,
  SettingsNavigation,
} from "../components/settings/SettingsNavigation";
import { DashboardView } from "../components/views/DashboardView";
import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import type { FlightContextChangedPayload } from "../contracts/FlightContextChangedPayload";
import type { UnifiedState } from "../core/coreApi";
import type { ProcessStatus } from "../core/processApi";
import * as processApi from "../core/processApi";
import { useConnectionStore } from "../stores/connectionStore";
import { useConnectivityStore } from "../stores/connectivityStore";
import { useFlightStore } from "../stores/flightStore";
import { useSessionStore } from "../stores/sessionStore";
import { useUiStore } from "../stores/uiStore";
import { useWorldStore } from "../stores/worldStore";

// ── Mocks ─────────────────────────────────────────────────────────────────

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../core/processApi", () => ({
  startRio: vi.fn(),
  stopRio: vi.fn(),
  restartRio: vi.fn(),
  getProcessStatus: vi.fn(
    async () => useConnectivityStore.getState().processStatus,
  ),
  getAppMode: vi.fn(),
  getRioPreferences: vi.fn().mockResolvedValue(null),
  applyRioPreferences: vi.fn(),
}));

// ── Helpers ────────────────────────────────────────────────────────────────

function deferredRequest() {
  let resolve!: () => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<void>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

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

describe("DashboardView Rio provider control", () => {
  beforeEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("opens the provider destination from the Windows Integration Dashboard", () => {
    const select = vi.fn();
    render(
      <SettingsNavigation.Provider
        value={{
          section: "Audio & speech",
          select,
          ProviderControls: RioProviderControls,
        }}
      >
        <DashboardView />
      </SettingsNavigation.Provider>,
    );
    fireEvent.click(screen.getByText("Configure AI provider"));
    expect(select).toHaveBeenCalledWith("AI provider");
    expect(useUiStore.getState().activeTab).toBe("settings");
    expect(processApi.applyRioPreferences).not.toHaveBeenCalled();
  });

  it("shows the observed provider and keeps credential setup out of Dashboard", async () => {
    renderDashboard({
      processStatus: [
        {
          name: "Rio",
          state: "Running",
          pid: 1,
          uptime_seconds: 0,
          rio_voice: {
            provider: "openai",
            launch: "fixture",
            state: "openai_auth_required",
          },
        },
      ],
    });
    expect(
      await screen.findByText(/OpenAI · Check the OpenAI auth file path/),
    ).toBeVisible();
    expect(screen.queryByRole("combobox")).toBeNull();
    expect(processApi.getRioPreferences).not.toHaveBeenCalled();
  });
});

describe("DashboardView Rio service requests", () => {
  beforeEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("disables only Rio Start and Restart on Linux even with a running service", () => {
    const platform = vi
      .spyOn(navigator, "platform", "get")
      .mockReturnValue("Linux x86_64");
    try {
      renderDashboard({
        processStatus: [
          { name: "Rio", state: "Running", pid: 42, uptime_seconds: null },
        ],
      });
      expect(
        screen.getByText(
          "Starting or restarting Rio from Dashboard is unsupported on Linux.",
        ),
      ).toBeVisible();
      for (const name of ["Start", "Restart Rio"]) {
        const button = screen.getByRole("button", { name });
        expect(button).toBeDisabled();
        fireEvent.click(button);
      }
      expect(processApi.startRio).not.toHaveBeenCalled();
      expect(processApi.restartRio).not.toHaveBeenCalled();
      expect(screen.getByRole("button", { name: "Stop" })).toBeEnabled();
    } finally {
      platform.mockRestore();
    }
  });

  it.each([
    { operation: "start", button: "Start", other: "Stop", connected: false },
    { operation: "stop", button: "Stop", other: "Start", connected: true },
  ])("reports the $operation request independently of observed status", async ({
    operation,
    button,
    other,
    connected,
  }) => {
    const first = deferredRequest();
    const retry = deferredRequest();
    const command = connected ? processApi.stopRio : processApi.startRio;
    const otherCommand = connected ? processApi.startRio : processApi.stopRio;
    vi.mocked(command)
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(retry.promise);
    const initialService: ProcessStatus = {
      name: "Rio",
      state: connected ? "Running" : "Stopped",
      pid: connected ? 42 : null,
      uptime_seconds: null,
    };
    renderDashboard({
      coreConnected: true,
      processStatus: [initialService],
      connectivity: makeConnectivity({
        rio: { connected, stale: false, epoch: 1 },
      }),
    });
    const requestedButton = screen.getByRole("button", { name: button });
    const otherButton = screen.getByRole("button", { name: other });

    fireEvent.click(requestedButton);
    expect(screen.getByText(`Rio ${operation} request pending…`)).toBeVisible();
    expect(requestedButton).toBeDisabled();
    expect(otherButton).toBeDisabled();
    fireEvent.click(requestedButton);
    fireEvent.click(otherButton);
    expect(command).toHaveBeenCalledTimes(1);
    expect(otherCommand).not.toHaveBeenCalled();
    expect(useSessionStore.getState().messages).toHaveLength(0);

    await act(async () => first.reject(new Error("process manager busy")));
    const failureText = `Rio ${operation} failed: process manager busy`;
    expect(screen.getByRole("alert")).toHaveTextContent(failureText);
    expect(requestedButton).toBeEnabled();
    expect(otherButton).toBeEnabled();
    expect(useSessionStore.getState().messages).toEqual([
      expect.objectContaining({
        speaker: "System",
        text: failureText,
        isFinal: true,
      }),
    ]);

    fireEvent.click(requestedButton);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText(`Rio ${operation} request pending…`)).toBeVisible();
    await act(async () => retry.resolve());
    expect(
      screen.getByText(`Rio ${operation} request accepted.`),
    ).toBeVisible();
    expect(requestedButton).toBeEnabled();
    expect(otherButton).toBeEnabled();
    expect(command).toHaveBeenCalledTimes(2);
    expect(screen.getByText(`Service · ${initialService.state}`)).toBeVisible();
    const beforeConnection = connected ? "Connected" : "Disconnected";
    const afterConnection = connected ? "Disconnected" : "Connected";
    expect(
      screen.getByText(`Core connection · ${beforeConnection}`),
    ).toBeVisible();

    const nextState = connected ? "Stopped" : "Running";
    act(() =>
      useConnectivityStore.setState({
        processStatus: [{ ...initialService, state: nextState }],
      }),
    );
    expect(await screen.findByText(`Service · ${nextState}`)).toBeVisible();
    expect(
      screen.getByText(`Core connection · ${beforeConnection}`),
    ).toBeVisible();
    act(() =>
      useConnectivityStore.setState({
        connectivity: makeConnectivity({
          rio: { connected: !connected, stale: false, epoch: 2 },
        }),
      }),
    );
    expect(
      screen.getByText(`Core connection · ${afterConnection}`),
    ).toBeVisible();
    expect(
      screen.getByText(`Rio ${operation} request accepted.`),
    ).toBeVisible();
    expect(useSessionStore.getState().messages).toHaveLength(1);
  });

  it("invalidates an older read on Stop admission and displays the completion read atomically", async () => {
    const controller = createProviderApplyStore(() =>
      processApi.getProcessStatus(),
    );
    const running: ProcessStatus = {
      name: "Rio",
      state: "Running",
      pid: 11,
      uptime_seconds: 4,
      rio_voice: { launch: "before-stop", provider: "grok", state: "ready" },
    };
    const stopped: ProcessStatus = {
      name: "Rio",
      state: "Stopped",
      pid: null,
      uptime_seconds: null,
    };
    useConnectivityStore.setState({ processStatus: [running] });
    render(
      <SettingsNavigation.Provider
        value={{
          section: "Audio & speech",
          select: vi.fn(),
          providerApply: controller,
        }}
      >
        <DashboardView />
      </SettingsNavigation.Provider>,
    );
    await screen.findByText("Service · Running");
    const stop = deferredRequest();
    vi.mocked(processApi.stopRio).mockReturnValueOnce(stop.promise);
    let finishOld!: (rows: ProcessStatus[]) => void;
    vi.mocked(processApi.getProcessStatus)
      .mockImplementationOnce(
        () =>
          new Promise((r) => {
            finishOld = r;
          }),
      )
      .mockResolvedValueOnce([stopped]);
    const older = controller.getState().refresh();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await act(async () => {
      finishOld([stopped]);
      await older;
    });
    expect(screen.getByText("Service · Running")).toBeVisible();
    expect(screen.getByText("Grok (xAI) · Ready for PTT")).toBeVisible();
    await act(async () => stop.resolve());
    expect(screen.getByText("Service · Stopped")).toBeVisible();
    expect(screen.getByText("Rio stopped")).toBeVisible();
    expect(screen.queryByText(/Ready for PTT/)).toBeNull();
  });

  it("keeps a pending request guarded when the pilot returns to Dashboard", async () => {
    const start = deferredRequest();
    const stop = deferredRequest();
    vi.mocked(processApi.startRio).mockReturnValueOnce(start.promise);
    vi.mocked(processApi.stopRio).mockReturnValueOnce(stop.promise);
    const previous = renderDashboard();
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    previous.unmount();

    renderDashboard();
    const startButton = screen.getByRole("button", { name: "Start" });
    const stopButton = screen.getByRole("button", { name: "Stop" });
    expect(screen.getByText("Rio start request pending…")).toBeVisible();
    expect(startButton).toBeDisabled();
    expect(stopButton).toBeDisabled();
    fireEvent.click(startButton);
    fireEvent.click(stopButton);
    expect(processApi.startRio).toHaveBeenCalledTimes(1);
    expect(processApi.stopRio).not.toHaveBeenCalled();

    await act(async () => start.reject("start timed out"));
    expect(screen.getByRole("alert")).toHaveTextContent("Rio start failed");
    fireEvent.click(stopButton);
    expect(screen.getByText("Rio stop request pending…")).toBeVisible();
    await act(async () => stop.resolve());
    expect(screen.getByText("Rio stop request accepted.")).toBeVisible();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(useSessionStore.getState().messages).toEqual([
      expect.objectContaining({
        speaker: "System",
        text: "Rio start failed: start timed out",
      }),
    ]);
  });
});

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

  it("shows Running with ok class when state is Running", () => {
    renderDashboard({
      processStatus: [
        { name: "Core", state: "Running", pid: null, uptime_seconds: null },
      ],
    });
    const runningText = screen.getByText("Running");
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

  it("shows embedded Core without claiming a process state when no Core proc found", () => {
    renderDashboard();
    expect(
      screen.getByText("Embedded (no process state reported)"),
    ).toBeDefined();
    expect(screen.queryByText("Running (in-process)")).toBeNull();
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
