import { cleanup, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TelemetryView } from "../components/views/TelemetryView";
import type { UnifiedState } from "../core/coreApi";
import { useConnectionStore } from "../stores/connectionStore";
import { useWorldStore } from "../stores/worldStore";

function makeCoreState(overrides: Partial<UnifiedState> = {}): UnifiedState {
  return {
    version: "1.0",
    revision: 1,
    status: {
      dcs_bios: { connected: true, stale: false, epoch: 1 },
      vaicom_state: { connected: false, stale: false, epoch: 1 },
      vaicom_events: { connected: true, stale: false, epoch: 1 },
      dcs_lua: { connected: true, stale: false, epoch: 1 },
      rio: { connected: true, stale: false, epoch: 1 },
    },
    snapshot: { phase: "Startup", phase_confidence: 0 },
    bios: {},
    lua: {},
    derived: { power_state: "unknown", phase: "Startup", phase_confidence: 0 },
    ...overrides,
  };
}

function renderTelemetry() {
  return render(
    <TelemetryView
      openStateViewer={vi.fn()}
      copyStateToClipboard={vi.fn()}
      copyFeedback="Copy JSON"
    />,
  );
}

describe("TelemetryView", () => {
  beforeEach(() => {
    cleanup();
    useConnectionStore.getState().reset();
    useWorldStore.getState().reset();
  });

  it("uses connectionStore coreConnected to gate raw worldStore inspection", () => {
    useConnectionStore.setState({ coreConnected: false });
    useWorldStore.getState().commitRawState(makeCoreState());

    renderTelemetry();

    expect(screen.getAllByText("Core API disconnected.")).toHaveLength(2);
    expect(screen.queryByText("View State")).toBeNull();
    expect(screen.queryByText("Copy JSON")).toBeNull();
  });

  it("renders status and raw actions from worldStore coreState when connected", () => {
    useConnectionStore.setState({ coreConnected: true });
    useWorldStore.getState().commitRawState(makeCoreState());

    renderTelemetry();

    expect(screen.getByText("DCS:")).toBeDefined();
    expect(screen.getByText("VAICOM:")).toBeDefined();
    expect(screen.getByText("Rio:")).toBeDefined();
    expect(screen.getAllByText("Connected")).toHaveLength(2);
    expect(screen.getByText("Disconnected")).toBeDefined();
    expect(screen.getByText("View State")).toBeDefined();
    expect(screen.getByText("Copy JSON")).toBeDefined();
  });

  it("distinguishes a connected Core awaiting its first state", () => {
    useConnectionStore.setState({ coreConnected: true });
    renderTelemetry();
    expect(
      screen.getAllByText("Waiting for the first Core state."),
    ).toHaveLength(2);
    expect(screen.queryByText("Core API disconnected.")).toBeNull();
    expect(screen.queryByText("View State")).toBeNull();
    expect(screen.queryByText("Copy JSON")).toBeNull();
  });
});
