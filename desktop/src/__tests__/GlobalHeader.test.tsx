import { cleanup, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { GlobalHeader } from "../components/layout/GlobalHeader";
import type { UnifiedState } from "../core/coreApi";
import { useUiStore } from "../stores/uiStore";
import { useWorldStore } from "../stores/worldStore";

function makeState(
  overrides: {
    coreConnected?: boolean;
    dcsConnected?: boolean;
    vaicomConnected?: boolean;
    agentConnected?: boolean;
  } = {},
): { coreConnected: boolean; coreState: UnifiedState } {
  const {
    dcsConnected = false,
    vaicomConnected = false,
    agentConnected = false,
  } = overrides;
  return {
    coreConnected: overrides.coreConnected ?? false,
    coreState: {
      version: "1.0",
      revision: 1,
      status: {
        dcsBios: { connected: dcsConnected, stale: false, epoch: 0 },
        vaicomState: { connected: vaicomConnected, stale: false, epoch: 0 },
        vaicomEvents: { connected: false, stale: false, epoch: 0 },
        dcsLua: { connected: false, stale: false, epoch: 0 },
        agent: { connected: agentConnected, stale: false, epoch: 0 },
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
    },
  };
}

function seedStores(opts: {
  coreConnected?: boolean;
  dcsConnected?: boolean;
  vaicomConnected?: boolean;
  agentConnected?: boolean;
  appVersion?: string;
  appMode?: string;
}) {
  const { coreConnected, coreState } = makeState(opts);
  useWorldStore.setState({ coreConnected, coreState });
  useUiStore.setState({
    appVersion: opts.appVersion ?? "1.0",
    appMode: opts.appMode ?? "prod",
  });
}

function getPillEl(label: string): HTMLElement {
  const pill = screen
    .getByText(new RegExp(`${label}:`))
    .closest(".status-pill");
  if (!(pill instanceof HTMLElement)) {
    throw new Error(`Missing status pill for ${label}`);
  }
  return pill;
}

describe("GlobalHeader status pills", () => {
  beforeEach(() => {
    cleanup();
    // Reset stores to initial state
    useWorldStore.setState({ coreConnected: false, coreState: null });
    useUiStore.setState({ appVersion: "", appMode: "" });
  });

  it("all disconnected on mount → all pills have waiting class", () => {
    seedStores({});
    render(<GlobalHeader />);
    expect(getPillEl("Core").classList.contains("waiting")).toBe(true);
    expect(getPillEl("DCS").classList.contains("waiting")).toBe(true);
    expect(getPillEl("VAICOM").classList.contains("waiting")).toBe(true);
    expect(getPillEl("Agent").classList.contains("waiting")).toBe(true);
  });

  it("all connected → all pills have ok class", () => {
    seedStores({
      coreConnected: true,
      dcsConnected: true,
      vaicomConnected: true,
      agentConnected: true,
    });
    render(<GlobalHeader />);
    expect(getPillEl("Core").classList.contains("ok")).toBe(true);
    expect(getPillEl("DCS").classList.contains("ok")).toBe(true);
    expect(getPillEl("VAICOM").classList.contains("ok")).toBe(true);
    expect(getPillEl("Agent").classList.contains("ok")).toBe(true);
  });

  it("coreConnected true then false → Core pill has error, others waiting", () => {
    seedStores({ coreConnected: true });
    const { rerender } = render(<GlobalHeader />);
    // Now disconnect core
    useWorldStore.setState({
      coreConnected: false,
      coreState: makeState().coreState,
    });
    rerender(<GlobalHeader />);
    expect(getPillEl("Core").classList.contains("error")).toBe(true);
    expect(getPillEl("DCS").classList.contains("waiting")).toBe(true);
    expect(getPillEl("VAICOM").classList.contains("waiting")).toBe(true);
    expect(getPillEl("Agent").classList.contains("waiting")).toBe(true);
  });

  it("VAICOM disconnected after connection → warning class (not error)", () => {
    seedStores({ vaicomConnected: true });
    const { rerender } = render(<GlobalHeader />);
    // Now disconnect VAICOM
    useWorldStore.setState({
      coreConnected: false,
      coreState: makeState().coreState,
    });
    rerender(<GlobalHeader />);
    const pill = getPillEl("VAICOM");
    expect(pill.classList.contains("warning")).toBe(true);
    expect(pill.classList.contains("error")).toBe(false);
    expect(pill.textContent).toContain("LOST");
  });
});

describe("GlobalHeader reconnection banner", () => {
  beforeEach(() => {
    cleanup();
    useWorldStore.setState({
      coreConnected: false,
      coreState: null,
      reconnecting: false,
      reconnectAttempt: 0,
      retryController: null,
    });
    useUiStore.setState({ appVersion: "1.0", appMode: "prod" });
  });

  it("does not render banner when reconnecting=false", () => {
    useWorldStore.setState({ reconnecting: false });
    render(<GlobalHeader />);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText(/Reconnecting/)).toBeNull();
  });

  it("renders amber banner when reconnecting=true", () => {
    useWorldStore.setState({ reconnecting: true, reconnectAttempt: 1 });
    render(<GlobalHeader />);
    const banner = screen.getByRole("alert");
    expect(banner).toBeTruthy();
    expect(banner.textContent).toContain("Reconnecting");
    expect(banner.textContent).toContain("1");
  });

  it("shows attempt count in banner", () => {
    useWorldStore.setState({ reconnecting: true, reconnectAttempt: 5 });
    render(<GlobalHeader />);
    expect(screen.getByRole("alert").textContent).toContain("5");
  });

  it("renders Retry Now button when reconnecting=true", () => {
    useWorldStore.setState({ reconnecting: true, reconnectAttempt: 1 });
    render(<GlobalHeader />);
    expect(screen.getByRole("button", { name: /retry now/i })).toBeTruthy();
  });

  it("Retry Now button calls retryNow action", async () => {
    const retryNow = vi.fn();
    useWorldStore.setState((s) => ({
      ...s,
      reconnecting: true,
      reconnectAttempt: 1,
      retryNow,
    }));
    render(<GlobalHeader />);
    const btn = screen.getByRole("button", { name: /retry now/i });
    btn.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    expect(retryNow).toHaveBeenCalledTimes(1);
  });

  it("banner disappears when reconnecting transitions to false", () => {
    useWorldStore.setState({ reconnecting: true, reconnectAttempt: 2 });
    const { rerender } = render(<GlobalHeader />);
    expect(screen.getByRole("alert")).toBeTruthy();

    useWorldStore.setState({ reconnecting: false });
    rerender(<GlobalHeader />);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("banner is outside <header> DOM element", () => {
    useWorldStore.setState({ reconnecting: true, reconnectAttempt: 1 });
    const { container } = render(<GlobalHeader />);
    const header = container.querySelector("header");
    const banner = screen.getByRole("alert");
    expect(header).toBeTruthy();
    expect(header?.contains(banner)).toBe(false);
  });
});
