import { cleanup, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { DashboardView } from "../components/views/DashboardView";
import type { ProcessStatus } from "../core/processApi";
import { useSessionStore } from "../stores/sessionStore";
import { useWorldStore } from "../stores/worldStore";

// ── Mocks ─────────────────────────────────────────────────────────────────

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../core/processApi", () => ({
  startAgent: vi.fn(),
  stopAgent: vi.fn(),
  restartAgent: vi.fn(),
  getProcessStatus: vi.fn(),
  getAppMode: vi.fn(),
}));

// ── Helpers ────────────────────────────────────────────────────────────────

function renderDashboard(processStatus: ProcessStatus[]) {
  useWorldStore.setState({
    coreState: null,
    coreConnected: false,
    processStatus,
  });
  useSessionStore.setState({ messages: [] });
  return render(<DashboardView />);
}

// ── Tests ─────────────────────────────────────────────────────────────────

describe("DashboardView — renderCoreServiceRow", () => {
  beforeEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("shows Failed status with reason and error class when state is { Failed: string }", () => {
    renderDashboard([
      {
        name: "Core",
        state: { Failed: "segfault" },
        pid: null,
        uptime_seconds: null,
      },
    ]);
    const failedText = screen.getByText("Failed: segfault");
    expect(failedText).toBeDefined();
    expect(failedText.className).toContain("error");
  });

  it("shows Stopped with warning class and not Running when state is Stopped", () => {
    renderDashboard([
      { name: "Core", state: "Stopped", pid: null, uptime_seconds: null },
    ]);
    const stoppedText = screen.getByText("Stopped");
    expect(stoppedText).toBeDefined();
    expect(stoppedText.className).toContain("warning");
    expect(screen.queryByText("Running (in-process)")).toBeNull();
  });

  it("shows Running (in-process) with ok class when state is Running", () => {
    renderDashboard([
      { name: "Core", state: "Running", pid: null, uptime_seconds: null },
    ]);
    const runningText = screen.getByText("Running (in-process)");
    expect(runningText).toBeDefined();
    expect(runningText.className).toContain("ok");
  });

  it("shows Starting... with warning class when state is Starting", () => {
    renderDashboard([
      { name: "Core", state: "Starting", pid: null, uptime_seconds: null },
    ]);
    const startingText = screen.getByText("Starting...");
    expect(startingText).toBeDefined();
    expect(startingText.className).toContain("warning");
  });

  it("shows Stopping... with warning class when state is Stopping", () => {
    renderDashboard([
      { name: "Core", state: "Stopping", pid: null, uptime_seconds: null },
    ]);
    const stoppingText = screen.getByText("Stopping...");
    expect(stoppingText).toBeDefined();
    expect(stoppingText.className).toContain("warning");
  });

  it("shows Running (in-process) with ok class when no Core proc found", () => {
    renderDashboard([]);
    const runningText = screen.getByText("Running (in-process)");
    expect(runningText).toBeDefined();
    expect(runningText.className).toContain("ok");
  });
});
