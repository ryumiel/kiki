import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { Sidebar } from "../components/layout/Sidebar";
import type { UnifiedState } from "../core/coreApi";
import { useWorldStore } from "../stores/worldStore";

function makeCoreState(version: string): UnifiedState {
  return {
    version,
    revision: 1,
    status: {
      dcsBios: { connected: false, stale: false, epoch: 0 },
      vaicomState: { connected: false, stale: false, epoch: 0 },
      vaicomEvents: { connected: false, stale: false, epoch: 0 },
      dcsLua: { connected: false, stale: false, epoch: 0 },
      agent: { connected: false, stale: false, epoch: 0 },
    },
    snapshot: { kinematics: {}, phase: "startup", phase_confidence: 0 },
    engine: {},
    fuel: {},
    controls: {},
    systems: {},
    warnings: {},
    armament: {},
    identity: {},
    power_state: null,
  };
}

beforeEach(() => {
  cleanup();
  useWorldStore.setState({ coreState: null });
});

describe("Sidebar — section rendering", () => {
  it("renders all three section headers", () => {
    render(<Sidebar activeTab="dashboard" setActiveTab={() => {}} />);
    expect(screen.getByText("Pre-Flight")).toBeDefined();
    expect(screen.getByText("In-Flight")).toBeDefined();
    expect(screen.getByText(/Monitor/)).toBeDefined();
  });

  it("renders all pre-flight tabs", () => {
    render(<Sidebar activeTab="dashboard" setActiveTab={() => {}} />);
    expect(screen.getByText("Launch Readiness")).toBeDefined();
    expect(screen.getByText("System Health")).toBeDefined();
    expect(screen.getByText("Settings")).toBeDefined();
  });

  it("renders all in-flight tabs", () => {
    render(<Sidebar activeTab="dashboard" setActiveTab={() => {}} />);
    expect(screen.getByText("Comms & Transcripts")).toBeDefined();
    expect(screen.getByText("Voice HUD")).toBeDefined();
    expect(screen.getByText("Radio Panel")).toBeDefined();
    expect(screen.getByText("What Can I Say?")).toBeDefined();
    expect(screen.getByText("Session Timeline")).toBeDefined();
  });

  it("renders monitor & debug tabs when expanded", () => {
    render(<Sidebar activeTab="dashboard" setActiveTab={() => {}} />);
    expect(screen.getByText("Action Feed")).toBeDefined();
    expect(screen.getByText("Telemetry")).toBeDefined();
    expect(screen.getByText("Intent Testing")).toBeDefined();
    expect(screen.getByText("Dashboard")).toBeDefined();
  });
});

describe("Sidebar — active tab highlighting", () => {
  it("marks the active tab button with class 'active'", () => {
    render(<Sidebar activeTab="voice-hud" setActiveTab={() => {}} />);
    const btn = screen.getByText("Voice HUD");
    expect(btn.className).toContain("active");
  });

  it("does not mark inactive tab with class 'active'", () => {
    render(<Sidebar activeTab="voice-hud" setActiveTab={() => {}} />);
    const btn = screen.getByText("Settings");
    expect(btn.className).not.toContain("active");
  });
});

describe("Sidebar — tab navigation", () => {
  it("calls setActiveTab when clicking a tab", () => {
    const setTab = vi.fn();
    render(<Sidebar activeTab="dashboard" setActiveTab={setTab} />);
    fireEvent.click(screen.getByText("Settings"));
    expect(setTab).toHaveBeenCalledWith("settings");
  });

  it("calls setActiveTab with 'launch-readiness' when clicking Launch Readiness", () => {
    const setTab = vi.fn();
    render(<Sidebar activeTab="dashboard" setActiveTab={setTab} />);
    fireEvent.click(screen.getByText("Launch Readiness"));
    expect(setTab).toHaveBeenCalledWith("launch-readiness");
  });
});

describe("Sidebar — MONITOR section collapse/expand", () => {
  it("starts expanded (monitor tabs visible)", () => {
    render(<Sidebar activeTab="dashboard" setActiveTab={() => {}} />);
    expect(screen.getByText("Action Feed")).toBeDefined();
  });

  it("collapses monitor section when header is clicked", () => {
    render(<Sidebar activeTab="dashboard" setActiveTab={() => {}} />);
    const header = screen.getByText(/Monitor/);
    fireEvent.click(header);
    expect(screen.queryByText("Action Feed")).toBeNull();
    expect(screen.queryByText("Telemetry")).toBeNull();
  });

  it("expands monitor section when header is clicked again", () => {
    render(<Sidebar activeTab="dashboard" setActiveTab={() => {}} />);
    const header = screen.getByText(/Monitor/);
    fireEvent.click(header); // collapse
    fireEvent.click(header); // expand
    expect(screen.getByText("Action Feed")).toBeDefined();
  });

  it("auto-collapses monitor section when coreState becomes non-null", async () => {
    render(<Sidebar activeTab="dashboard" setActiveTab={() => {}} />);
    // Initially expanded
    expect(screen.getByText("Action Feed")).toBeDefined();
    // Simulate health data arriving
    useWorldStore.setState({ coreState: makeCoreState("1.0") });
    // After state update, MONITOR should collapse
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByText("Action Feed")).toBeNull();
  });

  it("does NOT auto-collapse again after manual re-expand", async () => {
    render(<Sidebar activeTab="dashboard" setActiveTab={() => {}} />);
    // Trigger auto-collapse
    useWorldStore.setState({ coreState: makeCoreState("1.0") });
    await new Promise((r) => setTimeout(r, 50));
    // Manually expand
    const header = screen.getByText(/Monitor/);
    fireEvent.click(header);
    expect(screen.getByText("Action Feed")).toBeDefined();
    // Additional coreState updates should NOT collapse it again
    useWorldStore.setState({ coreState: makeCoreState("1.1") });
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.getByText("Action Feed")).toBeDefined();
  });
});

describe("Sidebar — keyboard shortcut handler", () => {
  it("Ctrl+H navigates to launch-readiness", () => {
    const setTab = vi.fn();
    render(<Sidebar activeTab="dashboard" setActiveTab={setTab} />);
    fireEvent.keyDown(document, { key: "h", ctrlKey: true });
    expect(setTab).toHaveBeenCalledWith("launch-readiness");
  });

  it("Ctrl+T navigates to session-timeline", () => {
    const setTab = vi.fn();
    render(<Sidebar activeTab="dashboard" setActiveTab={setTab} />);
    fireEvent.keyDown(document, { key: "t", ctrlKey: true });
    expect(setTab).toHaveBeenCalledWith("session-timeline");
  });

  it("Ctrl+K navigates to callability", () => {
    const setTab = vi.fn();
    render(<Sidebar activeTab="dashboard" setActiveTab={setTab} />);
    fireEvent.keyDown(document, { key: "k", ctrlKey: true });
    expect(setTab).toHaveBeenCalledWith("callability");
  });

  it("Ctrl+1 navigates to first positional tab (launch-readiness)", () => {
    const setTab = vi.fn();
    render(<Sidebar activeTab="dashboard" setActiveTab={setTab} />);
    fireEvent.keyDown(document, { key: "1", ctrlKey: true });
    expect(setTab).toHaveBeenCalledWith("launch-readiness");
  });

  it("Ctrl+3 navigates to third positional tab (settings)", () => {
    const setTab = vi.fn();
    render(<Sidebar activeTab="dashboard" setActiveTab={setTab} />);
    fireEvent.keyDown(document, { key: "3", ctrlKey: true });
    expect(setTab).toHaveBeenCalledWith("settings");
  });

  it("does not fire on non-ctrl key", () => {
    const setTab = vi.fn();
    render(<Sidebar activeTab="dashboard" setActiveTab={setTab} />);
    fireEvent.keyDown(document, { key: "h", ctrlKey: false });
    expect(setTab).not.toHaveBeenCalled();
  });
});
