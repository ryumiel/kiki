import { cleanup, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { GlobalHeader } from "../components/layout/GlobalHeader";
import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import { useConnectionStore } from "../stores/connectionStore";
import { useConnectivityStore } from "../stores/connectivityStore";
import { useUiStore } from "../stores/uiStore";

function makeConnectivity(
  overrides: {
    dcsConnected?: boolean;
    vaicomConnected?: boolean;
    rioConnected?: boolean;
  } = {},
): ConnectivityChangedPayload {
  const {
    dcsConnected = false,
    vaicomConnected = false,
    rioConnected = false,
  } = overrides;
  return {
    dcs_bios: { connected: dcsConnected, stale: false, epoch: 0 },
    vaicom_state: { connected: vaicomConnected, stale: false, epoch: 0 },
    vaicom_events: { connected: false, stale: false, epoch: 0 },
    dcs_lua: { connected: false, stale: false, epoch: 0 },
    rio: { connected: rioConnected, stale: false, epoch: 0 },
  };
}

function seedStores(opts: {
  coreConnected?: boolean;
  dcsConnected?: boolean;
  vaicomConnected?: boolean;
  rioConnected?: boolean;
  appVersion?: string;
  appMode?: string;
}) {
  useConnectionStore.setState({ coreConnected: opts.coreConnected ?? false });
  useConnectivityStore.setState({ connectivity: makeConnectivity(opts) });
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
    useConnectionStore.getState().reset();
    useConnectivityStore.getState().reset();
    useUiStore.setState({ appVersion: "", appMode: "" });
  });

  it("all disconnected on mount → all pills have waiting class", () => {
    seedStores({});
    render(<GlobalHeader />);
    expect(getPillEl("Core").classList.contains("waiting")).toBe(true);
    expect(getPillEl("DCS").classList.contains("waiting")).toBe(true);
    expect(getPillEl("VAICOM").classList.contains("waiting")).toBe(true);
    expect(getPillEl("Rio").classList.contains("waiting")).toBe(true);
  });

  it("all connected → all pills have ok class", () => {
    seedStores({
      coreConnected: true,
      dcsConnected: true,
      vaicomConnected: true,
      rioConnected: true,
    });
    render(<GlobalHeader />);
    expect(getPillEl("Core").classList.contains("ok")).toBe(true);
    expect(getPillEl("DCS").classList.contains("ok")).toBe(true);
    expect(getPillEl("VAICOM").classList.contains("ok")).toBe(true);
    expect(getPillEl("Rio").classList.contains("ok")).toBe(true);
  });

  it("coreConnected true then false → Core pill has error, others waiting", () => {
    seedStores({ coreConnected: true });
    const { rerender } = render(<GlobalHeader />);
    // Now disconnect core
    useConnectionStore.setState({
      coreConnected: false,
    });
    rerender(<GlobalHeader />);
    expect(getPillEl("Core").classList.contains("error")).toBe(true);
    expect(getPillEl("DCS").classList.contains("waiting")).toBe(true);
    expect(getPillEl("VAICOM").classList.contains("waiting")).toBe(true);
    expect(getPillEl("Rio").classList.contains("waiting")).toBe(true);
  });

  it("VAICOM disconnected after connection → warning class (not error)", () => {
    seedStores({ vaicomConnected: true });
    const { rerender } = render(<GlobalHeader />);
    // Now disconnect VAICOM
    useConnectionStore.setState({ coreConnected: false });
    useConnectivityStore.setState({ connectivity: makeConnectivity() });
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
    useConnectionStore.getState().reset();
    useConnectivityStore.getState().reset();
    useConnectionStore.setState({
      coreConnected: false,
      reconnecting: false,
      reconnectAttempt: 0,
      retryController: null,
    });
    useUiStore.setState({ appVersion: "1.0", appMode: "prod" });
  });

  it("does not render banner when reconnecting=false", () => {
    useConnectionStore.setState({ reconnecting: false });
    render(<GlobalHeader />);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText(/Reconnecting/)).toBeNull();
  });

  it("renders amber banner when reconnecting=true", () => {
    useConnectionStore.setState({ reconnecting: true, reconnectAttempt: 1 });
    render(<GlobalHeader />);
    const banner = screen.getByRole("alert");
    expect(banner).toBeTruthy();
    expect(banner.textContent).toContain("Reconnecting");
    expect(banner.textContent).toContain("1");
  });

  it("shows attempt count in banner", () => {
    useConnectionStore.setState({ reconnecting: true, reconnectAttempt: 5 });
    render(<GlobalHeader />);
    expect(screen.getByRole("alert").textContent).toContain("5");
  });

  it("renders Retry Now button when reconnecting=true", () => {
    useConnectionStore.setState({ reconnecting: true, reconnectAttempt: 1 });
    render(<GlobalHeader />);
    expect(screen.getByRole("button", { name: /retry now/i })).toBeTruthy();
  });

  it("Retry Now button calls retryNow action", async () => {
    const retryNow = vi.fn();
    useConnectionStore.setState((s) => ({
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
    useConnectionStore.setState({ reconnecting: true, reconnectAttempt: 2 });
    const { rerender } = render(<GlobalHeader />);
    expect(screen.getByRole("alert")).toBeTruthy();

    useConnectionStore.setState({ reconnecting: false });
    rerender(<GlobalHeader />);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("banner is outside <header> DOM element", () => {
    useConnectionStore.setState({ reconnecting: true, reconnectAttempt: 1 });
    const { container } = render(<GlobalHeader />);
    const header = container.querySelector("header");
    const banner = screen.getByRole("alert");
    expect(header).toBeTruthy();
    expect(header?.contains(banner)).toBe(false);
  });
});
