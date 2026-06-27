import { cleanup, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TranscriptView } from "../components/views/TranscriptView";
import { useConnectivityStore } from "../stores/connectivityStore";
import { useSessionStore } from "../stores/sessionStore";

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
    expect(screen.getByText("Rio Disconnected")).toBeDefined();
  });
});
