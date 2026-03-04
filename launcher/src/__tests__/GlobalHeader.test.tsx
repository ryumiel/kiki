import { describe, it, expect, beforeEach } from "vitest";
import { render, screen, cleanup } from "@testing-library/react";
import { GlobalHeader } from "../components/layout/GlobalHeader";
import type { UnifiedState } from "../core/coreApi";

function makeState(overrides: {
  coreConnected?: boolean;
  dcsConnected?: boolean;
  vaicomConnected?: boolean;
  agentConnected?: boolean;
} = {}): { coreConnected: boolean; coreState: UnifiedState } {
  const { dcsConnected = false, vaicomConnected = false, agentConnected = false } = overrides;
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
      power_state: {},
    },
  };
}

function getPillEl(label: string): Element {
  return screen.getByText(new RegExp(`${label}:`)).closest(".status-pill")!;
}

describe("GlobalHeader status pills", () => {
  beforeEach(() => {
    cleanup();
  });

  it("all disconnected on mount → all pills have waiting class", () => {
    const { coreConnected, coreState } = makeState();
    render(
      <GlobalHeader
        appVersion="1.0"
        appMode="prod"
        coreConnected={coreConnected}
        coreState={coreState}
      />,
    );
    expect(getPillEl("Core").classList.contains("waiting")).toBe(true);
    expect(getPillEl("DCS").classList.contains("waiting")).toBe(true);
    expect(getPillEl("VAICOM").classList.contains("waiting")).toBe(true);
    expect(getPillEl("Agent").classList.contains("waiting")).toBe(true);
  });

  it("all connected → all pills have ok class", () => {
    const { coreConnected, coreState } = makeState({
      coreConnected: true,
      dcsConnected: true,
      vaicomConnected: true,
      agentConnected: true,
    });
    render(
      <GlobalHeader
        appVersion="1.0"
        appMode="prod"
        coreConnected={coreConnected}
        coreState={coreState}
      />,
    );
    expect(getPillEl("Core").classList.contains("ok")).toBe(true);
    expect(getPillEl("DCS").classList.contains("ok")).toBe(true);
    expect(getPillEl("VAICOM").classList.contains("ok")).toBe(true);
    expect(getPillEl("Agent").classList.contains("ok")).toBe(true);
  });

  it("coreConnected true then false → Core pill has error, others waiting", () => {
    const { rerender } = render(
      <GlobalHeader
        appVersion="1.0"
        appMode="prod"
        coreConnected={true}
        coreState={makeState({ coreConnected: true }).coreState}
      />,
    );
    // Now disconnect core
    rerender(
      <GlobalHeader
        appVersion="1.0"
        appMode="prod"
        coreConnected={false}
        coreState={makeState().coreState}
      />,
    );
    expect(getPillEl("Core").classList.contains("error")).toBe(true);
    expect(getPillEl("DCS").classList.contains("waiting")).toBe(true);
    expect(getPillEl("VAICOM").classList.contains("waiting")).toBe(true);
    expect(getPillEl("Agent").classList.contains("waiting")).toBe(true);
  });

  it("VAICOM disconnected after connection → warning class (not error)", () => {
    const { rerender } = render(
      <GlobalHeader
        appVersion="1.0"
        appMode="prod"
        coreConnected={false}
        coreState={makeState({ vaicomConnected: true }).coreState}
      />,
    );
    // Now disconnect VAICOM
    rerender(
      <GlobalHeader
        appVersion="1.0"
        appMode="prod"
        coreConnected={false}
        coreState={makeState().coreState}
      />,
    );
    const pill = getPillEl("VAICOM");
    expect(pill.classList.contains("warning")).toBe(true);
    expect(pill.classList.contains("error")).toBe(false);
    expect(pill.textContent).toContain("LOST");
  });
});
