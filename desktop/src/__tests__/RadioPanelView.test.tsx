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
    roster_observed: true,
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
    expect(screen.getByText("Comms or mission data unavailable")).toBeDefined();
  });

  it("distinguishes a received empty roster, including empty categories", () => {
    useFlightStore.setState({
      comms: { ...makeComms(), recipients: { AWACS: [] } },
    });
    render(<RadioPanelView />);
    expect(
      screen.getByText("No contacts in the received roster"),
    ).toBeDefined();
    expect(screen.getByText("ARC-159")).toBeDefined();
  });

  it("retains received contacts when mission metadata is missing", () => {
    const comms = {
      ...makeComms(),
      mission: {},
    };
    useFlightStore.setState({ comms });
    render(<RadioPanelView />);
    expect(screen.getByText("Darkstar")).toBeDefined();
  });

  it("reports unavailable mission data instead of an empty roster", () => {
    const comms = {
      ...makeComms(),
      mission: {},
      roster_observed: true,
      recipients: {},
    };
    useFlightStore.setState({ comms });
    render(<RadioPanelView />);
    expect(screen.getByText("Comms or mission data unavailable")).toBeDefined();
  });

  it("treats older empty payloads and reset state as unavailable", () => {
    const { roster_observed: _observed, ...oldComms } = makeComms();
    useFlightStore.setState({ comms: { ...oldComms, recipients: {} } });
    const view = render(<RadioPanelView />);
    expect(screen.getByText("Roster not yet observed")).toBeDefined();
    useFlightStore.setState({
      comms: { ...makeComms(), roster_observed: false },
    });
    view.rerender(<RadioPanelView />);
    expect(screen.queryByText("Darkstar")).toBeNull();
    expect(screen.getByText("Roster not yet observed")).toBeDefined();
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
