import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { Sidebar, type ViewTab } from "../components/layout/Sidebar";
import { useConnectionStore } from "../stores/connectionStore";

beforeEach(() => {
  cleanup();
  useConnectionStore.getState().reset();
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

  it.each([
    false,
    true,
  ])("preserves manual collapsed=%s through health updates", (collapsed) => {
    render(<Sidebar activeTab="telemetry" setActiveTab={() => {}} />);
    const header = screen.getByRole("button", { name: "Monitor & Debug" });
    if (collapsed) fireEvent.click(header);
    act(() =>
      useConnectionStore.setState({ hydratedOnce: true, coreConnected: true }),
    );
    act(() => useConnectionStore.setState({ reconnecting: true }));
    expect(header.getAttribute("aria-expanded")).toBe(String(!collapsed));
    expect(
      screen.getAllByRole("button", { name: "Telemetry", current: "page" }),
    ).toHaveLength(1);
    expect(screen.queryByText("Action Feed") !== null).toBe(!collapsed);
  });

  it.each(["Enter", " "])("toggles with %s and retains focus", (key) => {
    render(<Sidebar activeTab="telemetry" setActiveTab={() => {}} />);
    const header = screen.getByRole("button", { name: "Monitor & Debug" });
    header.focus();
    fireEvent.keyDown(header, { key });
    expect(header.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(header);
    expect(screen.getByRole("button", { name: "Telemetry" }).className).toBe(
      "active",
    );
    fireEvent.keyDown(header, { key });
    expect(header.getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(header);
  });

  it("keeps only the active monitor child visible as shortcuts change destinations", () => {
    function Navigation() {
      const [tab, setTab] = useState<ViewTab>("telemetry");
      return <Sidebar activeTab={tab} setActiveTab={setTab} />;
    }
    render(<Navigation />);
    const header = screen.getByRole("button", { name: "Monitor & Debug" });
    fireEvent.click(header);
    fireEvent.keyDown(document, { key: "9", ctrlKey: true });
    expect(
      screen.getByRole("button", { name: "Action Feed", current: "page" }),
    ).toBeDefined();
    expect(screen.queryByText("Telemetry")).toBeNull();
    fireEvent.keyDown(document, { key: "h", ctrlKey: true });
    expect(
      screen.getByRole("button", { name: "Launch Readiness", current: "page" }),
    ).toBeDefined();
    expect(screen.queryByText("Action Feed")).toBeNull();
    expect(header.getAttribute("aria-expanded")).toBe("false");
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
