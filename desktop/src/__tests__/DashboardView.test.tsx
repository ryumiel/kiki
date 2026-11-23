import "@testing-library/jest-dom/vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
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

  it("applies both provider changes and only shows readiness for the selected provider and launch", async () => {
    const defaultPath = "C:\\Users\\Pilot\\.codex\\auth.json";
    const customPath = "C:\\Fixtures\\private auth.json";
    vi.mocked(processApi.getRioPreferences).mockResolvedValueOnce({
      provider: "grok",
      openai_auth_path: defaultPath,
    });
    vi.mocked(processApi.applyRioPreferences).mockImplementation(
      async (preferences) => preferences,
    );
    const grok: ProcessStatus = {
      name: "Rio",
      state: "Running",
      pid: 1,
      uptime_seconds: 1,
      rio_voice: { provider: "grok", launch: "old-grok", state: "ready" },
    };
    renderDashboard({ processStatus: [grok] });
    expect(await screen.findByText("Grok · Ready for PTT")).toBeDefined();

    const selector = screen.getByLabelText("Voice provider");
    fireEvent.change(selector, { target: { value: "openai" } });
    const authFile = screen.getByLabelText("OpenAI auth file");
    expect((authFile as HTMLInputElement).value).toBe(defaultPath);
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(await screen.findByText("OpenAI · Starting…")).toBeDefined();
    expect(screen.queryByText("Grok · Ready for PTT")).toBeNull();
    expect(processApi.applyRioPreferences).toHaveBeenLastCalledWith({
      provider: "openai",
      openai_auth_path: defaultPath,
    });

    const openAi: ProcessStatus = {
      ...grok,
      pid: 2,
      rio_voice: {
        provider: "openai",
        launch: "new-openai",
        state: "openai_auth_required",
      },
    };
    act(() => useConnectivityStore.setState({ processStatus: [openAi] }));
    expect(
      screen.getByText(/Check the OpenAI auth file path and permissions/),
    ).toBeDefined();
    fireEvent.change(authFile, { target: { value: customPath } });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(await screen.findByText("OpenAI · Starting…")).toBeDefined();
    expect(processApi.applyRioPreferences).toHaveBeenLastCalledWith({
      provider: "openai",
      openai_auth_path: customPath,
    });

    fireEvent.change(selector, { target: { value: "grok" } });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(await screen.findByText("Grok · Starting…")).toBeDefined();
    act(() => useConnectivityStore.setState({ processStatus: [grok] }));
    expect(screen.queryByText("Grok · Ready for PTT")).toBeNull();
    act(() =>
      useConnectivityStore.setState({
        processStatus: [
          {
            ...grok,
            pid: 3,
            rio_voice: { provider: "grok", launch: "new-grok", state: "ready" },
          },
        ],
      }),
    );
    expect(screen.getByText("Grok · Ready for PTT")).toBeDefined();
    expect(processApi.applyRioPreferences).toHaveBeenLastCalledWith({
      provider: "grok",
      openai_auth_path: customPath,
    });
  });

  it("keeps provider readiness separate from connectivity after restarting Rio", async () => {
    const restart = deferredRequest();
    vi.mocked(processApi.getRioPreferences).mockResolvedValueOnce({
      provider: "grok",
      openai_auth_path: null,
    });
    vi.mocked(processApi.applyRioPreferences).mockImplementationOnce(
      async (preferences) => preferences,
    );
    vi.mocked(processApi.restartRio).mockReturnValueOnce(restart.promise);
    const running: ProcessStatus = {
      name: "Rio",
      state: "Running",
      pid: 1,
      uptime_seconds: null,
      rio_voice: { provider: "grok", launch: "grok", state: "ready" },
    };
    renderDashboard({ coreConnected: true, processStatus: [running] });
    expect(await screen.findByText("Grok · Ready for PTT")).toBeVisible();

    fireEvent.change(screen.getByLabelText("Voice provider"), {
      target: { value: "openai" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    expect(await screen.findByText("OpenAI · Starting…")).toBeVisible();

    const beforeRestart: ProcessStatus = {
      ...running,
      rio_voice: { provider: "openai", launch: "old-openai", state: "ready" },
    };
    act(() =>
      useConnectivityStore.setState({ processStatus: [beforeRestart] }),
    );
    expect(screen.getByText("OpenAI · Ready for PTT")).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "Restart Rio" }));
    expect(processApi.restartRio).toHaveBeenCalledTimes(1);
    await act(async () => restart.resolve());
    act(() =>
      useConnectivityStore.setState({
        connectivity: makeConnectivity({
          rio: { connected: true, stale: false, epoch: 1 },
        }),
      }),
    );
    expect(screen.getByText("Service · Running")).toBeVisible();
    expect(screen.getByText("Core connection · Connected")).toBeVisible();
    expect(screen.getByText("OpenAI · Starting…")).toBeVisible();
    expect(screen.queryByText(/Ready for PTT/)).toBeNull();

    act(() =>
      useConnectivityStore.setState({
        processStatus: [
          {
            ...beforeRestart,
            rio_voice: {
              provider: "openai",
              launch: "new-openai",
              state: "ready",
            },
          },
        ],
      }),
    );
    expect(screen.getByText("OpenAI · Ready for PTT")).toBeVisible();
    expect(useSessionStore.getState().messages).toHaveLength(0);
  });
});

describe("DashboardView Rio service requests", () => {
  beforeEach(() => {
    cleanup();
    vi.clearAllMocks();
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
    expect(screen.getByText(`Service · ${nextState}`)).toBeVisible();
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
