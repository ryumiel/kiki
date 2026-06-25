import { cleanup, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { RadioPanelView } from "../components/views/RadioPanelView";
import type { CommsChangedPayload } from "../contracts/CommsChangedPayload";
import { useFlightStore } from "../stores/flightStore";

function makeComms(): CommsChangedPayload {
  return {
    mission: {
      title: "Case I Recovery",
      theatre: "Caucasus",
      multiplayer: true,
    },
    player: {
      callsign: "Kiki 1-1",
      username: "pilot",
      coalition: "blue",
      airborne: false,
    },
    radios: [
      {
        name: "ARC-159",
        frequency_mhz: 305,
        modulation: "AM",
        guard: true,
      },
    ],
    recipients: {
      AWACS: [
        {
          id_: 7,
          callsign: "Darkstar",
          type: "AWACS",
          freq: 251,
        },
      ],
    },
  };
}

describe("RadioPanelView", () => {
  beforeEach(() => {
    cleanup();
    useFlightStore.getState().reset();
  });

  it("renders empty mission, radio, and contact states from null flightStore comms", () => {
    render(<RadioPanelView />);

    expect(screen.getAllByText("Mission")).toHaveLength(2);
    expect(screen.getByText("Player")).toBeDefined();
    expect(screen.getByText("No radio data available")).toBeDefined();
    expect(screen.getByText("No contacts available")).toBeDefined();
  });

  it("renders populated radio and contact state from flightStore comms", () => {
    useFlightStore.setState({ comms: makeComms() });

    render(<RadioPanelView />);

    expect(screen.getByText("Case I Recovery")).toBeDefined();
    expect(screen.getByText("Kiki 1-1")).toBeDefined();
    expect(screen.getByText("Caucasus")).toBeDefined();
    expect(screen.getByText("ARC-159")).toBeDefined();
    expect(screen.getByText("305.000 MHz")).toBeDefined();
    expect(screen.getByText("GRD")).toBeDefined();
    expect(screen.getAllByText("AWACS")).toHaveLength(2);
    expect(screen.getByText("Darkstar")).toBeDefined();
    expect(screen.getByText(/251\.000\s*MHz/)).toBeDefined();
  });
});
