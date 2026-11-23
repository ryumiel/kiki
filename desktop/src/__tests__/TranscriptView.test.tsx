import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TranscriptView } from "../components/views/TranscriptView";
import { useConnectivityStore } from "../stores/connectivityStore";
import { useSessionStore } from "../stores/sessionStore";
import { useUiStore } from "../stores/uiStore";

vi.mock("../core/pttApi", () => ({
  getPttSlotInfo: vi.fn().mockResolvedValue([]),
}));

function seedRioConnected(connected: boolean) {
  useConnectivityStore.setState({
    connectivity: {
      dcs_bios: { connected: false, stale: false, epoch: 0 },
      vaicom_state: { connected: false, stale: false, epoch: 0 },
      vaicom_events: { connected: false, stale: false, epoch: 0 },
      dcs_lua: { connected: false, stale: false, epoch: 0 },
      rio: { connected, stale: false, epoch: 0 },
    },
  });
}

describe("TranscriptView", () => {
  beforeEach(() => {
    cleanup();
    useConnectivityStore.getState().reset();
    useSessionStore.setState({
      messages: [],
      rioStatus: "idle",
    });
  });

  it("uses connectivity store Rio status for the connected banner", () => {
    seedRioConnected(true);
    render(<TranscriptView />);
    expect(screen.getByText("Ready")).toBeDefined();
    expect(screen.queryByText("Rio Disconnected")).toBeNull();
  });

  it("shows disconnected when connectivity store Rio is not connected", () => {
    seedRioConnected(false);
    render(<TranscriptView />);
    const status = screen.getByText("Rio Disconnected");
    const recovery = screen.getByRole("button", { name: "Dashboard Services" });
    const log = screen.getByRole("heading", { name: "Kiki Message Log" });
    const disclosure = screen.getByRole("button", {
      name: "Show Dev PTT Controls",
    });
    expect(
      status.compareDocumentPosition(recovery) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      recovery.compareDocumentPosition(log) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      log.compareDocumentPosition(disclosure) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(disclosure.getAttribute("aria-expanded")).toBe("false");
    expect(disclosure.getAttribute("aria-controls")).toBeNull();
    disclosure.focus();
    fireEvent.click(disclosure);
    expect(disclosure.getAttribute("aria-expanded")).toBe("true");
    const controlledId = disclosure.getAttribute("aria-controls");
    expect(controlledId).toBe("dev-ptt-controls");
    expect(
      document
        .getElementById("dev-ptt-controls")
        ?.contains(screen.getByRole("heading", { name: "Dev PTT Controls" })),
    ).toBe(true);
    fireEvent.click(disclosure);
    expect(disclosure.getAttribute("aria-expanded")).toBe("false");
    expect(disclosure.getAttribute("aria-controls")).toBeNull();
    expect(document.getElementById("dev-ptt-controls")).toBeNull();
    fireEvent.click(recovery);
    expect(useUiStore.getState().activeTab).toBe("dashboard");
  });
});
